//! OpenAPI 3.1 document for the supported HTTP surface.
//!
//! The document is assembled from the same resource list the REST routes use
//! so a newly added core resource does not silently disappear from the spec.
//! Request/response bodies are intentionally generic (`object`) for now: the
//! authoritative field-level contracts live in `docs/api.md` and the GraphQL
//! schema, while this document is for discovery, client generation and
//! tooling.

use axum::Json;
use serde_json::{json, Map, Value};

/// The CRM workspace routes: path, method, tag and summary.
const CRM: &[(&str, &str, &str, &str)] = &[
    ("config", "get", "read", "What the caller may do"),
    ("records/{object}", "post", "write", "Create a record"),
    (
        "records/{object}/{id}",
        "get",
        "read",
        "Fetch one record with labels",
    ),
    ("records/{object}/{id}", "patch", "write", "Update a record"),
    (
        "records/{object}/{id}",
        "delete",
        "write",
        "Archive or delete a record",
    ),
    (
        "records/{object}/{id}/restore",
        "post",
        "write",
        "Restore a record",
    ),
    (
        "records/{object}/{id}/timeline",
        "get",
        "read",
        "Timeline of a record",
    ),
    (
        "records/{object}/{id}/associations",
        "get",
        "read",
        "Related records",
    ),
    ("fields/{object}", "get", "read", "Field catalogue"),
    (
        "query/{object}",
        "post",
        "read",
        "Filter, sort, group and page records",
    ),
    ("bulk/{object}", "post", "write", "Change several records"),
    ("export/{object}", "post", "read", "Export records as CSV"),
    (
        "import/{object}",
        "post",
        "write",
        "Import records from CSV",
    ),
    ("activities", "get", "read", "Workspace timeline"),
    ("activities", "post", "write", "Log an activity"),
    ("activities/{id}", "patch", "write", "Update an activity"),
    ("activities/{id}", "delete", "write", "Delete an activity"),
    ("associations", "post", "write", "Relate two records"),
    ("associations/{id}", "delete", "write", "Remove a relation"),
    ("invitations", "get", "read", "Open invitations"),
    ("invitations", "post", "write", "Invite someone by link"),
    (
        "invitations/{id}",
        "delete",
        "write",
        "Withdraw an invitation",
    ),
    ("members/{id}", "delete", "write", "Remove a member"),
    ("pipelines", "get", "read", "Pipelines with their stages"),
    ("pipelines", "post", "write", "Create a pipeline"),
    ("pipelines/{id}", "patch", "write", "Update a pipeline"),
    ("pipelines/{id}", "delete", "write", "Delete a pipeline"),
    ("pipelines/{id}/board", "get", "read", "Deals by stage"),
    ("pipelines/{id}/stages", "post", "write", "Add a stage"),
    ("stages/{id}", "patch", "write", "Update a stage"),
    ("stages/{id}", "delete", "write", "Delete a stage"),
    (
        "opportunities/{id}/move",
        "post",
        "write",
        "Move a deal to a stage",
    ),
    (
        "opportunities/{id}/history",
        "get",
        "read",
        "Stage history of a deal",
    ),
    (
        "leads/{id}/matches",
        "get",
        "read",
        "Records a lead may already be",
    ),
    ("leads/{id}/convert", "post", "write", "Convert a lead"),
    ("views/{object}", "get", "read", "Saved list views"),
    ("views/{object}", "post", "write", "Save a list view"),
    ("saved-views/{id}", "patch", "write", "Update a list view"),
    ("saved-views/{id}", "delete", "write", "Delete a list view"),
    (
        "preferences/{key}",
        "get",
        "read",
        "A preference of the caller",
    ),
    ("preferences/{key}", "put", "write", "Store a preference"),
    ("dashboard", "get", "read", "Dashboard figures"),
    ("reports/{name}", "get", "read", "A sales report"),
    ("data-quality", "get", "read", "Data quality checks"),
    ("duplicates/{object}", "get", "read", "Likely duplicates"),
    (
        "duplicates/{object}/dismiss",
        "post",
        "write",
        "Mark two records as different",
    ),
    (
        "duplicates/{object}/merge",
        "post",
        "write",
        "Merge records",
    ),
    (
        "ingest/pyoutreach/messages",
        "post",
        "write",
        "Take message events from PyOutreach",
    ),
    (
        "ingest/pyoutreach/people",
        "post",
        "write",
        "Learn which person a profile is",
    ),
    (
        "ingest/voxora/calls",
        "post",
        "write",
        "Take finished calls from Voxora-Studio",
    ),
    ("automations", "get", "read", "List automation rules"),
    ("automations", "post", "write", "Create an automation rule"),
    (
        "automations/order",
        "post",
        "write",
        "Set the order rules run in",
    ),
    ("automations/runs", "get", "read", "What rules did"),
    (
        "automations/{id}",
        "get",
        "read",
        "Fetch one automation rule",
    ),
    (
        "automations/{id}",
        "put",
        "write",
        "Replace an automation rule",
    ),
    (
        "automations/{id}",
        "delete",
        "write",
        "Delete an automation rule",
    ),
    ("lead-scoring", "get", "read", "Scoring rules"),
    (
        "lead-scoring",
        "put",
        "write",
        "Replace the scoring rules and score all leads",
    ),
    (
        "leads/{id}/score",
        "get",
        "read",
        "A lead's score and its reasons",
    ),
    ("forms", "get", "read", "List web forms"),
    ("forms", "post", "write", "Create a web form"),
    ("forms/{id}", "put", "write", "Replace a web form"),
    ("forms/{id}", "delete", "write", "Delete a web form"),
    (
        "consents/{object}/{id}",
        "get",
        "read",
        "What a lead or person agreed to in forms",
    ),
    (
        "channels",
        "get",
        "read",
        "List phone and messaging providers",
    ),
    (
        "channels",
        "post",
        "write",
        "Add a phone or messaging provider",
    ),
    (
        "channels/{id}",
        "put",
        "write",
        "Replace a provider's settings",
    ),
    ("channels/{id}", "delete", "write", "Remove a provider"),
    (
        "channels/{id}/token",
        "post",
        "write",
        "Issue a new token for a provider",
    ),
    (
        "assist/record/{object}/{id}",
        "post",
        "read",
        "Summarize a record, if the server has an AI provider",
    ),
    (
        "assist/filter/{object}",
        "post",
        "read",
        "Turn words into a filter, if the server has an AI provider",
    ),
];

const RESOURCES: &[&str] = &[
    "people",
    "companies",
    "opportunities",
    "tasks",
    "notes",
    "taskTargets",
    "noteTargets",
];

fn object_schema() -> Value {
    json!({"type": "object", "additionalProperties": true})
}

fn operation(id: &str, method: &str, summary: &str, with_body: bool) -> Value {
    let mut operation = Map::new();
    operation.insert("operationId".into(), json!(id));
    operation.insert("summary".into(), json!(summary));
    operation.insert("tags".into(), json!([method]));
    operation.insert(
        "responses".into(),
        json!({
            "200": {
                "description": "Successful response",
                "content": {"application/json": {"schema": object_schema()}}
            },
            "400": {"description": "Invalid request"},
            "401": {"description": "Authentication required"},
            "403": {"description": "Forbidden"}
        }),
    );
    if with_body {
        operation.insert(
            "requestBody".into(),
            json!({
                "required": true,
                "content": {"application/json": {"schema": object_schema()}}
            }),
        );
    }
    Value::Object(operation)
}

fn all_paths() -> Value {
    let mut paths = Map::new();
    paths.insert(
        "/healthz".into(),
        json!({"get": operation("healthz", "health", "Liveness probe", false)}),
    );
    paths.insert(
        "/client-config".into(),
        json!({"get": operation("clientConfig", "config", "Client configuration", false)}),
    );
    paths.insert(
        "/openapi.json".into(),
        json!({"get": operation("openapi", "meta", "This OpenAPI document", false)}),
    );
    paths.insert(
        "/rest/me".into(),
        json!({"get": operation("me", "auth", "Current authenticated user", false)}),
    );
    for resource in RESOURCES {
        let base = format!("/rest/{resource}");
        paths.insert(
            base.clone(),
            json!({
                "get": operation(&format!("list_{resource}"), "read", "List records", false),
                "post": operation(&format!("create_{resource}"), "write", "Create a record", true)
            }),
        );
        paths.insert(
            format!("{base}/{{id}}"),
            json!({
                "get": operation(&format!("get_{resource}"), "read", "Fetch one record", false),
                "patch": operation(&format!("update_{resource}"), "write", "Update a record", true),
                "delete": operation(&format!("delete_{resource}"), "write", "Soft-delete a record", false)
            }),
        );
        paths.insert(
            format!("{base}/{{id}}/restore"),
            json!({"patch": operation(&format!("restore_{resource}"), "write", "Restore a record", false)}),
        );
        paths.insert(
            format!("{base}/export"),
            json!({"get": operation(&format!("export_{resource}"), "read", "Export records", false)}),
        );
        paths.insert(
            format!("{base}/import"),
            json!({"post": operation(&format!("import_{resource}"), "write", "Import records", true)}),
        );
        paths.insert(
            format!("{base}/groupBy"),
            json!({"get": operation(&format!("group_{resource}"), "read", "Group records", false)}),
        );
    }
    for (path, method, tag, summary) in CRM {
        let id = format!(
            "crm_{method}_{}",
            path.replace(['/', '-'], "_").replace(['{', '}'], "")
        );
        let body = matches!(*method, "post" | "patch" | "put");
        paths
            .entry(format!("/rest/crm/{path}"))
            .or_insert_with(|| json!({}))[*method] = operation(&id, tag, summary, body);
    }
    paths.insert(
        "/auth/signup".into(),
        json!({"post": operation("signup", "auth", "Create account and workspace", true)}),
    );
    paths.insert(
        "/auth/signin".into(),
        json!({"post": operation("signin", "auth", "Sign in", true)}),
    );
    paths.insert(
        "/auth/refresh".into(),
        json!({"post": operation("refresh", "auth", "Rotate session tokens", true)}),
    );
    paths.insert(
        "/auth/signout".into(),
        json!({"post": operation("signout", "auth", "Revoke the current session", false)}),
    );
    paths.insert(
        "/auth/invitations/lookup".into(),
        json!({"post": operation("lookupInvitation", "auth", "What an invitation is for", true)}),
    );
    paths.insert(
        "/auth/invitations/accept".into(),
        json!({"post": operation("acceptInvitation", "auth", "Join the workspace", true)}),
    );
    paths.insert(
        "/graphql".into(),
        json!({
            "get": operation("graphqlPlayground", "graphql", "GraphQL playground", false),
            "post": operation("graphql", "graphql", "Execute a GraphQL operation", true)
        }),
    );
    paths.insert(
        "/metadata".into(),
        json!({
            "get": operation("metadataPlayground", "graphql", "Metadata GraphQL playground", false),
            "post": operation("metadataGraphql", "graphql", "Execute a metadata GraphQL operation", true)
        }),
    );
    paths.insert(
        "/public/forms/{id}".into(),
        json!({
            "get": operation("showForm", "public", "A web form and a token to send it with", false),
            "post": operation("submitForm", "public", "Send a web form", true)
        }),
    );
    paths.insert(
        "/hooks/channels/{id}".into(),
        json!({"post": operation("channelEvent", "public", "A call or message reported by a provider", true)}),
    );
    paths.insert(
        "/files/upload/{id}".into(),
        json!({"put": operation("uploadFile", "files", "Upload a file", true)}),
    );
    paths.insert(
        "/files/{id}".into(),
        json!({"get": operation("downloadFile", "files", "Download a file", false)}),
    );
    Value::Object(paths)
}

pub fn document() -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Squid-CRM API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Self-hostable CRM backend with REST and GraphQL APIs. \
                Request/response bodies are described generically here; see docs/api.md \
                and the GraphQL schema for field-level contracts."
        },
        "servers": [{"url": "/", "description": "Same origin"}],
        "tags": [
            {"name": "read"}, {"name": "write"}, {"name": "auth"},
            {"name": "graphql"}, {"name": "files"}, {"name": "health"},
            {"name": "config"}, {"name": "meta"}
        ],
        "components": {
            "securitySchemes": {
                "bearerAuth": {"type": "http", "scheme": "bearer"},
                "apiKeyAuth": {"type": "apiKey", "in": "header", "name": "Authorization"},
                "cookieAuth": {"type": "apiKey", "in": "cookie", "name": "squid-crm-session"}
            }
        },
        "security": [{"bearerAuth": []}, {"apiKeyAuth": []}, {"cookieAuth": []}],
        "paths": all_paths()
    })
}

pub async fn spec() -> Json<Value> {
    Json(document())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_is_valid_openapi_31_and_covers_core_resources() {
        let doc = document();
        assert_eq!(doc["openapi"], "3.1.0");
        let paths = doc["paths"].as_object().expect("paths object");
        for resource in RESOURCES {
            assert!(paths.contains_key(&format!("/rest/{resource}")));
            assert!(paths.contains_key(&format!("/rest/{resource}/{{id}}")));
            assert!(paths.contains_key(&format!("/rest/{resource}/groupBy")));
        }
        // Every workspace route is described, and nothing that does not exist.
        let router = concat!(
            include_str!("crm.rs"),
            include_str!("members.rs"),
            include_str!("automation.rs"),
            include_str!("intake.rs"),
            include_str!("assist.rs")
        );
        let mut served: Vec<&str> = router
            .split('"')
            .filter(|s| s.starts_with("/rest/crm/") && !s.contains(' '))
            .collect();
        served.sort_unstable();
        served.dedup();
        let described: Vec<&str> = paths
            .keys()
            .filter(|p| p.starts_with("/rest/crm/"))
            .map(String::as_str)
            .collect();
        assert_eq!(described, served);
        assert!(paths.contains_key("/graphql"));
        assert!(paths.contains_key("/openapi.json"));
    }

    #[test]
    fn every_path_has_at_least_one_operation() {
        let doc = document();
        for (path, item) in doc["paths"].as_object().expect("paths object") {
            assert!(
                item.as_object()
                    .is_some_and(|operations| !operations.is_empty()),
                "{path} has no operations"
            );
        }
    }
}
