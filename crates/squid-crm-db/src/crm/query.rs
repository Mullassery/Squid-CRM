//! Filtered, sorted and grouped record lists: the engine behind list pages,
//! saved views, data-quality checks and drill-downs.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::field::{title, Field, Kind};
use super::invalid;
use crate::{escape_like, quote_identifier, Db};

const MAX_DEPTH: usize = 5;
const MAX_RULES: usize = 50;
const MAX_COLUMNS: usize = 40;
pub const MAX_PAGE: i64 = 200;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Join {
    And,
    Or,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Filter {
    Group {
        op: Join,
        conditions: Vec<Filter>,
    },
    Rule {
        field: String,
        operator: String,
        #[serde(default)]
        value: Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sort {
    pub field: String,
    #[serde(default)]
    pub descending: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RecordQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
    pub sort: Vec<Sort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    pub columns: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// IANA time zone "today" and "this quarter" are meant in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    /// List archived records instead of live ones.
    pub archived: bool,
}

/// Who is asking, for `"me"`, and where days begin.
#[derive(Debug, Clone)]
pub(crate) struct Viewer {
    pub member_id: Option<Uuid>,
    pub time_zone: String,
}

pub(crate) fn find<'a>(fields: &'a [Field], key: &str) -> anyhow::Result<&'a Field> {
    fields
        .iter()
        .find(|f| f.key == key)
        .ok_or_else(|| invalid(format!("Unknown field: {key}")))
}

fn texts(rule: &str, value: &Value) -> anyhow::Result<Vec<String>> {
    let one = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let values = match value {
        Value::Array(items) => items.iter().map(one).collect::<Option<Vec<_>>>(),
        other => one(other).map(|v| vec![v]),
    };
    values
        .filter(|v| !v.is_empty() && v.len() <= 200)
        .ok_or_else(|| invalid(format!("{rule}: a value is required")))
}

fn number(rule: &str, value: &Value) -> anyhow::Result<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n: &f64| n.is_finite())
        .ok_or_else(|| invalid(format!("{rule}: a number is required")))
}

fn day(rule: &str, value: &Value) -> anyhow::Result<NaiveDate> {
    value
        .as_str()
        .and_then(|s| NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok())
        .ok_or_else(|| invalid(format!("{rule}: a date (YYYY-MM-DD) is required")))
}

/// (unit, offset) of a named period such as `lastQuarter`.
fn period(name: &str) -> Option<(&'static str, i32)> {
    Some(match name {
        "today" => ("day", 0),
        "yesterday" => ("day", -1),
        "tomorrow" => ("day", 1),
        "thisWeek" => ("week", 0),
        "lastWeek" => ("week", -1),
        "nextWeek" => ("week", 1),
        "thisMonth" => ("month", 0),
        "lastMonth" => ("month", -1),
        "nextMonth" => ("month", 1),
        "thisQuarter" => ("quarter", 0),
        "lastQuarter" => ("quarter", -1),
        "nextQuarter" => ("quarter", 1),
        "thisYear" => ("year", 0),
        "lastYear" => ("year", -1),
        "nextYear" => ("year", 1),
        _ => return None,
    })
}

type Sql<'a> = QueryBuilder<'a, Postgres>;

fn push_rule(
    sql: &mut Sql<'_>,
    field: &Field,
    operator: &str,
    value: &Value,
    viewer: &Viewer,
) -> anyhow::Result<()> {
    let x = &field.sql;
    let rule = format!("{} {operator}", field.key);
    match operator {
        "isEmpty" => {
            sql.push(format!("({x}) IS NULL"));
            return Ok(());
        }
        "isNotEmpty" => {
            sql.push(format!("({x}) IS NOT NULL"));
            return Ok(());
        }
        _ => {}
    }
    match (field.kind, operator) {
        (Kind::Text | Kind::Select, "contains" | "notContains" | "startsWith") => {
            let term = escape_like(&texts(&rule, value)?.remove(0));
            let (compare, pattern) = match operator {
                "contains" => ("ILIKE", format!("%{term}%")),
                "notContains" => ("NOT ILIKE", format!("%{term}%")),
                _ => ("ILIKE", format!("{term}%")),
            };
            sql.push(format!("COALESCE(({x})::text, '') {compare} "))
                .push_bind(pattern);
        }
        (Kind::Text | Kind::Select, "eq" | "in" | "neq" | "notIn") => {
            let values: Vec<String> = texts(&rule, value)?
                .iter()
                .map(|v| v.to_lowercase())
                .collect();
            let not = if matches!(operator, "neq" | "notIn") {
                "NOT "
            } else {
                ""
            };
            sql.push(format!("{not}COALESCE(lower(({x})::text) = ANY("))
                .push_bind(values)
                .push("), false)");
        }
        (Kind::Relation, "eq" | "in" | "neq" | "notIn") => {
            let mut ids = Vec::new();
            for item in texts(&rule, value)? {
                if item == "me" && field.relation.as_deref() == Some("member") {
                    // An API key is nobody: "mine" then matches nothing.
                    ids.extend(viewer.member_id);
                } else {
                    ids.push(
                        item.parse::<Uuid>()
                            .map_err(|_| invalid(format!("{rule}: a record id is required")))?,
                    );
                }
            }
            let not = if matches!(operator, "neq" | "notIn") {
                "NOT "
            } else {
                ""
            };
            sql.push(format!("{not}COALESCE(({x}) = ANY("))
                .push_bind(ids)
                .push("), false)");
        }
        (Kind::Boolean, "eq") => {
            let wanted = value
                .as_bool()
                .or_else(|| value.as_str()?.parse().ok())
                .ok_or_else(|| invalid(format!("{rule}: true or false is required")))?;
            sql.push(format!("COALESCE(({x}), false) = "))
                .push_bind(wanted);
        }
        (Kind::Number | Kind::Money, "eq" | "gt" | "gte" | "lt" | "lte") => {
            let compare = match operator {
                "eq" => "=",
                "gt" => ">",
                "gte" => ">=",
                "lt" => "<",
                _ => "<=",
            };
            sql.push(format!("COALESCE(({x})::float8 {compare} "))
                .push_bind(number(&rule, value)?)
                .push(", false)");
        }
        (Kind::Number | Kind::Money, "neq") => {
            sql.push(format!("({x})::float8 IS DISTINCT FROM "))
                .push_bind(number(&rule, value)?);
        }
        (Kind::Date, "on" | "before" | "after") => {
            let date = day(&rule, value)?;
            let next = date
                .succ_opt()
                .ok_or_else(|| invalid("Date out of range"))?;
            let bounds = match operator {
                "before" => vec![("<", date)],
                "after" => vec![(">=", next)],
                _ => vec![(">=", date), ("<", next)],
            };
            for (index, (compare, date)) in bounds.into_iter().enumerate() {
                sql.push(if index > 0 { " AND " } else { "" })
                    .push(format!("COALESCE(({x}) {compare} ("))
                    .push_bind(date.to_string())
                    .push("::timestamp AT TIME ZONE ")
                    .push_bind(viewer.time_zone.clone())
                    .push("), false)");
            }
        }
        (Kind::Date, "inLastDays" | "notInLastDays" | "inNextDays") => {
            let days = number(&rule, value)?;
            if !(0.0..=36500.0).contains(&days) {
                return Err(invalid(format!("{rule}: 0 to 36500 days")));
            }
            let days = days as i32;
            match operator {
                "inLastDays" => sql
                    .push(format!(
                        "COALESCE(({x}) BETWEEN now() - make_interval(days => "
                    ))
                    .push_bind(days)
                    .push(") AND now(), false)"),
                // Never counts as "not in the last 30 days".
                "notInLastDays" => sql
                    .push(format!("COALESCE(({x}) < now() - make_interval(days => "))
                    .push_bind(days)
                    .push("), true)"),
                _ => sql
                    .push(format!(
                        "COALESCE(({x}) BETWEEN now() AND now() + make_interval(days => "
                    ))
                    .push_bind(days)
                    .push("), false)"),
            };
        }
        (Kind::Date, "period") => {
            let name = value.as_str().unwrap_or_default();
            let (unit, offset) =
                period(name).ok_or_else(|| invalid(format!("{rule}: unknown period {name}")))?;
            let step = if unit == "quarter" {
                "3 months".into()
            } else {
                format!("1 {unit}")
            };
            for (compare, by) in [(">=", offset), ("<", offset + 1)] {
                sql.push(format!(
                    "{}COALESCE(({x}) {compare} ((date_trunc('{unit}', now() AT TIME ZONE ",
                    if compare == "<" { " AND " } else { "" }
                ))
                .push_bind(viewer.time_zone.clone())
                .push(format!(") + {by} * interval '{step}') AT TIME ZONE "))
                .push_bind(viewer.time_zone.clone())
                .push("), false)");
            }
        }
        _ => {
            return Err(invalid(format!(
                "{} does not support {operator}",
                field.key
            )))
        }
    }
    Ok(())
}

pub(crate) fn push_filter(
    sql: &mut Sql<'_>,
    fields: &[Field],
    filter: &Filter,
    viewer: &Viewer,
    depth: usize,
    rules: &mut usize,
) -> anyhow::Result<()> {
    match filter {
        Filter::Group { op, conditions } => {
            if depth >= MAX_DEPTH {
                return Err(invalid("The filter is nested too deeply"));
            }
            if conditions.is_empty() {
                sql.push("true");
                return Ok(());
            }
            sql.push("(");
            for (index, condition) in conditions.iter().enumerate() {
                if index > 0 {
                    sql.push(if *op == Join::And { " AND " } else { " OR " });
                }
                push_filter(sql, fields, condition, viewer, depth + 1, rules)?;
            }
            sql.push(")");
        }
        Filter::Rule {
            field,
            operator,
            value,
        } => {
            *rules += 1;
            if *rules > MAX_RULES {
                return Err(invalid("The filter has too many conditions"));
            }
            let field = find(fields, field)?;
            let Some(within) = &field.within else {
                sql.push("(");
                push_rule(sql, field, operator, value, viewer)?;
                sql.push(")");
                return Ok(());
            };
            // "Not" over many records means "none of them".
            let (not, operator) = match operator.as_str() {
                "neq" => ("NOT ", "eq"),
                "notIn" => ("NOT ", "in"),
                "notContains" => ("NOT ", "contains"),
                "isEmpty" => ("NOT ", "isNotEmpty"),
                other => ("", other),
            };
            let (before, after) = within.split_once("{cond}").unwrap_or((within, ""));
            sql.push(not).push(before);
            push_rule(sql, field, operator, value, viewer)?;
            sql.push(after);
        }
    }
    Ok(())
}

impl Db {
    /// Workspace member id of a user, for "me".
    pub async fn member_id(
        &self,
        workspace_id: Uuid,
        user_id: Option<Uuid>,
    ) -> anyhow::Result<Option<Uuid>> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM core.workspace_members WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(workspace_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub(crate) async fn viewer(
        &self,
        workspace_id: Uuid,
        user_id: Option<Uuid>,
        time_zone: Option<&str>,
    ) -> anyhow::Result<Viewer> {
        let time_zone = time_zone.unwrap_or("UTC");
        let known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $1)")
                .bind(time_zone)
                .fetch_one(&self.pool)
                .await?;
        if !known {
            return Err(invalid("Unknown time zone"));
        }
        Ok(Viewer {
            member_id: self.member_id(workspace_id, user_id).await?,
            time_zone: time_zone.to_string(),
        })
    }

    fn push_where(
        sql: &mut Sql<'_>,
        object: &str,
        fields: &[Field],
        query: &RecordQuery,
        viewer: &Viewer,
    ) -> anyhow::Result<()> {
        sql.push(if query.archived {
            " WHERE t.deleted_at IS NOT NULL"
        } else {
            " WHERE t.deleted_at IS NULL"
        });
        if let Some(search) = query
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let pattern = format!("%{}%", escape_like(search));
            sql.push(format!(" AND ({} ILIKE ", title(object)))
                .push_bind(pattern.clone());
            sql.push(" OR t.search_vector ILIKE ")
                .push_bind(pattern)
                .push(")");
        }
        if let Some(filter) = &query.filter {
            sql.push(" AND ");
            push_filter(sql, fields, filter, viewer, 0, &mut 0)?;
        }
        Ok(())
    }

    /// `{records, total, groups, labels}`. `labels` names the records that
    /// relation columns point at.
    pub async fn query_records(
        &self,
        workspace_id: Uuid,
        object: &str,
        query: &RecordQuery,
        user_id: Option<Uuid>,
    ) -> anyhow::Result<Value> {
        let fields = self.crm_fields(workspace_id, object).await?;
        let viewer = self
            .viewer(workspace_id, user_id, query.time_zone.as_deref())
            .await?;
        self.query_fields(workspace_id, object, &fields, query, &viewer, MAX_PAGE)
            .await
    }

    pub(crate) async fn query_fields(
        &self,
        workspace_id: Uuid,
        object: &str,
        fields: &[Field],
        query: &RecordQuery,
        viewer: &Viewer,
        max: i64,
    ) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let table = format!("{schema}.{} t", quote_identifier(object));
        if query.columns.len() > MAX_COLUMNS {
            return Err(invalid(format!("At most {MAX_COLUMNS} columns")));
        }
        let group = match &query.group_by {
            Some(key) => {
                let field = find(fields, key)?;
                if field.filter_only
                    || !matches!(
                        field.kind,
                        Kind::Text | Kind::Select | Kind::Relation | Kind::Boolean
                    )
                {
                    return Err(invalid(format!("Cannot group by {key}")));
                }
                Some(field)
            }
            None => None,
        };
        let columns = shown(fields, query.columns.iter().chain(&query.group_by))?;
        let mut sql = select(object, &columns);
        sql.push(format!(" FROM {table}"));
        Self::push_where(&mut sql, object, fields, query, viewer)?;
        sql.push(" ORDER BY ");
        if let Some(group) = group {
            sql.push(format!("{} NULLS LAST, ", group.sql));
        }
        push_order(&mut sql, &schema, fields, query)?;
        sql.push(" LIMIT ")
            .push_bind(query.limit.unwrap_or(50).clamp(1, max));
        sql.push(" OFFSET ")
            .push_bind(query.offset.unwrap_or(0).max(0));
        let records: Vec<Value> = sql.build_query_scalar().fetch_all(&self.pool).await?;

        let mut count = Sql::new(format!("SELECT count(*) FROM {table}"));
        Self::push_where(&mut count, object, fields, query, viewer)?;
        let total: i64 = count.build_query_scalar().fetch_one(&self.pool).await?;

        let mut groups = Vec::new();
        if let Some(group) = group {
            let mut sql = Sql::new(format!(
                "SELECT jsonb_build_object('value', g, 'count', count(*)) FROM (SELECT {} AS g FROM {table}",
                group.sql
            ));
            Self::push_where(&mut sql, object, fields, query, viewer)?;
            sql.push(") x GROUP BY g ORDER BY g NULLS LAST LIMIT 500");
            groups = sql.build_query_scalar().fetch_all(&self.pool).await?;
        }

        let labels = self
            .labels(workspace_id, &columns, &records, group, &groups)
            .await?;
        Ok(json!({"records": records, "total": total, "groups": groups, "labels": labels}))
    }

    /// The ids of every record a query matches, in its order, whatever its
    /// `limit`, `offset` and `group_by`. With `records_by_id` this reads a
    /// long list in parts that changes made meanwhile cannot shift.
    pub async fn matching_ids(
        &self,
        workspace_id: Uuid,
        object: &str,
        fields: &[Field],
        query: &RecordQuery,
        user_id: Option<Uuid>,
    ) -> anyhow::Result<Vec<Uuid>> {
        let viewer = self
            .viewer(workspace_id, user_id, query.time_zone.as_deref())
            .await?;
        let schema = Self::schema(workspace_id)?;
        let mut sql = Sql::new(format!(
            "SELECT t.id FROM {schema}.{} t",
            quote_identifier(object)
        ));
        Self::push_where(&mut sql, object, fields, query, &viewer)?;
        sql.push(" ORDER BY ");
        push_order(&mut sql, &schema, fields, query)?;
        Ok(sql.build_query_scalar().fetch_all(&self.pool).await?)
    }

    /// `records` and `labels` as in `query_records`, in the order of `ids`.
    /// Ids that no longer exist are left out.
    pub async fn records_by_id(
        &self,
        workspace_id: Uuid,
        object: &str,
        fields: &[Field],
        columns: &[String],
        ids: &[Uuid],
    ) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let columns = shown(fields, columns)?;
        let mut sql = select(object, &columns);
        sql.push(" FROM unnest(").push_bind(ids.to_vec());
        sql.push(format!(
            ") WITH ORDINALITY AS wanted(id, place) JOIN {schema}.{} t ON t.id = wanted.id
             ORDER BY wanted.place",
            quote_identifier(object)
        ));
        let records: Vec<Value> = sql.build_query_scalar().fetch_all(&self.pool).await?;
        let labels = self
            .labels(workspace_id, &columns, &records, None, &[])
            .await?;
        Ok(json!({"records": records, "labels": labels}))
    }

    /// How many records match a filter.
    pub(crate) async fn count_records(
        &self,
        workspace_id: Uuid,
        object: &str,
        fields: &[Field],
        filter: &Filter,
        viewer: &Viewer,
    ) -> anyhow::Result<i64> {
        let schema = Self::schema(workspace_id)?;
        let mut sql = Sql::new(format!(
            "SELECT count(*) FROM {schema}.{} t",
            quote_identifier(object)
        ));
        let query = RecordQuery {
            filter: Some(filter.clone()),
            ..Default::default()
        };
        Self::push_where(&mut sql, object, fields, &query, viewer)?;
        Ok(sql.build_query_scalar().fetch_one(&self.pool).await?)
    }

    async fn labels(
        &self,
        workspace_id: Uuid,
        columns: &[&Field],
        records: &[Value],
        group: Option<&Field>,
        groups: &[Value],
    ) -> anyhow::Result<Value> {
        let mut wanted: BTreeMap<String, BTreeSet<Uuid>> = BTreeMap::new();
        let mut want = |field: &Field, value: Option<&Value>| {
            if let (Some(object), Some(id)) = (
                field.relation.as_ref(),
                value.and_then(Value::as_str).and_then(|id| id.parse().ok()),
            ) {
                wanted.entry(object.clone()).or_default().insert(id);
            }
        };
        for field in columns {
            for record in records {
                want(field, record.get(&field.key));
            }
        }
        if let Some(field) = group {
            for item in groups {
                want(field, item.get("value"));
            }
        }
        self.name_records(workspace_id, wanted).await
    }

    /// `{object: {id: name}}`, including members, pipelines and stages.
    pub(crate) async fn name_records(
        &self,
        workspace_id: Uuid,
        wanted: BTreeMap<String, BTreeSet<Uuid>>,
    ) -> anyhow::Result<Value> {
        let schema = Self::schema(workspace_id)?;
        let mut out: Map<String, Value> = Map::new();
        let mut records = BTreeSet::new();
        for (object, ids) in wanted {
            let sql = match object.as_str() {
                "member" => "SELECT m.id, u.email FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id WHERE m.id = ANY($1)".to_string(),
                "pipeline" => format!("SELECT id, name FROM {schema}.\"crm$pipeline\" WHERE id = ANY($1)"),
                "stage" => format!("SELECT id, name FROM {schema}.\"crm$pipeline_stage\" WHERE id = ANY($1)"),
                _ => {
                    records.extend(ids.into_iter().map(|id| (object.clone(), id)));
                    continue;
                }
            };
            let rows: Vec<(Uuid, String)> = sqlx::query_as(&sql)
                .bind(ids.into_iter().collect::<Vec<_>>())
                .fetch_all(&self.pool)
                .await?;
            let names: Map<String, Value> = rows
                .into_iter()
                .map(|(id, name)| (id.to_string(), json!(name)))
                .collect();
            out.insert(object, Value::Object(names));
        }
        for ((object, id), name) in self.record_titles(workspace_id, &records, true).await? {
            out.entry(object).or_insert_with(|| json!({}))[id.to_string()] = json!(name);
        }
        Ok(Value::Object(out))
    }
}

/// The fields to show, each once.
fn shown<'a>(
    fields: &'a [Field],
    keys: impl IntoIterator<Item = &'a String>,
) -> anyhow::Result<Vec<&'a Field>> {
    let mut columns: Vec<&Field> = Vec::new();
    for key in keys {
        let field = find(fields, key)?;
        if field.filter_only {
            return Err(invalid(format!("{key} can only be used in a filter")));
        }
        if !columns.iter().any(|c| c.key == field.key) {
            columns.push(field);
        }
    }
    Ok(columns)
}

/// `SELECT` one JSON object per record.
fn select(object: &str, columns: &[&Field]) -> Sql<'static> {
    let mut sql = Sql::new("SELECT jsonb_build_object('id', t.id, 'title', ");
    sql.push(title(object)).push(")");
    for field in columns {
        // Keys are metadata names, which are valid identifiers, or ours.
        sql.push(format!(
            " || jsonb_build_object('{}', {})",
            field.key, field.shown
        ));
    }
    sql
}

fn push_order(
    sql: &mut Sql,
    schema: &str,
    fields: &[Field],
    query: &RecordQuery,
) -> anyhow::Result<()> {
    if query.sort.len() > 5 {
        return Err(invalid("At most 5 sort fields"));
    }
    for sort in &query.sort {
        let field = find(fields, &sort.field)?;
        if field.filter_only {
            return Err(invalid(format!("Cannot sort by {}", sort.field)));
        }
        let expression = match field.kind {
            Kind::Text => format!("lower(({})::text)", field.sql),
            Kind::Relation => relation_order(schema, field),
            _ => field.sql.clone(),
        };
        sql.push(format!(
            "{expression} {} NULLS LAST, ",
            if sort.descending { "DESC" } else { "ASC" }
        ));
    }
    if query.sort.is_empty() {
        sql.push("t.created_at DESC, ");
    }
    sql.push("t.id");
    Ok(())
}

/// Sort relation columns by what the reader sees, not by id.
fn relation_order(schema: &str, field: &Field) -> String {
    let id = &field.sql;
    match field.relation.as_deref() {
        Some("member") => format!(
            "(SELECT u.email FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id WHERE m.id = {id})"
        ),
        Some("pipeline") => format!("(SELECT p.position FROM {schema}.\"crm$pipeline\" p WHERE p.id = {id})"),
        Some("stage") => format!("(SELECT s.position FROM {schema}.\"crm$pipeline_stage\" s WHERE s.id = {id})"),
        Some(object @ ("person" | "company" | "opportunity" | "lead")) => format!(
            "(SELECT lower({}) FROM {schema}.{object} n WHERE n.id = {id})",
            super::title_sql(object, "n")
        ),
        _ => id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_parse_as_groups_and_rules() {
        let filter: Filter = serde_json::from_value(json!({"op": "and", "conditions": [
            {"field": "company.industry", "operator": "eq", "value": "Retail"},
            {"op": "or", "conditions": [{"field": "email", "operator": "isEmpty"}]}]}))
        .unwrap();
        let Filter::Group { op, conditions } = filter else {
            panic!("group")
        };
        assert_eq!(op, Join::And);
        assert!(matches!(conditions[0], Filter::Rule { .. }));
        assert!(matches!(conditions[1], Filter::Group { op: Join::Or, .. }));
    }

    #[test]
    fn values_are_checked() {
        assert!(number("x", &json!("12.5")).is_ok());
        assert!(number("x", &json!("12.5; DROP")).is_err());
        assert!(day("x", &json!("2026-13-01")).is_err());
        assert!(day("x", &json!("é")).is_err());
        assert!(texts("x", &json!([])).is_err());
        assert!(period("nextQuarter").is_some() && period("someday").is_none());
    }
}
