//! What can be shown, filtered, sorted and edited on each object: built-in
//! columns, custom fields from the metadata, fields of related records and
//! figures computed from the timeline and tasks.
//!
//! SQL in this file is built from constants and from identifiers that passed
//! `assert_valid_identifier`; caller values are always bound.

use serde::Serialize;
use serde_json::Value;
use squid_crm_core::FieldMetadataType;
use uuid::Uuid;

use super::{title_sql, STANDARD_OBJECTS};
use crate::{assert_valid_identifier, quote_identifier, Db};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Number,
    Money,
    Date,
    Select,
    Relation,
    Boolean,
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// Where an edited value is stored.
#[derive(Debug, Clone)]
pub(crate) enum Store {
    Column(String, FieldMetadataType),
    /// A text column that is '' rather than NULL when empty.
    Required(&'static str),
    /// One key of a JSON column; `true` if empty is '' rather than null.
    Key(&'static str, &'static str, bool),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub key: String,
    pub label: String,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<Choice>>,
    /// Object a relation points at (`member`, `pipeline` and `stage` too).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    pub custom: bool,
    /// Related record this field belongs to, e.g. "Company".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub editable: bool,
    /// Fields of many related records can only be filtered on.
    pub filter_only: bool,
    /// Value to compare and sort by.
    #[serde(skip)]
    pub(crate) sql: String,
    /// Value returned to the client.
    #[serde(skip)]
    pub(crate) shown: String,
    /// `EXISTS (...)` around a condition on related records, with `{cond}`.
    #[serde(skip)]
    pub(crate) within: Option<String>,
    #[serde(skip)]
    pub(crate) store: Option<Store>,
}

pub(crate) const LIFECYCLE: &[&str] = &[
    "PROSPECT",
    "CUSTOMER",
    "FORMER_CUSTOMER",
    "PARTNER",
    "OTHER",
];
const PRIORITY: &[&str] = &["LOW", "MEDIUM", "HIGH"];
const LEAD_STATUS: &[&str] = &["NEW", "CONTACTED", "QUALIFIED", "UNQUALIFIED", "CONVERTED"];

/// Timeline kinds that count as contact with a record.
pub(crate) const ENGAGEMENT: &str = "'CALL','MEETING','EMAIL','MESSAGE','EVENT','TASK_COMPLETED'";

fn sentence(value: &str) -> String {
    let lower = value.replace('_', " ").to_lowercase();
    let mut chars = lower.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn field(key: &str, label: &str, kind: Kind, sql: String) -> Field {
    Field {
        key: key.into(),
        label: label.into(),
        kind,
        options: None,
        relation: None,
        custom: false,
        group: None,
        editable: false,
        filter_only: false,
        shown: sql.clone(),
        sql,
        within: None,
        store: None,
    }
}

impl Field {
    fn store(mut self, store: Store) -> Self {
        self.editable = true;
        self.store = Some(store);
        self
    }
    fn to(mut self, object: &str) -> Self {
        self.relation = Some(object.into());
        self
    }
    fn choices(mut self, values: &[&str]) -> Self {
        self.options = Some(
            values
                .iter()
                .map(|v| Choice {
                    value: (*v).into(),
                    label: sentence(v),
                })
                .collect(),
        );
        self
    }
}

/// The built-in fields of an object read through table alias `a`.
fn built_in(object: &str, schema: &str, a: &str) -> Vec<Field> {
    use FieldMetadataType as T;
    let text = |key: &str, label: &str, column: &str| {
        field(key, label, Kind::Text, format!("{a}.{column}"))
            .store(Store::Column(column.into(), T::Text))
    };
    let required = |key: &str, label: &str, column: &'static str| {
        field(key, label, Kind::Text, format!("NULLIF({a}.{column}, '')"))
            .store(Store::Required(column))
    };
    let json = |key: &str, label: &str, column: &'static str, name: &'static str, blank: bool| {
        field(
            key,
            label,
            Kind::Text,
            format!("NULLIF({a}.{column}->>'{name}', '')"),
        )
        .store(Store::Key(column, name, blank))
    };
    let select = |key: &str, label: &str, column: &str, values: &[&str]| {
        field(key, label, Kind::Select, format!("{a}.{column}"))
            .store(Store::Column(column.into(), T::Select))
            .choices(values)
    };
    let relation = |key: &str, label: &str, column: &str, to: &str| {
        field(key, label, Kind::Relation, format!("{a}.{column}"))
            .store(Store::Column(column.into(), T::Relation))
            .to(to)
    };
    let date = |key: &str, label: &str, column: &str| {
        field(key, label, Kind::Date, format!("{a}.{column}"))
    };
    let stage = |column: &str| {
        format!("(SELECT s.{column} FROM {schema}.\"crm$pipeline_stage\" s WHERE s.id = {a}.pipeline_stage_id)")
    };

    let mut fields = match object {
        "person" => vec![
            required("firstName", "First name", "name_first"),
            required("lastName", "Last name", "name_last"),
            required("email", "Email", "primary_email"),
            json("phone", "Phone", "phones", "primaryPhoneNumber", true),
            text("jobTitle", "Job title", "job_title"),
            relation("companyId", "Company", "company_id", "company"),
            text("leadSource", "Lead source", "lead_source"),
            select(
                "lifecycleStage",
                "Lifecycle stage",
                "lifecycle_stage",
                LIFECYCLE,
            ),
            json(
                "linkedin",
                "LinkedIn",
                "linkedin_link",
                "primaryLinkUrl",
                true,
            ),
        ],
        "lead" => vec![
            required("firstName", "First name", "name_first"),
            required("lastName", "Last name", "name_last"),
            required("email", "Email", "primary_email"),
            text("phone", "Phone", "phone"),
            select("status", "Status", "status", LEAD_STATUS),
            text("companyName", "Company name", "company_name"),
            text("jobTitle", "Job title", "job_title"),
            text("website", "Website", "website"),
            text("industry", "Industry", "industry"),
            text("country", "Country", "country"),
            text("leadSource", "Lead source", "lead_source"),
            relation("ownerId", "Owner", "owner_id", "member"),
            text("description", "Description", "description"),
            field("score", "Score", Kind::Number, format!("{a}.score")),
            date("assignedAt", "Assigned", "assigned_at"),
            date("respondBy", "Respond by", "respond_by"),
            date("firstResponseAt", "First response", "first_response_at"),
            field(
                "responseOverdue",
                "Response overdue",
                Kind::Boolean,
                format!(
                    "({a}.first_response_at IS NULL AND {a}.converted_at IS NULL AND COALESCE({a}.respond_by < now(), false))"
                ),
            ),
            field(
                "responseMisses",
                "Missed response deadlines",
                Kind::Number,
                format!("{a}.response_misses"),
            ),
            date("convertedAt", "Converted", "converted_at"),
            field(
                "convertedPersonId",
                "Converted to person",
                Kind::Relation,
                format!("{a}.converted_person_id"),
            )
            .to("person"),
            field(
                "convertedCompanyId",
                "Converted to company",
                Kind::Relation,
                format!("{a}.converted_company_id"),
            )
            .to("company"),
            field(
                "convertedOpportunityId",
                "Converted to opportunity",
                Kind::Relation,
                format!("{a}.converted_opportunity_id"),
            )
            .to("opportunity"),
        ],
        "company" => {
            let mut revenue = field(
                "annualRevenue",
                "Annual revenue",
                Kind::Money,
                format!("(({a}.annual_revenue->>'amountMicros')::numeric / 1000000)"),
            )
            .store(Store::Column("annual_revenue".into(), T::Currency));
            revenue.shown = format!("{a}.annual_revenue");
            vec![
                text("name", "Name", "name"),
                json("website", "Website", "domain_name", "primaryLinkUrl", true),
                text("industry", "Industry", "industry"),
                relation(
                    "accountOwnerId",
                    "Account owner",
                    "account_owner_id",
                    "member",
                ),
                revenue,
                json("street", "Street", "address", "addressStreet1", false),
                json("city", "City", "address", "addressCity", false),
                json("state", "State", "address", "addressState", false),
                json("postcode", "Postcode", "address", "addressPostcode", false),
                json("country", "Country", "address", "addressCountry", false),
                json(
                    "linkedin",
                    "LinkedIn",
                    "linkedin_link",
                    "primaryLinkUrl",
                    true,
                ),
            ]
        }
        "opportunity" => {
            let mut amount = field(
                "amount",
                "Amount",
                Kind::Money,
                format!("(({a}.amount->>'amountMicros')::numeric / 1000000)"),
            )
            .store(Store::Column("amount".into(), T::Currency));
            amount.shown = format!("{a}.amount");
            vec![
                text("name", "Name", "name"),
                amount,
                field(
                    "currency",
                    "Currency",
                    Kind::Text,
                    format!("NULLIF({a}.amount->>'currencyCode', '')"),
                ),
                date("closeDate", "Close date", "close_date")
                    .store(Store::Column("close_date".into(), T::DateTime)),
                // Changed through the pipeline, which checks required fields.
                field(
                    "pipelineId",
                    "Pipeline",
                    Kind::Relation,
                    format!("{a}.pipeline_id"),
                )
                .to("pipeline"),
                field(
                    "stageId",
                    "Stage",
                    Kind::Relation,
                    format!("{a}.pipeline_stage_id"),
                )
                .to("stage"),
                field("stageKind", "Outcome", Kind::Select, stage("kind"))
                    .choices(&["OPEN", "WON", "LOST"]),
                field(
                    "probability",
                    "Probability (%)",
                    Kind::Number,
                    stage("probability"),
                ),
                date("stageEnteredAt", "In stage since", "stage_entered_at"),
                relation("companyId", "Company", "company_id", "company"),
                relation(
                    "pointOfContactId",
                    "Point of contact",
                    "point_of_contact_id",
                    "person",
                ),
                relation("ownerId", "Owner", "owner_id", "member"),
                date("closedAt", "Closed", "closed_at"),
                text("lostReason", "Lost reason", "lost_reason"),
            ]
        }
        "task" => vec![
            text("title", "Title", "title"),
            select(
                "status",
                "Status",
                "status",
                &["TODO", "IN_PROGRESS", "DONE"],
            ),
            select("priority", "Priority", "priority", PRIORITY),
            date("dueAt", "Due", "due_at").store(Store::Column("due_at".into(), T::DateTime)),
            field(
                "overdue",
                "Overdue",
                Kind::Boolean,
                format!(
                    "({a}.status IS DISTINCT FROM 'DONE' AND COALESCE({a}.due_at < now(), false))"
                ),
            ),
            relation("assigneeId", "Assignee", "assignee_id", "member"),
            json("body", "Description", "body_v2", "markdown", false),
        ],
        "note" => vec![
            text("title", "Title", "title"),
            json("body", "Body", "body_v2", "markdown", false),
        ],
        _ => Vec::new(),
    };
    if STANDARD_OBJECTS.iter().any(|(name, _)| *name == object) {
        fields.push(field(
            "createdBy",
            "Created by",
            Kind::Text,
            format!("{a}.created_by->>'name'"),
        ));
    }
    fields.push(date("createdAt", "Created", "created_at"));
    fields.push(date("updatedAt", "Last changed", "updated_at"));
    fields
}

/// Condition that note or task `item` (alias `r`) is linked to record
/// `record` of `object`: through its target table or an association.
pub(crate) fn linked(schema: &str, item: &str, object: &str, record: &str) -> String {
    let association = format!(
        "EXISTS (SELECT 1 FROM {schema}.\"crm$association\" l
            WHERE (l.from_object = '{item}' AND l.from_id = r.id AND l.to_object = '{object}' AND l.to_id = {record})
               OR (l.to_object = '{item}' AND l.to_id = r.id AND l.from_object = '{object}' AND l.from_id = {record}))"
    );
    match object {
        "person" | "company" | "opportunity" => format!(
            "(EXISTS (SELECT 1 FROM {schema}.{item}_target l WHERE l.{item}_id = r.id AND l.deleted_at IS NULL
                AND l.target_{object}_id = {record}) OR {association})"
        ),
        _ => association,
    }
}

fn computed(object: &str, schema: &str) -> Vec<Field> {
    if matches!(object, "task" | "note") {
        return Vec::new();
    }
    let tasks = |condition: &str| {
        format!(
            "(SELECT count(*) FROM {schema}.task r WHERE r.deleted_at IS NULL AND r.status IS DISTINCT FROM 'DONE'
               {condition} AND {})",
            linked(schema, "task", object, "t.id")
        )
    };
    let activity = |select: &str, condition: &str| {
        format!(
            "(SELECT {select} FROM {schema}.\"crm$activity\" a JOIN {schema}.\"crm$activity_target\" x ON x.activity_id = a.id
               WHERE x.object_name = '{object}' AND x.record_id = t.id AND a.deleted_at IS NULL AND {condition})"
        )
    };
    let mut out = vec![
        // A message we sent is not contact until the person reacts to it.
        field(
            "lastActivityAt",
            "Last activity",
            Kind::Date,
            format!(
                "GREATEST({}, (SELECT max(r.created_at) FROM {schema}.note r WHERE r.deleted_at IS NULL AND {}))",
                activity(
                    "max(CASE WHEN a.source = 'PYOUTREACH' THEN (a.properties->>'engagedAt')::timestamptz ELSE a.occurred_at END)",
                    &format!("a.kind IN ({ENGAGEMENT}) AND a.occurred_at <= now()"),
                ),
                linked(schema, "note", object, "t.id"),
            ),
        ),
        field("openTaskCount", "Open tasks", Kind::Number, tasks("")),
        field("overdueTaskCount", "Overdue tasks", Kind::Number, tasks("AND r.due_at < now()")),
    ];
    let count = |table: &str, condition: &str| {
        format!(
            "(SELECT count(*) FROM {schema}.{table} r WHERE r.deleted_at IS NULL AND {condition})"
        )
    };
    let kind = |kind: &str, column: &str| {
        format!(
            "r.{column} = t.id AND r.pipeline_stage_id IN
                (SELECT id FROM {schema}.\"crm$pipeline_stage\" WHERE kind = '{kind}')"
        )
    };
    let sent = "a.source = 'PYOUTREACH' AND a.properties->>'channel' = 'email' AND a.properties->>'status' <> 'failed'";
    // Ours alone: an opt-out can come without any message, and answers are theirs.
    let whatsapp = r#"a.source = 'PYOUTREACH' AND a.properties->>'channel' = 'whatsapp'"#;
    let whatsapp_sent = &format!(
        r#"{whatsapp} AND a.properties->'events' @> '[{{"verb":"sent"}}]' AND a.properties->>'status' <> 'failed'"#
    );
    let refused = "a.properties->>'status' IN ('unsubscribed', 'complained')";
    match object {
        "company" => out.extend([
            field("peopleCount", "People", Kind::Number, count("person", "r.company_id = t.id")),
            field("openDealCount", "Open deals", Kind::Number, count("opportunity", &kind("OPEN", "company_id"))),
            field("wonDealCount", "Won deals", Kind::Number, count("opportunity", &kind("WON", "company_id"))),
        ]),
        "person" => out.extend([
            field("openDealCount", "Open deals", Kind::Number, count("opportunity", &kind("OPEN", "point_of_contact_id"))),
            field("wonDealCount", "Won deals", Kind::Number, count("opportunity", &kind("WON", "point_of_contact_id"))),
            field(
                "emailValid",
                "Email looks valid",
                Kind::Boolean,
                "(t.primary_email ~ '^[^@[:space:]]+@[^@[:space:]]+[.][^@[:space:]]+$')".into(),
            ),
            field("emailsSent", "Campaign emails sent", Kind::Number, activity("count(*)", sent)),
            field(
                "emailsOpened",
                "Campaign emails engaged",
                Kind::Number,
                activity("count(*)", &format!("{sent} AND a.properties->>'engagedAt' IS NOT NULL")),
            ),
            field("lastEmailedAt", "Last campaign email", Kind::Date, activity("max(a.occurred_at)", sent)),
            field(
                "lastEngagedAt",
                "Last email engagement",
                Kind::Date,
                activity("max((a.properties->>'engagedAt')::timestamptz)", sent),
            ),
            field(
                "unsubscribed",
                "Unsubscribed (PyOutreach)",
                Kind::Boolean,
                format!(
                    "(EXISTS {})",
                    activity("1", &format!("a.source = 'PYOUTREACH' AND {refused}"))
                ),
            ),
            field(
                "emailUnsubscribed",
                "Unsubscribed from email",
                Kind::Boolean,
                format!(
                    "(EXISTS {})",
                    activity("1", &format!("a.source = 'PYOUTREACH' AND a.properties->>'channel' = 'email' AND {refused}"))
                ),
            ),
            field("whatsappSent", "WhatsApp messages sent", Kind::Number, activity("count(*)", whatsapp_sent)),
            field(
                "whatsappEngaged",
                "WhatsApp messages engaged",
                Kind::Number,
                activity("count(*)", &format!("{whatsapp_sent} AND a.properties->>'engagedAt' IS NOT NULL")),
            ),
            field(
                "whatsappFailed",
                "WhatsApp messages failed",
                Kind::Number,
                activity("count(*)", &format!("{whatsapp} AND a.properties->>'status' = 'failed'")),
            ),
            field("lastWhatsappAt", "Last WhatsApp message to them", Kind::Date, activity("max(a.occurred_at)", whatsapp_sent)),
            field(
                "lastWhatsappReplyAt",
                "Last WhatsApp message from them",
                Kind::Date,
                activity("max((a.properties->>'repliedAt')::timestamptz)", whatsapp),
            ),
            field(
                "whatsappUnsubscribed",
                "Stopped marketing on WhatsApp",
                Kind::Boolean,
                format!("(EXISTS {})", activity("1", &format!("{whatsapp} AND {refused}"))),
            ),
        ]),
        _ => {}
    }
    out
}

/// Fields of the one record a relation points at.
fn through_one(schema: &str, object: &str, column: &str, prefix: &str, label: &str) -> Vec<Field> {
    built_in(object, schema, "o")
        .into_iter()
        .map(|mut f| {
            let wrap = |sql: &str| {
                format!("(SELECT {sql} FROM {schema}.{object} o WHERE o.id = {column} AND o.deleted_at IS NULL)")
            };
            f.sql = wrap(&f.sql);
            f.shown = wrap(&f.shown);
            f.key = format!("{prefix}.{}", f.key);
            f.group = Some(label.into());
            f.store = None;
            f.editable = false;
            f
        })
        .collect()
}

/// Fields of any of the records that point at this one.
fn through_many(
    schema: &str,
    object: &str,
    condition: &str,
    prefix: &str,
    label: &str,
) -> Vec<Field> {
    built_in(object, schema, "r")
        .into_iter()
        .map(|mut f| {
            f.within = Some(format!(
                "EXISTS (SELECT 1 FROM {schema}.{object} r WHERE r.deleted_at IS NULL AND {condition} AND ({{cond}}))"
            ));
            f.key = format!("{prefix}.{}", f.key);
            f.group = Some(label.into());
            f.store = None;
            f.editable = false;
            f.filter_only = true;
            f
        })
        .collect()
}

fn related(object: &str, schema: &str) -> Vec<Field> {
    let mut out = Vec::new();
    match object {
        "person" => {
            out.extend(through_one(
                schema,
                "company",
                "t.company_id",
                "company",
                "Company",
            ));
            out.extend(through_many(
                schema,
                "opportunity",
                "r.point_of_contact_id = t.id",
                "opportunities",
                "Any opportunity",
            ));
        }
        "company" => {
            out.extend(through_many(
                schema,
                "person",
                "r.company_id = t.id",
                "people",
                "Any person",
            ));
            out.extend(through_many(
                schema,
                "opportunity",
                "r.company_id = t.id",
                "opportunities",
                "Any opportunity",
            ));
        }
        "opportunity" => {
            out.extend(through_one(
                schema,
                "company",
                "t.company_id",
                "company",
                "Company",
            ));
            out.extend(through_one(
                schema,
                "person",
                "t.point_of_contact_id",
                "pointOfContact",
                "Point of contact",
            ));
        }
        _ => {}
    }
    if !matches!(object, "task" | "note") {
        let condition = linked(schema, "task", object, "t.id");
        out.extend(through_many(
            schema, "task", &condition, "tasks", "Any task",
        ));
    }
    out
}

fn custom_options(options: Option<&Value>) -> Option<Vec<Choice>> {
    let choices: Vec<Choice> = options?
        .as_array()?
        .iter()
        .filter_map(|option| {
            let value = option.as_str().or_else(|| option.get("value")?.as_str())?;
            let label = option.get("label").and_then(Value::as_str).unwrap_or(value);
            Some(Choice {
                value: value.into(),
                label: label.into(),
            })
        })
        .collect();
    (!choices.is_empty()).then_some(choices)
}

impl Db {
    /// Every field of an object, for lists, filters, forms and CSV.
    pub async fn crm_fields(&self, workspace_id: Uuid, object: &str) -> anyhow::Result<Vec<Field>> {
        let schema = Self::schema(workspace_id)?;
        let mut fields = built_in(object, &schema, "t");
        let metadata = self.find_object_by_name(workspace_id, object).await?;
        for custom in metadata.iter().flat_map(|m| &m.fields) {
            if custom.is_system || !custom.is_active {
                continue;
            }
            assert_valid_identifier(&custom.name)?;
            let column = format!("t.{}", quote_identifier(&custom.name));
            use FieldMetadataType as T;
            let (kind, sql) = match custom.field_type {
                T::Number | T::Numeric | T::Rating | T::Position => (Kind::Number, column.clone()),
                T::Boolean => (Kind::Boolean, column.clone()),
                T::Date | T::DateTime => (Kind::Date, format!("{column}::timestamptz")),
                T::Currency => (
                    Kind::Money,
                    format!("(({column}->>'amountMicros')::numeric / 1000000)"),
                ),
                T::Select => (Kind::Select, column.clone()),
                T::Relation => (Kind::Relation, column.clone()),
                T::Text => (Kind::Text, column.clone()),
                T::MorphRelation | T::TsVector => continue,
                // Composite values are shown as they are, not edited here.
                _ => (Kind::Text, format!("{column}::text")),
            };
            let key = if fields.iter().any(|f| f.key == custom.name) {
                format!("custom_{}", custom.name)
            } else {
                custom.name.clone()
            };
            let mut f = field(&key, &custom.label, kind, sql);
            f.shown = column;
            f.custom = true;
            f.options = custom_options(custom.options.as_ref().map(|o| &o.0));
            f.relation = custom
                .relation
                .as_ref()
                .map(|r| r.target_object_metadata.name_singular.clone())
                .map(|name| {
                    if name == "workspaceMember" {
                        "member".into()
                    } else {
                        name
                    }
                });
            let editable = match kind {
                Kind::Text => custom.field_type == T::Text,
                Kind::Relation => f.relation.is_some(),
                _ => true,
            };
            if editable && custom.is_ui_editable {
                f = f.store(Store::Column(custom.name.clone(), custom.field_type));
            }
            fields.push(f);
        }
        fields.extend(computed(object, &schema));
        fields.extend(related(object, &schema));
        Ok(fields)
    }
}

/// Display name of a record in alias `t`.
pub(crate) fn title(object: &str) -> String {
    title_sql(object, "t")
}
