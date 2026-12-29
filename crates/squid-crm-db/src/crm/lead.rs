//! Leads and their conversion into a person, company and opportunity.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use squid_crm_core::FieldMetadataType;
use uuid::Uuid;

use super::field::ENGAGEMENT;
use super::record::{assignments, write};
use super::{invalid, not_found, CrmError};
use crate::{Db, PersonFieldSeed};

pub(crate) const VIEW_FIELDS: &[(&str, f64)] = &[
    ("name", 200.0),
    ("email", 200.0),
    ("status", 140.0),
    ("companyName", 180.0),
    ("leadSource", 140.0),
    ("createdAt", 150.0),
];

/// Metadata of the built-in lead object, shown next to custom fields.
pub(crate) fn metadata_fields() -> Vec<PersonFieldSeed> {
    use FieldMetadataType as T;
    [
        ("id", "ID", T::Uuid),
        ("createdAt", "Creation date", T::DateTime),
        ("updatedAt", "Last update", T::DateTime),
        ("deletedAt", "Deletion date", T::DateTime),
        ("name", "Name", T::FullName),
        ("email", "Email", T::Text),
        ("phone", "Phone", T::Text),
        ("status", "Status", T::Select),
        ("companyName", "Company name", T::Text),
        ("jobTitle", "Job title", T::Text),
        ("website", "Website", T::Text),
        ("industry", "Industry", T::Text),
        ("country", "Country", T::Text),
        ("leadSource", "Lead source", T::Text),
        ("description", "Description", T::Text),
        ("ownerId", "Owner", T::Uuid),
        ("convertedAt", "Converted", T::DateTime),
    ]
    .into_iter()
    .map(|(name, label, field_type)| PersonFieldSeed {
        name,
        label,
        field_type,
        nullable: !matches!(name, "id" | "createdAt" | "updatedAt" | "status"),
        unique: name == "id",
        searchable: matches!(name, "name" | "email" | "companyName"),
    })
    .collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DealInput {
    pub name: String,
    #[serde(default)]
    pub amount: Option<Value>,
    #[serde(default)]
    pub close_date: Option<DateTime<Utc>>,
    #[serde(default)]
    pub stage_id: Option<Uuid>,
}

/// Ids link existing records; without them new ones are created.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ConvertInput {
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    /// Do not link or create a company.
    pub without_company: bool,
    pub opportunity: Option<DealInput>,
}

#[derive(Debug, Clone)]
pub struct Converted {
    pub person: (Uuid, bool),
    pub company: Option<(Uuid, bool)>,
    pub opportunity: Option<Uuid>,
}

#[derive(Deserialize)]
struct Lead {
    name_first: String,
    name_last: String,
    primary_email: String,
    phone: Option<String>,
    job_title: Option<String>,
    company_name: Option<String>,
    website: Option<String>,
    industry: Option<String>,
    country: Option<String>,
    lead_source: Option<String>,
    owner_id: Option<Uuid>,
    status: String,
}

/// Domain of a website or email address, for matching companies.
const DOMAIN_SQL: &str =
    "regexp_replace(regexp_replace(lower(btrim(X)), '^([a-z]+://)?(www[.])?', ''), '[/:?#].*$', '')";

impl Db {
    /// Whether the workspace has the built-in lead object.
    pub async fn has_leads(&self, workspace_id: Uuid) -> anyhow::Result<bool> {
        let schema = Self::schema(workspace_id)?;
        Ok(sqlx::query_scalar(
            "SELECT to_regclass($1) IS NOT NULL AND NOT EXISTS (
                SELECT 1 FROM core.object_metadata WHERE workspace_id = $2 AND NOT is_system
                   AND (name_singular = 'lead' OR name_plural = 'leads'))",
        )
        .bind(format!("{schema}.lead"))
        .bind(workspace_id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Existing people and companies a lead probably is, to choose from
    /// before converting it.
    pub async fn lead_matches(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let row: Option<Value> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(l) FROM {schema}.lead l WHERE id = $1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let lead: Lead = serde_json::from_value(row.ok_or_else(|| not_found("Lead not found"))?)?;
        let people: Vec<Value> = sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('id', p.id, 'title', {}, 'detail', p.primary_email, 'companyId', p.company_id)
               FROM {schema}.person p
              WHERE p.deleted_at IS NULL AND $1 <> '' AND (lower(btrim(p.primary_email)) = lower(btrim($1))
                 OR EXISTS (SELECT 1 FROM unnest(p.additional_emails) e WHERE lower(btrim(e)) = lower(btrim($1))))
              ORDER BY p.created_at LIMIT 10",
            super::title_sql("person", "p")
        ))
        .bind(&lead.primary_email)
        .fetch_all(&self.pool)
        .await?;
        let companies: Vec<Value> = sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('id', c.id, 'title', {}, 'detail', NULLIF(c.domain_name->>'primaryLinkUrl', ''))
               FROM {schema}.company c
              WHERE c.deleted_at IS NULL AND (
                    lower(btrim(c.name)) = lower(btrim($1))
                 OR (NULLIF({site}, '') IS NOT NULL AND {site} = {wanted}))
              ORDER BY c.created_at LIMIT 10",
            super::title_sql("company", "c"),
            site = DOMAIN_SQL.replace('X', "c.domain_name->>'primaryLinkUrl'"),
            wanted = DOMAIN_SQL.replace('X', "$2::text"),
        ))
        .bind(&lead.company_name)
        .bind(&lead.website)
        .fetch_all(&self.pool)
        .await?;
        Ok(json!({"people": people, "companies": companies}))
    }

    /// Convert a lead in one transaction. Its notes, tasks, associations and
    /// engagement history also appear on the new records; the lead keeps its
    /// own and records what it became.
    pub async fn convert_lead(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        input: &ConvertInput,
    ) -> anyhow::Result<Converted> {
        let schema = Self::schema(workspace_id)?;
        if input.without_company && input.company_id.is_some() {
            return Err(invalid("Choose a company or no company, not both"));
        }
        let mut fields = BTreeMap::new();
        for object in ["lead", "person", "company", "opportunity"] {
            fields.insert(object, self.crm_fields(workspace_id, object).await?);
        }
        for (object, record) in [("person", input.person_id), ("company", input.company_id)] {
            if let Some(record) = record {
                let key = std::collections::BTreeSet::from([(object.to_string(), record)]);
                if self
                    .record_titles(workspace_id, &key, false)
                    .await?
                    .is_empty()
                {
                    return Err(not_found(format!("No such {object}")));
                }
            }
        }

        let mut tx = self.pool.begin().await?;
        let row: Option<Value> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(l) FROM {schema}.lead l WHERE id = $1 AND deleted_at IS NULL FOR UPDATE"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let row = row.ok_or_else(|| not_found("Lead not found"))?;
        let lead: Lead = serde_json::from_value(row.clone())?;
        if lead.status == "CONVERTED" {
            return Err(CrmError::Conflict("This lead is already converted".into()).into());
        }
        // Custom fields carry over where the other object has the same one.
        let carried = |object: &str| -> Map<String, Value> {
            fields["lead"]
                .iter()
                .filter(|f| f.custom && !row[&f.key].is_null())
                .filter(|f| {
                    fields[object].iter().any(|other| {
                        other.custom
                            && other.editable
                            && other.key == f.key
                            && other.kind == f.kind
                            && other.relation == f.relation
                    })
                })
                .map(|f| (f.key.clone(), row[&f.key].clone()))
                .collect()
        };
        let set = |values: &mut Map<String, Value>, key: &str, value: &Option<String>| {
            if let Some(value) = value.as_deref().filter(|v| !v.trim().is_empty()) {
                values.insert(key.into(), json!(value));
            }
        };

        // Company: the chosen one, the linked person's, or a new one.
        let company = if input.without_company {
            None
        } else if let Some(company) = input.company_id {
            Some((company, false))
        } else if let Some(company) = lead
            .company_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
        {
            let mut values = carried("company");
            values.insert("name".into(), json!(company));
            set(&mut values, "website", &lead.website);
            set(&mut values, "industry", &lead.industry);
            set(&mut values, "country", &lead.country);
            if let Some(owner) = lead.owner_id {
                values.insert("accountOwnerId".into(), json!(owner));
            }
            let assigned = assignments(&fields["company"], &values, true)?;
            write(&mut tx, &schema, "company", None, &assigned)
                .await?
                .map(|id| (id, true))
        } else {
            None
        };

        let person = match input.person_id {
            Some(person) => {
                // Fill in what is missing; never overwrite what is there.
                sqlx::query(&format!(
                    "UPDATE {schema}.person SET
                        job_title = COALESCE(NULLIF(job_title, ''), $2),
                        lead_source = COALESCE(NULLIF(lead_source, ''), $3),
                        company_id = COALESCE(company_id, $4),
                        phones = CASE WHEN COALESCE(phones->>'primaryPhoneNumber', '') = '' AND $5::text IS NOT NULL
                                      THEN phones || jsonb_build_object('primaryPhoneNumber', $5::text) ELSE phones END,
                        updated_at = now()
                      WHERE id = $1"
                ))
                .bind(person)
                .bind(&lead.job_title)
                .bind(&lead.lead_source)
                .bind(company.map(|c| c.0))
                .bind(&lead.phone)
                .execute(&mut *tx)
                .await?;
                (person, false)
            }
            None => {
                let mut values = carried("person");
                let named =
                    !(lead.name_first.trim().is_empty() && lead.name_last.trim().is_empty());
                let first = if named {
                    &lead.name_first
                } else {
                    &lead.primary_email
                };
                if first.trim().is_empty() && lead.name_last.trim().is_empty() {
                    return Err(invalid(
                        "Give the lead a name or an email before converting it",
                    ));
                }
                values.insert("firstName".into(), json!(first));
                values.insert("lastName".into(), json!(lead.name_last));
                values.insert("email".into(), json!(lead.primary_email));
                values.insert("lifecycleStage".into(), json!("PROSPECT"));
                set(&mut values, "phone", &lead.phone);
                set(&mut values, "jobTitle", &lead.job_title);
                set(&mut values, "leadSource", &lead.lead_source);
                if let Some((company, _)) = company {
                    values.insert("companyId".into(), json!(company));
                }
                let assigned = assignments(&fields["person"], &values, true)?;
                self.ensure_not_erased(
                    workspace_id,
                    &[&lead.primary_email],
                    &lead.phone.iter().cloned().collect::<Vec<_>>(),
                )
                .await?;
                let person = write(&mut tx, &schema, "person", None, &assigned)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("person was not created"))?;
                (person, true)
            }
        };

        let opportunity = match &input.opportunity {
            None => None,
            Some(deal) => {
                let mut values = carried("opportunity");
                values.insert("name".into(), json!(deal.name));
                if deal.name.trim().is_empty() {
                    return Err(invalid("Name the opportunity"));
                }
                if let Some(amount) = &deal.amount {
                    values.insert("amount".into(), amount.clone());
                }
                values.insert("closeDate".into(), json!(deal.close_date));
                values.insert("pointOfContactId".into(), json!(person.0));
                values.insert("companyId".into(), json!(company.map(|c| c.0)));
                values.insert("ownerId".into(), json!(lead.owner_id));
                let assigned = assignments(&fields["opportunity"], &values, true)?;
                let deal_id = write(&mut tx, &schema, "opportunity", None, &assigned)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("opportunity was not created"))?;
                if let Some(stage) = deal.stage_id {
                    super::pipeline::place(&mut tx, &schema, deal_id, stage, None, None).await?;
                }
                Some(deal_id)
            }
        };

        let targets: Vec<(&str, Uuid)> = [
            Some(("person", person.0)),
            company.map(|c| ("company", c.0)),
            opportunity.map(|o| ("opportunity", o)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let actor: Value = sqlx::query_scalar("SELECT core.current_actor()")
            .fetch_one(&mut *tx)
            .await?;
        let conversion: Uuid = sqlx::query_scalar(&format!(
            "INSERT INTO {schema}.\"crm$activity\" (kind, occurred_at, source, actor, properties)
             VALUES ('LEAD_CONVERTED', clock_timestamp(), core.actor_source($1), $1, $2) RETURNING id"
        ))
        .bind(&actor)
        .bind(json!({"leadId": id, "personId": person.0, "companyId": company.map(|c| c.0), "opportunityId": opportunity}))
        .fetch_one(&mut *tx)
        .await?;
        for (object, record) in std::iter::once(("lead", id)).chain(targets.iter().copied()) {
            sqlx::query(&format!(
                "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
                 VALUES ($1, $2, $3, $2 = 'lead')"
            ))
            .bind(conversion)
            .bind(object)
            .bind(record)
            .execute(&mut *tx)
            .await?;
        }
        for (object, record) in &targets {
            sqlx::query(&format!(
                "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id)
                 SELECT a.id, $2, $3 FROM {schema}.\"crm$activity\" a
                   JOIN {schema}.\"crm$activity_target\" x ON x.activity_id = a.id
                  WHERE x.object_name = 'lead' AND x.record_id = $1 AND a.kind IN ({ENGAGEMENT}, 'TASK_REOPENED')
                 ON CONFLICT DO NOTHING"
            ))
            .bind(id)
            .bind(object)
            .bind(record)
            .execute(&mut *tx)
            .await?;
            for item in ["note", "task"] {
                sqlx::query(&format!(
                    "INSERT INTO {schema}.{item}_target ({item}_id, target_{object}_id, created_by, updated_by)
                     SELECT DISTINCT r.id, $2, r.created_by, r.updated_by FROM {schema}.{item} r
                      WHERE r.deleted_at IS NULL AND {}",
                    super::field::linked(&schema, item, "lead", "$1")
                ))
                .bind(id)
                .bind(record)
                .execute(&mut *tx)
                .await?;
            }
        }
        // Other links (custom objects) move to the person as well.
        sqlx::query(&format!(
            "INSERT INTO {schema}.\"crm$association\" (from_object, from_id, to_object, to_id, label, actor)
             SELECT LEAST(o, 'person'), CASE WHEN o <= 'person' THEN r ELSE $2 END,
                    GREATEST(o, 'person'), CASE WHEN o <= 'person' THEN $2 ELSE r END, label, actor
               FROM (SELECT CASE WHEN from_object = 'lead' AND from_id = $1 THEN to_object ELSE from_object END AS o,
                            CASE WHEN from_object = 'lead' AND from_id = $1 THEN to_id ELSE from_id END AS r, label, actor
                       FROM {schema}.\"crm$association\"
                      WHERE (from_object = 'lead' AND from_id = $1) OR (to_object = 'lead' AND to_id = $1)) l
              WHERE o NOT IN ('note', 'task') AND (o, r) IS DISTINCT FROM ('person', $2)
             ON CONFLICT DO NOTHING"
        ))
        .bind(id)
        .bind(person.0)
        .execute(&mut *tx)
        .await?;

        sqlx::query(&format!(
            "UPDATE {schema}.lead SET status = 'CONVERTED', converted_at = now(), converted_person_id = $2,
                    converted_company_id = $3, converted_opportunity_id = $4, updated_at = now() WHERE id = $1"
        ))
        .bind(id)
        .bind(person.0)
        .bind(company.map(|c| c.0))
        .bind(opportunity)
        .execute(&mut *tx)
        .await?;
        // A restriction or objection follows the person.
        sqlx::query(
            "INSERT INTO core.processing_restrictions (workspace_id, person_id, scope, request_id, created_at)
             SELECT workspace_id, $2, scope, request_id, created_at FROM core.processing_restrictions
              WHERE person_id = $1 ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(person.0)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Converted {
            person,
            company,
            opportunity,
        })
    }
}
