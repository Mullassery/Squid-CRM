//! Data-subject request support (PyDSR `dsr-task.v1`).
//!
//! People are found by email (primary or additional, case-insensitive),
//! phone number or explicit person id, including soft-deleted people:
//! a soft delete still holds their data. Erasure is a hard delete across
//! every place Squid-CRM copies a person, and leaves only hashes behind in
//! `core.erased_subjects`, which `create_person` / `update_person` check.

use std::collections::BTreeSet;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use squid_crm_core::Phones;
use uuid::Uuid;

use crate::{assert_valid_schema, Db};

/// Error returned by `create_person` / `update_person` when the person's
/// email or phone belongs to someone erased under a data-subject request.
/// The API maps it to 409.
#[derive(Debug, thiserror::Error)]
#[error("{}", squid_crm_core::error::ERASED_SUBJECT)]
pub struct ErasedSubject;

/// Person columns a rectification may set.
pub const RECTIFIABLE: &[&str] = &[
    "name_first",
    "name_last",
    "primary_email",
    "job_title",
    "avatar_url",
];

pub fn normalise(kind: &str, value: &str) -> String {
    let v = value.trim();
    match kind {
        "email" => v.to_lowercase(),
        "phone" => {
            let digits: String = v.chars().filter(|c| c.is_ascii_digit()).collect();
            if v.starts_with('+') {
                format!("+{digits}")
            } else {
                digits
            }
        }
        _ => v.to_string(),
    }
}

pub fn subject_hash(workspace_id: Uuid, kind: &str, value: &str) -> String {
    let mut h = Sha256::new();
    h.update(
        format!(
            // Stored in erasure tombstones: never change this prefix, or erased
            // people would no longer be recognised.
            "squid-erasure:{workspace_id}:{kind}:{}",
            normalise(kind, value)
        )
        .as_bytes(),
    );
    hex::encode(h.finalize())
}

/// The (kind, value) pairs a person's phones are known by: the number as
/// stored, and with its calling code.
pub fn phone_values(phones: &Phones) -> Vec<String> {
    let number = phones.primary_phone_number.trim();
    if number.is_empty() {
        return Vec::new();
    }
    let mut out = vec![number.to_string()];
    let code = phones.primary_phone_calling_code.trim();
    if !code.is_empty() {
        out.push(format!("{code}{number}"));
    }
    out
}

pub struct DsrSubject<'a> {
    pub emails: Vec<&'a str>,
    pub phones: Vec<&'a str>,
    pub person_ids: Vec<Uuid>,
}

impl Db {
    /// Fails with [`ErasedSubject`] if any email or phone was erased.
    pub async fn ensure_not_erased(
        &self,
        workspace_id: Uuid,
        emails: &[&str],
        phones: &[String],
    ) -> anyhow::Result<()> {
        let mut kinds = Vec::new();
        let mut hashes = Vec::new();
        for e in emails.iter().filter(|e| !e.trim().is_empty()) {
            kinds.push("email".to_string());
            hashes.push(subject_hash(workspace_id, "email", e));
        }
        for p in phones.iter().filter(|p| !p.trim().is_empty()) {
            kinds.push("phone".to_string());
            hashes.push(subject_hash(workspace_id, "phone", p));
        }
        if hashes.is_empty() {
            return Ok(());
        }
        let erased: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM core.erased_subjects WHERE workspace_id = $1
               AND (kind, value_hash) IN (SELECT * FROM UNNEST($2::text[], $3::text[])))",
        )
        .bind(workspace_id)
        .bind(&kinds)
        .bind(&hashes)
        .fetch_one(&self.pool)
        .await?;
        if erased {
            return Err(ErasedSubject.into());
        }
        Ok(())
    }

    /// Every person (live or soft-deleted) matching the subject.
    pub async fn dsr_find_people(
        &self,
        workspace_id: Uuid,
        subject: &DsrSubject<'_>,
    ) -> anyhow::Result<Vec<Uuid>> {
        let schema = Self::workspace_schema_name(workspace_id);
        assert_valid_schema(&schema)?;
        let emails: Vec<String> = subject
            .emails
            .iter()
            .map(|e| normalise("email", e))
            .filter(|e| !e.is_empty())
            .collect();
        let phones: Vec<String> = subject
            .phones
            .iter()
            .map(|p| normalise("phone", p))
            .filter(|p| !p.is_empty())
            .collect();
        let ids: Vec<Uuid> = sqlx::query_scalar(&format!(
            "SELECT id FROM {schema}.person
              WHERE lower(trim(primary_email)) = ANY($1)
                 OR EXISTS (SELECT 1 FROM unnest(additional_emails) a WHERE lower(trim(a)) = ANY($1))
                 OR (cardinality($2::text[]) > 0 AND (
                       regexp_replace(phones->>'primaryPhoneNumber', '[^0-9]', '', 'g') = ANY(SELECT ltrim(p, '+') FROM unnest($2::text[]) p)
                    OR regexp_replace(coalesce(phones->>'primaryPhoneCallingCode', '') || (phones->>'primaryPhoneNumber'), '[^0-9]', '', 'g')
                         = ANY(SELECT ltrim(p, '+') FROM unnest($2::text[]) p)))
                 OR id = ANY($3)"
        ))
        .bind(&emails)
        .bind(&phones)
        .bind(&subject.person_ids)
        .fetch_all(&self.pool)
        .await?;
        Ok(ids)
    }

    /// Every lead matching the subject, and those the people came from.
    pub async fn dsr_find_leads(
        &self,
        workspace_id: Uuid,
        people: &[Uuid],
        identifiers: &[(&str, &str)],
    ) -> anyhow::Result<Vec<Uuid>> {
        if !self.has_leads(workspace_id).await? {
            return Ok(Vec::new());
        }
        let schema = Self::schema(workspace_id)?;
        let of = |kind: &str| -> Vec<String> {
            identifiers
                .iter()
                .filter(|(k, _)| *k == kind)
                .map(|(k, v)| normalise(k, v).trim_start_matches('+').to_string())
                .filter(|v| !v.is_empty())
                .collect()
        };
        Ok(sqlx::query_scalar(&format!(
            "SELECT l.id FROM {schema}.lead l
              WHERE l.converted_person_id = ANY($1) OR lower(btrim(l.primary_email)) = ANY($2)
                 OR regexp_replace(COALESCE(l.phone, ''), '[^0-9]', '', 'g') = ANY($3)
                 OR EXISTS (SELECT 1 FROM {schema}.person p WHERE p.id = ANY($1) AND l.primary_email <> ''
                             AND lower(btrim(l.primary_email)) IN (
                                SELECT lower(btrim(e)) FROM unnest(array_append(p.additional_emails, p.primary_email)) e))"
        ))
        .bind(people)
        .bind(of("email"))
        .bind(of("phone"))
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn dsr_export_leads(
        &self,
        workspace_id: Uuid,
        leads: &[Uuid],
    ) -> anyhow::Result<Value> {
        if leads.is_empty() {
            return Ok(json!([]));
        }
        let schema = Self::schema(workspace_id)?;
        Ok(sqlx::query_scalar(&format!(
            "SELECT jsonb_agg(to_jsonb(l) - 'search_vector' || jsonb_build_object('activities',
                    (SELECT COALESCE(jsonb_agg(to_jsonb(a) ORDER BY a.occurred_at), '[]'::jsonb) FROM {schema}.\"crm$activity\" a
                      WHERE a.id IN (SELECT activity_id FROM {schema}.\"crm$activity_target\"
                                      WHERE object_name = 'lead' AND record_id = l.id)),
                    'form_submissions', (SELECT COALESCE(jsonb_agg(to_jsonb(s) - 'token_hash' ORDER BY s.created_at), '[]'::jsonb)
                      FROM {schema}.\"crm$form_submission\" s WHERE s.lead_id = l.id),
                    'restrictions', (SELECT COALESCE(jsonb_agg(jsonb_build_object('scope', x.scope, 'created_at', x.created_at)), '[]'::jsonb)
                      FROM core.processing_restrictions x WHERE x.person_id = l.id)))
               FROM {schema}.lead l WHERE l.id = ANY($1)"
        ))
        .bind(leads)
        .fetch_one(&self.pool)
        .await?)
    }

    /// The people's records and what is linked to them, as JSON.
    pub async fn dsr_export(&self, workspace_id: Uuid, people: &[Uuid]) -> anyhow::Result<Value> {
        let schema = Self::workspace_schema_name(workspace_id);
        assert_valid_schema(&schema)?;
        let q = |sql: String| {
            let pool = self.pool.clone();
            let people = people.to_vec();
            async move {
                let rows: Vec<Value> = sqlx::query_scalar(&sql)
                    .bind(&people)
                    .fetch_all(&pool)
                    .await?;
                anyhow::Ok(Value::Array(rows))
            }
        };
        Ok(json!({
            "people": q(format!("SELECT to_jsonb(p) - 'search_vector' FROM {schema}.person p WHERE id = ANY($1)")).await?,
            "notes": q(format!("SELECT to_jsonb(n) - 'search_vector' FROM {schema}.note n WHERE id IN (SELECT note_id FROM {schema}.note_target WHERE target_person_id = ANY($1))")).await?,
            "tasks": q(format!("SELECT to_jsonb(t) - 'search_vector' FROM {schema}.task t WHERE id IN (SELECT task_id FROM {schema}.task_target WHERE target_person_id = ANY($1))")).await?,
            "opportunities": q(format!("SELECT to_jsonb(o) - 'search_vector' FROM {schema}.opportunity o WHERE point_of_contact_id = ANY($1)")).await?,
            "activities": q(format!("SELECT to_jsonb(a) FROM {schema}.\"crm$activity\" a WHERE id IN (SELECT activity_id FROM {schema}.\"crm$activity_target\" WHERE object_name = 'person' AND record_id = ANY($1)) ORDER BY occurred_at")).await?,
            "associations": q(format!("SELECT to_jsonb(a) FROM {schema}.\"crm$association\" a WHERE (from_object = 'person' AND from_id = ANY($1)) OR (to_object = 'person' AND to_id = ANY($1))")).await?,
            "restrictions": q(format!("SELECT jsonb_build_object('scope', scope, 'created_at', created_at) FROM core.processing_restrictions WHERE workspace_id = '{workspace_id}' AND person_id = ANY($1)")).await?,
        }))
    }

    /// Hard-delete the people and every copy Squid-CRM keeps of them, and keep
    /// hashes of their emails and phones (and of `extra` identifiers) so
    /// they are not re-created.
    pub async fn dsr_erase(
        &self,
        workspace_id: Uuid,
        people: &[Uuid],
        extra: &[(&str, &str)],
        request_id: &str,
    ) -> anyhow::Result<()> {
        let schema = Self::workspace_schema_name(workspace_id);
        assert_valid_schema(&schema)?;
        let leads = self.dsr_find_leads(workspace_id, people, extra).await?;
        let mut tx = self.pool.begin().await?;

        // Tombstones from the stored people and from the request.
        let stored: Vec<(String, Vec<String>, Value)> = sqlx::query_as(&format!(
            "SELECT primary_email, additional_emails, phones FROM {schema}.person WHERE id = ANY($1)"
        ))
        .bind(people)
        .fetch_all(&mut *tx)
        .await?;
        let mut pairs: BTreeSet<(String, String)> = BTreeSet::new();
        for (primary, additional, phones) in &stored {
            for e in std::iter::once(primary).chain(additional.iter()) {
                if !e.trim().is_empty() {
                    pairs.insert(("email".into(), subject_hash(workspace_id, "email", e)));
                }
            }
            if let Ok(phones) = serde_json::from_value::<Phones>(phones.clone()) {
                for p in phone_values(&phones) {
                    pairs.insert(("phone".into(), subject_hash(workspace_id, "phone", &p)));
                }
            }
        }
        // A lead may be known by an email its person does not have.
        let mut lead_emails = Vec::new();
        let mut lead_phones = Vec::new();
        if !leads.is_empty() {
            let stored: Vec<(String, Option<String>)> = sqlx::query_as(&format!(
                "SELECT primary_email, phone FROM {schema}.lead WHERE id = ANY($1)"
            ))
            .bind(&leads)
            .fetch_all(&mut *tx)
            .await?;
            for (email, phone) in stored {
                if !email.trim().is_empty() {
                    pairs.insert(("email".into(), subject_hash(workspace_id, "email", &email)));
                    lead_emails.push(email.trim().to_lowercase());
                }
                if let Some(phone) = phone.filter(|p| !p.trim().is_empty()) {
                    pairs.insert(("phone".into(), subject_hash(workspace_id, "phone", &phone)));
                    lead_phones.push(phone);
                }
            }
        }
        for (kind, value) in extra {
            if (*kind == "email" || *kind == "phone") && !value.trim().is_empty() {
                pairs.insert((kind.to_string(), subject_hash(workspace_id, kind, value)));
            }
        }
        // Last ten digits of each number, as channels compare them.
        let mut tails: BTreeSet<String> = BTreeSet::new();
        let mut tail = |phone: &str| {
            let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
            if digits.len() >= 7 {
                tails.insert(digits[digits.len().saturating_sub(10)..].to_string());
            }
        };
        for (_, _, phones) in &stored {
            if let Ok(phones) = serde_json::from_value::<Phones>(phones.clone()) {
                phone_values(&phones).iter().for_each(|p| tail(p));
            }
        }
        lead_phones.iter().for_each(|p| tail(p));
        for (_, value) in extra.iter().filter(|(kind, _)| *kind == "phone") {
            tail(value);
        }
        let (kinds, hashes): (Vec<String>, Vec<String>) = pairs.into_iter().unzip();
        sqlx::query(
            "INSERT INTO core.erased_subjects (workspace_id, kind, value_hash, request_id)
             SELECT $1, k, h, $4 FROM UNNEST($2::text[], $3::text[]) AS t(k, h)
             ON CONFLICT DO NOTHING",
        )
        .bind(workspace_id)
        .bind(&kinds)
        .bind(&hashes)
        .bind(request_id)
        .execute(&mut *tx)
        .await?;

        if !people.is_empty() {
            purge_people(&mut tx, &schema, workspace_id, people).await?;
        }
        if !leads.is_empty() {
            purge_leads(&mut tx, &schema, &leads).await?;
        }
        // Which rules ran for them.
        let gone: Vec<Uuid> = people.iter().chain(&leads).copied().collect();
        for table in ["automation_runs", "automation_events", "lead_score_changes"] {
            sqlx::query(&format!(
                "DELETE FROM core.{table} WHERE workspace_id = $1 AND record_id = ANY($2)"
            ))
            .bind(workspace_id)
            .bind(&gone)
            .execute(&mut *tx)
            .await?;
        }

        // Copies: webhook delivery bodies, cached idempotent responses that
        // mention any of the people.
        let mut needles: Vec<String> = people.iter().chain(&leads).map(Uuid::to_string).collect();
        needles.extend(lead_emails);
        for (primary, additional, _) in &stored {
            needles.extend(
                std::iter::once(primary)
                    .chain(additional.iter())
                    .filter(|e| !e.trim().is_empty())
                    .map(|e| e.trim().to_lowercase()),
            );
        }
        for (kind, value) in extra {
            if *kind == "email" && !value.trim().is_empty() {
                needles.push(value.trim().to_lowercase());
            }
        }
        if !needles.is_empty() {
            let patterns: Vec<String> = needles
                .iter()
                .map(|n| format!("%{}%", n.replace('%', "\\%").replace('_', "\\_")))
                .collect();
            sqlx::query(
                "DELETE FROM core.webhook_deliveries WHERE workspace_id = $1 AND request_body IS NOT NULL
                   AND lower(convert_from(request_body, 'UTF8')) LIKE ANY($2)",
            )
            .bind(workspace_id)
            .bind(&patterns)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "DELETE FROM core.idempotency_keys WHERE workspace_id = $1 AND response_body IS NOT NULL
                   AND lower(convert_from(response_body, 'UTF8')) LIKE ANY($2)",
            )
            .bind(workspace_id)
            .bind(&patterns)
            .execute(&mut *tx)
            .await?;
            // Timeline entries shared with other records outlive the person's
            // own (removed by the delete trigger), but not if they name them:
            // an email logged on a company quotes the sender.
            sqlx::query(&format!(
                "DELETE FROM {schema}.\"crm$activity\" a
                  WHERE lower(concat_ws(' ', a.title, a.body, a.external_id, a.actor::text, a.properties::text))
                        LIKE ANY($1)"
            ))
            .bind(&patterns)
            .execute(&mut *tx)
            .await?;
            // Calls and messages name people by number.
            let phones: Vec<String> = tails.into_iter().collect();
            sqlx::query(&format!(
                "DELETE FROM {schema}.\"crm$activity\" a WHERE a.source LIKE 'CHANNEL:%' AND (
                    right(regexp_replace(COALESCE(a.properties->>'from', ''), '[^0-9]', '', 'g'), 10) = ANY($1)
                 OR right(regexp_replace(COALESCE(a.properties->>'to', ''), '[^0-9]', '', 'g'), 10) = ANY($1))"
            ))
            .bind(&phones)
            .execute(&mut *tx)
            .await?;
            // Audience export snapshots hold rendered copies of people.
            sqlx::query(
                "DELETE FROM core.audience_exports e USING core.audiences a
                  WHERE e.audience_id = a.id AND a.workspace_id = $1
                    AND lower(e.content) LIKE ANY($2)",
            )
            .bind(workspace_id)
            .bind(&patterns)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Set rectified values. Returns the fields set, or the first key that
    /// is not a rectifiable column.
    pub async fn dsr_rectify(
        &self,
        workspace_id: Uuid,
        people: &[Uuid],
        leads: &[Uuid],
        changes: &Map<String, Value>,
    ) -> anyhow::Result<Result<usize, String>> {
        let schema = Self::workspace_schema_name(workspace_id);
        assert_valid_schema(&schema)?;
        for key in changes.keys() {
            if !RECTIFIABLE.contains(&key.as_str()) {
                return Ok(Err(key.clone()));
            }
        }
        let mut tx = self.pool.begin().await?;
        // The timeline records that the fields changed, not the wrong values.
        sqlx::query("SET LOCAL squid.redact = 'on'")
            .execute(&mut *tx)
            .await?;
        for (key, value) in changes {
            let text = match value {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            // `key` is one of RECTIFIABLE, never caller text.
            sqlx::query(&format!(
                "UPDATE {schema}.person SET {key} = $2, updated_at = now() WHERE id = ANY($1)"
            ))
            .bind(people)
            .bind(&text)
            .execute(&mut *tx)
            .await?;
            if !leads.is_empty() && key != "avatar_url" {
                sqlx::query(&format!(
                    "UPDATE {schema}.lead SET {key} = $2, updated_at = now() WHERE id = ANY($1)"
                ))
                .bind(leads)
                .bind(&text)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(Ok(changes.len()))
    }

    /// Scores of the leads, with what counted, for somebody who asks how they
    /// were ranked. Empty if none is scored.
    pub async fn dsr_lead_scores(
        &self,
        workspace_id: Uuid,
        leads: &[Uuid],
    ) -> anyhow::Result<Vec<Value>> {
        if leads.is_empty() {
            return Ok(Vec::new());
        }
        let schema = Self::schema(workspace_id)?;
        Ok(sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('lead_id', id, 'score', score, 'reasons', score_reasons)
               FROM {schema}.lead WHERE id = ANY($1) AND score IS NOT NULL"
        ))
        .bind(leads)
        .fetch_all(&self.pool)
        .await?)
    }

    /// `people` may hold leads too. A restricted lead loses its score.
    pub async fn dsr_restrict(
        &self,
        workspace_id: Uuid,
        people: &[Uuid],
        scopes: &[String],
        request_id: &str,
    ) -> anyhow::Result<()> {
        for scope in scopes {
            sqlx::query(
                "INSERT INTO core.processing_restrictions (workspace_id, person_id, scope, request_id)
                 SELECT $1, p, $3, $4 FROM UNNEST($2::uuid[]) AS p ON CONFLICT DO NOTHING",
            )
            .bind(workspace_id)
            .bind(people)
            .bind(scope)
            .bind(request_id)
            .execute(&self.pool)
            .await?;
        }
        if self.has_leads(workspace_id).await? {
            crate::actor::automation(None, &[], self.rescore_leads(workspace_id, Some(people)))
                .await?;
        }
        Ok(())
    }

    /// People with any restriction (restriction or objection). Anything
    /// that activates people (audiences, exports) must leave them out.
    pub async fn restricted_person_ids(
        &self,
        workspace_id: Uuid,
    ) -> anyhow::Result<BTreeSet<Uuid>> {
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT person_id FROM core.processing_restrictions WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(ids.into_iter().collect())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn dsr_log(
        &self,
        workspace_id: Uuid,
        request_id: &str,
        task_id: &str,
        request_type: &str,
        outcome: &str,
        detail: Option<&str>,
        people: usize,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO core.dsr_task_log (workspace_id, request_id, task_id, request_type, outcome, detail, people)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(workspace_id)
        .bind(request_id)
        .bind(task_id)
        .bind(request_type)
        .bind(outcome)
        .bind(detail)
        .bind(people as i32)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Hard-delete people from a workspace with the notes and tasks only about
/// them, and unlink them from the rest. Used by erasure and by retention
/// (people soft-deleted before the retention cutoff).
/// An erasure tombstone: workspace, kind, hash, request id.
pub type Tombstone = (Uuid, String, String, String);

impl Db {
    pub async fn erasure_tombstones(&self) -> anyhow::Result<Vec<Tombstone>> {
        Ok(sqlx::query_as(
            "SELECT workspace_id, kind, value_hash, request_id FROM core.erased_subjects",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// People, live or soft-deleted, whose email or phone matches an
    /// erasure tombstone of their workspace. Ids only.
    pub async fn resurfaced_people(
        &self,
    ) -> anyhow::Result<std::collections::BTreeMap<Uuid, Vec<Uuid>>> {
        let workspaces: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT e.workspace_id FROM core.erased_subjects e
               JOIN information_schema.tables t
                 ON t.table_schema = 'workspace_' || replace(e.workspace_id::text, '-', '')
                AND t.table_name = 'person'",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = std::collections::BTreeMap::new();
        for workspace_id in workspaces {
            let schema = Self::workspace_schema_name(workspace_id);
            assert_valid_schema(&schema)?;
            let erased: BTreeSet<(String, String)> = sqlx::query_as(
                "SELECT kind, value_hash FROM core.erased_subjects WHERE workspace_id = $1",
            )
            .bind(workspace_id)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .collect();
            let people: Vec<(Uuid, String, Vec<String>, Value)> = sqlx::query_as(&format!(
                "SELECT id, primary_email, additional_emails, phones FROM {schema}.person"
            ))
            .fetch_all(&self.pool)
            .await?;
            let mut found = Vec::new();
            for (id, primary, additional, phones) in people {
                let mut keys: Vec<(String, String)> = std::iter::once(&primary)
                    .chain(additional.iter())
                    .filter(|e| !e.trim().is_empty())
                    .map(|e| ("email".to_string(), subject_hash(workspace_id, "email", e)))
                    .collect();
                if let Ok(phones) = serde_json::from_value::<Phones>(phones) {
                    for p in phone_values(&phones) {
                        keys.push(("phone".into(), subject_hash(workspace_id, "phone", &p)));
                    }
                }
                if keys.iter().any(|k| erased.contains(k)) {
                    found.push(id);
                }
            }
            if !found.is_empty() {
                out.insert(workspace_id, found);
            }
        }
        Ok(out)
    }

    /// After a restore: put back tombstones the replaced database held and
    /// erase anyone in the restored data who matches one. Returns how many
    /// people were erased.
    pub async fn replay_erasures(&self, tombstones: &[Tombstone]) -> anyhow::Result<usize> {
        for (workspace_id, kind, hash, request_id) in tombstones {
            // A workspace missing from the backup has no people to match.
            sqlx::query(
                "INSERT INTO core.erased_subjects (workspace_id, kind, value_hash, request_id)
                 SELECT $1, $2, $3, $4 WHERE EXISTS (SELECT 1 FROM core.workspaces WHERE id = $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(workspace_id)
            .bind(kind)
            .bind(hash)
            .bind(request_id)
            .execute(&self.pool)
            .await?;
        }
        let mut total = 0;
        for (workspace_id, people) in self.resurfaced_people().await? {
            total += people.len();
            self.dsr_erase(workspace_id, &people, &[], "restore-replay")
                .await?;
        }
        // Leads who never became a person.
        let workspaces: Vec<Uuid> =
            sqlx::query_scalar("SELECT DISTINCT workspace_id FROM core.erased_subjects")
                .fetch_all(&self.pool)
                .await?;
        for workspace_id in workspaces {
            if !self.has_leads(workspace_id).await? {
                continue;
            }
            let schema = Self::schema(workspace_id)?;
            let erased: BTreeSet<(String, String)> = sqlx::query_as(
                "SELECT kind, value_hash FROM core.erased_subjects WHERE workspace_id = $1",
            )
            .bind(workspace_id)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .collect();
            let leads: Vec<(String, Option<String>)> =
                sqlx::query_as(&format!("SELECT primary_email, phone FROM {schema}.lead"))
                    .fetch_all(&self.pool)
                    .await?;
            for (email, phone) in leads {
                let phone = phone.unwrap_or_default();
                let known: Vec<(&str, &str)> = [("email", email.as_str()), ("phone", &phone)]
                    .into_iter()
                    .filter(|(kind, value)| {
                        !value.trim().is_empty()
                            && erased.contains(&(
                                (*kind).to_string(),
                                subject_hash(workspace_id, kind, value),
                            ))
                    })
                    .collect();
                if !known.is_empty() {
                    total += 1;
                    self.dsr_erase(workspace_id, &[], &known, "restore-replay")
                        .await?;
                }
            }
        }
        Ok(total)
    }
}

/// Hard-delete leads with the notes and tasks only about them.
pub(crate) async fn purge_leads(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    schema: &str,
    leads: &[Uuid],
) -> anyhow::Result<()> {
    for item in ["note", "task"] {
        sqlx::query(&format!(
            "DELETE FROM {schema}.{item} r
              WHERE EXISTS (SELECT 1 FROM {schema}.\"crm$association\" l WHERE l.from_object = 'lead'
                               AND l.from_id = ANY($1) AND l.to_object = '{item}' AND l.to_id = r.id)
                AND NOT EXISTS (SELECT 1 FROM {schema}.{item}_target x WHERE x.{item}_id = r.id)
                AND NOT EXISTS (SELECT 1 FROM {schema}.\"crm$association\" l
                                 WHERE ((l.to_object = '{item}' AND l.to_id = r.id)
                                     OR (l.from_object = '{item}' AND l.from_id = r.id))
                                   AND NOT (l.from_object = 'lead' AND l.from_id = ANY($1)))"
        ))
        .bind(leads)
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query(&format!("DELETE FROM {schema}.lead WHERE id = ANY($1)"))
        .bind(leads)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM core.processing_restrictions WHERE person_id = ANY($1)")
        .bind(leads)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn purge_people(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    schema: &str,
    workspace_id: Uuid,
    people: &[Uuid],
) -> anyhow::Result<()> {
    // Notes and tasks about only these people go with them; links
    // from notes and tasks about others are removed.
    for (item, target, key) in [
        ("note", "note_target", "note_id"),
        ("task", "task_target", "task_id"),
    ] {
        sqlx::query(&format!(
            "DELETE FROM {schema}.{item} WHERE id IN (
                    SELECT {key} FROM {schema}.{target} WHERE target_person_id = ANY($1)
                 ) AND NOT EXISTS (
                    SELECT 1 FROM {schema}.{target} o WHERE o.{key} = {schema}.{item}.id
                      AND (o.target_person_id IS NULL OR o.target_person_id <> ALL($1))
                 )"
        ))
        .bind(people)
        .execute(&mut **tx)
        .await?;
        sqlx::query(&format!(
            "DELETE FROM {schema}.{target} WHERE target_person_id = ANY($1)"
        ))
        .bind(people)
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query(&format!(
            "UPDATE {schema}.opportunity SET point_of_contact_id = NULL WHERE point_of_contact_id = ANY($1)"
        ))
        .bind(people)
        .execute(&mut **tx)
        .await?;
    sqlx::query(&format!("DELETE FROM {schema}.person WHERE id = ANY($1)"))
        .bind(people)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "DELETE FROM core.processing_restrictions WHERE workspace_id = $1 AND person_id = ANY($2)",
    )
    .bind(workspace_id)
    .bind(people)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_like_pydsr() {
        assert_eq!(normalise("email", " Ada@Example.COM "), "ada@example.com");
        assert_eq!(normalise("phone", "+44 (20) 7946-0000"), "+442079460000");
        let w = Uuid::nil();
        assert_eq!(
            subject_hash(w, "email", "ADA@example.com"),
            subject_hash(w, "email", "ada@example.com")
        );
        assert_ne!(
            subject_hash(w, "email", "a@b.c"),
            subject_hash(Uuid::max(), "email", "a@b.c")
        );
    }
}
