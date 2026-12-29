//! Web forms: a public page whose answers become a lead.
//!
//! Anybody can send a form, so nothing sent here changes a record that
//! exists. If the email address already belongs to an open lead, the answers
//! are logged on it for a person to read.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::record::{assignments, write};
use super::{invalid, not_found, CrmError};
use crate::Db;

/// Lead fields a visitor may fill in.
pub const FORM_FIELDS: &[&str] = &[
    "firstName",
    "lastName",
    "email",
    "phone",
    "companyName",
    "jobTitle",
    "website",
    "industry",
    "country",
    "description",
];
const MAX_FORMS: i64 = 100;
/// Consent-based purposes of PyConsent's taxonomy a form can ask for.
pub const CONSENT_PURPOSES: &[&str] = &[
    "marketing_email",
    "marketing_calls",
    "personalization",
    "analytics",
    "advertising",
    "sale_sharing",
];
/// Longest answer, in characters. A comment may be longer.
const MAX_ANSWER: usize = 300;
const MAX_COMMENT: usize = 5000;
/// More than this in a minute, on one form, is not people.
const MAX_PER_MINUTE: i64 = 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FormField {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FormInput {
    pub name: String,
    pub title: String,
    #[serde(default)]
    pub intro: Option<String>,
    pub fields: Vec<FormField>,
    #[serde(default)]
    pub consent_text: Option<String>,
    #[serde(default)]
    pub consent_required: bool,
    /// What the consent is for, in PyConsent's words. Empty if the text only
    /// asks to answer the enquiry.
    #[serde(default)]
    pub consent_purposes: Vec<String>,
    /// Where the visitor can read what happens to their data.
    #[serde(default)]
    pub privacy_url: Option<String>,
    pub success_message: String,
    #[serde(default)]
    pub lead_source: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// A form as the public page needs it.
#[derive(Debug, Clone)]
pub struct PublicForm {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub form: FormInput,
}

#[derive(Debug, Clone)]
pub struct Submission {
    pub answers: Map<String, Value>,
    pub consent: bool,
    pub page_url: Option<String>,
    /// Hash of the one-time token.
    pub token_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Submitted {
    pub lead_id: Uuid,
    /// False if it was added to a lead that existed.
    pub created: bool,
}

const FORM: &str = "jsonb_build_object('name', f.name, 'title', f.title, 'intro', f.intro, 'fields', f.fields,
        'consentText', f.consent_text, 'consentRequired', f.consent_required,
        'consentPurposes', f.consent_purposes, 'privacyUrl', f.privacy_url, 'successMessage', f.success_message,
        'leadSource', f.lead_source, 'enabled', f.enabled)";

fn check(form: &FormInput) -> anyhow::Result<()> {
    let text = |label: &str, value: &str, max: usize, needed: bool| {
        if (needed && value.trim().is_empty()) || value.chars().count() > max {
            Err(invalid(format!("{label} must be up to {max} characters")))
        } else {
            Ok(())
        }
    };
    text("name", &form.name, 120, true)?;
    text("title", &form.title, 200, true)?;
    text("intro", form.intro.as_deref().unwrap_or(""), 2000, false)?;
    text("successMessage", &form.success_message, 1000, true)?;
    text(
        "leadSource",
        form.lead_source.as_deref().unwrap_or(""),
        120,
        false,
    )?;
    let consent = form.consent_text.as_deref().unwrap_or("");
    text("consentText", consent, 2000, false)?;
    if form.consent_required && consent.trim().is_empty() {
        return Err(invalid("Write what the visitor agrees to"));
    }
    let mut purposes = std::collections::BTreeSet::new();
    for purpose in &form.consent_purposes {
        if !CONSENT_PURPOSES.contains(&purpose.as_str()) || !purposes.insert(purpose) {
            return Err(invalid(format!("Unknown or repeated purpose: {purpose}")));
        }
    }
    if !purposes.is_empty() && consent.trim().is_empty() {
        return Err(invalid("Write what the visitor agrees to"));
    }
    // Consent that is a condition of being answered is not freely given.
    if !purposes.is_empty() && form.consent_required {
        return Err(invalid(
            "Consent to marketing, analytics or sharing must be optional",
        ));
    }
    if form.privacy_url.as_deref().is_some_and(|url| {
        !url.trim().is_empty()
            && (url.len() > 2000 || !(url.starts_with("https://") || url.starts_with("http://")))
    }) {
        return Err(invalid("privacyUrl must be a web address"));
    }
    if form.fields.is_empty() || form.fields.len() > FORM_FIELDS.len() {
        return Err(invalid("Choose the fields to ask for"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for field in &form.fields {
        if !FORM_FIELDS.contains(&field.key.as_str()) {
            return Err(invalid(format!(
                "{} cannot be asked for on a form",
                field.key
            )));
        }
        if !seen.insert(&field.key) {
            return Err(invalid(format!("{} is on the form twice", field.key)));
        }
        text("label", &field.label, 200, true)?;
    }
    // Otherwise nobody could answer the enquiry.
    if !form
        .fields
        .iter()
        .any(|f| f.required && matches!(f.key.as_str(), "email" | "phone"))
    {
        return Err(invalid(
            "Ask for an email address or phone number, and require it",
        ));
    }
    Ok(())
}

/// The answers to the form's questions, cleaned up. Anything else is dropped.
fn read_answers(
    form: &FormInput,
    given: &Map<String, Value>,
) -> anyhow::Result<Map<String, Value>> {
    let mut out = Map::new();
    for field in &form.fields {
        let answer = match given.get(&field.key) {
            None | Some(Value::Null) => "",
            Some(Value::String(text)) => text.trim(),
            Some(_) => return Err(invalid(format!("{} must be text", field.label))),
        };
        if answer.is_empty() {
            if field.required {
                return Err(invalid(format!("{} is required", field.label)));
            }
            continue;
        }
        let comment = field.key == "description";
        let max = if comment { MAX_COMMENT } else { MAX_ANSWER };
        if answer.chars().count() > max {
            return Err(invalid(format!("{} is too long", field.label)));
        }
        if answer
            .chars()
            .any(|c| c.is_control() && !(comment && matches!(c, '\n' | '\r' | '\t')))
        {
            return Err(invalid(format!(
                "{} has characters that cannot be used",
                field.label
            )));
        }
        if field.key == "phone" && answer.bytes().filter(u8::is_ascii_digit).count() < 5 {
            return Err(invalid(format!("{} is not a phone number", field.label)));
        }
        out.insert(field.key.clone(), json!(answer));
    }
    Ok(out)
}

impl Db {
    pub async fn list_forms(&self, workspace_id: Uuid) -> anyhow::Result<Vec<Value>> {
        let counts = if self.has_leads(workspace_id).await? {
            let schema = Self::schema(workspace_id)?;
            format!(
                "jsonb_build_object('submissions', (SELECT count(*) FROM {schema}.\"crm$form_submission\" s WHERE s.form_id = f.id),
                    'lastSubmissionAt', (SELECT max(created_at) FROM {schema}.\"crm$form_submission\" s WHERE s.form_id = f.id))"
            )
        } else {
            "'{}'::jsonb".into()
        };
        Ok(sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('id', f.id, 'createdAt', f.created_at, 'updatedAt', f.updated_at)
                    || {FORM} || {counts}
               FROM core.lead_forms f WHERE f.workspace_id = $1 ORDER BY f.created_at"
        ))
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Create a form (`id` None) or replace one. Returns its id.
    pub async fn save_form(
        &self,
        workspace_id: Uuid,
        id: Option<Uuid>,
        form: &FormInput,
    ) -> anyhow::Result<Uuid> {
        if !self.has_leads(workspace_id).await? {
            return Err(not_found("This workspace has no leads"));
        }
        check(form)?;
        if id.is_none() {
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM core.lead_forms WHERE workspace_id = $1")
                    .bind(workspace_id)
                    .fetch_one(&self.pool)
                    .await?;
            if count >= MAX_FORMS {
                return Err(invalid(format!("A workspace can have {MAX_FORMS} forms")));
            }
        }
        let clean = |text: &Option<String>| {
            text.as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        };
        let saved: Option<Uuid> = sqlx::query_scalar(if id.is_some() {
            "UPDATE core.lead_forms SET name = $3, title = $4, intro = $5, fields = $6, consent_text = $7,
                    consent_required = $8, success_message = $9, lead_source = $10, enabled = $11,
                    consent_purposes = $12, privacy_url = $13, updated_at = now()
              WHERE workspace_id = $1 AND id = $2 RETURNING id"
        } else {
            "INSERT INTO core.lead_forms (workspace_id, id, name, title, intro, fields, consent_text,
                    consent_required, success_message, lead_source, enabled, consent_purposes, privacy_url)
             VALUES ($1, COALESCE($2, gen_random_uuid()), $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING id"
        })
        .bind(workspace_id)
        .bind(id)
        .bind(form.name.trim())
        .bind(form.title.trim())
        .bind(clean(&form.intro))
        .bind(serde_json::to_value(&form.fields)?)
        .bind(clean(&form.consent_text))
        .bind(form.consent_required)
        .bind(form.success_message.trim())
        .bind(clean(&form.lead_source))
        .bind(form.enabled)
        .bind(&form.consent_purposes)
        .bind(clean(&form.privacy_url))
        .fetch_optional(&self.pool)
        .await?;
        saved.ok_or_else(|| not_found("Form not found"))
    }

    /// Its leads, and what their visitors agreed to, stay.
    pub async fn delete_form(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<()> {
        let done = sqlx::query("DELETE FROM core.lead_forms WHERE workspace_id = $1 AND id = $2")
            .bind(workspace_id)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(not_found("Form not found"));
        }
        Ok(())
    }

    /// A form that is turned on, for the public page.
    pub async fn public_form(&self, id: Uuid) -> anyhow::Result<PublicForm> {
        let row: Option<(Uuid, Value)> = sqlx::query_as(&format!(
            "SELECT f.workspace_id, {FORM} FROM core.lead_forms f WHERE f.id = $1 AND f.enabled"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let (workspace_id, form) = row.ok_or_else(|| not_found("Form not found"))?;
        if !self.has_leads(workspace_id).await? {
            return Err(not_found("Form not found"));
        }
        Ok(PublicForm {
            id,
            workspace_id,
            form: serde_json::from_value(form)?,
        })
    }

    pub async fn submit_form(
        &self,
        public: &PublicForm,
        submission: &Submission,
    ) -> anyhow::Result<Submitted> {
        let (form, workspace_id) = (&public.form, public.workspace_id);
        let schema = Self::schema(workspace_id)?;
        let mut values = read_answers(form, &submission.answers)?;
        if form.consent_required && !submission.consent {
            return Err(invalid("Please agree to continue"));
        }
        let shown: Vec<Value> = form
            .fields
            .iter()
            .filter_map(|f| Some(json!({"label": f.label, "value": values.get(&f.key)?})))
            .collect();
        let comment = values.get("description").cloned();
        let source = form.lead_source.as_deref().unwrap_or(&form.name);
        values.insert("leadSource".into(), json!(source));
        let fields = self.crm_fields(workspace_id, "lead").await?;
        let assigned = assignments(&fields, &values, true)?;
        self.check_assignments(workspace_id, &assigned).await?;

        let mut tx = self.pool.begin().await?;
        // One at a time per form: counts, tokens and repeated addresses.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 22))")
            .bind(public.id.to_string())
            .execute(&mut *tx)
            .await?;
        let (used, recent): (bool, i64) = sqlx::query_as(&format!(
            "SELECT EXISTS (SELECT 1 FROM {schema}.\"crm$form_submission\" WHERE token_hash = $1),
                    (SELECT count(*) FROM {schema}.\"crm$form_submission\"
                      WHERE form_id = $2 AND created_at > now() - interval '1 minute')"
        ))
        .bind(&submission.token_hash)
        .bind(public.id)
        .fetch_one(&mut *tx)
        .await?;
        if used {
            return Err(CrmError::Conflict("This form was already sent".into()).into());
        }
        if recent >= MAX_PER_MINUTE {
            return Err(CrmError::Busy(
                "Too many people are sending this form. Try again in a minute.".into(),
            )
            .into());
        }
        let existing: Option<Uuid> = match values.get("email").and_then(Value::as_str) {
            Some(email) => {
                sqlx::query_scalar(&format!(
                    "SELECT id FROM {schema}.lead WHERE lower(primary_email) = lower($1)
                        AND deleted_at IS NULL AND converted_at IS NULL ORDER BY created_at DESC LIMIT 1"
                ))
                .bind(email)
                .fetch_optional(&mut *tx)
                .await?
            }
            None => None,
        };
        let lead_id = match existing {
            Some(id) => id,
            None => write(&mut tx, &schema, "lead", None, &assigned)
                .await?
                .ok_or_else(|| not_found("Lead not found"))?,
        };
        sqlx::query(&format!(
            "INSERT INTO {schema}.\"crm$form_submission\"
                (form_id, lead_id, consent, consent_text, page_url, token_hash, consent_purposes, privacy_url)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"
        ))
        .bind(public.id)
        .bind(lead_id)
        .bind(submission.consent)
        .bind(&form.consent_text)
        .bind(&submission.page_url)
        .bind(&submission.token_hash)
        .bind(&form.consent_purposes)
        .bind(&form.privacy_url)
        .execute(&mut *tx)
        .await?;
        let activity: Uuid = sqlx::query_scalar(&format!(
            "INSERT INTO {schema}.\"crm$activity\" (kind, title, body, occurred_at, source, actor, properties)
             VALUES ('EVENT', $1, $2, now(), 'FORM', $3, $4) RETURNING id"
        ))
        .bind(format!("Sent the form \"{}\"", form.name))
        .bind(comment.as_ref().and_then(Value::as_str))
        .bind(json!({"type": "SYSTEM", "id": null, "name": "Web form"}))
        .bind(json!({"formId": public.id, "answers": shown, "consent": submission.consent,
                     "pageUrl": submission.page_url}))
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(&format!(
            "INSERT INTO {schema}.\"crm$activity_target\" (activity_id, object_name, record_id, is_subject)
             VALUES ($1, 'lead', $2, true)"
        ))
        .bind(activity)
        .bind(lead_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Submitted {
            lead_id,
            created: existing.is_none(),
        })
    }

    /// What a lead, or the person it became, was asked and answered on forms.
    /// This is evidence of what they said, not permission to message them:
    /// that is for the consent platform to decide.
    pub async fn form_consents(
        &self,
        workspace_id: Uuid,
        object: &str,
        id: Uuid,
    ) -> anyhow::Result<Vec<Value>> {
        if !matches!(object, "lead" | "person") || !self.has_leads(workspace_id).await? {
            return Ok(Vec::new());
        }
        let schema = Self::schema(workspace_id)?;
        let column = if object == "lead" {
            "l.id"
        } else {
            "l.converted_person_id"
        };
        Ok(sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('at', s.created_at, 'formId', s.form_id, 'formName', f.name,
                    'given', s.consent, 'text', s.consent_text, 'purposes', s.consent_purposes,
                    'privacyUrl', s.privacy_url, 'pageUrl', s.page_url)
               FROM {schema}.\"crm$form_submission\" s JOIN {schema}.lead l ON l.id = s.lead_id
               LEFT JOIN core.lead_forms f ON f.id = s.form_id
              WHERE {column} = $1 ORDER BY s.created_at DESC LIMIT 100"
        ))
        .bind(id)
        .fetch_all(&self.pool)
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> FormInput {
        serde_json::from_value(json!({
            "name": "Contact", "title": "Talk to us", "successMessage": "Thank you",
            "fields": [
                {"key": "email", "label": "Email", "required": true},
                {"key": "description", "label": "Message"},
            ],
        }))
        .unwrap()
    }

    fn answers(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_form_must_leave_a_way_to_answer() {
        assert!(check(&form()).is_ok());
        let mut optional = form();
        optional.fields[0].required = false;
        assert!(check(&optional).is_err());
        let mut inside = form();
        inside.fields[1].key = "ownerId".into();
        assert!(check(&inside).is_err());
    }

    #[test]
    fn marketing_consent_is_a_free_choice() {
        let mut asks = form();
        asks.consent_purposes = vec!["marketing_email".into()];
        assert!(check(&asks).is_err(), "no text");
        asks.consent_text = Some("Send me news by email".into());
        assert!(check(&asks).is_ok());
        asks.consent_required = true;
        assert!(check(&asks).is_err(), "a condition");
        asks.consent_purposes.clear();
        assert!(check(&asks).is_ok());
        asks.privacy_url = Some("javascript:alert(1)".into());
        assert!(check(&asks).is_err());
    }

    #[test]
    fn only_what_was_asked_is_kept() {
        let kept = read_answers(
            &form(),
            &answers(json!({"email": " a@b.example ", "status": "QUALIFIED", "description": "Hi\nthere"})),
        )
        .unwrap();
        assert_eq!(
            Value::Object(kept),
            json!({"email": "a@b.example", "description": "Hi\nthere"})
        );
    }

    #[test]
    fn bad_answers_are_refused() {
        for bad in [
            json!({}),
            json!({"email": "  "}),
            json!({"email": 5}),
            json!({"email": "a@b.example\nBcc: x@y.example"}),
            json!({"email": "a@b.example", "description": "x".repeat(MAX_COMMENT + 1)}),
        ] {
            assert!(
                read_answers(&form(), &answers(bad.clone())).is_err(),
                "{bad}"
            );
        }
    }
}
