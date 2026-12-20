//! Data quality: records with something missing or wrong, probable
//! duplicates, and merging companies.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::query::{Filter, Join};
use super::{invalid, not_found, title_sql};
use crate::{quote_identifier, Db};

fn rule(field: &str, operator: &str, value: Value) -> Filter {
    Filter::Rule {
        field: field.into(),
        operator: operator.into(),
        value,
    }
}

fn all(conditions: Vec<Filter>) -> Filter {
    Filter::Group {
        op: Join::And,
        conditions,
    }
}

struct Check {
    key: &'static str,
    object: &'static str,
    label: &'static str,
    filter: Filter,
}

fn checks(leads: bool) -> Vec<Check> {
    let empty = |field: &str| rule(field, "isEmpty", Value::Null);
    let open = || rule("stageKind", "eq", json!("OPEN"));
    let check = |key, object, label, filter| Check {
        key,
        object,
        label,
        filter,
    };
    let mut out = vec![
        check(
            "person-no-email",
            "person",
            "People without an email",
            empty("email"),
        ),
        check(
            "person-bad-email",
            "person",
            "People with an email that cannot be right",
            all(vec![
                rule("email", "isNotEmpty", Value::Null),
                rule("emailValid", "eq", json!(false)),
            ]),
        ),
        check(
            "person-no-company",
            "person",
            "People without a company",
            empty("companyId"),
        ),
        check(
            "company-no-owner",
            "company",
            "Companies without an owner",
            empty("accountOwnerId"),
        ),
        check(
            "company-no-website",
            "company",
            "Companies without a website",
            empty("website"),
        ),
        check(
            "company-no-industry",
            "company",
            "Companies without an industry",
            empty("industry"),
        ),
        check(
            "deal-no-owner",
            "opportunity",
            "Open deals without an owner",
            all(vec![open(), empty("ownerId")]),
        ),
        check(
            "deal-no-amount",
            "opportunity",
            "Open deals without an amount",
            all(vec![open(), empty("amount")]),
        ),
        check(
            "deal-no-close-date",
            "opportunity",
            "Open deals without a close date",
            all(vec![open(), empty("closeDate")]),
        ),
        check(
            "deal-late",
            "opportunity",
            "Open deals past their close date",
            all(vec![
                open(),
                rule("closeDate", "notInLastDays", json!(0)),
                rule("closeDate", "isNotEmpty", Value::Null),
            ]),
        ),
        check(
            "deal-stale",
            "opportunity",
            "Open deals without activity for 30 days",
            all(vec![
                open(),
                rule("createdAt", "notInLastDays", json!(30)),
                rule("lastActivityAt", "notInLastDays", json!(30)),
            ]),
        ),
        check(
            "task-no-assignee",
            "task",
            "Open tasks nobody is assigned to",
            all(vec![
                rule("status", "neq", json!("DONE")),
                empty("assigneeId"),
            ]),
        ),
    ];
    if leads {
        let unfinished = || rule("status", "in", json!(["NEW", "CONTACTED", "QUALIFIED"]));
        out.extend([
            check(
                "lead-no-owner",
                "lead",
                "Open leads without an owner",
                all(vec![unfinished(), empty("ownerId")]),
            ),
            check(
                "lead-stale",
                "lead",
                "Open leads without activity for 30 days",
                all(vec![
                    unfinished(),
                    rule("createdAt", "notInLastDays", json!(30)),
                    rule("lastActivityAt", "notInLastDays", json!(30)),
                ]),
            ),
        ]);
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct DuplicatePair {
    pub reason: String,
    pub records: [Value; 2],
}

impl Db {
    /// Each check with the filter that lists its records, and their count.
    pub async fn data_quality(&self, workspace_id: Uuid) -> anyhow::Result<Vec<Value>> {
        let viewer = self.viewer(workspace_id, None, None).await?;
        let mut out = Vec::new();
        let mut fields = std::collections::BTreeMap::new();
        for check in checks(self.has_leads(workspace_id).await?) {
            if !fields.contains_key(check.object) {
                fields.insert(
                    check.object,
                    self.crm_fields(workspace_id, check.object).await?,
                );
            }
            let count = self
                .count_records(
                    workspace_id,
                    check.object,
                    &fields[check.object],
                    &check.filter,
                    &viewer,
                )
                .await?;
            out.push(
                json!({"key": check.key, "object": check.object, "label": check.label,
                            "filter": check.filter, "count": count}),
            );
        }
        Ok(out)
    }

    /// Pairs that look like the same person or company, oldest first. Pairs
    /// marked as different are left out.
    pub async fn duplicates(
        &self,
        workspace_id: Uuid,
        object: &str,
        limit: i64,
    ) -> anyhow::Result<Vec<DuplicatePair>> {
        let schema = Self::schema(workspace_id)?;
        let (keys, detail) = match object {
            "person" => (
                format!(
                    "SELECT id, created_at, 'Same email' AS reason, 1 AS rank, lower(btrim(e)) AS k FROM {schema}.person
                        CROSS JOIN LATERAL unnest(array_append(additional_emails, primary_email)) e WHERE deleted_at IS NULL
                     UNION SELECT id, created_at, 'Same phone', 2,
                            NULLIF(regexp_replace(COALESCE(phones->>'primaryPhoneCallingCode', '') || (phones->>'primaryPhoneNumber'), '[^0-9]', '', 'g'), '')
                       FROM {schema}.person WHERE deleted_at IS NULL AND length(regexp_replace(phones->>'primaryPhoneNumber', '[^0-9]', '', 'g')) >= 7
                     UNION SELECT id, created_at, 'Same name and company', 3, lower(btrim(name_first || ' ' || name_last)) || ' ' || company_id
                       FROM {schema}.person WHERE deleted_at IS NULL AND btrim(name_first || name_last) <> ''"
                ),
                "primary_email",
            ),
            "company" => (
                format!(
                    "SELECT id, created_at, 'Same website' AS reason, 1 AS rank,
                            regexp_replace(regexp_replace(lower(btrim(domain_name->>'primaryLinkUrl')), '^([a-z]+://)?(www[.])?', ''), '[/:?#].*$', '') AS k
                       FROM {schema}.company WHERE deleted_at IS NULL
                     UNION SELECT id, created_at, 'Same name', 2, regexp_replace(lower(name), '[^[:alnum:]]+', '', 'g')
                       FROM {schema}.company WHERE deleted_at IS NULL"
                ),
                "domain_name->>'primaryLinkUrl'",
            ),
            _ => return Err(invalid("Duplicates are found for people and companies")),
        };
        // Each group is compared with its oldest record, not pair by pair.
        let rows: Vec<(String, Uuid, Uuid)> = sqlx::query_as(&format!(
            "WITH keys AS ({keys}), first AS (
                SELECT reason, rank, id, first_value(id) OVER (PARTITION BY rank, k ORDER BY created_at, id) AS kept
                  FROM keys WHERE COALESCE(k, '') <> ''
             ), pairs AS (SELECT DISTINCT ON (kept, id) reason, rank, kept, id FROM first WHERE id <> kept ORDER BY kept, id, rank)
             SELECT reason, kept, id FROM pairs
              WHERE NOT EXISTS (SELECT 1 FROM core.duplicate_dismissals d WHERE d.workspace_id = $1 AND d.object_name = $2
                                   AND d.record_a = LEAST(kept, id) AND d.record_b = GREATEST(kept, id))
              ORDER BY rank, kept, id LIMIT $3"
        ))
        .bind(workspace_id)
        .bind(object)
        .bind(limit.clamp(1, 500))
        .fetch_all(&self.pool)
        .await?;
        let ids: Vec<Uuid> = rows.iter().flat_map(|(_, a, b)| [*a, *b]).collect();
        let records: std::collections::BTreeMap<Uuid, Value> = sqlx::query_as::<_, (Uuid, Value)>(&format!(
            "SELECT t.id, jsonb_build_object('id', t.id, 'title', {}, 'detail', NULLIF({detail}, ''),
                    'createdAt', t.created_at, 'updatedAt', t.updated_at) FROM {schema}.{object} t WHERE t.id = ANY($1)",
            title_sql(object, "t")
        ))
        .bind(&ids)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect();
        Ok(rows
            .into_iter()
            .filter_map(|(reason, a, b)| {
                Some(DuplicatePair {
                    reason,
                    records: [records.get(&a)?.clone(), records.get(&b)?.clone()],
                })
            })
            .collect())
    }

    pub async fn dismiss_duplicate(
        &self,
        workspace_id: Uuid,
        object: &str,
        a: Uuid,
        b: Uuid,
    ) -> anyhow::Result<()> {
        if a == b {
            return Err(invalid("Two different records are required"));
        }
        let records = BTreeSet::from([(object.to_string(), a), (object.to_string(), b)]);
        if self
            .record_titles(workspace_id, &records, true)
            .await?
            .len()
            != 2
        {
            return Err(not_found("Record not found"));
        }
        sqlx::query(
            "INSERT INTO core.duplicate_dismissals (workspace_id, object_name, record_a, record_b)
             VALUES ($1, $2, LEAST($3::uuid, $4::uuid), GREATEST($3::uuid, $4::uuid)) ON CONFLICT DO NOTHING",
        )
        .bind(workspace_id)
        .bind(object)
        .bind(a)
        .bind(b)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Merge companies into `keep`, which keeps its values; what it lacks is
    /// filled in. The others are archived and everything linked to them moves.
    pub async fn merge_companies(
        &self,
        workspace_id: Uuid,
        keep: Uuid,
        others: &[Uuid],
    ) -> anyhow::Result<()> {
        let schema = Self::schema(workspace_id)?;
        let others: BTreeSet<Uuid> = others.iter().copied().filter(|id| *id != keep).collect();
        if others.is_empty() || others.len() > 20 {
            return Err(invalid("Choose 1 to 20 other companies"));
        }
        let custom = self.custom_links(workspace_id, "company").await?;
        let has_leads = self.has_leads(workspace_id).await?;
        let mut tx = self.pool.begin().await?;
        let live: Vec<Uuid> = sqlx::query_scalar(&format!(
            "SELECT id FROM {schema}.company WHERE id = ANY($1) AND deleted_at IS NULL ORDER BY id FOR UPDATE"
        ))
        .bind(others.iter().copied().chain([keep]).collect::<Vec<_>>())
        .fetch_all(&mut *tx)
        .await?;
        if live.len() != others.len() + 1 {
            return Err(not_found("Company not found"));
        }
        for other in others {
            let link = |column: &str| {
                format!("{column} = CASE WHEN COALESCE(t.{column}->>'primaryLinkUrl', '') = '' THEN s.{column} ELSE t.{column} END")
            };
            sqlx::query(&format!(
                "UPDATE {schema}.company t SET name = COALESCE(NULLIF(t.name, ''), s.name), {}, {},
                        address = s.address || jsonb_strip_nulls(t.address),
                        annual_revenue = CASE WHEN t.annual_revenue->>'amountMicros' IS NULL THEN s.annual_revenue ELSE t.annual_revenue END,
                        account_owner_id = COALESCE(t.account_owner_id, s.account_owner_id),
                        industry = COALESCE(NULLIF(t.industry, ''), s.industry), updated_at = now()
                   FROM {schema}.company s WHERE t.id = $1 AND s.id = $2",
                link("domain_name"),
                link("linkedin_link")
            ))
            .bind(keep)
            .bind(other)
            .execute(&mut *tx)
            .await?;
            for item in ["task", "note"] {
                for sql in [
                    format!(
                        "DELETE FROM {schema}.{item}_target l USING {schema}.{item}_target w
                          WHERE l.target_company_id = $2 AND w.target_company_id = $1 AND l.{item}_id = w.{item}_id
                            AND l.deleted_at IS NULL AND w.deleted_at IS NULL"
                    ),
                    format!("UPDATE {schema}.{item}_target SET target_company_id = $1, updated_at = now() WHERE target_company_id = $2"),
                ] {
                    sqlx::query(&sql).bind(keep).bind(other).execute(&mut *tx).await?;
                }
            }
            let mut moves = vec![("person", "company_id"), ("opportunity", "company_id")];
            if has_leads {
                moves.push(("lead", "converted_company_id"));
            }
            for (table, column) in moves {
                sqlx::query(&format!(
                    "UPDATE {schema}.{table} SET {column} = $1, updated_at = now() WHERE {column} = $2"
                ))
                .bind(keep)
                .bind(other)
                .execute(&mut *tx)
                .await?;
            }
            super::repoint_record(&mut tx, &schema, "company", other, keep).await?;
            custom
                .apply(&mut tx, &schema, "company", other, keep)
                .await?;
            sqlx::query(&format!(
                "UPDATE {schema}.company SET deleted_at = now(), updated_at = now() WHERE id = $1"
            ))
            .bind(other)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(&format!(
            "UPDATE {schema}.company SET search_vector = NULLIF(lower(concat_ws(' ', name, NULLIF(domain_name->>'primaryLinkUrl', ''))), '') WHERE id = $1"
        ))
        .bind(keep)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Custom fields of an object, and custom relations pointing at it.
    pub(crate) async fn custom_links(
        &self,
        workspace_id: Uuid,
        object: &str,
    ) -> anyhow::Result<CustomLinks> {
        let mut links = CustomLinks::default();
        for other in self.list_objects(workspace_id).await? {
            let name = other.name_singular.clone();
            let known = name == object
                || !other.is_system
                || super::STANDARD_OBJECTS.iter().any(|(n, _)| *n == name);
            if !known {
                continue;
            }
            for field in other.fields.iter().filter(|f| !f.is_system) {
                use squid_crm_core::FieldMetadataType as T;
                if field.field_type == T::MorphRelation {
                    continue;
                }
                crate::assert_valid_identifier(&field.name)?;
                if name == object {
                    links.own.push(field.name.clone());
                }
                if field
                    .relation
                    .as_ref()
                    .is_some_and(|r| r.target_object_metadata.name_singular == object)
                {
                    crate::assert_valid_identifier(&name)?;
                    links.pointing.push((name.clone(), field.name.clone()));
                }
            }
        }
        Ok(links)
    }
}

#[derive(Debug, Default)]
pub(crate) struct CustomLinks {
    own: Vec<String>,
    pointing: Vec<(String, String)>,
}

impl CustomLinks {
    /// On a merge: keep custom values the surviving record lacks, and move
    /// relations from other objects.
    pub(crate) async fn apply(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        schema: &str,
        object: &str,
        from: Uuid,
        to: Uuid,
    ) -> anyhow::Result<()> {
        if !self.own.is_empty() {
            let set: Vec<String> = self
                .own
                .iter()
                .map(|name| format!("{0} = COALESCE(t.{0}, s.{0})", quote_identifier(name)))
                .collect();
            sqlx::query(&format!(
                "UPDATE {schema}.{object} t SET {} FROM {schema}.{object} s WHERE t.id = $1 AND s.id = $2",
                set.join(", ")
            ))
            .bind(to)
            .bind(from)
            .execute(&mut **tx)
            .await?;
        }
        for (table, column) in &self.pointing {
            let column = quote_identifier(column);
            sqlx::query(&format!(
                "UPDATE {schema}.{} SET {column} = $1 WHERE {column} = $2",
                quote_identifier(table)
            ))
            .bind(to)
            .bind(from)
            .execute(&mut **tx)
            .await?;
        }
        Ok(())
    }
}
