//! Links between any two records, next to the built-in ones (a person's
//! company, an opportunity's company and contact).

use std::collections::BTreeSet;

use serde_json::{json, Value};
use uuid::Uuid;

use super::activity::RecordRef;
use super::{invalid, not_found, title_sql};
use crate::Db;

impl Db {
    /// Everything linked to a record: `{object, id, title, label, kind}` with
    /// `kind` `PRIMARY` for built-in relations (changed on the record itself)
    /// and `LINK` for associations, which also have an `associationId`.
    pub async fn associations(
        &self,
        workspace_id: Uuid,
        record: &RecordRef,
    ) -> anyhow::Result<Vec<Value>> {
        let schema = Self::schema(workspace_id)?;
        let built_in: &[(&str, &str, &str)] = match record.object.as_str() {
            "person" => &[
                ("company", "t.id = (SELECT company_id FROM {s}.person WHERE id = $1)", "Company"),
                ("opportunity", "t.point_of_contact_id = $1", "Point of contact"),
            ],
            "company" => &[
                ("person", "t.company_id = $1", "Works at"),
                ("opportunity", "t.company_id = $1", "Company"),
            ],
            "opportunity" => &[
                ("company", "t.id = (SELECT company_id FROM {s}.opportunity WHERE id = $1)", "Company"),
                (
                    "person",
                    "t.id = (SELECT point_of_contact_id FROM {s}.opportunity WHERE id = $1)",
                    "Point of contact",
                ),
            ],
            "task" => &[
                ("person", "t.id IN (SELECT target_person_id FROM {s}.task_target WHERE task_id = $1 AND deleted_at IS NULL)", "About"),
                ("company", "t.id IN (SELECT target_company_id FROM {s}.task_target WHERE task_id = $1 AND deleted_at IS NULL)", "About"),
                ("opportunity", "t.id IN (SELECT target_opportunity_id FROM {s}.task_target WHERE task_id = $1 AND deleted_at IS NULL)", "About"),
            ],
            "note" => &[
                ("person", "t.id IN (SELECT target_person_id FROM {s}.note_target WHERE note_id = $1 AND deleted_at IS NULL)", "About"),
                ("company", "t.id IN (SELECT target_company_id FROM {s}.note_target WHERE note_id = $1 AND deleted_at IS NULL)", "About"),
                ("opportunity", "t.id IN (SELECT target_opportunity_id FROM {s}.note_target WHERE note_id = $1 AND deleted_at IS NULL)", "About"),
            ],
            "lead" => &[
                ("person", "t.id = (SELECT converted_person_id FROM {s}.lead WHERE id = $1)", "Converted to"),
                ("company", "t.id = (SELECT converted_company_id FROM {s}.lead WHERE id = $1)", "Converted to"),
                ("opportunity", "t.id = (SELECT converted_opportunity_id FROM {s}.lead WHERE id = $1)", "Converted to"),
            ],
            _ => &[],
        };
        let mut out = Vec::new();
        for (object, condition, label) in built_in {
            let detail = match *object {
                "person" => "t.job_title",
                "company" => "NULLIF(t.domain_name->>'primaryLinkUrl', '')",
                _ => "(SELECT name FROM {s}.\"crm$pipeline_stage\" s WHERE s.id = t.pipeline_stage_id)",
            };
            let rows: Vec<Value> = sqlx::query_scalar(
                &format!(
                    "SELECT jsonb_build_object('object', '{object}', 'id', t.id, 'title', {title},
                            'detail', {detail}, 'label', '{label}', 'kind', 'PRIMARY'{amount})
                       FROM {{s}}.{object} t WHERE t.deleted_at IS NULL AND {condition}
                      ORDER BY t.created_at DESC LIMIT 200",
                    title = title_sql(object, "t"),
                    amount = if *object == "opportunity" {
                        ", 'amount', t.amount"
                    } else {
                        ""
                    },
                )
                .replace("{s}", &schema),
            )
            .bind(record.id)
            .fetch_all(&self.pool)
            .await?;
            out.extend(rows);
        }

        let links: Vec<(Uuid, String, Uuid, String)> = sqlx::query_as(&format!(
            "SELECT id, CASE WHEN from_object = $1 AND from_id = $2 THEN to_object ELSE from_object END,
                    CASE WHEN from_object = $1 AND from_id = $2 THEN to_id ELSE from_id END, label
               FROM {schema}.\"crm$association\"
              WHERE (from_object = $1 AND from_id = $2) OR (to_object = $1 AND to_id = $2)
              ORDER BY created_at DESC LIMIT 500"
        ))
        .bind(&record.object)
        .bind(record.id)
        .fetch_all(&self.pool)
        .await?;
        let wanted: BTreeSet<_> = links.iter().map(|l| (l.1.clone(), l.2)).collect();
        let titles = self.record_titles(workspace_id, &wanted, false).await?;
        for (id, object, other, label) in links {
            if let Some(title) = titles.get(&(object.clone(), other)) {
                out.push(
                    json!({"object": object, "id": other, "title": title, "label": label,
                                "kind": "LINK", "associationId": id}),
                );
            }
        }
        Ok(out)
    }

    pub async fn create_association(
        &self,
        workspace_id: Uuid,
        from: &RecordRef,
        to: &RecordRef,
        label: &str,
    ) -> anyhow::Result<Uuid> {
        let label = label.trim();
        if label.chars().count() > 100 {
            return Err(invalid("label must be at most 100 characters"));
        }
        let from = (self.crm_object(workspace_id, &from.object).await?, from.id);
        let to = (self.crm_object(workspace_id, &to.object).await?, to.id);
        if from == to {
            return Err(invalid("A record cannot be linked to itself"));
        }
        let wanted = BTreeSet::from([from.clone(), to.clone()]);
        if self
            .record_titles(workspace_id, &wanted, false)
            .await?
            .len()
            != 2
        {
            return Err(not_found("Record not found"));
        }
        let schema = Self::schema(workspace_id)?;
        // One link per pair and label, whichever side it is made from.
        let (from, to) = if from <= to { (from, to) } else { (to, from) };
        Ok(sqlx::query_scalar(&format!(
            "INSERT INTO {schema}.\"crm$association\" (from_object, from_id, to_object, to_id, label, actor)
             VALUES ($1, $2, $3, $4, $5, core.current_actor())
             ON CONFLICT (from_object, from_id, to_object, to_id, label) DO UPDATE SET label = EXCLUDED.label
             RETURNING id"
        ))
        .bind(&from.0)
        .bind(from.1)
        .bind(&to.0)
        .bind(to.1)
        .bind(label)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn delete_association(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let done = sqlx::query(&format!(
            "DELETE FROM {schema}.\"crm$association\" WHERE id = $1"
        ))
        .bind(id)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(not_found("Association not found"));
        }
        Ok(())
    }
}
