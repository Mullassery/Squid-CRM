//! Creating and editing records by field key: inline edits, bulk updates,
//! imports and lead conversion all go through here, so custom fields and the
//! built-in columns behave the same.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use sqlx::{Postgres, Transaction};
use squid_crm_core::{Actor, FieldMetadataType};
use uuid::Uuid;

use super::field::{Field, Kind, Store};
use super::query::find;
use super::{invalid, not_found, CrmError, STANDARD_OBJECTS};
use crate::{custom_field_expression, quote_identifier, Db};

const MAX_TEXT: usize = 100_000;

/// Columns to write, as SQL expressions over JSON text binds `$2...`.
#[derive(Debug, Default)]
pub(crate) struct Assignments {
    columns: Vec<(String, String)>,
    binds: Vec<String>,
    emails: Vec<String>,
    phones: Vec<String>,
    /// Records the values point at, to check they exist.
    relations: BTreeSet<(String, Uuid)>,
}

fn blank(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty())
}

/// Check a value against its field and return it as it is stored.
fn normalise(field: &Field, value: &Value) -> anyhow::Result<Value> {
    let label = &field.label;
    if blank(value) {
        return Ok(Value::Null);
    }
    let text = || match value {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    Ok(match field.kind {
        Kind::Text => {
            let text = text().ok_or_else(|| invalid(format!("{label} must be text")))?;
            if text.len() > MAX_TEXT {
                return Err(invalid(format!("{label} is too long")));
            }
            let parts: Vec<&str> = text.split('@').collect();
            if field.key == "email"
                && (text.len() > 320
                    || text.contains(char::is_whitespace)
                    || parts.len() != 2
                    || parts[0].is_empty()
                    || !parts[1].contains('.'))
            {
                return Err(invalid(format!("{label} is not a valid email address")));
            }
            json!(text)
        }
        Kind::Select => {
            let text = text().ok_or_else(|| invalid(format!("{label} must be text")))?;
            match &field.options {
                None => json!(text),
                Some(options) => options
                    .iter()
                    .find(|o| {
                        o.value.eq_ignore_ascii_case(&text) || o.label.eq_ignore_ascii_case(&text)
                    })
                    .map(|o| json!(o.value))
                    .ok_or_else(|| invalid(format!("{label}: {text} is not one of the options")))?,
            }
        }
        Kind::Number => {
            let number = value
                .as_f64()
                .or_else(|| value.as_str()?.trim().parse().ok())
                .filter(|n: &f64| n.is_finite())
                .ok_or_else(|| invalid(format!("{label} must be a number")))?;
            if value.is_number() {
                value.clone()
            } else {
                json!(number)
            }
        }
        Kind::Boolean => {
            let text = text().map(|t| t.to_lowercase());
            let parsed = value.as_bool().or(match text.as_deref() {
                Some("true" | "yes" | "1") => Some(true),
                Some("false" | "no" | "0") => Some(false),
                _ => None,
            });
            json!(parsed.ok_or_else(|| invalid(format!("{label} must be true or false")))?)
        }
        Kind::Date => {
            let text = text().ok_or_else(|| invalid(format!("{label} must be a date")))?;
            let time = DateTime::parse_from_rfc3339(&text)
                .map(|t| t.with_timezone(&Utc))
                .ok()
                .or_else(|| {
                    NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                        .ok()?
                        .and_hms_opt(0, 0, 0)
                        .map(|t| t.and_utc())
                })
                .ok_or_else(|| invalid(format!("{label} must be a date (YYYY-MM-DD)")))?;
            json!(time.to_rfc3339_opts(SecondsFormat::Millis, true))
        }
        Kind::Money => {
            let micros = value.get("amountMicros").unwrap_or(&Value::Null);
            let micros = micros.as_i64().or_else(|| micros.as_str()?.parse().ok());
            let currency = value
                .get("currencyCode")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_uppercase();
            if !value.is_object() || (micros.is_none() && !value["amountMicros"].is_null()) {
                return Err(invalid(format!(
                    "{label} must have amountMicros and currencyCode"
                )));
            }
            if micros.is_some()
                && (currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()))
            {
                return Err(invalid(format!(
                    "{label} needs a three-letter currency code"
                )));
            }
            json!({"amountMicros": micros, "currencyCode": currency})
        }
        Kind::Relation => {
            let id: Option<Uuid> = value.as_str().and_then(|id| id.trim().parse().ok());
            json!(id.ok_or_else(|| invalid(format!("{label} must be a record id")))?)
        }
    })
}

/// What a JSON column holds on a new record.
fn json_default(column: &str) -> &'static str {
    match column {
        "phones" => {
            r#"{"primaryPhoneNumber":"","primaryPhoneCountryCode":"","primaryPhoneCallingCode":"","additionalPhones":[]}"#
        }
        "linkedin_link" | "domain_name" => {
            r#"{"primaryLinkLabel":"","primaryLinkUrl":"","secondaryLinks":[]}"#
        }
        "body_v2" => r#"{"blocknote":null,"markdown":null}"#,
        _ => "{}",
    }
}

pub(crate) fn assignments(
    fields: &[Field],
    values: &Map<String, Value>,
    creating: bool,
) -> anyhow::Result<Assignments> {
    let mut out = Assignments::default();
    // Several fields can live in one JSON column (an address).
    let mut keys: BTreeMap<&str, Vec<(&str, String)>> = BTreeMap::new();
    for (key, value) in values {
        let field = find(fields, key)?;
        let Some(store) = &field.store else {
            return Err(invalid(format!("{} cannot be edited", field.label)));
        };
        let value = normalise(field, value)?;
        if let (Some(object), Some(id)) = (
            &field.relation,
            value.as_str().and_then(|id| id.parse().ok()),
        ) {
            out.relations.insert((object.clone(), id));
        }
        if let Some(text) = value.as_str() {
            match field.key.as_str() {
                "email" => out.emails.push(text.into()),
                "phone" => out.phones.push(text.into()),
                _ => {}
            }
        }
        match store {
            Store::Column(column, kind) => {
                // Amounts are objects even when empty.
                let value =
                    if value.is_null() && *kind == FieldMetadataType::Currency && !field.custom {
                        json!({"amountMicros": null, "currencyCode": ""})
                    } else {
                        value
                    };
                out.binds.push(value.to_string());
                // JSON null reads as SQL NULL for every type but JSON itself.
                let expression =
                    custom_field_expression(&format!("${}", out.binds.len() + 1), *kind);
                let expression = if *kind == FieldMetadataType::Currency {
                    format!("NULLIF({expression}, 'null'::jsonb)")
                } else {
                    expression
                };
                out.columns.push((quote_identifier(column), expression));
            }
            Store::Required(column) => {
                out.binds.push(value.to_string());
                out.columns.push((
                    quote_identifier(column),
                    format!("COALESCE(${}::jsonb #>> '{{}}', '')", out.binds.len() + 1),
                ));
            }
            Store::Key(column, name, empty) => {
                let value = if value.is_null() && *empty {
                    json!("")
                } else {
                    value
                };
                out.binds.push(value.to_string());
                let entry = keys.entry(column).or_default();
                entry.push((name, format!("${}::jsonb", out.binds.len() + 1)));
                if *column == "body_v2" {
                    // The rich-text copy would show the old text.
                    entry.push(("blocknote", "'null'::jsonb".into()));
                }
            }
        }
    }
    for (column, entries) in keys {
        let base = if creating {
            format!("'{}'::jsonb", json_default(column))
        } else {
            format!(
                "COALESCE({}, '{}'::jsonb)",
                quote_identifier(column),
                json_default(column)
            )
        };
        let pairs: Vec<String> = entries
            .iter()
            .map(|(key, value)| format!("'{key}', {value}"))
            .collect();
        out.columns.push((
            quote_identifier(column),
            format!("{base} || jsonb_build_object({})", pairs.join(", ")),
        ));
    }
    Ok(out)
}

/// The text the object's plain search matches against.
fn search_sql(object: &str) -> &'static str {
    match object {
        "person" => "concat_ws(' ', NULLIF(name_first, ''), NULLIF(name_last, ''), NULLIF(primary_email, ''), job_title)",
        "lead" => "concat_ws(' ', NULLIF(name_first, ''), NULLIF(name_last, ''), NULLIF(primary_email, ''), job_title, company_name)",
        "company" => "concat_ws(' ', name, NULLIF(domain_name->>'primaryLinkUrl', ''))",
        "task" | "note" => "title",
        _ => "name",
    }
}

/// Insert (`id` None) or update one record. Returns None if it is gone.
pub(crate) async fn write(
    tx: &mut Transaction<'_, Postgres>,
    schema: &str,
    object: &str,
    id: Option<Uuid>,
    values: &Assignments,
) -> anyhow::Result<Option<Uuid>> {
    let table = format!("{schema}.{}", quote_identifier(object));
    let mut columns = values.columns.clone();
    let sql = if id.is_some() {
        columns.push(("updated_at".into(), "now()".into()));
        let set: Vec<String> = columns
            .iter()
            .map(|(column, value)| format!("{column} = {value}"))
            .collect();
        format!(
            "UPDATE {table} SET {} WHERE id = $1 AND deleted_at IS NULL RETURNING id",
            set.join(", ")
        )
    } else {
        if STANDARD_OBJECTS.iter().any(|(name, _)| *name == object) {
            let actor = serde_json::to_string(&Actor::default())?.replace('\'', "''");
            for column in ["created_by", "updated_by"] {
                columns.push((column.into(), format!("'{actor}'::jsonb")));
            }
        }
        columns.push(("id".into(), "COALESCE($1, gen_random_uuid())".into()));
        let (names, expressions): (Vec<String>, Vec<String>) = columns.into_iter().unzip();
        format!(
            "INSERT INTO {table} ({}) VALUES ({}) RETURNING id",
            names.join(", "),
            expressions.join(", ")
        )
    };
    let mut query = sqlx::query_scalar::<_, Uuid>(&sql).bind(id);
    for bind in &values.binds {
        query = query.bind(bind);
    }
    let Some(id) = query.fetch_optional(&mut **tx).await? else {
        return Ok(None);
    };
    sqlx::query(&format!(
        "UPDATE {table} SET search_vector = NULLIF(lower({0}), '')
          WHERE id = $1 AND search_vector IS DISTINCT FROM NULLIF(lower({0}), '')",
        search_sql(object)
    ))
    .bind(id)
    .execute(&mut **tx)
    .await?;
    Ok(Some(id))
}

/// What an import did. Errors are (row index, message); the other rows are
/// kept.
#[derive(Debug, Default)]
pub struct Imported {
    pub created: Vec<Uuid>,
    pub updated: Vec<Uuid>,
    pub would_create: usize,
    pub would_update: usize,
    pub errors: Vec<(usize, String)>,
}

impl Db {
    pub(crate) async fn check_assignments(
        &self,
        workspace_id: Uuid,
        values: &Assignments,
    ) -> anyhow::Result<()> {
        let emails: Vec<&str> = values.emails.iter().map(String::as_str).collect();
        self.ensure_not_erased(workspace_id, &emails, &values.phones)
            .await?;
        let (members, records): (BTreeSet<_>, BTreeSet<_>) = values
            .relations
            .iter()
            .cloned()
            .partition(|(object, _)| object == "member");
        if self
            .record_titles(workspace_id, &records, false)
            .await?
            .len()
            != records.len()
        {
            return Err(not_found("A linked record does not exist"));
        }
        if !members.is_empty() {
            let ids: Vec<Uuid> = members.into_iter().map(|(_, id)| id).collect();
            let known: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM core.workspace_members WHERE workspace_id = $1 AND id = ANY($2)",
            )
            .bind(workspace_id)
            .bind(&ids)
            .fetch_one(&self.pool)
            .await?;
            if known != ids.len() as i64 {
                return Err(not_found("No such member"));
            }
        }
        Ok(())
    }

    /// Create a record (`id` None) or change the given fields of one.
    pub async fn write_record(
        &self,
        workspace_id: Uuid,
        object: &str,
        id: Option<Uuid>,
        values: &Map<String, Value>,
    ) -> anyhow::Result<Uuid> {
        let fields = self.crm_fields(workspace_id, object).await?;
        self.write_fields(workspace_id, object, &fields, id, values)
            .await
    }

    pub(crate) async fn write_fields(
        &self,
        workspace_id: Uuid,
        object: &str,
        fields: &[Field],
        id: Option<Uuid>,
        values: &Map<String, Value>,
    ) -> anyhow::Result<Uuid> {
        if values.is_empty() {
            return Err(invalid("No fields supplied"));
        }
        if id.is_none() {
            let required: &[&str] = match object {
                "person" => &["firstName", "lastName"],
                "lead" => &["firstName", "lastName", "email", "companyName"],
                "company" | "opportunity" => &["name"],
                "task" => &["title"],
                "note" => &["title", "body"],
                _ => &[],
            };
            if !required.is_empty()
                && required
                    .iter()
                    .all(|key| values.get(*key).is_none_or(blank))
            {
                let labels: Vec<String> = fields
                    .iter()
                    .filter(|f| required.contains(&f.key.as_str()))
                    .map(|f| f.label.to_lowercase())
                    .collect();
                return Err(invalid(format!("Enter a {}", labels.join(" or "))));
            }
        }
        let schema = Self::schema(workspace_id)?;
        let assigned = assignments(fields, values, id.is_none())?;
        self.check_assignments(workspace_id, &assigned).await?;
        let mut tx = self.pool.begin().await?;
        if object == "lead" {
            if values
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("CONVERTED"))
            {
                return Err(invalid("Convert the lead to set this status"));
            }
            if let Some(id) = id {
                let status: Option<String> = sqlx::query_scalar(&format!(
                    "SELECT status FROM {schema}.lead WHERE id = $1 FOR UPDATE"
                ))
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
                if status.as_deref() == Some("CONVERTED") {
                    return Err(CrmError::Conflict(
                        "This lead was converted and can no longer be edited".into(),
                    )
                    .into());
                }
            }
        }
        let id = write(&mut tx, &schema, object, id, &assigned)
            .await?
            .ok_or_else(|| not_found("Record not found"))?;
        tx.commit().await?;
        Ok(id)
    }

    /// Id of the one live record (or member) with this name or email.
    async fn find_by_name(
        &self,
        workspace_id: Uuid,
        object: &str,
        name: &str,
    ) -> anyhow::Result<Uuid> {
        let schema = Self::schema(workspace_id)?;
        let sql = match object {
            "member" => {
                "SELECT m.id FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id
                          WHERE m.workspace_id = $2 AND lower(u.email) = lower($1) LIMIT 2"
                    .to_string()
            }
            _ => {
                let object = self.crm_object(workspace_id, object).await?;
                let email = if object == "person" {
                    "OR lower(t.primary_email) = lower($1)"
                } else {
                    ""
                };
                format!(
                    "SELECT t.id FROM {schema}.{} t WHERE t.deleted_at IS NULL AND $2::uuid IS NOT NULL
                        AND (lower({}) = lower($1) {email}) LIMIT 2",
                    quote_identifier(&object),
                    super::title_sql(&object, "t")
                )
            }
        };
        let ids: Vec<Uuid> = sqlx::query_scalar(&sql)
            .bind(name.trim())
            .bind(workspace_id)
            .fetch_all(&self.pool)
            .await?;
        match ids[..] {
            [id] => Ok(id),
            [] => Err(not_found(format!("No {object} named \"{name}\""))),
            _ => Err(invalid(format!(
                "Several records of {object} are named \"{name}\"; use the id"
            ))),
        }
    }

    /// Import rows keyed by field. A relation may be given by name. With
    /// `match_by` (`id`, `email` or `name`), a row that matches a record
    /// updates it, and its empty cells are ignored.
    pub async fn import_records(
        &self,
        workspace_id: Uuid,
        object: &str,
        rows: Vec<Map<String, Value>>,
        match_by: Option<&str>,
        dry_run: bool,
    ) -> anyhow::Result<Imported> {
        let schema = Self::schema(workspace_id)?;
        let fields = self.crm_fields(workspace_id, object).await?;
        let table = format!("{schema}.{}", quote_identifier(object));
        let match_sql = match (match_by, object) {
            (None, _) => None,
            (Some("id"), _) => Some("t.id::text = lower($1)".to_string()),
            (Some("email"), "person" | "lead") => {
                Some("lower(btrim(t.primary_email)) = lower(btrim($1))".to_string())
            }
            (Some("name"), _) => Some(format!(
                "lower({}) = lower(btrim($1))",
                super::title_sql(object, "t")
            )),
            _ => return Err(invalid("Match by id, email (people and leads) or name")),
        };
        let mut out = Imported::default();
        for (index, mut row) in rows.into_iter().enumerate() {
            let result: anyhow::Result<()> = async {
                let mut existing = None;
                if let (Some(sql), Some(by)) = (&match_sql, match_by) {
                    let key = match by {
                        "name" if matches!(object, "person" | "lead") => Some(format!(
                            "{} {}",
                            row.get("firstName").and_then(Value::as_str).unwrap_or_default(),
                            row.get("lastName").and_then(Value::as_str).unwrap_or_default()
                        )),
                        "name" if matches!(object, "task" | "note") => {
                            row.get("title").and_then(Value::as_str).map(str::to_string)
                        }
                        _ => row.get(by).and_then(Value::as_str).map(str::to_string),
                    };
                    if let Some(key) = key.filter(|k| !k.trim().is_empty()) {
                        let ids: Vec<Uuid> = sqlx::query_scalar(&format!(
                            "SELECT t.id FROM {table} t WHERE t.deleted_at IS NULL AND {sql} LIMIT 2"
                        ))
                        .bind(key.trim())
                        .fetch_all(&self.pool)
                        .await?;
                        if ids.len() > 1 {
                            return Err(invalid(format!("Several records match \"{}\"", key.trim())));
                        }
                        existing = ids.first().copied();
                        if existing.is_none() && by == "id" {
                            return Err(not_found(format!("No record with id {}", key.trim())));
                        }
                    }
                }
                row.remove("id");
                row.retain(|_, value| !blank(value));
                for (key, value) in row.iter_mut() {
                    if let (Some(to), Some(name)) = (&find(&fields, key)?.relation, value.as_str()) {
                        if name.trim().parse::<Uuid>().is_err() {
                            *value = json!(self.find_by_name(workspace_id, to, name).await?);
                        }
                    }
                }
                if row.is_empty() {
                    return Err(invalid("The row is empty"));
                }
                if dry_run {
                    let assigned = assignments(&fields, &row, existing.is_none())?;
                    self.check_assignments(workspace_id, &assigned).await?;
                    if existing.is_some() { out.would_update += 1 } else { out.would_create += 1 }
                    return Ok(());
                }
                let id = self.write_fields(workspace_id, object, &fields, existing, &row).await?;
                if existing.is_some() { out.updated.push(id) } else { out.created.push(id) }
                Ok(())
            }
            .await;
            if let Err(error) = result {
                let known = error.downcast_ref::<CrmError>().is_some()
                    || error.downcast_ref::<crate::ErasedSubject>().is_some();
                if !known {
                    return Err(error);
                }
                out.errors.push((index, error.to_string()));
            }
        }
        Ok(out)
    }

    /// One record with every field, for the record page.
    pub async fn read_record(
        &self,
        workspace_id: Uuid,
        object: &str,
        id: Uuid,
    ) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let fields = self.crm_fields(workspace_id, object).await?;
        let own: Vec<&Field> = fields.iter().filter(|f| f.group.is_none()).collect();
        let values: Vec<String> = own
            .chunks(40)
            .map(|chunk| {
                let pairs: Vec<String> = chunk
                    .iter()
                    .map(|f| format!("'{}', {}", f.key, f.shown))
                    .collect();
                format!("jsonb_build_object({})", pairs.join(", "))
            })
            .collect();
        let mut record: Value = sqlx::query_scalar(&format!(
            "SELECT jsonb_build_object('id', t.id, 'title', {}, 'archivedAt', t.deleted_at, 'fields', {})
               FROM {schema}.{} t WHERE t.id = $1",
            super::title_sql(object, "t"),
            values.join(" || "),
            quote_identifier(object)
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| not_found("Record not found"))?;
        let mut wanted: BTreeMap<String, BTreeSet<Uuid>> = BTreeMap::new();
        for field in &own {
            if let (Some(to), Some(id)) = (
                &field.relation,
                record["fields"][&field.key]
                    .as_str()
                    .and_then(|id| id.parse().ok()),
            ) {
                wanted.entry(to.clone()).or_default().insert(id);
            }
        }
        record["labels"] = self.name_records(workspace_id, wanted).await?;
        Ok(record)
    }

    /// Archive or restore a record of any object.
    pub async fn archive_record(
        &self,
        workspace_id: Uuid,
        object: &str,
        id: Uuid,
        archive: bool,
    ) -> anyhow::Result<bool> {
        let schema = Self::schema(workspace_id)?;
        let sql = format!(
            "UPDATE {schema}.{} SET deleted_at = {}, updated_at = now() WHERE id = $1 AND deleted_at IS {} NULL",
            quote_identifier(object),
            if archive { "now()" } else { "NULL" },
            if archive { "" } else { "NOT" },
        );
        Ok(sqlx::query(&sql)
            .bind(id)
            .execute(&self.pool)
            .await?
            .rows_affected()
            > 0)
    }

    pub async fn destroy_record(
        &self,
        workspace_id: Uuid,
        object: &str,
        id: Uuid,
    ) -> anyhow::Result<bool> {
        let schema = Self::schema(workspace_id)?;
        let done = sqlx::query(&format!(
            "DELETE FROM {schema}.{} WHERE id = $1",
            quote_identifier(object)
        ))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }
}
