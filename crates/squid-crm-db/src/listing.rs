//! One page of a standard object, filtered, ordered and counted by PostgreSQL.
//!
//! Field names never reach the SQL text: `Lister::field` maps the ones it
//! knows to columns, and every value is a bind parameter.
//!
//! A filter is two-valued. An empty field matches `neq`, and otherwise only
//! `IsNull`, so `Not` means "does not match" rather than SQL's "unknown".

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::postgres::PgRow;
use sqlx::{Postgres, QueryBuilder, Row};
use squid_crm_core::{
    Company, Note, NoteTarget, Opportunity, OpportunityStage, Task, TaskStatus, TaskTarget,
};
use uuid::Uuid;

use crate::{assert_valid_schema, Db};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterOp {
    IsNull,
    NotNull,
    Eq,
    Neq,
    In,
    Contains,
    StartsWith,
    EndsWith,
    /// `%` and `_` are wildcards; there is no escape character.
    Like,
    ILike,
    /// Ignoring case, without wildcards.
    IContains,
    IStartsWith,
    Gt,
    Gte,
    Lt,
    Lte,
    /// Matches nothing: an operator the caller does not know.
    Never,
}

#[derive(Debug, Clone)]
pub enum ListFilter {
    And(Vec<ListFilter>),
    Or(Vec<ListFilter>),
    Not(Box<ListFilter>),
    Leaf {
        field: String,
        op: FilterOp,
        values: Vec<String>,
        /// Read an empty text field as `""`.
        or_empty: bool,
    },
}

#[derive(Debug, Clone)]
pub struct ListOrder {
    pub field: String,
    pub descending: bool,
    pub nulls_first: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub filter: Option<ListFilter>,
    /// Applied in turn, then the object's own order. Unknown fields are ignored.
    pub order: Vec<ListOrder>,
    pub limit: i64,
    pub offset: i64,
    /// Record ids. One that is not in the list is ignored.
    pub after: Option<Uuid>,
    pub before: Option<Uuid>,
    /// A cursor that was found replaces the offset instead of adding to it.
    pub after_replaces_offset: bool,
    /// Where an offset is past the end, still report the last record in `end`.
    pub end_past_last: bool,
}

#[derive(Debug, Clone)]
pub struct ListPage<T> {
    pub rows: Vec<T>,
    /// Records that match the filter, on every page.
    pub total: i64,
    pub has_next: bool,
    pub has_previous: bool,
    pub start: Option<Uuid>,
    pub end: Option<Uuid>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Object {
    Company,
    Opportunity,
    Person,
    Task,
    Note,
    TaskTarget,
    NoteTarget,
}

impl Object {
    fn table(self) -> &'static str {
        match self {
            Self::Company => "company",
            Self::Opportunity => "opportunity",
            Self::Person => "person",
            Self::Task => "task",
            Self::Note => "note",
            Self::TaskTarget => "task_target",
            Self::NoteTarget => "note_target",
        }
    }

    /// The order without `order`, ending in the id so that pages never overlap.
    fn default_order(self) -> &'static str {
        match self {
            Self::Company | Self::Opportunity => "t.name ASC NULLS LAST, t.created_at ASC, t.id",
            _ => "t.position ASC, t.created_at ASC, t.id",
        }
    }

    /// The object behind the first part of a dotted field, with its column.
    fn relation(self, name: &str) -> Option<(Object, &'static str)> {
        Some(match (self, name) {
            (Self::Opportunity | Self::Person, "company") => (Self::Company, "company_id"),
            (Self::Opportunity, "pointOfContact") => (Self::Person, "point_of_contact_id"),
            (Self::TaskTarget, "task") => (Self::Task, "task_id"),
            (Self::NoteTarget, "note") => (Self::Note, "note_id"),
            (Self::TaskTarget | Self::NoteTarget, "targetCompany") => {
                (Self::Company, "target_company_id")
            }
            (Self::TaskTarget | Self::NoteTarget, "targetOpportunity") => {
                (Self::Opportunity, "target_opportunity_id")
            }
            (Self::TaskTarget | Self::NoteTarget, "targetPerson") => {
                (Self::Person, "target_person_id")
            }
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Uuid,
    Number,
    Time,
}

/// The amount as the API reads it: a value it cannot parse counts as empty.
fn amount(column: &str) -> String {
    format!(
        "CASE WHEN jsonb_typeof({column}->'amountMicros') = 'number'
               AND {column}->>'amountMicros' ~ '^-?[0-9]+$'
               AND COALESCE(jsonb_typeof({column}->'currencyCode'), 'string') = 'string'
              THEN ({column}->>'amountMicros')::float8 END"
    )
}

struct Lister<'a> {
    schema: &'a str,
    workspace_id: Uuid,
    object: Object,
}

impl Lister<'_> {
    fn field(&self, object: Object, alias: &str, name: &str) -> Option<(String, Kind)> {
        if let Some((relation, rest)) = name.split_once('.') {
            let owner = match (object, relation) {
                (Object::Company, "accountOwner") => Some("account_owner_id"),
                (Object::Task, "assignee") => Some("assignee_id"),
                _ => None,
            };
            if let Some(column) = owner {
                return self.member_field(&format!("{alias}.{column}"), rest);
            }
            if let Some((related, column)) = object.relation(relation) {
                let inner = format!("{alias}_r");
                let (expr, kind) = self.field(related, &inner, rest)?;
                let (schema, table) = (self.schema, related.table());
                return Some((
                    format!(
                        "(SELECT {expr} FROM {schema}.{table} {inner}
                           WHERE {inner}.id = {alias}.{column} AND {inner}.deleted_at IS NULL)"
                    ),
                    kind,
                ));
            }
        }
        use Object::*;
        let column = |column: &str, kind| Some((format!("{alias}.{column}"), kind));
        match (object, name) {
            (_, "id") => column("id", Kind::Uuid),
            (_, "createdAt") => column("created_at", Kind::Time),
            (_, "updatedAt") => column("updated_at", Kind::Time),
            (_, "deletedAt") => column("deleted_at", Kind::Time),
            (_, "position") => column("position", Kind::Number),
            (_, "searchVector") => column("search_vector", Kind::Text),
            (Company | Opportunity, "name") => column("name", Kind::Text),
            (Company, "accountOwnerId") => column("account_owner_id", Kind::Uuid),
            (Company, "annualRevenue" | "annualRevenue.amountMicros") => {
                Some((amount(&format!("{alias}.annual_revenue")), Kind::Number))
            }
            (Company, "domainName.primaryLinkUrl") => Some((
                format!(
                    "CASE WHEN jsonb_typeof({alias}.domain_name->'primaryLinkUrl') = 'string'
                          THEN {alias}.domain_name->>'primaryLinkUrl' ELSE '' END"
                ),
                Kind::Text,
            )),
            (Opportunity, "amount" | "amount.amountMicros") => {
                Some((amount(&format!("{alias}.amount")), Kind::Number))
            }
            (Opportunity, "closeDate") => column("close_date", Kind::Time),
            // As `row_to_opportunity` and `row_to_task` read them.
            (Opportunity, "stage") => {
                let known = [
                    OpportunityStage::New,
                    OpportunityStage::Screening,
                    OpportunityStage::Meeting,
                    OpportunityStage::Proposal,
                    OpportunityStage::Customer,
                ]
                .map(|stage| format!("'{}'", stage.as_str()))
                .join(", ");
                let default = OpportunityStage::default().as_str();
                Some((
                    format!(
                        "CASE WHEN {alias}.stage IN ({known}) THEN {alias}.stage
                              ELSE '{default}' END"
                    ),
                    Kind::Text,
                ))
            }
            (Task, "status") => {
                let known = [TaskStatus::Todo, TaskStatus::InProgress, TaskStatus::Done]
                    .map(|status| format!("'{}'", status.as_str()))
                    .join(", ");
                Some((
                    format!("CASE WHEN {alias}.status IN ({known}) THEN {alias}.status END"),
                    Kind::Text,
                ))
            }
            (Opportunity | Person, "companyId") => column("company_id", Kind::Uuid),
            (Opportunity, "pointOfContactId") => column("point_of_contact_id", Kind::Uuid),
            (Opportunity, "ownerId") => column("owner_id", Kind::Uuid),
            (Person, "name.firstName") => column("name_first", Kind::Text),
            (Person, "name.lastName") => column("name_last", Kind::Text),
            (Person, "emails.primaryEmail") => column("primary_email", Kind::Text),
            (Person, "jobTitle") => column("job_title", Kind::Text),
            (Task | Note, "title") => column("title", Kind::Text),
            (Task, "dueAt") => column("due_at", Kind::Time),
            (Task, "assigneeId") => column("assignee_id", Kind::Uuid),
            (TaskTarget, "taskId") => column("task_id", Kind::Uuid),
            (NoteTarget, "noteId") => column("note_id", Kind::Uuid),
            (TaskTarget | NoteTarget, "targetCompanyId") => column("target_company_id", Kind::Uuid),
            (TaskTarget | NoteTarget, "targetOpportunityId") => {
                column("target_opportunity_id", Kind::Uuid)
            }
            (TaskTarget | NoteTarget, "targetPersonId") => column("target_person_id", Kind::Uuid),
            _ => None,
        }
    }

    /// A field of the member whose user id is in `column`. Members have no
    /// name of their own, so it is read from the email address.
    fn member_field(&self, column: &str, name: &str) -> Option<(String, Kind)> {
        const LOCAL: &str = "split_part(u.email, '@', 1)";
        let (expr, kind) = match name {
            "id" => ("m.id".to_string(), Kind::Uuid),
            "userId" => ("m.user_id".to_string(), Kind::Uuid),
            "userEmail" => ("u.email".to_string(), Kind::Text),
            "name.firstName" => (format!("split_part({LOCAL}, '.', 1)"), Kind::Text),
            "name.lastName" => (
                format!(
                    "CASE WHEN strpos({LOCAL}, '.') > 0
                          THEN substr({LOCAL}, strpos({LOCAL}, '.') + 1) ELSE '' END"
                ),
                Kind::Text,
            ),
            _ => return None,
        };
        let workspace = self.workspace_id;
        Some((
            format!(
                "(SELECT {expr} FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id
                   WHERE m.workspace_id = '{workspace}' AND m.user_id = {column})"
            ),
            kind,
        ))
    }

    fn push_where(&self, sql: &mut QueryBuilder<'_, Postgres>, query: &ListQuery) {
        let (schema, table) = (self.schema, self.object.table());
        sql.push(format!(
            " FROM {schema}.{table} t WHERE t.deleted_at IS NULL"
        ));
        if let Some(filter) = &query.filter {
            sql.push(" AND ");
            self.push_filter(sql, filter);
        }
    }

    fn push_filter(&self, sql: &mut QueryBuilder<'_, Postgres>, filter: &ListFilter) {
        let (items, joiner, none) = match filter {
            ListFilter::And(items) => (items, " AND ", "true"),
            ListFilter::Or(items) => (items, " OR ", "false"),
            ListFilter::Not(item) => {
                sql.push("(NOT ");
                self.push_filter(sql, item);
                sql.push(")");
                return;
            }
            ListFilter::Leaf {
                field,
                op,
                values,
                or_empty,
            } => return self.push_leaf(sql, field, *op, values, *or_empty),
        };
        if items.is_empty() {
            sql.push(none);
            return;
        }
        sql.push("(");
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                sql.push(joiner);
            }
            self.push_filter(sql, item);
        }
        sql.push(")");
    }

    fn push_leaf(
        &self,
        sql: &mut QueryBuilder<'_, Postgres>,
        field: &str,
        op: FilterOp,
        values: &[String],
        or_empty: bool,
    ) {
        use FilterOp::*;
        let (mut expr, mut kind) = self
            .field(self.object, "t", field)
            .unwrap_or_else(|| ("NULL::text".to_string(), Kind::Text));
        if or_empty && kind == Kind::Text {
            expr = format!("COALESCE({expr}, '')");
        }
        match op {
            Never => {
                sql.push("false");
                return;
            }
            IsNull => {
                sql.push(format!("({expr}) IS NULL"));
                return;
            }
            NotNull => {
                sql.push(format!("({expr}) IS NOT NULL"));
                return;
            }
            Neq => {
                sql.push("(NOT ");
                self.push_leaf(sql, field, Eq, values, or_empty);
                sql.push(")");
                return;
            }
            _ => {}
        }
        // Ids compare as text, except where the index can answer.
        if kind == Kind::Uuid && !matches!(op, Eq | In) {
            expr = format!("({expr})::text");
            kind = Kind::Text;
        }
        let first = values.first().cloned().unwrap_or_default();
        let compare = match op {
            Eq | In => "=",
            Gt => ">",
            Gte => ">=",
            Lt => "<",
            Lte => "<=",
            _ if kind == Kind::Text => "",
            // Text operators do not match numbers and dates.
            _ => {
                sql.push("false");
                return;
            }
        };
        sql.push("COALESCE(");
        if op == In {
            sql.push(format!("({expr}) = ANY("));
            match kind {
                // PostgreSQL text cannot hold NUL, so such a value matches nothing.
                Kind::Text => sql.push_bind(
                    values
                        .iter()
                        .filter(|value| !value.contains('\0'))
                        .cloned()
                        .collect::<Vec<_>>(),
                ),
                Kind::Uuid => {
                    sql.push_bind(values.iter().filter_map(|v| uuid(v)).collect::<Vec<_>>())
                }
                Kind::Number => {
                    sql.push_bind(values.iter().filter_map(|v| number(v)).collect::<Vec<_>>())
                }
                Kind::Time => {
                    sql.push_bind(values.iter().filter_map(|v| time(v)).collect::<Vec<_>>())
                }
            };
            sql.push(")");
        } else if kind == Kind::Uuid {
            sql.push(format!("{expr} = ")).push_bind(uuid(&first));
        } else if kind == Kind::Number {
            sql.push(format!("({expr}) {compare} "))
                .push_bind(number(&first));
        } else if kind == Kind::Time {
            sql.push(format!("({expr}) {compare} "))
                .push_bind(time(&first));
        } else {
            let value = (!first.contains('\0')).then_some(first);
            match op {
                Contains => {
                    sql.push(format!("strpos({expr}, "));
                    sql.push_bind(value).push(") > 0");
                }
                IContains => {
                    sql.push(format!("strpos(lower({expr}), lower("));
                    sql.push_bind(value).push(")) > 0");
                }
                StartsWith => {
                    sql.push(format!("starts_with({expr}, "));
                    sql.push_bind(value).push(")");
                }
                IStartsWith => {
                    sql.push(format!("starts_with(lower({expr}), lower("));
                    sql.push_bind(value).push("))");
                }
                EndsWith => {
                    let length = value.as_ref().map(|v| v.chars().count() as i32);
                    sql.push(format!("right({expr}, "));
                    sql.push_bind(length).push(") = ").push_bind(value);
                }
                Like => {
                    sql.push(format!("({expr}) LIKE "));
                    sql.push_bind(value).push(" ESCAPE ''");
                }
                ILike => {
                    sql.push(format!("lower({expr}) LIKE lower("));
                    sql.push_bind(value).push(") ESCAPE ''");
                }
                // By code point, whatever the database's collation.
                _ => {
                    sql.push(format!("({expr}) COLLATE \"C\" {compare} "));
                    sql.push_bind(value);
                }
            }
        }
        sql.push(", false)");
    }

    fn order_sql(&self, order: &[ListOrder]) -> String {
        let mut terms: Vec<String> = Vec::new();
        for term in order {
            let Some((expr, kind)) = self.field(self.object, "t", &term.field) else {
                continue;
            };
            let collate = if kind == Kind::Text {
                " COLLATE \"C\""
            } else {
                ""
            };
            let direction = if term.descending { "DESC" } else { "ASC" };
            let nulls = if term.nulls_first { "FIRST" } else { "LAST" };
            terms.push(format!("({expr}){collate} {direction} NULLS {nulls}"));
        }
        terms.push(self.object.default_order().to_string());
        terms.join(", ")
    }
}

/// Only the form ids are written in matches: `eq` compares text.
fn uuid(raw: &str) -> Option<Uuid> {
    Uuid::parse_str(raw).ok().filter(|id| id.to_string() == raw)
}

fn number(raw: &str) -> Option<f64> {
    raw.parse().ok().filter(|value: &f64| !value.is_nan())
}

fn time(raw: &str) -> Option<DateTime<Utc>> {
    if let Ok(value) = DateTime::parse_from_rfc3339(raw) {
        return Some(value.with_timezone(&Utc));
    }
    let date = NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc())
}

impl Db {
    async fn list_page<T>(
        &self,
        workspace_id: Uuid,
        object: Object,
        select: &str,
        read: fn(&PgRow) -> T,
        query: &ListQuery,
    ) -> anyhow::Result<ListPage<T>> {
        let schema = Self::workspace_schema_name(workspace_id);
        assert_valid_schema(&schema)?;
        let lister = Lister {
            schema: &schema,
            workspace_id,
            object,
        };
        let limit = query.limit.max(1);
        let offset = query.offset.clamp(0, i64::from(i32::MAX));
        let order = lister.order_sql(&query.order);

        if query.after.is_none() && query.before.is_none() {
            let mut count = QueryBuilder::new("SELECT count(*)");
            lister.push_where(&mut count, query);
            let total: i64 = count.build_query_scalar().fetch_one(&self.pool).await?;
            let mut sql = QueryBuilder::new(format!("SELECT {select}"));
            lister.push_where(&mut sql, query);
            sql.push(format!(" ORDER BY {order} LIMIT "))
                .push_bind(limit)
                .push(" OFFSET ")
                .push_bind(offset);
            let rows = sql.build().fetch_all(&self.pool).await?;
            if !rows.is_empty() || total == 0 || !query.end_past_last {
                return Ok(ListPage {
                    total,
                    has_next: offset + (rows.len() as i64) < total && !rows.is_empty(),
                    has_previous: offset.min(total) > 0,
                    start: rows.first().map(|row| row.get("id")),
                    end: rows.last().map(|row| row.get("id")),
                    rows: rows.iter().map(read).collect(),
                });
            }
        }

        // A cursor is a record's place in the list: number the matching ids,
        // then read only the page. `skipped` ends at `after`; `stop` is the
        // last place before `before`, which counts only if it comes later.
        let mut sql = QueryBuilder::new(format!(
            "WITH list AS MATERIALIZED (
                SELECT t.id AS list_id, row_number() OVER (ORDER BY {order}) AS place"
        ));
        lister.push_where(&mut sql, query);
        sql.push("), found AS (SELECT count(*) AS total, max(place) FILTER (WHERE list_id = ");
        sql.push_bind(query.after)
            .push(") AS after_place, max(place) FILTER (WHERE list_id = ");
        sql.push_bind(query.before)
            .push(") AS before_place FROM list), bounds AS (SELECT total,");
        sql.push(
            " COALESCE(after_place, 0) AS skipped,
              CASE WHEN before_place > COALESCE(after_place, 0) THEN before_place - 1
                   ELSE total END AS stop,
              CASE WHEN after_place IS NOT NULL AND ",
        );
        sql.push_bind(query.after_replaces_offset)
            .push(" THEN 0 ELSE ");
        sql.push_bind(offset).push(
            "::bigint END AS list_offset FROM found)
             SELECT b.total AS list_total, b.skipped, b.stop, b.list_offset,
                    (SELECT list_id FROM list WHERE place = b.stop AND b.stop > b.skipped) AS last_id,
                    page.*
               FROM bounds b LEFT JOIN LATERAL (
                    SELECT ",
        );
        sql.push(select)
            .push(format!(
                ", list.place FROM list JOIN {schema}.{} ON id = list_id
                    WHERE place > b.skipped + b.list_offset
                      AND place <= LEAST(b.stop, b.skipped + b.list_offset + ",
                object.table()
            ))
            .push_bind(limit)
            .push(")) page ON true ORDER BY page.place");
        let rows = sql.build().fetch_all(&self.pool).await?;
        let bounds = rows
            .first()
            .ok_or_else(|| anyhow::anyhow!("the list query returned no bounds"))?;
        let remaining = bounds.get::<i64, _>("stop") - bounds.get::<i64, _>("skipped");
        let start = bounds.get::<i64, _>("list_offset").min(remaining);
        let last_id: Option<Uuid> = bounds.get("last_id");
        let ids: Vec<Uuid> = rows.iter().filter_map(|row| row.get("id")).collect();
        Ok(ListPage {
            total: bounds.get("list_total"),
            has_next: (start + limit).min(remaining) < remaining,
            has_previous: start > 0 || query.after.is_some(),
            start: ids.first().copied(),
            end: ids
                .last()
                .copied()
                .or(last_id.filter(|_| query.end_past_last)),
            rows: if ids.is_empty() {
                Vec::new()
            } else {
                rows.iter().map(read).collect()
            },
        })
    }

    pub async fn companies_page(
        &self,
        workspace_id: Uuid,
        query: &ListQuery,
    ) -> anyhow::Result<ListPage<Company>> {
        self.ensure_workspace_company_table(workspace_id).await?;
        self.list_page(
            workspace_id,
            Object::Company,
            crate::COMPANY_SELECT,
            crate::row_to_company,
            query,
        )
        .await
    }

    pub async fn opportunities_page(
        &self,
        workspace_id: Uuid,
        query: &ListQuery,
    ) -> anyhow::Result<ListPage<Opportunity>> {
        self.ensure_workspace_opportunity_table(workspace_id)
            .await?;
        self.list_page(
            workspace_id,
            Object::Opportunity,
            crate::OPPORTUNITY_SELECT,
            crate::row_to_opportunity,
            query,
        )
        .await
    }

    pub async fn tasks_page(
        &self,
        workspace_id: Uuid,
        query: &ListQuery,
    ) -> anyhow::Result<ListPage<Task>> {
        self.ensure_workspace_task_table(workspace_id).await?;
        self.list_page(
            workspace_id,
            Object::Task,
            crate::TASK_SELECT,
            crate::row_to_task,
            query,
        )
        .await
    }

    pub async fn notes_page(
        &self,
        workspace_id: Uuid,
        query: &ListQuery,
    ) -> anyhow::Result<ListPage<Note>> {
        self.ensure_workspace_note_table(workspace_id).await?;
        self.list_page(
            workspace_id,
            Object::Note,
            crate::NOTE_SELECT,
            crate::row_to_note,
            query,
        )
        .await
    }

    pub async fn task_targets_page(
        &self,
        workspace_id: Uuid,
        query: &ListQuery,
    ) -> anyhow::Result<ListPage<TaskTarget>> {
        self.ensure_workspace_task_table(workspace_id).await?;
        self.ensure_workspace_task_target_table(workspace_id)
            .await?;
        self.list_page(
            workspace_id,
            Object::TaskTarget,
            crate::TASK_TARGET_SELECT,
            crate::row_to_task_target,
            query,
        )
        .await
    }

    pub async fn note_targets_page(
        &self,
        workspace_id: Uuid,
        query: &ListQuery,
    ) -> anyhow::Result<ListPage<NoteTarget>> {
        self.ensure_workspace_note_table(workspace_id).await?;
        self.ensure_workspace_note_target_table(workspace_id)
            .await?;
        self.list_page(
            workspace_id,
            Object::NoteTarget,
            crate::NOTE_TARGET_SELECT,
            crate::row_to_note_target,
            query,
        )
        .await
    }
}
