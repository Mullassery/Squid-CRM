//! CRM workspace tests: timeline, leads, pipelines, views, reports, imports
//! and what other systems are sent. Needs `TEST_DATABASE_URL` like
//! `integration.rs`.

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use squid_crm_api::{app, AppState};
use squid_crm_core::{AiConfig, AiProvider, Config, Role};
use squid_crm_db::Db;
use tower::ServiceExt;
use uuid::Uuid;

struct Crm {
    app: Router,
    db: Db,
    workspace: Uuid,
    /// The signed-in owner's session cookie and member id.
    cookie: String,
    member: Uuid,
    state: AppState,
}

#[derive(Debug)]
struct Reply {
    status: StatusCode,
    body: Value,
    text: String,
}

impl Reply {
    #[track_caller]
    fn ok(self) -> Value {
        assert!(self.status.is_success(), "{}: {}", self.status, self.text);
        self.body
    }
    #[track_caller]
    fn fails(self, status: StatusCode) -> String {
        assert_eq!(self.status, status, "{}", self.text);
        self.body["messages"][0]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

fn email(tag: &str) -> String {
    format!("{tag}-{}@example.com", Uuid::new_v4().simple())
}

impl Crm {
    async fn new() -> Self {
        let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL");
        let db = Db::connect(&url, 5).await.unwrap();
        db.migrate().await.unwrap();
        let state = AppState::new(
            db.clone(),
            Config {
                database_url: url,
                bind_addr: "127.0.0.1:0".into(),
                frontend_url: "http://localhost:3001".into(),
                jwt_secret: "integration-test-secret-at-least-32-characters".into(),
                login_token_ttl_secs: 300,
                access_token_ttl_secs: 3600,
                refresh_token_ttl_secs: 86_400,
                max_page_size: 100,
                cookie_secure: false,
                s3: None,
                http_job_allow_private: true,
                http_job_allowed_hosts: Vec::new(),
                ai: None,
            },
        );
        let app = app(state.clone());
        let signup = app
            .clone()
            .oneshot(
                Request::post("/auth/signup")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({"email": email("owner"), "password": "super-secret-password", "workspaceName": "Acme"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(signup.status(), StatusCode::CREATED);
        let cookie = signup.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let body: Value =
            serde_json::from_slice(&to_bytes(signup.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        let workspace: Uuid = body["workspace"]["id"].as_str().unwrap().parse().unwrap();
        db.ensure_standard_metadata(workspace).await.unwrap();
        let user: Uuid = body["user"]["id"].as_str().unwrap().parse().unwrap();
        let member = db.member_id(workspace, Some(user)).await.unwrap().unwrap();
        Self {
            app,
            db,
            workspace,
            cookie,
            member,
            state,
        }
    }

    async fn call(&self, credential: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        let request = match credential.strip_prefix("Bearer ") {
            Some(_) => request.header(header::AUTHORIZATION, credential),
            None => request.header(header::COOKIE, credential),
        };
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let response = self
            .app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            text,
        }
    }
    async fn get(&self, path: &str) -> Reply {
        self.call(&self.cookie, "GET", path, None).await
    }
    async fn post(&self, path: &str, body: Value) -> Reply {
        self.call(&self.cookie, "POST", path, Some(body)).await
    }
    async fn patch(&self, path: &str, body: Value) -> Reply {
        self.call(&self.cookie, "PATCH", path, Some(body)).await
    }
    async fn put(&self, path: &str, body: Value) -> Reply {
        self.call(&self.cookie, "PUT", path, Some(body)).await
    }
    /// A request nobody signed in for.
    async fn public(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        self.call("other=1", method, path, body).await
    }
    /// Carry out everything rules have to do in this workspace.
    async fn automate(&self) {
        for _ in 0..50 {
            if !squid_crm_api::automation::run_automations(&self.state, Some(self.workspace))
                .await
                .unwrap()
            {
                return;
            }
        }
        panic!("rules never came to an end");
    }
    async fn rule(&self, rule: Value) -> String {
        self.post("/rest/crm/automations", rule).await.ok()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
    async fn runs(&self, rule: &str) -> Vec<Value> {
        self.get(&format!("/rest/crm/automations/runs?ruleId={rule}"))
            .await
            .ok()["runs"]
            .as_array()
            .unwrap()
            .clone()
    }
    async fn delete(&self, path: &str) -> Reply {
        self.call(&self.cookie, "DELETE", path, None).await
    }
    async fn create(&self, object: &str, values: Value) -> String {
        let record = self
            .post(&format!("/rest/crm/records/{object}"), values)
            .await
            .ok();
        record["id"].as_str().unwrap().to_string()
    }
    async fn fields(&self, object: &str, id: &str) -> Value {
        self.get(&format!("/rest/crm/records/{object}/{id}"))
            .await
            .ok()["fields"]
            .clone()
    }
    async fn timeline(&self, object: &str, id: &str) -> Vec<Value> {
        let body = self
            .get(&format!(
                "/rest/crm/records/{object}/{id}/timeline?limit=200"
            ))
            .await
            .ok();
        body["items"].as_array().unwrap().clone()
    }
    /// Titles a query returns, in order.
    async fn titles(&self, object: &str, query: Value) -> Vec<String> {
        let body = self
            .post(&format!("/rest/crm/query/{object}"), query)
            .await
            .ok();
        body["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["title"].as_str().unwrap().to_string())
            .collect()
    }
    async fn graphql(&self, query: &str, variables: Value) -> Value {
        let body = self
            .post("/graphql", json!({"query": query, "variables": variables}))
            .await
            .ok();
        assert!(body["errors"].is_null(), "{body}");
        body["data"].clone()
    }
    async fn pipeline(&self) -> Value {
        self.get("/rest/crm/pipelines").await.ok()["pipelines"][0].clone()
    }
    async fn stage(&self, name: &str) -> String {
        let pipeline = self.pipeline().await;
        let stage = pipeline["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .cloned();
        stage.unwrap()["id"].as_str().unwrap().to_string()
    }
    async fn api_key(&self) -> String {
        let role = self.db.list_roles(self.workspace).await.unwrap()[0].id;
        let key = self
            .graphql(
                "mutation($input: CreateApiKeyInput!) { createApiKey(input: $input) { id } }",
                json!({"input": {"name": "Connector", "expiresAt": "2035-01-01T00:00:00Z", "roleId": role}}),
            )
            .await;
        let id = key["createApiKey"]["id"].clone();
        let token = self
            .graphql(
                "mutation($id: UUID!) { generateApiKeyToken(apiKeyId: $id, expiresAt: \"2035-01-01T00:00:00Z\") { token } }",
                json!({"id": id}),
            )
            .await;
        format!(
            "Bearer {}",
            token["generateApiKeyToken"]["token"].as_str().unwrap()
        )
    }
    /// Sign in a second user with the plain member role.
    async fn second_member(&self) -> (String, Uuid) {
        let user = self.db.create_user(&email("member"), "x").await.unwrap();
        self.db
            .add_workspace_member(self.workspace, user.id, Role::Member)
            .await
            .unwrap();
        let (_, token, _) = self
            .state
            .issue_session(user.id, self.workspace)
            .await
            .unwrap();
        let name = self.cookie.split('=').next().unwrap();
        let member = self
            .db
            .member_id(self.workspace, Some(user.id))
            .await
            .unwrap()
            .unwrap();
        (format!("{name}={token}"), member)
    }
    async fn sql(&self, sql: &str) {
        let schema = Db::workspace_schema_name(self.workspace);
        let pool = sqlx::PgPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        sqlx::raw_sql(&sql.replace("{s}", &schema))
            .execute(&pool)
            .await
            .unwrap();
    }
    async fn hook(&self, operations: &[&str]) -> Uuid {
        let operations: Vec<String> = operations.iter().map(|o| o.to_string()).collect();
        // Nothing listens there; deliveries are recorded before they are sent.
        self.db
            .create_webhook(
                self.workspace,
                None,
                "http://127.0.0.1:9/hook",
                &operations,
                None,
                Some("secret"),
            )
            .await
            .unwrap()
            .id
    }
    /// (event, data) of every delivery recorded for a webhook, oldest first.
    async fn deliveries(&self, hook: Uuid) -> Vec<(String, Value)> {
        let pool = sqlx::PgPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let rows: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT request_body FROM core.webhook_deliveries WHERE webhook_id = $1 ORDER BY created_at")
                .bind(hook)
                .fetch_all(&pool)
                .await
                .unwrap();
        rows.iter()
            .map(|row| {
                let body: Value = serde_json::from_slice(row).unwrap();
                (
                    body["event"].as_str().unwrap().to_string(),
                    body["data"].clone(),
                )
            })
            .collect()
    }
}

fn kinds(items: &[Value]) -> Vec<&str> {
    items.iter().map(|i| i["kind"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn every_write_path_reaches_the_timeline_with_its_actor() {
    let crm = Crm::new().await;
    let key = crm.api_key().await;
    // REST with an API key, GraphQL with a session, REST with a session.
    let created = crm
        .call(&key, "POST", "/rest/people", Some(json!({"name": {"firstName": "Ada", "lastName": "L"}, "emails": {"primaryEmail": ""}})))
        .await
        .ok();
    let id = created["data"]["createPerson"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    crm.graphql(
        "mutation($id: UUID!) { updatePerson(id: $id, data: { jobTitle: \"CTO\" }) { id } }",
        json!({"id": id}),
    )
    .await;
    crm.patch(&format!("/rest/people/{id}"), json!({"jobTitle": "CEO"}))
        .await
        .ok();
    let items = crm.timeline("person", &id).await;
    assert_eq!(
        kinds(&items),
        ["RECORD_UPDATED", "RECORD_UPDATED", "RECORD_CREATED"]
    );
    assert_eq!(
        items[0]["properties"]["changes"]["job_title"],
        json!({"from": "CTO", "to": "CEO"})
    );
    assert_eq!(items[0]["source"], "APP");
    assert_eq!(items[0]["actor"]["type"], "USER");
    assert!(items[0]["actor"]["name"]
        .as_str()
        .unwrap()
        .starts_with("owner-"));
    assert_eq!(items[2]["source"], "API");
    assert_eq!(items[2]["actor"]["type"], "API_KEY");
    assert_eq!(items[2]["actor"]["name"], "Connector");

    // CSV import is recorded too.
    let csv = crm.app.clone().oneshot(
        Request::post("/rest/people/import")
            .header(header::COOKIE, &crm.cookie)
            .body(Body::from("firstName,primaryEmail\nGrace,g@example.com\n"))
            .unwrap(),
    );
    assert_eq!(csv.await.unwrap().status(), StatusCode::OK);
    let found = crm
        .post("/rest/crm/query/person", json!({"search": "grace"}))
        .await
        .ok();
    let grace = found["records"][0]["id"].as_str().unwrap();
    assert_eq!(
        kinds(&crm.timeline("person", grace).await),
        ["RECORD_CREATED"]
    );
}

#[tokio::test]
async fn concurrent_requests_do_not_swap_actors() {
    let crm = Crm::new().await;
    let key = crm.api_key().await;
    // Together, on the shared five-connection pool.
    let calls = (0..30).map(|i| {
        let credential = if i % 2 == 0 { &crm.cookie } else { &key };
        let body = json!({"name": format!("C{i}")});
        let crm = &crm;
        async move {
            let reply = crm
                .call(credential, "POST", "/rest/crm/records/company", Some(body))
                .await
                .ok();
            (i, reply["id"].as_str().unwrap().to_string())
        }
    });
    let done: Vec<(i32, String)> = futures_util::future::join_all(calls).await;
    for (i, id) in done {
        let items = crm.timeline("company", &id).await;
        assert_eq!(
            items[0]["actor"]["type"],
            if i % 2 == 0 { "USER" } else { "API_KEY" },
            "company {i}"
        );
    }
}

#[tokio::test]
async fn activities_notes_and_tasks_share_one_timeline() {
    let crm = Crm::new().await;
    let person = crm.create("person", json!({"firstName": "Ada"})).await;
    let company = crm.create("company", json!({"name": "Acme"})).await;
    let activity = crm
        .post(
            "/rest/crm/activities",
            json!({"kind": "CALL", "title": "Intro", "body": "Went well", "occurredAt": "2026-01-05T10:00:00Z",
                   "targets": [{"object": "person", "id": person}, {"object": "companies", "id": company}]}),
        )
        .await
        .ok();
    let note = crm
        .create("note", json!({"title": "Minutes", "body": "Long chat"}))
        .await;
    let task = crm.create("task", json!({"title": "Send quote"})).await;
    for (path, key, id) in [
        ("noteTargets", "noteId", &note),
        ("taskTargets", "taskId", &task),
    ] {
        crm.post(
            &format!("/rest/{path}"),
            json!({key: id, "targetPersonId": person}),
        )
        .await
        .ok();
    }
    crm.patch(
        &format!("/rest/crm/records/task/{task}"),
        json!({"status": "DONE"}),
    )
    .await
    .ok();
    let items = crm.timeline("person", &person).await;
    assert_eq!(
        kinds(&items),
        ["TASK_COMPLETED", "TASK", "NOTE", "RECORD_CREATED", "CALL"]
    );
    let call = items.last().unwrap();
    assert_eq!(call["actor"]["type"], "USER");
    assert_eq!(call["targets"].as_array().unwrap().len(), 2);
    assert_eq!(
        kinds(&crm.timeline("company", &company).await),
        ["RECORD_CREATED", "CALL"]
    );

    // Pages follow each other without gaps or repeats.
    let mut seen = Vec::new();
    let mut cursor = String::new();
    loop {
        let page = crm
            .get(&format!(
                "/rest/crm/records/person/{person}/timeline?limit=2{cursor}"
            ))
            .await
            .ok();
        seen.extend(page["items"].as_array().unwrap().clone());
        match page["nextCursor"].as_str() {
            Some(next) => cursor = format!("&cursor={next}"),
            None => break,
        }
    }
    assert_eq!(kinds(&seen), kinds(&items));
    let calls = crm
        .get(&format!(
            "/rest/crm/records/person/{person}/timeline?kinds=CALL,NOTE"
        ))
        .await
        .ok();
    assert_eq!(kinds(calls["items"].as_array().unwrap()), ["NOTE", "CALL"]);

    // What the system recorded cannot be rewritten; a logged call can.
    let created = items
        .iter()
        .find(|i| i["kind"] == "RECORD_CREATED")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    crm.patch(
        &format!("/rest/crm/activities/{created}"),
        json!({"title": "x"}),
    )
    .await
    .fails(StatusCode::NOT_FOUND);
    let id = activity["id"].as_str().unwrap();
    crm.patch(
        &format!("/rest/crm/activities/{id}"),
        json!({"title": "Intro call"}),
    )
    .await
    .ok();
    crm.delete(&format!("/rest/crm/activities/{id}")).await.ok();
    assert!(!kinds(&crm.timeline("person", &person).await).contains(&"CALL"));
}

#[tokio::test]
async fn external_events_are_attributed_and_idempotent() {
    let crm = Crm::new().await;
    let key = crm.api_key().await;
    let person = crm.create("person", json!({"firstName": "Ada"})).await;
    let event = |title: &str| {
        json!({"kind": "EVENT", "title": title, "source": "billing", "externalId": "inv-1",
               "targets": [{"object": "person", "id": person}]})
    };
    let first = crm
        .call(
            &key,
            "POST",
            "/rest/crm/activities",
            Some(event("Invoice sent")),
        )
        .await;
    assert_eq!(first.status, StatusCode::CREATED);
    let again = crm
        .call(
            &key,
            "POST",
            "/rest/crm/activities",
            Some(event("Invoice paid")),
        )
        .await;
    assert_eq!(again.status, StatusCode::OK);
    let items = crm.timeline("person", &person).await;
    assert_eq!(kinds(&items).iter().filter(|k| **k == "EVENT").count(), 1);
    let item = items.iter().find(|i| i["kind"] == "EVENT").unwrap();
    assert_eq!(
        (item["source"].as_str(), item["title"].as_str()),
        (Some("BILLING"), Some("Invoice paid"))
    );
    // Nobody can pose as the app or as PyOutreach.
    for source in ["APP", "pyoutreach", "a b"] {
        let mut body = event("x");
        body["source"] = json!(source);
        crm.call(&key, "POST", "/rest/crm/activities", Some(body))
            .await
            .fails(StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn workspaces_and_roles_are_kept_apart() {
    let (a, b) = (Crm::new().await, Crm::new().await);
    let person = a.create("person", json!({"firstName": "Ada"})).await;
    let pipeline = a.pipeline().await["id"].as_str().unwrap().to_string();
    for path in [
        format!("/rest/crm/records/person/{person}"),
        format!("/rest/crm/pipelines/{pipeline}/board"),
    ] {
        b.get(&path).await.fails(StatusCode::NOT_FOUND);
    }
    assert_eq!(b.timeline("person", &person).await.len(), 0);
    b.patch(
        &format!("/rest/crm/records/person/{person}"),
        json!({"firstName": "Eve"}),
    )
    .await
    .fails(StatusCode::NOT_FOUND);
    b.post(
        "/rest/crm/activities",
        json!({"kind": "CALL", "targets": [{"object": "person", "id": person}]}),
    )
    .await
    .fails(StatusCode::NOT_FOUND);
    b.create("company", json!({"name": "B"})).await;
    b.post(
        "/rest/crm/records/opportunity",
        json!({"name": "Deal", "companyId": person}),
    )
    .await
    .fails(StatusCode::NOT_FOUND);

    let (cookie, _) = a.second_member().await;
    a.call(
        &cookie,
        "POST",
        "/rest/crm/pipelines",
        Some(json!({"name": "Mine"})),
    )
    .await
    .fails(StatusCode::FORBIDDEN);
    a.call(
        &cookie,
        "DELETE",
        &format!("/rest/crm/records/person/{person}?permanent=true"),
        None,
    )
    .await
    .fails(StatusCode::FORBIDDEN);
    a.call(
        &cookie,
        "POST",
        "/rest/crm/bulk/person",
        Some(json!({"action": "delete", "ids": [person]})),
    )
    .await
    .fails(StatusCode::FORBIDDEN);
    let config = a.call(&cookie, "GET", "/rest/crm/config", None).await.ok();
    assert_eq!(
        (&config["can"]["update"], &config["can"]["configure"]),
        (&json!(true), &json!(false))
    );
    a.call("none=1", "GET", "/rest/crm/dashboard", None)
        .await
        .fails(StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn stages_and_the_api_stage_stay_in_step() {
    let crm = Crm::new().await;
    let stage_of = |id: String| {
        let crm = &crm;
        async move {
            crm.get(&format!("/rest/opportunities/{id}")).await.ok()["data"]["opportunity"]["stage"]
                .clone()
        }
    };
    // Written through the old API, found on the board.
    let deal = crm
        .post(
            "/rest/opportunities",
            json!({"name": "Old API", "stage": "MEETING"}),
        )
        .await
        .ok();
    let id = deal["data"]["createOpportunity"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        crm.fields("opportunity", &id).await["stageId"],
        json!(crm.stage("Meeting").await)
    );
    crm.patch(
        &format!("/rest/opportunities/{id}"),
        json!({"stage": "PROPOSAL"}),
    )
    .await
    .ok();
    assert_eq!(
        crm.fields("opportunity", &id).await["stageId"],
        json!(crm.stage("Proposal").await)
    );

    // Moved on the board, read through the old API. Only won is CUSTOMER.
    let go = format!("/rest/crm/opportunities/{id}/move");
    crm.post(&go, json!({"stageId": crm.stage("Won").await}))
        .await
        .ok();
    assert_eq!(stage_of(id.clone()).await, "CUSTOMER");
    assert!(!crm.fields("opportunity", &id).await["closedAt"].is_null());
    crm.post(&go, json!({"stageId": crm.stage("Lost").await}))
        .await
        .ok();
    assert_eq!(stage_of(id.clone()).await, "PROPOSAL");
    crm.post(&go, json!({"stageId": crm.stage("New").await}))
        .await
        .ok();
    assert!(crm.fields("opportunity", &id).await["closedAt"].is_null());

    let history = crm
        .get(&format!("/rest/crm/opportunities/{id}/history"))
        .await
        .ok();
    let moves: Vec<&str> = history["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["to"].as_str().unwrap())
        .collect();
    assert_eq!(moves, ["New", "Lost", "Won", "Proposal", "Meeting"]);
    assert!(history["history"][0]["secondsInPrevious"].is_number());
    let timeline = crm.timeline("opportunity", &id).await;
    assert_eq!(
        kinds(&timeline)
            .iter()
            .filter(|k| **k == "STAGE_CHANGED")
            .count(),
        4
    );
}

#[tokio::test]
async fn a_stage_can_require_fields() {
    let crm = Crm::new().await;
    let proposal = crm.stage("Proposal").await;
    crm.patch(
        &format!("/rest/crm/stages/{proposal}"),
        json!({"requiredFields": ["amount", "closeDate"]}),
    )
    .await
    .ok();
    crm.patch(
        &format!("/rest/crm/stages/{proposal}"),
        json!({"requiredFields": ["secret"]}),
    )
    .await
    .fails(StatusCode::BAD_REQUEST);
    let deal = crm.create("opportunity", json!({"name": "Big"})).await;
    let go = format!("/rest/crm/opportunities/{deal}/move");
    let refused = crm.post(&go, json!({"stageId": proposal})).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.body["code"], "MISSING_FIELDS");
    assert_eq!(
        refused.body["missingFields"],
        json!([{"key": "amount", "label": "Amount"}, {"key": "closeDate", "label": "Close date"}])
    );
    // A refused move changes nothing, not even the fields it brought.
    let half = crm
        .post(
            &go,
            json!({"stageId": proposal, "fields": {"closeDate": "2026-05-01"}}),
        )
        .await;
    assert_eq!(
        half.body["missingFields"],
        json!([{"key": "amount", "label": "Amount"}])
    );
    assert!(crm.fields("opportunity", &deal).await["closeDate"].is_null());
    crm.post(&go, json!({"stageId": proposal, "fields": {"closeDate": "2026-05-01", "amount": {"amountMicros": 5_000_000, "currencyCode": "eur"}}}))
        .await
        .ok();
    let fields = crm.fields("opportunity", &deal).await;
    assert_eq!(
        fields["amount"],
        json!({"amountMicros": 5_000_000, "currencyCode": "EUR"})
    );
    assert_eq!(fields["stageId"], json!(proposal));
}

#[tokio::test]
async fn the_board_keeps_order_and_adds_up_per_currency() {
    let crm = Crm::new().await;
    let (new, won) = (crm.stage("New").await, crm.stage("Won").await);
    let amount = |n: i64, c: &str| json!({"amountMicros": n * 1_000_000, "currencyCode": c});
    let mut deals = Vec::new();
    for (name, value) in [
        ("A", amount(100, "EUR")),
        ("B", amount(50, "EUR")),
        ("C", amount(70, "USD")),
        ("D", Value::Null),
    ] {
        deals.push(
            crm.create("opportunity", json!({"name": name, "amount": value}))
                .await,
        );
    }
    let pipeline = crm.pipeline().await["id"].as_str().unwrap().to_string();
    let board = || async {
        crm.get(&format!("/rest/crm/pipelines/{pipeline}/board"))
            .await
            .ok()["stages"][0]
            .clone()
    };
    let cards = |stage: &Value| -> Vec<String> {
        stage["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["title"].as_str().unwrap().to_string())
            .collect()
    };
    // D above A, twice over, and B to the end.
    for (deal, before) in [(3, Some(0)), (3, Some(0)), (1, None::<usize>)] {
        let before = before.map(|i| deals[i].clone());
        crm.post(
            &format!("/rest/crm/opportunities/{}/move", deals[deal]),
            json!({"stageId": new, "beforeId": before}),
        )
        .await
        .ok();
    }
    let stage = board().await;
    assert_eq!(cards(&stage), ["D", "A", "C", "B"]);
    assert_eq!(stage["count"], 4);
    assert_eq!(
        stage["totals"],
        json!([{"currencyCode": "EUR", "amountMicros": 150_000_000, "weightedMicros": 15_000_000},
               {"currencyCode": "USD", "amountMicros": 70_000_000, "weightedMicros": 7_000_000}])
    );
    // Reordering is not an edit of the deals that shifted.
    assert_eq!(
        kinds(&crm.timeline("opportunity", &deals[0]).await),
        ["RECORD_CREATED"]
    );
    let history = crm
        .get(&format!("/rest/crm/opportunities/{}/history", deals[3]))
        .await
        .ok();
    assert_eq!(history["history"].as_array().unwrap().len(), 1);

    // A stage in use asks where its deals go, and tells webhooks they moved.
    let hook = crm.hook(&["*"]).await;
    crm.delete(&format!("/rest/crm/stages/{new}"))
        .await
        .fails(StatusCode::CONFLICT);
    let moved = crm
        .delete(&format!("/rest/crm/stages/{new}?moveTo={won}"))
        .await
        .ok();
    assert_eq!(moved["moved"], 4);
    let events = crm.deliveries(hook).await;
    assert_eq!(events.len(), 4);
    assert!(events
        .iter()
        .all(|(event, data)| event == "opportunity.updated" && data["stage"] == "CUSTOMER"));
}

#[tokio::test]
async fn pipelines_can_be_configured_safely() {
    let crm = Crm::new().await;
    let made = crm
        .post("/rest/crm/pipelines", json!({"name": "Renewals", "stages": [
            {"name": "Due"}, {"name": "Talking", "probability": 60}, {"name": "Renewed", "kind": "WON"}]}))
        .await
        .ok();
    let id = made["id"].as_str().unwrap();
    let find = || async {
        let all = crm.get("/rest/crm/pipelines").await.ok();
        all["pipelines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .cloned()
            .unwrap()
    };
    let pipeline = find().await;
    let stage = |i: usize| pipeline["stages"][i]["id"].as_str().unwrap().to_string();
    assert_eq!(pipeline["stages"][2]["probability"], 100);
    crm.patch(
        &format!("/rest/crm/stages/{}", stage(1)),
        json!({"position": 0, "name": "In talks"}),
    )
    .await
    .ok();
    let names: Vec<Value> = find().await["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].clone())
        .collect();
    assert_eq!(names, ["In talks", "Due", "Renewed"]);
    let deal = crm.create("opportunity", json!({"name": "R"})).await;
    crm.post(
        &format!("/rest/crm/opportunities/{deal}/move"),
        json!({"stageId": stage(0)}),
    )
    .await
    .ok();
    assert_eq!(
        crm.fields("opportunity", &deal).await["pipelineId"],
        json!(id)
    );
    // Turning its stage into "won" would win the deal behind everyone's back.
    crm.patch(
        &format!("/rest/crm/stages/{}", stage(0)),
        json!({"kind": "WON"}),
    )
    .await
    .fails(StatusCode::CONFLICT);
    crm.delete(&format!("/rest/crm/pipelines/{id}"))
        .await
        .fails(StatusCode::CONFLICT);
    let default = crm.pipeline().await["id"].as_str().unwrap().to_string();
    crm.delete(&format!("/rest/crm/pipelines/{default}"))
        .await
        .fails(StatusCode::CONFLICT);
    crm.patch(
        &format!("/rest/crm/pipelines/{id}"),
        json!({"isDefault": true}),
    )
    .await
    .ok();
    assert_eq!(crm.pipeline().await["id"], json!(id));
}

#[tokio::test]
async fn leads_convert_and_keep_their_history() {
    let crm = Crm::new().await;
    crm.graphql(
        "{ objects { edges { node { id nameSingular } } } }",
        json!({}),
    )
    .await;
    // The same custom field on leads and people carries over.
    let objects = crm.db.list_objects(crm.workspace).await.unwrap();
    for name in ["lead", "person"] {
        let object = objects.iter().find(|o| o.name_singular == name).unwrap().id;
        crm.graphql(
            "mutation($input: CreateOneFieldMetadataInput!) { createOneField(input: $input) { id } }",
            json!({"input": {"field": {"type": "TEXT", "name": "favouriteColour", "label": "Colour", "objectMetadataId": object}}}),
        )
        .await;
    }
    let address = email("lead");
    let lead = crm
        .create(
            "lead",
            json!({"firstName": "Lin", "lastName": "Wu", "email": address, "phone": "+65 6123 4567", "companyName": "Wu Trading",
                   "website": "https://wu.example", "country": "Singapore", "industry": "Retail", "leadSource": "Trade fair",
                   "ownerId": crm.member, "favouriteColour": "green"}),
        )
        .await;
    crm.post(
        "/rest/crm/activities",
        json!({"kind": "CALL", "title": "First call", "targets": [{"object": "lead", "id": lead}]}),
    )
    .await
    .ok();
    let note = crm.create("note", json!({"title": "Wants a demo"})).await;
    let task = crm
        .create("task", json!({"title": "Book demo", "dueAt": "2026-01-01"}))
        .await;
    for (object, id) in [("note", &note), ("task", &task)] {
        crm.post(
            "/rest/crm/associations",
            json!({"from": {"object": "lead", "id": lead}, "to": {"object": object, "id": id}}),
        )
        .await
        .ok();
    }
    assert!(kinds(&crm.timeline("lead", &lead).await).contains(&"NOTE"));
    assert_eq!(
        crm.titles(
            "lead",
            json!({"filter": {"field": "overdueTaskCount", "operator": "gt", "value": 0}})
        )
        .await,
        ["Lin Wu"]
    );
    crm.patch(
        &format!("/rest/crm/records/lead/{lead}"),
        json!({"status": "CONVERTED"}),
    )
    .await
    .fails(StatusCode::BAD_REQUEST);

    let (all, named) = (crm.hook(&["*"]).await, crm.hook(&["lead.converted"]).await);
    let done = crm
        .post(
            &format!("/rest/crm/leads/{lead}/convert"),
            json!({"opportunity": {"name": "Wu rollout", "amount": {"amountMicros": 9_000_000, "currencyCode": "SGD"}, "stageId": crm.stage("Meeting").await}}),
        )
        .await
        .ok();
    let (person, company, deal) = (
        done["personId"].as_str().unwrap(),
        done["companyId"].as_str().unwrap(),
        done["opportunityId"].as_str().unwrap(),
    );
    let p = crm.fields("person", person).await;
    assert_eq!(p["email"], json!(address));
    assert_eq!(p["phone"], "+65 6123 4567");
    assert_eq!(
        (&p["leadSource"], &p["companyId"], &p["favouriteColour"]),
        (&json!("Trade fair"), &json!(company), &json!("green"))
    );
    assert_eq!(p["openTaskCount"], 1);
    let c = crm.fields("company", company).await;
    assert_eq!(
        (&c["name"], &c["country"], &c["website"]),
        (
            &json!("Wu Trading"),
            &json!("Singapore"),
            &json!("https://wu.example")
        )
    );
    let o = crm.fields("opportunity", deal).await;
    assert_eq!(
        (&o["pointOfContactId"], &o["ownerId"]),
        (&json!(person), &json!(crm.member))
    );
    assert_eq!(o["stageId"], json!(crm.stage("Meeting").await));
    for (object, id) in [
        ("person", person),
        ("company", company),
        ("opportunity", deal),
        ("lead", lead.as_str()),
    ] {
        let items = crm.timeline(object, id).await;
        for kind in ["CALL", "NOTE", "TASK", "LEAD_CONVERTED"] {
            assert!(kinds(&items).contains(&kind), "{object} lacks {kind}");
        }
    }
    // The lead stays as it was, read-only, and points at what it became.
    let l = crm.fields("lead", &lead).await;
    assert_eq!(
        (&l["status"], &l["convertedPersonId"], &l["firstName"]),
        (&json!("CONVERTED"), &json!(person), &json!("Lin"))
    );
    crm.patch(
        &format!("/rest/crm/records/lead/{lead}"),
        json!({"firstName": "X"}),
    )
    .await
    .fails(StatusCode::CONFLICT);
    crm.post(&format!("/rest/crm/leads/{lead}/convert"), json!({}))
        .await
        .fails(StatusCode::CONFLICT);

    // PyCustomerHub refuses objects it does not know, so "*" never sees leads.
    let events: Vec<String> = crm
        .deliveries(all)
        .await
        .into_iter()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(
        events,
        ["company.created", "person.created", "opportunity.created"]
    );
    assert_eq!(crm.deliveries(named).await[0].0, "lead.converted");
}

#[tokio::test]
async fn converting_into_existing_records_only_fills_gaps() {
    let crm = Crm::new().await;
    let address = email("known");
    let company = crm.create("company", json!({"name": "Wu Trading"})).await;
    let person = crm
        .create(
            "person",
            json!({"firstName": "Lin", "email": address, "jobTitle": "Buyer"}),
        )
        .await;
    let lead = crm
        .create("lead", json!({"firstName": "Linda", "email": address.to_uppercase(), "jobTitle": "Head", "phone": "123", "companyName": "wu trading"}))
        .await;
    let matches = crm
        .get(&format!("/rest/crm/leads/{lead}/matches"))
        .await
        .ok();
    assert_eq!(matches["people"][0]["id"], json!(person));
    assert_eq!(matches["companies"][0]["id"], json!(company));
    crm.post(
        &format!("/rest/crm/leads/{lead}/convert"),
        json!({"personId": person, "companyId": company}),
    )
    .await
    .ok();
    let p = crm.fields("person", &person).await;
    assert_eq!(
        (&p["firstName"], &p["jobTitle"]),
        (&json!("Lin"), &json!("Buyer"))
    );
    assert_eq!(
        (&p["phone"], &p["companyId"]),
        (&json!("123"), &json!(company))
    );

    // A conversion that fails leaves nothing behind.
    let lead = crm
        .create(
            "lead",
            json!({"firstName": "Zed", "companyName": "Zed Ltd"}),
        )
        .await;
    crm.post(
        &format!("/rest/crm/leads/{lead}/convert"),
        json!({"opportunity": {"name": "X", "stageId": Uuid::new_v4()}}),
    )
    .await
    .fails(StatusCode::NOT_FOUND);
    assert_eq!(crm.fields("lead", &lead).await["status"], "NEW");
    assert!(crm
        .titles("company", json!({"search": "Zed"}))
        .await
        .is_empty());
    assert!(crm
        .titles("person", json!({"search": "Zed"}))
        .await
        .is_empty());
}

#[tokio::test]
async fn filters_answer_the_questions_sales_teams_ask() {
    let crm = Crm::new().await;
    let today = chrono::Utc::now();
    let day = |n: i64| (today + chrono::Duration::days(n)).to_rfc3339();
    let india = crm
        .create("company", json!({"name": "Tata", "country": "India", "industry": "Steel", "annualRevenue": {"amountMicros": 9_000_000_000_000i64, "currencyCode": "INR"}}))
        .await;
    let other = crm
        .create(
            "company",
            json!({"name": "Small", "country": "India", "industry": "Retail"}),
        )
        .await;
    crm.create(
        "person",
        json!({"firstName": "Ann", "companyId": india, "lifecycleStage": "PROSPECT"}),
    )
    .await;
    let bob = crm
        .create("person", json!({"firstName": "Bob", "companyId": other}))
        .await;
    crm.create("person", json!({"firstName": "Cy"})).await;

    // Prospects at large companies in India.
    let and = |conditions: Value| json!({"filter": {"op": "and", "conditions": conditions}, "sort": [{"field": "firstName"}]});
    assert_eq!(
        crm.titles(
            "person",
            and(json!([
            {"field": "company.country", "operator": "eq", "value": "india"},
            {"field": "company.annualRevenue", "operator": "gte", "value": 1_000_000},
            {"field": "lifecycleStage", "operator": "eq", "value": "PROSPECT"}]))
        )
        .await,
        ["Ann"]
    );
    // Contacts by industry, or with no company at all.
    assert_eq!(
        crm.titles("person", json!({"sort": [{"field": "firstName", "descending": true}], "filter": {"op": "or", "conditions": [
            {"field": "company.industry", "operator": "in", "value": ["Retail", "Food"]},
            {"op": "and", "conditions": [{"field": "companyId", "operator": "isEmpty"}]}]}})).await,
        ["Cy", "Bob"]
    );
    // Without activity for 30 days: never, or long ago.
    let stale = json!({"filter": {"field": "lastActivityAt", "operator": "notInLastDays", "value": 30}, "sort": [{"field": "firstName"}]});
    let log = |person: String, at: String| {
        let crm = &crm;
        async move {
            crm.post("/rest/crm/activities", json!({"kind": "CALL", "occurredAt": at, "targets": [{"object": "person", "id": person}]})).await.ok()
        }
    };
    log(bob.clone(), day(-40)).await;
    assert_eq!(
        crm.titles("person", stale.clone()).await,
        ["Ann", "Bob", "Cy"]
    );
    log(bob.clone(), day(-2)).await;
    // A meeting next week is not activity yet.
    assert_eq!(crm.titles("person", stale).await, ["Ann", "Cy"]);

    // Customers with overdue tasks.
    let deal = crm
        .create(
            "opportunity",
            json!({"name": "Won one", "companyId": other, "closeDate": day(0)}),
        )
        .await;
    crm.post(
        &format!("/rest/crm/opportunities/{deal}/move"),
        json!({"stageId": crm.stage("Won").await}),
    )
    .await
    .ok();
    let task = crm
        .create(
            "task",
            json!({"title": "Late", "dueAt": day(-3), "assigneeId": crm.member}),
        )
        .await;
    crm.post(
        "/rest/taskTargets",
        json!({"taskId": task, "targetCompanyId": other}),
    )
    .await
    .ok();
    let customers = json!([{"field": "wonDealCount", "operator": "gt", "value": 0}, {"field": "overdueTaskCount", "operator": "gt", "value": 0}]);
    let customers = json!({"filter": {"op": "and", "conditions": customers}});
    assert_eq!(crm.titles("company", customers).await, ["Small"]);
    // To-many: any, and none of them.
    let any = |operator: &str| json!({"filter": {"field": "opportunities.stageKind", "operator": operator, "value": "WON"}, "sort": [{"field": "name"}]});
    assert_eq!(crm.titles("company", any("eq")).await, ["Small"]);
    assert_eq!(crm.titles("company", any("neq")).await, ["Tata"]);
    // Mine, closing this quarter, overdue.
    let one = |field: &str, operator: &str, value: Value| json!({"filter": {"field": field, "operator": operator, "value": value}, "timeZone": "Asia/Kolkata"});
    assert_eq!(
        crm.titles("task", one("assigneeId", "eq", json!("me")))
            .await,
        ["Late"]
    );
    assert_eq!(
        crm.titles("task", one("overdue", "eq", json!(true))).await,
        ["Late"]
    );
    assert_eq!(
        crm.titles(
            "opportunity",
            one("closeDate", "period", json!("thisQuarter"))
        )
        .await,
        ["Won one"]
    );
    assert!(crm
        .titles("opportunity", one("closeDate", "period", json!("nextYear")))
        .await
        .is_empty());
    assert_eq!(
        crm.titles("opportunity", one("closeDate", "inLastDays", json!(1)))
            .await,
        ["Won one"]
    );

    // Bad input is a 400 that says what is wrong, and never reaches SQL.
    for (query, message) in [
        (one("nope", "eq", json!(1)), "Unknown field: nope"),
        (one("name", "gt", json!(1)), "name does not support gt"),
        (
            one("closeDate", "on", json!("soon")),
            "a date (YYYY-MM-DD) is required",
        ),
        (json!({"timeZone": "Mars/Base"}), "Unknown time zone"),
        (
            json!({"sort": [{"field": "tasks.title"}]}),
            "Cannot sort by tasks.title",
        ),
        (json!({"nonsense": 1}), "Invalid body"),
    ] {
        let error = crm
            .post("/rest/crm/query/opportunity", query)
            .await
            .fails(StatusCode::BAD_REQUEST);
        assert!(error.contains(message), "{error}");
    }
    assert!(crm
        .titles("company", one("name", "contains", json!("%' OR 1=1 --")))
        .await
        .is_empty());
}

#[tokio::test]
async fn lists_group_sort_and_name_relations() {
    let crm = Crm::new().await;
    let company = crm.create("company", json!({"name": "Acme"})).await;
    for (name, with) in [("b", true), ("a", true), ("c", false)] {
        crm.create("person", json!({"firstName": name, "companyId": if with { json!(company) } else { Value::Null }})).await;
    }
    let body = crm
        .post("/rest/crm/query/people", json!({"columns": ["firstName", "company.name"], "groupBy": "companyId", "sort": [{"field": "firstName"}], "limit": 2}))
        .await
        .ok();
    assert_eq!(body["total"], 3);
    assert_eq!(
        body["groups"],
        json!([{"value": company, "count": 2}, {"value": null, "count": 1}])
    );
    assert_eq!(body["labels"]["company"][&company], "Acme");
    assert_eq!(body["records"][0]["firstName"], "a");
    assert_eq!(body["records"][0]["company.name"], "Acme");
    let fields = crm.get("/rest/crm/fields/person").await.ok();
    let email = fields["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "email")
        .unwrap()
        .clone();
    assert_eq!(email["editable"], true);
    // Every field any object offers can be selected, sorted and filtered.
    for object in ["person", "lead", "company", "opportunity", "task", "note"] {
        let fields = crm.get(&format!("/rest/crm/fields/{object}")).await.ok();
        let fields = fields["fields"].as_array().unwrap().clone();
        let filter: Vec<Value> = fields
            .iter()
            .map(|f| json!({"field": f["key"], "operator": "isNotEmpty"}))
            .collect();
        for part in filter.chunks(40) {
            crm.post(
                &format!("/rest/crm/query/{object}"),
                json!({"filter": {"op": "or", "conditions": part}}),
            )
            .await
            .ok();
        }
        let plain: Vec<&Value> = fields
            .iter()
            .filter(|f| f["filterOnly"] == false)
            .map(|f| &f["key"])
            .collect();
        for part in plain.chunks(5) {
            let sort: Vec<Value> = part.iter().map(|k| json!({"field": k})).collect();
            crm.post(
                &format!("/rest/crm/query/{object}"),
                json!({"columns": part, "sort": sort}),
            )
            .await
            .ok();
        }
    }
}

#[tokio::test]
async fn edits_are_validated_and_custom_fields_work_everywhere() {
    let crm = Crm::new().await;
    let objects = crm.db.list_objects(crm.workspace).await.unwrap();
    let person_object = objects
        .iter()
        .find(|o| o.name_singular == "person")
        .unwrap()
        .id;
    for (kind, name, options) in [
        (
            "SELECT",
            "tier",
            json!([{"value": "GOLD", "label": "Gold"}, {"value": "TIN", "label": "Tin"}]),
        ),
        ("NUMBER", "seats", Value::Null),
        ("BOOLEAN", "vip", Value::Null),
        ("DATE", "renewal", Value::Null),
    ] {
        crm.graphql(
            "mutation($input: CreateOneFieldMetadataInput!) { createOneField(input: $input) { id } }",
            json!({"input": {"field": {"type": kind, "name": name, "label": name, "options": options, "objectMetadataId": person_object}}}),
        )
        .await;
    }
    let person = crm
        .create("person", json!({"firstName": "Ada", "tier": "Gold", "seats": "12", "vip": true, "renewal": "2026-04-01"}))
        .await;
    let f = crm.fields("person", &person).await;
    assert_eq!(
        (&f["tier"], &f["seats"], &f["vip"], &f["renewal"]),
        (
            &json!("GOLD"),
            &json!(12.0),
            &json!(true),
            &json!("2026-04-01")
        )
    );
    assert_eq!(
        crm.titles("person", json!({"filter": {"op": "and", "conditions": [
            {"field": "tier", "operator": "eq", "value": "GOLD"}, {"field": "seats", "operator": "gt", "value": 10},
            {"field": "renewal", "operator": "on", "value": "2026-04-01"}]}})).await,
        ["Ada"]
    );
    let path = format!("/rest/crm/records/person/{person}");
    for (values, message) in [
        (json!({"tier": "Bronze"}), "not one of the options"),
        (json!({"email": "nope"}), "not a valid email"),
        (json!({"createdAt": "2020-01-01"}), "cannot be edited"),
        (json!({"company.name": "x"}), "cannot be edited"),
        (json!({"seats": "many"}), "must be a number"),
        (json!({}), "No fields supplied"),
    ] {
        let error = crm
            .patch(&path, values)
            .await
            .fails(StatusCode::BAD_REQUEST);
        assert!(error.contains(message), "{error}");
    }
    crm.patch(&path, json!({"companyId": Uuid::new_v4()}))
        .await
        .fails(StatusCode::NOT_FOUND);
    // Clearing, and fields that share a column.
    crm.patch(&path, json!({"tier": null, "seats": "", "phone": "123"}))
        .await
        .ok();
    let f = crm.fields("person", &person).await;
    assert!(f["tier"].is_null() && f["seats"].is_null());
    let company = crm
        .create(
            "company",
            json!({"name": "Acme", "city": "Pune", "country": "India"}),
        )
        .await;
    crm.patch(
        &format!("/rest/crm/records/company/{company}"),
        json!({"city": "Delhi"}),
    )
    .await
    .ok();
    let c = crm.get(&format!("/rest/companies/{company}")).await.ok()["data"]["company"]["address"]
        .clone();
    assert_eq!(
        (&c["addressCity"], &c["addressCountry"]),
        (&json!("Delhi"), &json!("India"))
    );

    let second = crm.create("person", json!({"firstName": "Bo"})).await;
    let bulk = crm
        .post("/rest/crm/bulk/person", json!({"action": "update", "ids": [person, second, Uuid::new_v4()], "values": {"tier": "TIN"}}))
        .await
        .ok();
    assert_eq!(
        (
            bulk["done"].as_array().unwrap().len(),
            bulk["errors"].as_array().unwrap().len()
        ),
        (2, 1)
    );
    crm.post(
        "/rest/crm/bulk/person",
        json!({"action": "archive", "ids": [second]}),
    )
    .await
    .ok();
    assert_eq!(
        crm.titles("person", json!({"archived": true})).await,
        ["Bo"]
    );
    crm.post(
        &format!("/rest/crm/records/person/{second}/restore"),
        json!({}),
    )
    .await
    .ok();
    assert_eq!(crm.titles("person", json!({})).await.len(), 2);
}

#[tokio::test]
async fn csv_round_trips_custom_fields_relations_and_amounts() {
    let (a, b) = (Crm::new().await, Crm::new().await);
    let objects = a.db.list_objects(a.workspace).await.unwrap();
    let deal_object = objects
        .iter()
        .find(|o| o.name_singular == "opportunity")
        .unwrap()
        .id;
    a.graphql(
        "mutation($input: CreateOneFieldMetadataInput!) { createOneField(input: $input) { id } }",
        json!({"input": {"field": {"type": "TEXT", "name": "region", "label": "Region", "objectMetadataId": deal_object}}}),
    )
    .await;
    let company = a
        .create("company", json!({"name": "Comma, \"Quote\" Ltd"}))
        .await;
    let deal = a
        .create("opportunity", json!({"name": "=Line\nbreak", "companyId": company, "region": "EMEA", "amount": {"amountMicros": 1_234_560_000i64, "currencyCode": "GBP"}}))
        .await;
    let export = a.post("/rest/crm/export/opportunity", json!({})).await;
    assert_eq!(export.status, StatusCode::OK);
    assert!(
        export.text.contains("1234.56,GBP") && export.text.contains("\"Comma, \"\"Quote\"\" Ltd\""),
        "{}",
        export.text
    );
    assert!(
        export.text.contains("'=Line"),
        "formulas are escaped: {}",
        export.text
    );

    // Change it here, then import the file back over it.
    a.patch(
        &format!("/rest/crm/records/opportunity/{deal}"),
        json!({"region": "APAC", "amount": null, "name": "x"}),
    )
    .await
    .ok();
    let preview = a
        .post(
            "/rest/crm/import/opportunity",
            json!({"csv": export.text, "matchBy": "id", "dryRun": true}),
        )
        .await
        .ok();
    assert_eq!(
        (&preview["updated"], &preview["errors"]),
        (&json!(1), &json!([]))
    );
    assert_eq!(
        a.fields("opportunity", &deal).await["region"],
        "APAC",
        "a dry run changes nothing"
    );
    a.post(
        "/rest/crm/import/opportunity",
        json!({"csv": export.text, "matchBy": "id"}),
    )
    .await
    .ok();
    let f = a.fields("opportunity", &deal).await;
    assert_eq!(
        (&f["region"], &f["name"], &f["companyId"]),
        (&json!("EMEA"), &json!("=Line\nbreak"), &json!(company))
    );
    assert_eq!(
        f["amount"],
        json!({"amountMicros": 1_234_560_000i64, "currencyCode": "GBP"})
    );

    // Another workspace: relations by name, mapped columns, bad rows reported.
    b.create("company", json!({"name": "Acme"})).await;
    let csv =
        "Deal,Firm,Value,Cur\nOne,Acme,10.5,eur\nTwo,Nobody,1,EUR\nThree,Acme,ten,EUR\nFour,,,\n";
    let mapping =
        json!({"Deal": "name", "Firm": "companyId", "Value": "amount", "Cur": "amountCurrency"});
    let hook = b.hook(&["opportunity.created"]).await;
    let result = b
        .post(
            "/rest/crm/import/opportunity",
            json!({"csv": csv, "mapping": mapping}),
        )
        .await
        .ok();
    assert_eq!(result["created"], 2);
    let errors: Vec<i64> = result["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["row"].as_i64().unwrap())
        .collect();
    assert_eq!(errors, [3, 4]);
    assert_eq!(
        b.deliveries(hook).await.len(),
        2,
        "imports feed the Hub like any other change"
    );
    b.post(
        "/rest/crm/import/opportunity",
        json!({"csv": csv, "mapping": {"Deal": "stageId"}}),
    )
    .await
    .fails(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn views_are_personal_or_shared() {
    let crm = Crm::new().await;
    let (cookie, _) = crm.second_member().await;
    let view = |name: &str, shared: bool| json!({"name": name, "shared": shared, "definition": {"columns": ["name"], "filter": {"field": "name", "operator": "contains", "value": "a"}}});
    let mine = crm
        .post("/rest/crm/views/company", view("Mine", false))
        .await
        .ok();
    crm.post("/rest/crm/views/company", view("Ours", true))
        .await
        .ok();
    let names = |body: Value| -> Vec<String> {
        body["views"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        names(crm.get("/rest/crm/views/company").await.ok()),
        ["Ours", "Mine"]
    );
    assert_eq!(
        names(
            crm.call(&cookie, "GET", "/rest/crm/views/company", None)
                .await
                .ok()
        ),
        ["Ours"]
    );
    let path = format!("/rest/crm/saved-views/{}", mine["id"].as_str().unwrap());
    crm.call(&cookie, "PATCH", &path, Some(json!({"name": "Stolen"})))
        .await
        .fails(StatusCode::NOT_FOUND);
    crm.call(&cookie, "DELETE", &path, None)
        .await
        .fails(StatusCode::NOT_FOUND);
    // Not listed to others through the metadata API either.
    let listed = crm
        .call(
            &cookie,
            "POST",
            "/metadata",
            Some(json!({"query": "{ getViews { name } }"})),
        )
        .await;
    assert!(!listed.text.contains("Mine"), "{}", listed.text);
    crm.patch(&path, json!({"name": "Renamed", "shared": true}))
        .await
        .ok();
    assert_eq!(
        names(
            crm.call(&cookie, "GET", "/rest/crm/views/company", None)
                .await
                .ok()
        ),
        ["Ours", "Renamed"]
    );
    let broken = json!({"name": "Broken", "definition": {"columns": ["nope"]}});
    crm.post("/rest/crm/views/company", broken)
        .await
        .fails(StatusCode::BAD_REQUEST);

    let layout = json!({"value": {"widgets": ["tasks"]}});
    crm.call(
        &crm.cookie,
        "PUT",
        "/rest/crm/preferences/dashboard",
        Some(layout.clone()),
    )
    .await
    .ok();
    assert_eq!(
        crm.get("/rest/crm/preferences/dashboard").await.ok(),
        layout
    );
    assert!(crm
        .call(&cookie, "GET", "/rest/crm/preferences/dashboard", None)
        .await
        .ok()["value"]
        .is_null());
}

#[tokio::test]
async fn dashboard_and_reports_count_real_records() {
    let crm = Crm::new().await;
    let empty = crm
        .get("/rest/crm/dashboard?timeZone=Europe/London")
        .await
        .ok();
    assert_eq!(
        (
            &empty["openDeals"],
            &empty["openTotals"],
            &empty["leads"]["new"]
        ),
        (&json!(0), &json!([]), &json!(0))
    );
    let now = chrono::Utc::now();
    let amount = |n: i64| json!({"amountMicros": n * 1_000_000, "currencyCode": "EUR"});
    let mut deals = Vec::new();
    for i in 1..=3 {
        deals.push(crm.create("opportunity", json!({"name": format!("D{i}"), "amount": amount(i * 100), "closeDate": now.to_rfc3339(), "ownerId": crm.member})).await);
    }
    for (deal, stage) in [(0, "Proposal"), (0, "Won"), (1, "Meeting"), (1, "Lost")] {
        crm.post(
            &format!("/rest/crm/opportunities/{}/move", deals[deal]),
            json!({"stageId": crm.stage(stage).await}),
        )
        .await
        .ok();
    }
    let lead = crm
        .create("lead", json!({"firstName": "L", "leadSource": "Web"}))
        .await;
    crm.post(&format!("/rest/crm/leads/{lead}/convert"), json!({}))
        .await
        .ok();
    crm.create("lead", json!({"firstName": "M", "leadSource": "Web"}))
        .await;
    let board = crm.get("/rest/crm/dashboard").await.ok();
    assert_eq!(
        (
            &board["openDeals"],
            &board["wonThisMonth"],
            &board["lostThisMonth"]
        ),
        (&json!(1), &json!(1), &json!(1))
    );
    assert_eq!(board["openTotals"][0]["amountMicros"], 300_000_000);
    assert_eq!(board["wonTotals"][0]["amountMicros"], 100_000_000);
    assert_eq!(
        (&board["leads"]["new"], &board["leads"]["converted"]),
        (&json!(2), &json!(1))
    );
    let (cookie, _) = crm.second_member().await;
    assert_eq!(
        crm.call(&cookie, "GET", "/rest/crm/dashboard?mine=true", None)
            .await
            .ok()["openDeals"],
        0
    );

    let report = |name: &str| {
        let (crm, path) = (&crm, format!("/rest/crm/reports/{name}"));
        async move { crm.get(&path).await.ok() }
    };
    let funnel = report("funnel").await;
    let reached: Vec<(String, i64)> = funnel["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().into(),
                s["reached"].as_i64().unwrap(),
            )
        })
        .collect();
    let expected = [
        ("New", 3),
        ("Screening", 2),
        ("Meeting", 2),
        ("Proposal", 1),
        ("Won", 1),
    ];
    assert_eq!(reached, expected.map(|(n, c)| (n.to_string(), c)));
    let month = now.format("%Y-%m").to_string();
    assert_eq!(
        report("revenue").await["months"][0],
        json!({"month": month, "currencyCode": "EUR", "amountMicros": 100_000_000, "weightedMicros": 100_000_000, "count": 1})
    );
    let forecast = report("forecast").await;
    assert_eq!(forecast["months"][0]["weightedMicros"], 30_000_000);
    let owners = report("owners").await;
    assert_eq!(
        (
            &owners["owners"][0]["won"],
            &owners["owners"][0]["lost"],
            &owners["owners"][0]["open"]
        ),
        (&json!(1), &json!(1), &json!(1))
    );
    assert_eq!(report("stages").await["stages"][0]["moves"], 2);
    assert_eq!(
        report("leads").await["sources"],
        json!([{"source": "Web", "count": 2, "converted": 1, "won": 0}])
    );
    assert_eq!(report("activities").await["members"], json!([]));
    crm.get("/rest/crm/reports/horoscope")
        .await
        .fails(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn data_quality_counts_match_their_lists() {
    let crm = Crm::new().await;
    crm.create("person", json!({"firstName": "NoMail"})).await;
    crm.create("company", json!({"name": "Bare"})).await;
    crm.create(
        "opportunity",
        json!({"name": "Bare deal", "closeDate": "2020-01-01"}),
    )
    .await;
    // Only the older API accepts an address like this.
    crm.post("/rest/people", json!({"name": {"firstName": "Bad", "lastName": ""}, "emails": {"primaryEmail": "not an email"}})).await.ok();
    let checks = crm.get("/rest/crm/data-quality").await.ok();
    let mut counts = std::collections::BTreeMap::new();
    for check in checks["checks"].as_array().unwrap() {
        let list = crm
            .post(
                &format!("/rest/crm/query/{}", check["object"].as_str().unwrap()),
                json!({"filter": check["filter"]}),
            )
            .await
            .ok();
        assert_eq!(list["total"], check["count"], "{}", check["key"]);
        counts.insert(
            check["key"].as_str().unwrap().to_string(),
            check["count"].as_i64().unwrap(),
        );
    }
    for (key, count) in [
        ("person-no-email", 1),
        ("person-bad-email", 1),
        ("person-no-company", 2),
        ("company-no-owner", 1),
        ("deal-no-amount", 1),
        ("deal-late", 1),
        ("deal-stale", 0),
        ("lead-stale", 0),
    ] {
        assert_eq!(counts[key], count, "{key}");
    }
}

#[tokio::test]
async fn duplicates_are_found_dismissed_and_merged() {
    let crm = Crm::new().await;
    let address = email("dup");
    let keep = crm
        .create("person", json!({"firstName": "Ada", "email": address}))
        .await;
    let other = crm.create("person", json!({"firstName": "Ada B", "email": address.to_uppercase(), "jobTitle": "CTO", "leadSource": "Web"})).await;
    let c1 = crm
        .create(
            "company",
            json!({"name": "Acme", "website": "https://www.acme.example/about"}),
        )
        .await;
    let c2 = crm.create("company", json!({"name": "Acme Inc", "website": "acme.example", "city": "Oslo", "industry": "Tools"})).await;
    let c3 = crm.create("company", json!({"name": "ACME"})).await;
    let deal = crm
        .create(
            "opportunity",
            json!({"name": "D", "companyId": c2, "pointOfContactId": other}),
        )
        .await;
    let note = crm.create("note", json!({"title": "N"})).await;
    crm.post(
        "/rest/noteTargets",
        json!({"noteId": note, "targetCompanyId": c2}),
    )
    .await
    .ok();
    crm.post(
        "/rest/crm/activities",
        json!({"kind": "CALL", "targets": [{"object": "person", "id": other}]}),
    )
    .await
    .ok();

    let pairs = crm.get("/rest/crm/duplicates/company").await.ok();
    let pairs: Vec<(String, String)> = pairs["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["reason"].as_str().unwrap().into(),
                p["records"][1]["id"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        [
            ("Same website".to_string(), c2.clone()),
            ("Same name".to_string(), c3.clone())
        ]
    );
    crm.post(
        "/rest/crm/duplicates/company/dismiss",
        json!({"ids": [c3, c1]}),
    )
    .await
    .ok();
    assert_eq!(
        crm.get("/rest/crm/duplicates/company").await.ok()["pairs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let hook = crm.hook(&["*"]).await;
    crm.post(
        "/rest/crm/duplicates/company/merge",
        json!({"keep": c1, "merge": [c2]}),
    )
    .await
    .ok();
    let c = crm.fields("company", &c1).await;
    assert_eq!(
        (&c["name"], &c["city"], &c["industry"]),
        (&json!("Acme"), &json!("Oslo"), &json!("Tools"))
    );
    assert_eq!(
        crm.fields("opportunity", &deal).await["companyId"],
        json!(c1)
    );
    assert!(kinds(&crm.timeline("company", &c1).await).contains(&"NOTE"));
    crm.post(
        "/rest/crm/duplicates/company/merge",
        json!({"keep": c1, "merge": [c2]}),
    )
    .await
    .fails(StatusCode::NOT_FOUND);

    let person_pairs = crm.get("/rest/crm/duplicates/person").await.ok();
    assert_eq!(person_pairs["pairs"][0]["reason"], "Same email");
    crm.post(
        "/rest/crm/duplicates/person/merge",
        json!({"keep": keep, "merge": [other]}),
    )
    .await
    .ok();
    let p = crm.fields("person", &keep).await;
    assert_eq!(
        (&p["firstName"], &p["jobTitle"], &p["leadSource"]),
        (&json!("Ada"), &json!("CTO"), &json!("Web"))
    );
    assert!(kinds(&crm.timeline("person", &keep).await).contains(&"CALL"));
    let events: Vec<String> = crm
        .deliveries(hook)
        .await
        .into_iter()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(
        events,
        [
            "company.updated",
            "company.soft_deleted",
            "person.updated",
            "person.soft_deleted"
        ]
    );
}

#[tokio::test]
async fn webhooks_carry_the_new_fields_and_nothing_the_hub_refuses() {
    let crm = Crm::new().await;
    let (all, named) = (
        crm.hook(&["*"]).await,
        crm.hook(&["activity.created", "lead.created"]).await,
    );
    let person = crm
        .create("person", json!({"firstName": "Ada", "leadSource": "Web"}))
        .await;
    let deal = crm.create("opportunity", json!({"name": "D"})).await;
    crm.post(
        &format!("/rest/crm/opportunities/{deal}/move"),
        json!({"stageId": crm.stage("Won").await}),
    )
    .await
    .ok();
    crm.patch(
        &format!("/rest/opportunities/{deal}"),
        json!({"name": "Old API"}),
    )
    .await
    .ok();
    crm.create("lead", json!({"firstName": "L"})).await;
    crm.post(
        "/rest/crm/activities",
        json!({"kind": "CALL", "targets": [{"object": "person", "id": person}]}),
    )
    .await
    .ok();
    crm.call(
        &crm.cookie,
        "DELETE",
        &format!("/rest/opportunities/{deal}?soft_delete=true"),
        None,
    )
    .await
    .ok();

    let events = crm.deliveries(all).await;
    // What `squid_crm_source.rs` in PyCustomerHub accepts.
    for (event, data) in &events {
        let (object, action) = event.split_once('.').unwrap();
        assert!(
            ["person", "company", "opportunity", "task", "note"].contains(&object),
            "{event}"
        );
        assert!(
            ["created", "updated", "deleted", "soft_deleted"].contains(&action),
            "{event}"
        );
        assert!(data["id"].is_string(), "{event}");
    }
    let names: Vec<&str> = events.iter().map(|(e, _)| e.as_str()).collect();
    assert_eq!(
        names,
        [
            "person.created",
            "opportunity.created",
            "opportunity.updated",
            "opportunity.updated",
            "opportunity.soft_deleted"
        ]
    );
    assert_eq!(events[0].1["leadSource"], "Web");
    assert_eq!(
        events[0].1["name"]["firstName"], "Ada",
        "existing keys are unchanged"
    );
    let moved = &events[2].1;
    assert_eq!(
        (&moved["stage"], &moved["stageName"], &moved["stageKind"]),
        (&json!("CUSTOMER"), &json!("Won"), &json!("WON"))
    );
    assert_eq!(
        (&moved["previousStageName"], &moved["probability"]),
        (&json!("New"), &json!(100))
    );
    assert_eq!(
        events[3].1["pipelineName"], "Sales pipeline",
        "the older API's events carry them too"
    );
    let events: Vec<String> = crm
        .deliveries(named)
        .await
        .into_iter()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(events, ["lead.created", "activity.created"]);
}

#[tokio::test]
async fn pyoutreach_mail_shows_on_the_contact() {
    let crm = Crm::new().await;
    let key = crm.api_key().await;
    let hook = crm.hook(&["*", "activity.created"]).await;
    let person = crm.create("person", json!({"firstName": "Ada"})).await;
    let events = crm.deliveries(hook).await.len();
    let (message, profile) = (Uuid::new_v4(), Uuid::new_v4());
    // Rows as PyReverseETL's webhook destination posts them.
    let event = |n: i32, name: &str, customer: &str, message: Uuid| {
        json!({"id": format!("{message}-{n}"), "event_id": format!("{message}-{n}"), "event_name": name,
               "occurred_at": format!("2026-02-01T10:0{n}:00Z"), "customer_id": customer, "message_id": message,
               "channel": "email", "template": "Welcome", "journey_id": null})
    };
    let send = |row: Value| {
        let (crm, key) = (&crm, key.clone());
        async move {
            crm.call(
                &key,
                "POST",
                "/rest/crm/ingest/pyoutreach/messages",
                Some(row),
            )
            .await
            .ok()
        }
    };
    // Direct mode: PyOutreach knows the person by their CRM id. The open
    // arrives before the send, and twice.
    assert_eq!(
        send(event(3, "message.opened", &person, message)).await["applied"],
        1
    );
    assert_eq!(
        send(event(3, "message.opened", &person, message)).await["duplicates"],
        1
    );
    send(json!([
        event(1, "message.sent", &person, message),
        event(2, "message.delivered", &person, message)
    ]))
    .await;
    assert_eq!(
        send(event(4, "journey.entered", &person, message)).await["ignored"],
        1
    );
    let items = crm.timeline("person", &person).await;
    let mail: Vec<&Value> = items.iter().filter(|i| i["kind"] == "EMAIL").collect();
    assert_eq!(mail.len(), 1);
    assert_eq!(
        (
            &mail[0]["source"],
            &mail[0]["title"],
            &mail[0]["actor"]["name"]
        ),
        (
            &json!("PYOUTREACH"),
            &json!("Welcome"),
            &json!("PyOutreach")
        )
    );
    assert_eq!(mail[0]["properties"]["status"], "opened");
    let verbs: Vec<&str> = mail[0]["properties"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["verb"].as_str().unwrap())
        .collect();
    assert_eq!(verbs, ["sent", "delivered", "opened"]);

    // Through the Hub: the id is a profile's, and is explained later.
    let second = Uuid::new_v4();
    assert_eq!(
        send(event(1, "message.sent", &profile.to_string(), second)).await["unmatched"],
        1
    );
    assert_eq!(crm.fields("person", &person).await["emailsSent"], 1);
    let link = json!({"records": [{"profile_id": profile, "crm_id": person}, {"profile_id": Uuid::new_v4(), "crm_id": Uuid::new_v4()}]});
    let linked = crm
        .call(
            &key,
            "POST",
            "/rest/crm/ingest/pyoutreach/people",
            Some(link),
        )
        .await
        .ok();
    assert_eq!(linked, json!({"linked": 1, "unknown": 1}));
    send(event(
        2,
        "message.unsubscribed",
        &profile.to_string(),
        second,
    ))
    .await;
    let f = crm.fields("person", &person).await;
    assert_eq!(
        (&f["emailsSent"], &f["emailsOpened"], &f["unsubscribed"]),
        (&json!(2), &json!(1), &json!(true))
    );
    // Sending is our doing; opening is contact.
    assert_eq!(
        f["lastActivityAt"].as_str().unwrap().get(..16),
        Some("2026-02-01T10:03")
    );
    let sent = json!({"filter": {"field": "lastEngagedAt", "operator": "isNotEmpty"}});
    assert_eq!(crm.titles("person", sent).await, ["Ada"]);
    // Nothing goes back out: PyOutreach would hear about its own mail.
    assert_eq!(crm.deliveries(hook).await.len(), events);
    crm.call(
        &key,
        "POST",
        "/rest/crm/ingest/pyoutreach/messages",
        Some(json!({"event_name": "message.sent"})),
    )
    .await
    .fails(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn privacy_requests_cover_leads_and_timelines() {
    let crm = Crm::new().await;
    let address = email("subject");
    let lead = crm
        .create(
            "lead",
            json!({"firstName": "Sub", "email": address, "phone": "+44 20 7946 0000"}),
        )
        .await;
    let note = crm
        .create("note", json!({"title": "About the subject"}))
        .await;
    crm.post(
        "/rest/crm/associations",
        json!({"from": {"object": "lead", "id": lead}, "to": {"object": "note", "id": note}}),
    )
    .await
    .ok();
    let person = crm
        .create("person", json!({"firstName": "Sub", "email": address}))
        .await;
    let company = crm.create("company", json!({"name": "Acme"})).await;
    crm.post("/rest/crm/activities", json!({"kind": "EMAIL", "body": format!("From {address}"), "targets": [{"object": "company", "id": company}, {"object": "person", "id": person}]}))
        .await
        .ok();
    let people = [person.parse::<Uuid>().unwrap()];
    let identifiers = [("email", address.as_str())];
    let leads = crm
        .db
        .dsr_find_leads(crm.workspace, &people, &identifiers)
        .await
        .unwrap();
    assert_eq!(leads, [lead.parse::<Uuid>().unwrap()]);
    let by_phone = crm
        .db
        .dsr_find_leads(crm.workspace, &[], &[("phone", "+442079460000")])
        .await
        .unwrap();
    assert_eq!(by_phone, leads);
    assert_eq!(
        crm.db
            .dsr_export_leads(crm.workspace, &leads)
            .await
            .unwrap()[0]["primary_email"],
        json!(address)
    );
    let export = crm.db.dsr_export(crm.workspace, &people).await.unwrap();
    assert!(export["activities"].to_string().contains(&address));

    crm.db
        .dsr_erase(crm.workspace, &people, &identifiers, "req")
        .await
        .unwrap();
    crm.get(&format!("/rest/crm/records/lead/{lead}"))
        .await
        .fails(StatusCode::NOT_FOUND);
    crm.get(&format!("/rest/crm/records/note/{note}"))
        .await
        .fails(StatusCode::NOT_FOUND);
    let left = crm.timeline("company", &company).await;
    assert!(
        !json!(left).to_string().contains(&address),
        "the shared email quoted them"
    );
    // Neither comes back, whichever door is tried.
    for object in ["lead", "person"] {
        crm.post(
            &format!("/rest/crm/records/{object}"),
            json!({"firstName": "Sub", "email": address}),
        )
        .await
        .fails(StatusCode::CONFLICT);
    }
    let csv = json!({"csv": format!("firstName,email\nSub,{address}\n")});
    assert_eq!(
        crm.post("/rest/crm/import/lead", csv).await.ok()["created"],
        0
    );
}

#[tokio::test]
async fn older_workspaces_are_upgraded_once_and_keep_their_lead_object() {
    let crm = Crm::new().await;
    let deal = crm.create("opportunity", json!({"name": "Old deal"})).await;
    // Put the workspace back to how release 0.4 left it, with its own `lead`.
    crm.sql(
        "DROP TABLE {s}.\"crm$form_submission\"; DROP TABLE {s}.lead;
         DROP TRIGGER \"crm$stage_sync\" ON {s}.opportunity; DROP TRIGGER \"crm$stage_log\" ON {s}.opportunity;
         DROP TRIGGER \"crm$activity_log\" ON {s}.opportunity;
         ALTER TABLE {s}.opportunity DROP COLUMN pipeline_id, DROP COLUMN pipeline_stage_id, DROP COLUMN stage_entered_at,
             DROP COLUMN closed_at, DROP COLUMN lost_reason;
         ALTER TABLE {s}.person DROP COLUMN lead_source, DROP COLUMN lifecycle_stage;
         ALTER TABLE {s}.company DROP COLUMN industry; ALTER TABLE {s}.task DROP COLUMN priority;
         DROP TABLE {s}.\"crm$stage_history\", {s}.\"crm$pipeline_stage\", {s}.\"crm$pipeline\", {s}.\"crm$external_person\",
             {s}.\"crm$association\", {s}.\"crm$activity_target\", {s}.\"crm$activity\" CASCADE;
         UPDATE {s}.opportunity SET stage = 'CUSTOMER';
         CREATE TABLE {s}.lead (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), name text, search_vector text, deleted_at timestamptz,
             created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), position float8 NOT NULL DEFAULT 0,
             created_by jsonb NOT NULL DEFAULT '{}', updated_by jsonb NOT NULL DEFAULT '{}');
         INSERT INTO {s}.lead (name) VALUES ('Theirs');",
    )
    .await;
    let pool = sqlx::PgPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    sqlx::query("UPDATE core.object_metadata SET is_system = false WHERE workspace_id = $1 AND name_singular = 'lead'")
        .bind(crm.workspace)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM core.workspace_migrations WHERE workspace_id = $1")
        .bind(crm.workspace)
        .execute(&pool)
        .await
        .unwrap();

    crm.db.migrate_workspaces().await.unwrap();
    crm.db.migrate_workspaces().await.unwrap();
    crm.db
        .ensure_standard_metadata(crm.workspace)
        .await
        .unwrap();
    assert_eq!(
        crm.fields("opportunity", &deal).await["stageId"],
        json!(crm.stage("Won").await)
    );
    assert!(
        crm.fields("opportunity", &deal).await["closedAt"].is_null(),
        "when it was won is unknown"
    );
    assert_eq!(
        crm.get("/rest/crm/reports/revenue").await.ok()["withoutDate"],
        1
    );
    assert_eq!(crm.get("/rest/crm/config").await.ok()["leads"], false);
    assert!(crm.get("/rest/crm/dashboard").await.ok()["leads"].is_null());
    let theirs = crm.get("/rest/leads").await.ok();
    assert!(theirs.to_string().contains("Theirs"), "{theirs}");
    crm.patch(
        &format!("/rest/opportunities/{deal}"),
        json!({"stage": "MEETING"}),
    )
    .await
    .ok();
    assert_eq!(
        kinds(&crm.timeline("opportunity", &deal).await),
        ["STAGE_CHANGED"]
    );
}

#[tokio::test]
async fn a_webhook_whose_last_attempt_fails_to_connect_ends_failed() {
    let crm = Crm::new().await;
    let hook = crm.hook(&["company.created"]).await; // 127.0.0.1:9: nothing listens
    crm.create("company", json!({"name": "Unreachable Ltd"}))
        .await;
    let pool = sqlx::PgPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    // Eight attempts with backoff take about 16 s; wait up to 30 s.
    let mut state = String::from("none");
    for _ in 0..120 {
        let row: Option<String> =
            sqlx::query_scalar("SELECT state FROM core.webhook_deliveries WHERE webhook_id = $1")
                .bind(hook)
                .fetch_optional(&pool)
                .await
                .unwrap();
        if let Some(s) = row {
            state = s;
            if state != "pending" {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert_eq!(
        state, "failed",
        "the final transport error must be recorded"
    );
}

// ----- rules, scores, forms and channels ---------------------------------------

fn is(field: &str, value: &str) -> Value {
    json!({"op": "and", "conditions": [{"field": field, "operator": "eq", "value": [value]}]})
}

#[tokio::test]
async fn rules_share_leads_out_and_say_what_they_did() {
    let crm = Crm::new().await;
    let (_, second) = crm.second_member().await;
    let rule = crm
        .rule(json!({
            "name": "Share web leads", "object": "lead", "trigger": {"type": "created"},
            "filter": is("leadSource", "Web"),
            "actions": [
                {"type": "assign", "members": [crm.member, second], "strategy": "roundRobin", "respondWithinMinutes": 30},
                {"type": "createTask", "title": "Call {record}", "dueInDays": 1, "priority": "HIGH"},
            ],
        }))
        .await;
    let mut owners = Vec::new();
    let mut leads = Vec::new();
    for name in ["Ann", "Bea", "Cat", "Dee"] {
        let lead = crm
            .create("lead", json!({"firstName": name, "leadSource": "Web"}))
            .await;
        crm.automate().await;
        let fields = crm.fields("lead", &lead).await;
        assert!(!fields["respondBy"].is_null(), "{fields}");
        assert_eq!(fields["responseOverdue"], false);
        owners.push(fields["ownerId"].as_str().unwrap().to_string());
        leads.push(lead);
    }
    assert_ne!(owners[0], owners[1]);
    assert_eq!(owners[..2], owners[2..], "they take turns");
    let other = crm
        .create("lead", json!({"firstName": "Eve", "leadSource": "Fair"}))
        .await;
    let owned = crm
        .create(
            "lead",
            json!({"firstName": "Fay", "leadSource": "Web", "ownerId": crm.member}),
        )
        .await;
    crm.automate().await;
    assert!(crm.fields("lead", &other).await["ownerId"].is_null());
    assert_eq!(
        crm.fields("lead", &owned).await["ownerId"],
        json!(crm.member)
    );

    let runs = crm.runs(&rule).await;
    assert_eq!(runs.len(), 5, "{runs:?}");
    assert!(runs.iter().all(|r| r["state"] == "succeeded"), "{runs:?}");
    assert_eq!(runs[4]["recordTitle"], "Ann");
    let task = runs[4]["results"][1]["taskId"].as_str().unwrap();
    let task = crm.fields("task", task).await;
    assert_eq!(task["title"], "Call Ann");
    assert_eq!(task["assigneeId"].as_str(), Some(owners[0].as_str()));
    // The timeline says that a rule did it, and which.
    let timeline = crm.timeline("lead", &leads[0]).await;
    let made = timeline.iter().find(|i| i["kind"] == "TASK").unwrap();
    assert_eq!(made["source"], "AUTOMATION", "{made}");
    let change = timeline
        .iter()
        .find(|i| i["kind"] == "RECORD_UPDATED")
        .unwrap();
    assert_eq!(change["source"], "AUTOMATION");
    assert_eq!(change["actor"]["name"], "Share web leads");
    assert!(
        change["properties"]["changes"].get("respond_by").is_none(),
        "{change}"
    );
}

#[tokio::test]
async fn the_least_loaded_member_is_next() {
    let crm = Crm::new().await;
    let (_, second) = crm.second_member().await;
    for _ in 0..2 {
        crm.create("lead", json!({"firstName": "Old", "ownerId": crm.member}))
            .await;
    }
    crm.rule(json!({
        "name": "Even out", "object": "lead", "trigger": {"type": "created"},
        "actions": [{"type": "assign", "members": [crm.member, second], "strategy": "leastLoaded"}],
    }))
    .await;
    let mut owners = Vec::new();
    for _ in 0..3 {
        let lead = crm.create("lead", json!({"firstName": "New"})).await;
        crm.automate().await;
        owners.push(crm.fields("lead", &lead).await["ownerId"].clone());
    }
    assert_eq!(owners[..2], [json!(second), json!(second)]);
}

#[tokio::test]
async fn late_leads_go_to_somebody_else() {
    let crm = Crm::new().await;
    let (_, second) = crm.second_member().await;
    let members = json!([crm.member, second]);
    crm.rule(json!({
        "name": "First", "object": "lead", "trigger": {"type": "created"},
        "actions": [{"type": "assign", "members": members, "strategy": "roundRobin", "respondWithinMinutes": 5}],
    }))
    .await;
    let late = crm
        .rule(json!({
            "name": "Too late", "object": "lead", "trigger": {"type": "responseOverdue"},
            "actions": [{"type": "assign", "members": members, "strategy": "roundRobin", "reassign": true, "respondWithinMinutes": 5}],
        }))
        .await;
    let answered = crm.create("lead", json!({"firstName": "Quick"})).await;
    let forgotten = crm.create("lead", json!({"firstName": "Slow"})).await;
    crm.automate().await;
    let before = crm.fields("lead", &forgotten).await["ownerId"].clone();
    // An incoming call is not an answer; an outgoing one is.
    for (lead, direction) in [(&answered, "outbound"), (&forgotten, "inbound")] {
        crm.post(
            "/rest/crm/activities",
            json!({"kind": "CALL", "properties": {"direction": direction}, "targets": [{"object": "lead", "id": lead}]}),
        )
        .await
        .ok();
    }
    assert!(!crm.fields("lead", &answered).await["firstResponseAt"].is_null());
    crm.sql("UPDATE {s}.lead SET respond_by = now() - interval '1 minute'")
        .await;
    assert_eq!(
        crm.fields("lead", &forgotten).await["responseOverdue"],
        true
    );
    crm.automate().await;
    let after = crm.fields("lead", &forgotten).await;
    assert_ne!(after["ownerId"], before);
    assert_eq!(after["responseMisses"], 1);
    assert_eq!(after["responseOverdue"], false, "with a new deadline");
    assert_eq!(crm.runs(&late).await.len(), 1);
    // Moving it on is an answer too.
    crm.patch(
        &format!("/rest/crm/records/lead/{forgotten}"),
        json!({"status": "CONTACTED"}),
    )
    .await
    .ok();
    assert!(!crm.fields("lead", &forgotten).await["firstResponseAt"].is_null());
}

#[tokio::test]
async fn rules_react_to_changes_stages_and_activities_without_looping() {
    let crm = Crm::new().await;
    // Two rules that would answer each other for ever.
    let ping = crm
        .rule(json!({
            "name": "Ping", "object": "company", "trigger": {"type": "updated", "fields": ["industry"]},
            "actions": [{"type": "updateFields", "values": {"country": "IN"}}],
        }))
        .await;
    let pong = crm
        .rule(json!({
            "name": "Pong", "object": "company", "trigger": {"type": "updated", "fields": ["country"]},
            "actions": [{"type": "updateFields", "values": {"industry": "Tea"}}],
        }))
        .await;
    let company = crm.create("company", json!({"name": "Acme"})).await;
    crm.automate().await;
    assert!(crm.runs(&ping).await.is_empty());
    crm.patch(
        &format!("/rest/crm/records/company/{company}"),
        json!({"industry": "Coffee"}),
    )
    .await
    .ok();
    crm.automate().await;
    assert_eq!(
        (crm.runs(&ping).await.len(), crm.runs(&pong).await.len()),
        (1, 1)
    );
    assert_eq!(crm.fields("company", &company).await["industry"], "Tea");

    let (meeting, won) = (crm.stage("Meeting").await, crm.stage("Won").await);
    let hook = crm.hook(&["opportunity.updated"]).await;
    crm.rule(json!({
        "name": "Follow up", "object": "opportunity", "trigger": {"type": "stageChanged", "stageId": meeting},
        "actions": [{"type": "createTask", "title": "Prepare {record}"}],
    }))
    .await;
    crm.rule(json!({
        "name": "Signed", "object": "opportunity", "trigger": {"type": "activityLogged", "kinds": ["MEETING"]},
        "actions": [{"type": "moveStage", "stageId": won}],
    }))
    .await;
    let deal = crm.create("opportunity", json!({"name": "Deal"})).await;
    crm.automate().await;
    assert!(!kinds(&crm.timeline("opportunity", &deal).await).contains(&"TASK"));
    crm.post(
        &format!("/rest/crm/opportunities/{deal}/move"),
        json!({"stageId": meeting}),
    )
    .await
    .ok();
    crm.automate().await;
    assert!(kinds(&crm.timeline("opportunity", &deal).await).contains(&"TASK"));
    crm.post(
        "/rest/crm/activities",
        json!({"kind": "MEETING", "targets": [{"object": "opportunity", "id": deal}]}),
    )
    .await
    .ok();
    let told = crm.deliveries(hook).await.len();
    crm.automate().await;
    assert_eq!(
        crm.fields("opportunity", &deal).await["stageId"],
        json!(won)
    );
    assert_eq!(
        crm.deliveries(hook).await.len(),
        told + 1,
        "webhooks hear of what rules do"
    );
}

#[tokio::test]
async fn scheduled_rules_take_each_record_once() {
    let crm = Crm::new().await;
    let rule = crm
        .rule(json!({
            "name": "Stuck", "object": "opportunity",
            "trigger": {"type": "schedule", "every": "day", "at": "09:00", "timeZone": "Asia/Kolkata"},
            "filter": {"op": "and", "conditions": [{"field": "name", "operator": "contains", "value": "Stuck"}]},
            "actions": [{"type": "createTask", "title": "Look at {record}"}],
        }))
        .await;
    crm.create("opportunity", json!({"name": "Stuck deal"}))
        .await;
    crm.create("opportunity", json!({"name": "Fine deal"}))
        .await;
    crm.automate().await;
    assert!(crm.runs(&rule).await.is_empty(), "not yet nine o'clock");
    for _ in 0..2 {
        crm.sql(&format!(
            "UPDATE core.automation_rules SET next_run_at = now() WHERE id = '{rule}'"
        ))
        .await;
        crm.automate().await;
    }
    let runs = crm.runs(&rule).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["recordTitle"], "Stuck deal");
    let next = crm.get(&format!("/rest/crm/automations/{rule}")).await.ok();
    assert!(
        next["nextRunAt"].as_str().unwrap().contains("03:30:00"),
        "nine in India: {next}"
    );
}

#[tokio::test]
async fn a_rule_that_cannot_work_is_refused_and_one_that_breaks_says_so() {
    let crm = Crm::new().await;
    let (member, second) = crm.second_member().await;
    let good = json!({"name": "R", "object": "lead", "trigger": {"type": "created"},
                      "actions": [{"type": "updateFields", "values": {"status": "CONTACTED"}}]});
    for (key, value) in [
        ("name", json!(" ")),
        ("object", json!("task")),
        ("object", json!("nothing")),
        ("trigger", json!({"type": "stageChanged"})),
        ("trigger", json!({"type": "schedule", "every": "hour"})),
        ("trigger", json!({"type": "updated", "fields": ["nothing"]})),
        ("filter", is("nothing", "x")),
        ("actions", json!([])),
        (
            "actions",
            json!([{"type": "updateFields", "values": {"status": "CONVERTED"}}]),
        ),
        (
            "actions",
            json!([{"type": "updateFields", "values": {"score": 100}}]),
        ),
        (
            "actions",
            json!([{"type": "assign", "members": [Uuid::new_v4()], "strategy": "roundRobin"}]),
        ),
        (
            "actions",
            json!([{"type": "moveStage", "stageId": Uuid::new_v4()}]),
        ),
        (
            "actions",
            json!([{"type": "sendWebhook", "webhookId": Uuid::new_v4()}]),
        ),
    ] {
        let mut rule = good.clone();
        rule[key] = value.clone();
        let reply = crm.post("/rest/crm/automations", rule).await;
        assert!(
            reply.status.is_client_error(),
            "{key} {value}: {}",
            reply.text
        );
    }
    crm.call(&member, "POST", "/rest/crm/automations", Some(good.clone()))
        .await
        .fails(StatusCode::FORBIDDEN);
    crm.call(&member, "GET", "/rest/crm/automations", None)
        .await
        .fails(StatusCode::FORBIDDEN);

    // A member who leaves is skipped; without any left the run fails.
    let rule = crm
        .rule(json!({"name": "Theirs", "object": "lead", "trigger": {"type": "created"},
                     "actions": [{"type": "assign", "members": [second], "strategy": "roundRobin"}]}))
        .await;
    crm.sql(&format!(
        "DELETE FROM core.workspace_members WHERE id = '{second}'"
    ))
    .await;
    crm.create("lead", json!({"firstName": "Ann"})).await;
    crm.automate().await;
    let runs = crm.runs(&rule).await;
    assert_eq!(runs[0]["state"], "failed", "{runs:?}");
    assert!(runs[0]["lastError"].as_str().unwrap().contains("members"));
    // Another workspace sees none of it.
    let other = Crm::new().await;
    other
        .get(&format!("/rest/crm/automations/{rule}"))
        .await
        .fails(StatusCode::NOT_FOUND);
    assert!(other.runs(&rule).await.is_empty());
}

#[tokio::test]
async fn a_rule_sends_the_record_to_the_webhook_it_names() {
    let crm = Crm::new().await;
    let named = crm.hook(&["note.created"]).await;
    let everything = crm.hook(&["*"]).await;
    crm.rule(json!({
        "name": "Tell them", "object": "lead", "trigger": {"type": "created"},
        "actions": [{"type": "sendWebhook", "webhookId": named}],
    }))
    .await;
    let lead = crm.create("lead", json!({"firstName": "Ann"})).await;
    crm.automate().await;
    let pool = sqlx::PgPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let job: Uuid = sqlx::query_scalar(
        "SELECT id FROM core.jobs WHERE workspace_id = $1 AND kind = 'automation.webhook'",
    )
    .bind(crm.workspace)
    .fetch_one(&pool)
    .await
    .unwrap();
    crm.graphql(
        "mutation($id: UUID!) { runJob(id: $id) { state } }",
        json!({"id": job}),
    )
    .await;
    let sent = crm.deliveries(named).await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "automation.triggered");
    assert_eq!(sent[0].1["record"]["firstName"], "Ann");
    assert_eq!(sent[0].1["id"], json!(lead));
    assert!(
        crm.deliveries(everything).await.is_empty(),
        "PyCustomerHub refuses events it does not know"
    );
}

#[tokio::test]
async fn scores_add_up_and_explain_themselves() {
    let crm = Crm::new().await;
    let india = crm
        .create("lead", json!({"firstName": "Ann", "country": "India"}))
        .await;
    let other = crm
        .create("lead", json!({"firstName": "Bea", "country": "Peru"}))
        .await;
    assert!(crm.fields("lead", &india).await["score"].is_null());
    let rules = json!({"rules": [
        {"name": "In India", "points": 60, "filter": {"field": "country", "operator": "contains", "value": "India"}},
        {"name": "Spoke to us", "points": 70, "filter": {"field": "lastActivityAt", "operator": "inLastDays", "value": 7}},
        {"name": "Peru", "points": -20, "filter": {"field": "country", "operator": "contains", "value": "Peru"}},
    ]});
    let saved = crm.put("/rest/crm/lead-scoring", rules).await.ok();
    assert_eq!(saved["changed"], 2, "{saved}");
    assert_eq!(crm.fields("lead", &india).await["score"], 60);
    assert_eq!(
        crm.fields("lead", &other).await["score"],
        0,
        "never below 0"
    );
    // A rule can wait for a score.
    crm.rule(json!({
        "name": "Hot", "object": "lead", "trigger": {"type": "updated", "fields": ["score"]},
        "filter": {"field": "score", "operator": "gte", "value": 90},
        "actions": [{"type": "updateFields", "values": {"status": "QUALIFIED"}}],
    }))
    .await;
    crm.post(
        "/rest/crm/activities",
        json!({"kind": "CALL", "targets": [{"object": "lead", "id": india}]}),
    )
    .await
    .ok();
    crm.automate().await;
    let fields = crm.fields("lead", &india).await;
    assert_eq!(
        (&fields["score"], &fields["status"]),
        (&json!(100), &json!("QUALIFIED"))
    );
    let why = crm
        .get(&format!("/rest/crm/leads/{india}/score"))
        .await
        .ok();
    assert_eq!(
        why["reasons"],
        json!([{"name": "In India", "points": 60}, {"name": "Spoke to us", "points": 70}])
    );
    assert_eq!(
        crm.titles(
            "lead",
            json!({"sort": [{"field": "score", "descending": true}]})
        )
        .await,
        ["Ann", "Bea"]
    );
    crm.put(
        "/rest/crm/lead-scoring",
        json!({"rules": [{"name": "Loop", "points": 1, "filter": {"field": "score", "operator": "gte", "value": 1}}]}),
    )
    .await
    .fails(StatusCode::BAD_REQUEST);
    crm.put("/rest/crm/lead-scoring", json!({"rules": []}))
        .await
        .ok();
    assert!(crm.fields("lead", &india).await["score"].is_null());
}

fn contact_form() -> Value {
    json!({
        "name": "Contact", "title": "Talk to us", "successMessage": "We will call you",
        "fields": [{"key": "firstName", "label": "Name"}, {"key": "email", "label": "Email", "required": true},
                   {"key": "description", "label": "Message"}],
        "consentText": "Send me news by email", "consentPurposes": ["marketing_email"],
        "privacyUrl": "https://acme.example/privacy", "leadSource": "Website",
    })
}

/// Open a form as a visitor would, some seconds ago.
async fn open_form(crm: &Crm, form: &str) -> String {
    let page = crm
        .public("GET", &format!("/public/forms/{form}"), None)
        .await
        .ok();
    tokio::time::sleep(std::time::Duration::from_millis(3000)).await;
    page["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_web_form_makes_a_lead_and_keeps_what_was_agreed() {
    let crm = Crm::new().await;
    let form = crm.post("/rest/crm/forms", contact_form()).await.ok()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/public/forms/{form}");
    let hook = crm.hook(&["lead.created", "form.submitted"]).await;
    let page = crm.public("GET", &path, None).await.ok();
    assert_eq!(page["title"], "Talk to us");
    assert!(page.get("leadSource").is_none(), "that is for us: {page}");
    let address = email("visitor");
    let answers = json!({"firstName": "Vi", "email": address, "description": "Call me", "status": "QUALIFIED", "ownerId": crm.member});
    let send = |token: &str, consent: bool, extra: Value| {
        let mut body = json!({"token": token, "answers": answers, "consent": consent,
                              "pageUrl": "https://acme.example/contact?email=secret@x.example"});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    };
    crm.public(
        "POST",
        &path,
        Some(send(page["token"].as_str().unwrap(), true, json!({}))),
    )
    .await
    .fails(StatusCode::BAD_REQUEST);

    let token = open_form(&crm, &form).await;
    let sent = crm
        .public("POST", &path, Some(send(&token, true, json!({}))))
        .await
        .ok();
    assert_eq!(sent, json!({"message": "We will call you"}));
    crm.public("POST", &path, Some(send(&token, true, json!({}))))
        .await
        .fails(StatusCode::CONFLICT);
    let found = crm.post("/rest/crm/query/lead", json!({})).await.ok();
    assert_eq!(found["total"], 1);
    let lead = found["records"][0]["id"].as_str().unwrap().to_string();
    let fields = crm.fields("lead", &lead).await;
    assert_eq!(fields["leadSource"], "Website");
    assert_eq!(fields["status"], "NEW");
    assert!(fields["ownerId"].is_null());

    // Somebody else's address changes nothing, and does not say it is known.
    let second = open_form(&crm, &form).await;
    let mut again = send(&second, false, json!({}));
    again["answers"]["firstName"] = json!("Mallory");
    assert_eq!(crm.public("POST", &path, Some(again)).await.ok(), sent);
    assert_eq!(crm.fields("lead", &lead).await["firstName"], "Vi");
    assert_eq!(
        crm.post("/rest/crm/query/lead", json!({})).await.ok()["total"],
        1
    );
    // A program fills in what people do not see.
    crm.public("POST", &path, Some(send("x", true, json!({"fax": "1"}))))
        .await
        .ok();
    let timeline = crm.timeline("lead", &lead).await;
    assert_eq!(
        kinds(&timeline).iter().filter(|k| **k == "EVENT").count(),
        2
    );
    assert!(!json!(timeline).to_string().contains("secret@x.example"));

    let consents = crm
        .get(&format!("/rest/crm/consents/lead/{lead}"))
        .await
        .ok();
    let given: Vec<bool> = consents["consents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["given"].as_bool().unwrap())
        .collect();
    assert_eq!(given, [false, true]);
    assert_eq!(consents["consents"][1]["text"], "Send me news by email");
    let told = crm.deliveries(hook).await;
    assert_eq!(told.len(), 3, "{told:?}");
    let form_event = told.iter().find(|t| t.0 == "form.submitted").unwrap();
    assert_eq!(
        form_event.1["consent"]["purposes"],
        json!(["marketing_email"])
    );
    assert!(!form_event.1.to_string().contains(&address));

    // Turned off, it is gone.
    let mut off = contact_form();
    off["enabled"] = json!(false);
    crm.put(&format!("/rest/crm/forms/{form}"), off).await.ok();
    crm.public("GET", &path, None)
        .await
        .fails(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn calls_are_logged_on_whoever_has_the_number() {
    let crm = Crm::new().await;
    let made = crm
        .post(
            "/rest/crm/channels",
            json!({"name": "Phone", "kind": "CALL", "createLeads": true,
                   "mapping": {"externalId": "CallSid", "direction": "Direction", "from": "From", "to": "To",
                               "status": "CallStatus", "duration": "CallDuration", "agentEmail": "agent"}}),
        )
        .await
        .ok();
    let id = made["channel"]["id"].as_str().unwrap().to_string();
    let token = made["token"].as_str().unwrap().to_string();
    let path = format!("/hooks/channels/{id}?token={token}");
    let person = crm
        .create(
            "person",
            json!({"firstName": "Pat", "phone": "098123 45678"}),
        )
        .await;
    let ringing = json!({"CallSid": "CA1", "Direction": "outbound-dial", "From": "+14155550100", "To": "+919812345678", "CallStatus": "ringing"});
    crm.public(
        "POST",
        &format!("/hooks/channels/{id}?token=wrong"),
        Some(ringing.clone()),
    )
    .await
    .fails(StatusCode::UNAUTHORIZED);
    let mut done = ringing.clone();
    done["CallStatus"] = json!("completed");
    done["CallDuration"] = json!("42");
    // The end of the call overtakes its start.
    for report in [done, ringing] {
        let reply = crm.public("POST", &path, Some(report)).await.ok();
        assert_eq!(reply["matched"], 1, "{reply}");
    }
    let timeline = crm.timeline("person", &person).await;
    let calls: Vec<&Value> = timeline.iter().filter(|i| i["kind"] == "CALL").collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["title"], "Outgoing call");
    assert_eq!(calls[0]["properties"]["status"], "completed");
    assert_eq!(calls[0]["properties"]["durationSeconds"], 42);

    // An unknown caller becomes one lead, however often they call.
    for sid in ["CA2", "CA3"] {
        crm.public("POST", &path, Some(json!({"CallSid": sid, "Direction": "inbound", "From": "+442079460958", "To": "+14155550100"})))
            .await
            .ok();
    }
    let leads = crm.post("/rest/crm/query/lead", json!({})).await.ok();
    assert_eq!(leads["total"], 1);
    assert_eq!(leads["records"][0]["title"], "+442079460958");
    // Somebody we called ourselves does not.
    let unknown = crm
        .public("POST", &path, Some(json!({"CallSid": "CA4", "Direction": "outbound-api", "From": "+14155550100", "To": "+33142685300"})))
        .await
        .ok();
    assert_eq!(unknown, json!({"matched": 0, "leadCreated": null}));
    crm.public("POST", &path, Some(json!({"Direction": "inbound"})))
        .await
        .fails(StatusCode::BAD_REQUEST);
    let listed = crm.get("/rest/crm/channels").await.ok()["channels"][0].clone();
    assert_eq!(
        (&listed["received"], &listed["unmatched"]),
        (&json!(6), &json!(1))
    );
    assert!(listed["lastError"].as_str().unwrap().contains("externalId"));
    assert!(!listed.to_string().contains(&token));
    let rotated = crm
        .post(&format!("/rest/crm/channels/{id}/token"), json!({}))
        .await
        .ok();
    assert_ne!(rotated["token"], json!(token));
    crm.public("POST", &path, Some(json!({})))
        .await
        .fails(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn restricted_and_erased_leads_are_left_alone() {
    let crm = Crm::new().await;
    crm.put(
        "/rest/crm/lead-scoring",
        json!({"rules": [{"name": "Named", "points": 50, "filter": {"field": "firstName", "operator": "isNotEmpty"}}]}),
    )
    .await
    .ok();
    let rule = crm
        .rule(json!({
            "name": "Touch", "object": "lead", "trigger": {"type": "updated", "fields": ["jobTitle"]},
            "actions": [{"type": "updateFields", "values": {"status": "CONTACTED"}}],
        }))
        .await;
    let address = email("subject");
    let lead = crm
        .create(
            "lead",
            json!({"firstName": "Sub", "email": address, "phone": "+44 20 7946 0123"}),
        )
        .await;
    crm.automate().await;
    let id: Uuid = lead.parse().unwrap();
    assert_eq!(crm.fields("lead", &lead).await["score"], 50);
    let scores = crm.db.dsr_lead_scores(crm.workspace, &[id]).await.unwrap();
    assert_eq!(scores[0]["reasons"][0]["name"], "Named");

    crm.db
        .dsr_restrict(crm.workspace, &[id], &["all".into()], "req-1")
        .await
        .unwrap();
    assert!(crm.fields("lead", &lead).await["score"].is_null());
    crm.patch(
        &format!("/rest/crm/records/lead/{lead}"),
        json!({"jobTitle": "Head"}),
    )
    .await
    .ok();
    crm.automate().await;
    let fields = crm.fields("lead", &lead).await;
    assert!(fields["score"].is_null());
    assert_eq!(fields["status"], "NEW");
    assert!(crm.runs(&rule).await.is_empty());
    // Correcting a person corrects the lead.
    let fix = json!({"job_title": "Director"});
    crm.db
        .dsr_rectify(crm.workspace, &[], &[id], fix.as_object().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(crm.fields("lead", &lead).await["jobTitle"], "Director");
    // Converting does not lift the restriction.
    let converted = crm
        .post(&format!("/rest/crm/leads/{lead}/convert"), json!({}))
        .await
        .ok();
    let person: Uuid = converted["personId"].as_str().unwrap().parse().unwrap();
    assert!(crm
        .db
        .restricted_person_ids(crm.workspace)
        .await
        .unwrap()
        .contains(&person));

    // A call that names them by number goes with them, wherever it is.
    let channel = crm
        .post(
            "/rest/crm/channels",
            json!({"name": "Phone", "kind": "CALL", "createLeads": true, "mapping": {"externalId": "id", "from": "from", "to": "to"}}),
        )
        .await
        .ok();
    let path = format!(
        "/hooks/channels/{}?token={}",
        channel["channel"]["id"].as_str().unwrap(),
        channel["token"].as_str().unwrap()
    );
    let twin = crm
        .create(
            "person",
            json!({"firstName": "Twin", "phone": "+442079460123"}),
        )
        .await;
    let call = |id: &str| json!({"id": id, "from": "+442079460123", "to": "+14155550100"});
    crm.public("POST", &path, Some(call("1"))).await.ok();
    assert!(kinds(&crm.timeline("person", &twin).await).contains(&"CALL"));
    crm.db
        .dsr_erase(crm.workspace, &[person], &[("email", &address)], "req-2")
        .await
        .unwrap();
    crm.get(&format!("/rest/crm/records/lead/{lead}"))
        .await
        .fails(StatusCode::NOT_FOUND);
    assert!(!kinds(&crm.timeline("person", &twin).await).contains(&"CALL"));
    // Calling again does not bring them back.
    crm.delete(&format!("/rest/crm/records/person/{twin}?permanent=true"))
        .await;
    let reply = crm.public("POST", &path, Some(call("2"))).await.ok();
    assert!(reply["leadCreated"].is_null(), "{reply}");
}

#[tokio::test]
async fn a_restored_backup_does_not_bring_leads_back() {
    let crm = Crm::new().await;
    let address = email("gone");
    crm.db
        .dsr_erase(crm.workspace, &[], &[("email", &address)], "req")
        .await
        .unwrap();
    crm.sql(&format!(
        "INSERT INTO {{s}}.lead (primary_email, created_by, updated_by) VALUES ('{address}', '{{}}', '{{}}')"
    ))
    .await;
    crm.db.replay_erasures(&[]).await.unwrap();
    assert_eq!(
        crm.post("/rest/crm/query/lead", json!({})).await.ok()["total"],
        0
    );
}

#[tokio::test]
async fn release_0_4_workspaces_gain_scores_forms_and_deadlines() {
    let crm = Crm::new().await;
    crm.create("lead", json!({"firstName": "Old"})).await;
    crm.sql(&format!(
        "DROP TRIGGER \"crm$automation\" ON {{s}}.\"crm$activity_target\";
         DROP TRIGGER \"crm$first_response\" ON {{s}}.\"crm$activity_target\";
         DROP TRIGGER \"crm$first_response\" ON {{s}}.lead;
         DROP TABLE {{s}}.\"crm$form_submission\";
         DROP INDEX {{s}}.\"crm$person_phone_idx\"; DROP INDEX {{s}}.\"crm$lead_phone_idx\"; DROP INDEX {{s}}.\"crm$lead_owner_idx\";
         ALTER TABLE {{s}}.lead DROP COLUMN score, DROP COLUMN score_reasons, DROP COLUMN assigned_at, DROP COLUMN respond_by,
             DROP COLUMN first_response_at, DROP COLUMN response_missed_at, DROP COLUMN response_misses;
         DROP INDEX {{s}}.\"crm$company_list_idx\";
         DELETE FROM core.workspace_migrations WHERE version >= 12 AND workspace_id = '{}'",
        crm.workspace
    ))
    .await;
    crm.db.migrate_workspaces().await.unwrap();
    crm.db.migrate_workspaces().await.unwrap();
    crm.put(
        "/rest/crm/lead-scoring",
        json!({"rules": [{"name": "Any", "points": 5, "filter": {"field": "firstName", "operator": "isNotEmpty"}}]}),
    )
    .await
    .ok();
    let leads = crm
        .post("/rest/crm/query/lead", json!({"columns": ["score"]}))
        .await
        .ok();
    assert_eq!(leads["records"][0]["score"], 5, "{leads}");
    crm.post("/rest/crm/forms", contact_form()).await.ok();
    let index: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(format!(
            "{}.\"crm$company_list_idx\"",
            Db::workspace_schema_name(crm.workspace)
        ))
        .fetch_one(&crm.db.pool)
        .await
        .unwrap();
    assert!(index);
}

#[tokio::test]
async fn servers_can_create_the_same_workspace_at_once() {
    let crm = Crm::new().await;
    for _ in 0..5 {
        let subdomain = format!("w{}", Uuid::new_v4().simple());
        let workspace = crm.db.create_workspace("Shared", &subdomain).await.unwrap();
        let create = || crm.db.create_workspace_schema(workspace.id);
        let (a, b, c) = tokio::join!(create(), create(), create());
        for result in [a, b, c] {
            result.unwrap();
        }
    }
}

// ----- lists ----------------------------------------------------------------------

fn names(list: &Value, object: &str) -> Vec<String> {
    list["data"][object]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["name"].as_str().unwrap_or("-").to_string())
        .collect()
}

#[tokio::test]
async fn lists_reach_every_record_past_ten_thousand() {
    let crm = Crm::new().await;
    crm.sql(
        "INSERT INTO {s}.company (name, created_by, updated_by)
         SELECT 'C' || lpad(n::text, 6, '0'), '{}', '{}' FROM generate_series(1, 10050) n",
    )
    .await;
    let last = crm.get("/rest/companies?limit=20&offset=10040").await.ok();
    assert_eq!(last["totalCount"], 10_050);
    assert_eq!(names(&last, "companies").len(), 10);
    assert_eq!(names(&last, "companies")[9], "C010050");
    assert_eq!(last["pageInfo"]["hasNextPage"], false);
    let found = crm
        .get("/rest/companies?filter=name[eq]:C010050")
        .await
        .ok();
    assert_eq!(found["totalCount"], 1);
    let found = crm
        .post(
            "/graphql",
            json!({"query": "{ company(filter: {name: {eq: \"C010050\"}}) { name } }"}),
        )
        .await
        .ok();
    assert_eq!(found["data"]["company"]["name"], "C010050");
}

#[tokio::test]
async fn lists_filter_order_and_page_in_the_database() {
    let crm = Crm::new().await;
    crm.sql(
        "INSERT INTO {s}.company (name, annual_revenue, created_by, updated_by) VALUES
            ('b', '{\"amountMicros\": 2}', '{}', '{}'), ('B', '{\"amountMicros\": \"x\"}', '{}', '{}'),
            ('a_c', '{\"amountMicros\": 10}', '{}', '{}'), ('abc', '{}', '{}', '{}'),
            (NULL, '{\"amountMicros\": null}', '{}', '{}')",
    )
    .await;
    let list = |query: &'static str| {
        let crm = &crm;
        async move { crm.get(&format!("/rest/companies?{query}")).await.ok() }
    };
    // By code point, whatever the database's collation.
    let all = list("order_by=name[AscNullsLast]").await;
    assert_eq!(names(&all, "companies"), ["B", "a_c", "abc", "b", "-"]);
    let all = list("order_by=annualRevenue[DescNullsLast],name[AscNullsFirst]").await;
    assert_eq!(names(&all, "companies"), ["a_c", "b", "-", "B", "abc"]);
    // An empty field is not equal to anything, so `neq` and `not` include it.
    for filter in ["name[neq]:b", "not(name[eq]:b)"] {
        let found = crm
            .get(&format!("/rest/companies?filter={filter}"))
            .await
            .ok();
        assert_eq!(found["totalCount"], 4, "{filter}");
    }
    for (filter, count) in [
        ("name[is]:NULL", 1),
        ("name[like]:a_c", 2),
        ("name[contains]:_", 1),
        ("name[ilike]:B", 2),
        ("annualRevenue[gt]:2", 1),
        ("annualRevenue[gt]:two", 0),
        ("id[eq]:not-an-id", 0),
        ("name[unknown]:b", 0),
        (
            "or(name[eq]:b,and(name[startsWith]:a,name[endsWith]:bc))",
            2,
        ),
    ] {
        let found = crm
            .get(&format!("/rest/companies?filter={filter}"))
            .await
            .ok();
        assert_eq!(found["totalCount"], count, "{filter}");
    }

    // The total stays that of the whole list on a page behind a cursor.
    let first = list("order_by=name[AscNullsLast]&limit=2").await;
    let after = first["pageInfo"]["endCursor"].as_str().unwrap();
    let next = crm
        .get(&format!(
            "/rest/companies?order_by=name[AscNullsLast]&limit=2&offset=3&starting_after={}",
            after.replace('+', "%2B").replace('=', "%3D")
        ))
        .await
        .ok();
    assert_eq!(names(&next, "companies"), ["abc", "b"]);
    assert_eq!(next["totalCount"], 5);
    assert_eq!(next["pageInfo"]["hasNextPage"], true);
    assert_eq!(next["pageInfo"]["hasPreviousPage"], true);
}

#[tokio::test]
async fn lists_follow_relations() {
    let crm = Crm::new().await;
    let zed = crm.create("company", json!({"name": "Zed"})).await;
    let acme = crm.create("company", json!({"name": "Acme"})).await;
    for (name, company) in [("one", Some(&zed)), ("two", Some(&acme)), ("three", None)] {
        crm.create("opportunity", json!({"name": name, "companyId": company}))
            .await;
    }
    let list = crm
        .get("/rest/opportunities?order_by=company.name[AscNullsLast]")
        .await
        .ok();
    assert_eq!(names(&list, "opportunities"), ["two", "one", "three"]);
    // Only records that have a company can fail to match one.
    let query = "query($f: OpportunityFilterInput) {
        opportunities(filter: $f) { totalCount edges { node { name } } } }";
    let filter = json!({"company": {"not": {"name": {"eq": "Acme"}}}});
    let found = crm
        .post(
            "/graphql",
            json!({"query": query, "variables": {"f": filter}}),
        )
        .await
        .ok();
    assert_eq!(found["data"]["opportunities"]["totalCount"], 1, "{found}");
    assert_eq!(
        found["data"]["opportunities"]["edges"][0]["node"]["name"],
        "one"
    );
}

#[tokio::test]
async fn reading_a_ready_workspace_writes_nothing_and_waits_for_no_writer() {
    let crm = Crm::new().await;
    let url = std::env::var("TEST_DATABASE_URL").unwrap();
    let separator = if url.contains('?') { '&' } else { '?' };
    let read_only = Db::connect(
        &format!("{url}{separator}options[default_transaction_read_only]=on"),
        1,
    )
    .await
    .unwrap();

    let writer = sqlx::PgPool::connect(&url).await.unwrap();
    let mut open = writer.begin().await.unwrap();
    let schema = Db::workspace_schema_name(crm.workspace);
    for table in ["company", "opportunity", "task", "note"] {
        let name = if ["task", "note"].contains(&table) {
            "title"
        } else {
            "name"
        };
        sqlx::query(&format!(
            "INSERT INTO {schema}.{table} ({name}, created_by, updated_by) VALUES ('new', '{{}}', '{{}}')"
        ))
        .execute(&mut *open)
        .await
        .unwrap();
    }
    let query = squid_crm_db::listing::ListQuery {
        limit: 20,
        ..Default::default()
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        read_only
            .ensure_standard_metadata(crm.workspace)
            .await
            .unwrap();
        assert_eq!(read_only.list_roles(crm.workspace).await.unwrap().len(), 3);
        let companies = read_only.companies_page(crm.workspace, &query).await;
        assert_eq!(companies.unwrap().total, 0);
        read_only
            .opportunities_page(crm.workspace, &query)
            .await
            .unwrap();
        read_only.tasks_page(crm.workspace, &query).await.unwrap();
        read_only.notes_page(crm.workspace, &query).await.unwrap();
        read_only
            .task_targets_page(crm.workspace, &query)
            .await
            .unwrap();
        read_only
            .note_targets_page(crm.workspace, &query)
            .await
            .unwrap();
    })
    .await
    .expect("a list waited for an open write");
    open.rollback().await.unwrap();
}

#[tokio::test]
async fn seeding_still_fills_in_what_is_missing() {
    let crm = Crm::new().await;
    let role_of = |id: Uuid| {
        let db = crm.db.clone();
        async move {
            let role: Option<Uuid> =
                sqlx::query_scalar("SELECT role_id FROM core.api_keys WHERE id = $1")
                    .bind(id)
                    .fetch_one(&db.pool)
                    .await
                    .unwrap();
            role
        }
    };
    let expires = chrono::Utc::now() + chrono::Duration::days(1);
    let key = crm
        .db
        .create_api_key(crm.workspace, None, "new", Role::Member, expires)
        .await
        .unwrap();
    assert_eq!(role_of(key.id).await, None);
    let roles = crm.db.list_roles(crm.workspace).await.unwrap();
    let member = roles.iter().find(|role| role.label == "Member").unwrap();
    assert_eq!(role_of(key.id).await, Some(member.id));

    let count = "SELECT count(*) FROM core.view_fields WHERE workspace_id = $1";
    let fields = || async {
        let count: i64 = sqlx::query_scalar(count)
            .bind(crm.workspace)
            .fetch_one(&crm.db.pool)
            .await
            .unwrap();
        count
    };
    let seeded = fields().await;
    for statement in [
        "DELETE FROM core.view_fields WHERE id = (SELECT id FROM core.view_fields WHERE workspace_id = $1 LIMIT 1)",
        "DELETE FROM core.object_metadata WHERE workspace_id = $1 AND name_singular = 'task'",
        "DELETE FROM core.role_permission_flags WHERE id = (SELECT id FROM core.role_permission_flags WHERE workspace_id = $1 LIMIT 1)",
    ] {
        sqlx::query(statement)
            .bind(crm.workspace)
            .execute(&crm.db.pool)
            .await
            .unwrap();
    }
    let flags = |roles: &[squid_crm_core::RoleRecord]| -> usize {
        roles.iter().map(|role| role.permission_flags.len()).sum()
    };
    crm.db
        .ensure_standard_metadata(crm.workspace)
        .await
        .unwrap();
    assert_eq!(fields().await, seeded);
    let after = crm.db.list_roles(crm.workspace).await.unwrap();
    assert_eq!(flags(&after), flags(&roles));
}

// ----- exports --------------------------------------------------------------------

fn ids_in(csv: &str) -> Vec<&str> {
    let mut lines = csv.lines();
    assert!(lines.next().unwrap().starts_with("id,"), "a header");
    lines.map(|line| line.split(',').next().unwrap()).collect()
}

#[tokio::test]
async fn exports_hold_every_record_past_ten_thousand() {
    const ALL: usize = 10_050;
    let crm = Crm::new().await;
    for (table, column) in [
        ("person", "name_first"),
        ("company", "name"),
        ("opportunity", "name"),
        ("task", "title"),
        ("note", "title"),
    ] {
        crm.sql(&format!(
            "INSERT INTO {{s}}.{table} ({column}, created_by, updated_by)
             SELECT 'R' || lpad(n::text, 6, '0'), '{{}}', '{{}}' FROM generate_series(1, {ALL}) n;
             INSERT INTO {{s}}.{table} ({column}, created_by, updated_by, deleted_at)
             VALUES ('Gone', '{{}}', '{{}}', now())"
        ))
        .await;
    }
    let check = |what: &str, csv: &str| {
        let ids = ids_in(csv);
        assert_eq!(ids.len(), ALL, "{what}");
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ALL, "{what} repeats a record");
        assert!(csv.contains("R000001") && csv.contains("R010050"), "{what}");
        assert!(!csv.contains("Gone"), "{what} holds a deleted record");
    };
    for resource in ["people", "companies", "opportunities", "tasks", "notes"] {
        let export = crm.get(&format!("/rest/{resource}/export")).await;
        assert_eq!(export.status, StatusCode::OK);
        check(resource, &export.text);
    }

    let export = crm
        .post(
            "/rest/crm/export/company",
            json!({"columns": ["name"], "sort": [{"field": "name", "descending": true}], "limit": 5, "offset": 5}),
        )
        .await;
    assert_eq!(export.status, StatusCode::OK, "{}", export.text);
    check("crm export", &export.text);
    let names: Vec<&str> = export
        .text
        .lines()
        .skip(1)
        .map(|line| line.split(',').nth(1).unwrap())
        .collect();
    assert!(names.windows(2).all(|pair| pair[0] > pair[1]), "in order");

    let audience = crm
        .post(
            "/api/v1/audiences",
            json!({"name": "All", "filter": {"FirstName": {"StartsWith": "R"}}}),
        )
        .await;
    let audience = audience.ok()["id"].as_str().unwrap().to_string();
    let restricted: Uuid = ids_in(&crm.get("/rest/people/export").await.text)[0]
        .parse()
        .unwrap();
    crm.db
        .dsr_restrict(crm.workspace, &[restricted], &["all".to_string()], "req")
        .await
        .unwrap();
    for format in ["csv", "json", "jsonl"] {
        let made = crm
            .post(
                &format!("/api/v1/audiences/{audience}/exports"),
                json!({"format": format}),
            )
            .await
            .ok();
        assert_eq!(made["row_count"], ALL as i64 - 1, "{format}");
        assert_eq!(made["restricted_excluded"], 1, "{format}");
        let id = made["id"].as_str().unwrap();
        let file = crm
            .get(&format!("/api/v1/audiences/{audience}/exports/{id}"))
            .await;
        assert!(!file.text.contains(&restricted.to_string()), "{format}");
        let count = match format {
            "csv" => ids_in(&file.text).len(),
            _ => {
                let content = file.ok()["content"].as_str().unwrap().to_string();
                if format == "json" {
                    let people: Vec<Value> = serde_json::from_str(&content).unwrap();
                    people.len()
                } else {
                    content
                        .lines()
                        .filter(|line| serde_json::from_str::<Value>(line).is_ok())
                        .count()
                }
            }
        };
        assert_eq!(count, ALL - 1, "{format}");
    }
}

#[tokio::test]
async fn exports_of_nothing_still_check_their_columns() {
    let crm = Crm::new().await;
    let export = crm
        .post("/rest/crm/export/company", json!({"columns": ["name"]}))
        .await;
    assert_eq!(
        (export.status, export.text.as_str()),
        (StatusCode::OK, "id,name")
    );
    let export = crm
        .post("/rest/crm/export/company", json!({"columns": ["nope"]}))
        .await;
    assert_eq!(export.status, StatusCode::BAD_REQUEST);
}

// ----- groupBy --------------------------------------------------------------------

#[tokio::test]
async fn groups_count_every_record_past_ten_thousand() {
    let crm = Crm::new().await;
    // The last 50 sort after the first 10,000 in every list.
    for (table, column, rest) in [
        ("person", "name_first", "created_at"),
        ("company", "name", "created_at"),
        ("opportunity", "name", "created_at"),
        ("task", "title", "position"),
        ("note", "title", "position"),
    ] {
        let rest_value = if rest == "position" {
            "n"
        } else {
            "now() + n * interval '1 ms'"
        };
        crm.sql(&format!(
            "INSERT INTO {{s}}.{table} ({column}, {rest}, created_by, updated_by)
             SELECT CASE WHEN n > 10000 THEN 'z' ELSE 'a' END, {rest_value}, '{{}}', '{{}}'
               FROM generate_series(1, 10050) n"
        ))
        .await;
    }
    for (resource, field, by) in [
        ("people", "name.firstName", r#"{"name":{"firstName":true}}"#),
        ("companies", "name", r#"{"name":true}"#),
        ("opportunities", "name", r#"{"name":true}"#),
        ("tasks", "title", r#"{"title":true}"#),
        ("notes", "title", r#"{"title":true}"#),
    ] {
        let path = |more: &str| {
            let by = by
                .replace('{', "%7B")
                .replace('}', "%7D")
                .replace('"', "%22");
            format!(
                "/rest/{resource}/groupBy?group_by=%5B{by}%5D&aggregate=%5B%22countNotEmptyId%22%5D{more}"
            )
        };
        let groups = crm.get(&path("")).await.ok();
        assert_eq!(
            groups[0]["countNotEmptyId"], "10000",
            "{resource}: {groups}"
        );
        assert_eq!(groups[1]["countNotEmptyId"], "50", "{resource}: {groups}");
        let only = crm.get(&path(&format!("&filter={field}[eq]:z"))).await.ok();
        assert_eq!(only.as_array().unwrap().len(), 1, "{resource}");
        assert_eq!(only[0]["countNotEmptyId"], "50", "{resource}");
    }
}

// ----- the assistant --------------------------------------------------------------

/// A stand-in for a provider: gives `reply` and keeps what it was asked.
async fn provider(reply: Value) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    let server = Router::new().fallback(move |body: axum::body::Bytes| {
        seen.lock()
            .unwrap()
            .push(serde_json::from_slice(&body).unwrap());
        let reply = reply.clone();
        async move { axum::Json(reply) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    (address, asked)
}

impl Crm {
    fn assisted_by(&mut self, provider: AiProvider, base_url: String) {
        let mut config = (*self.state.config).clone();
        config.ai = Some(AiConfig {
            provider,
            api_key: Some("key".into()),
            model: "test-model".into(),
            base_url,
        });
        self.state.config = std::sync::Arc::new(config);
        self.app = app(self.state.clone());
    }
}

#[tokio::test]
async fn the_assistant_sees_no_contact_details_and_nobody_restricted() {
    let mut crm = Crm::new().await;
    let address = email("subject");
    let lead = crm
        .create(
            "lead",
            json!({"firstName": "Ann", "email": address, "phone": "+442079460777", "ownerId": crm.member,
                   "description": format!("Write to {address} or call 020 7946 0777")}),
        )
        .await;
    let path = format!("/rest/crm/assist/record/lead/{lead}");
    assert!(crm.get("/rest/crm/config").await.ok()["assist"].is_null());
    crm.post(&path, json!({}))
        .await
        .fails(StatusCode::NOT_FOUND);

    let answer =
        json!({"summary": "Ann asked for a call.", "nextStep": "Call Ann.", "suggestions": []});
    let (url, asked) = provider(json!({
        "stop_reason": "end_turn",
        "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": answer.to_string()}],
    }))
    .await;
    crm.assisted_by(AiProvider::Anthropic, url);
    let reply = crm.post(&path, json!({})).await.ok();
    assert_eq!(reply["nextStep"], "Call Ann.");
    let sent = asked.lock().unwrap()[0].to_string();
    assert!(sent.contains("Ann") && sent.contains("[email]"), "{sent}");
    for secret in [address.as_str(), "7946", "owner-"] {
        assert!(!sent.contains(secret), "{secret} was sent: {sent}");
    }
    let config = crm.get("/rest/crm/config").await.ok();
    assert_eq!(config["assist"]["host"], "127.0.0.1");

    // A deal of a restricted person is as closed as the person.
    let person = crm.create("person", json!({"firstName": "Bea"})).await;
    let deal = crm
        .create(
            "opportunity",
            json!({"name": "Deal", "pointOfContactId": person}),
        )
        .await;
    crm.db
        .dsr_restrict(
            crm.workspace,
            &[person.parse().unwrap(), lead.parse().unwrap()],
            &["all".into()],
            "req",
        )
        .await
        .unwrap();
    for (object, id) in [("lead", &lead), ("person", &person), ("opportunity", &deal)] {
        crm.post(&format!("/rest/crm/assist/record/{object}/{id}"), json!({}))
            .await
            .fails(StatusCode::CONFLICT);
    }
    assert_eq!(asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_assistant_drafts_only_filters_that_work() {
    let mut crm = Crm::new().await;
    crm.create("lead", json!({"firstName": "Ann", "country": "India"}))
        .await;
    crm.create("lead", json!({"firstName": "Bea", "country": "Peru"}))
        .await;
    let choice = |answer: Value| json!({"choices": [{"message": {"content": answer.to_string()}}]});
    let (url, asked) = provider(choice(json!({"op": "and", "unclear": "", "conditions": [
        {"field": "country", "operator": "contains", "values": ["India"]},
        {"field": "createdAt", "operator": "inLastDays", "values": ["30"]},
        {"field": "status", "operator": "in", "values": ["NEW"]}]})))
    .await;
    crm.assisted_by(AiProvider::OpenAiCompatible, url);
    let drafted = crm
        .post(
            "/rest/crm/assist/filter/lead",
            json!({"text": "new leads from India this month"}),
        )
        .await
        .ok();
    assert_eq!(drafted["total"], 1);
    assert_eq!(
        crm.titles("lead", json!({"filter": drafted["filter"]}))
            .await,
        ["Ann"]
    );
    assert!(!asked.lock().unwrap()[0].to_string().contains("Peru"));
    for conditions in [
        json!([]),
        json!([{"field": "nothing", "operator": "eq", "values": ["1"]}]),
        json!([{"field": "country", "operator": "drop", "values": ["1"]}]),
    ] {
        let (url, _) = provider(choice(
            json!({"op": "and", "unclear": "no such field", "conditions": conditions}),
        ))
        .await;
        crm.assisted_by(AiProvider::OpenAiCompatible, url);
        let message = crm
            .post("/rest/crm/assist/filter/lead", json!({"text": "x"}))
            .await
            .fails(StatusCode::BAD_REQUEST);
        assert!(message.contains("no such field"), "{message}");
    }
    let (url, _) = provider(json!({"error": {"type": "overloaded"}})).await;
    crm.assisted_by(AiProvider::Anthropic, url);
    crm.post("/rest/crm/assist/filter/lead", json!({"text": "x"}))
        .await
        .fails(StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn voxora_calls_are_contact_only_if_real_and_answered() {
    let crm = Crm::new().await;
    let key = crm.api_key().await;
    let send = |row: Value| {
        let (crm, key) = (&crm, key.clone());
        async move {
            crm.call(&key, "POST", "/rest/crm/ingest/voxora/calls", Some(row))
                .await
        }
    };
    let address = email("called");
    let lead = crm
        .create("lead", json!({"firstName": "Ada", "email": address}))
        .await;
    // As Voxora-Studio's `write_call_activity` builds it, plus the record.
    let call = |id: &str, status: &str, disposition: &str, simulated: bool| {
        json!({"callId": id, "leadId": lead, "status": status, "disposition": disposition,
               "startedAt": "2026-12-01T10:00:00.123456+00:00", "endedAt": "2026-12-01T10:01:35+00:00",
               "durationMs": 95000, "direction": "outbound", "campaignId": "camp-1", "simulated": simulated,
               "transcript": "my secret"})
    };
    let calls = || async {
        let items = crm.timeline("lead", &lead).await;
        items
            .into_iter()
            .filter(|i| i["kind"] == "CALL")
            .collect::<Vec<_>>()
    };
    let contacted = || async { !crm.fields("lead", &lead).await["firstResponseAt"].is_null() };

    // A practice call never happened.
    let reply = send(call("c0", "completed", "answered", true)).await.ok();
    assert_eq!(
        reply,
        json!({"applied": 0, "updated": 0, "unmatched": 0, "ignored": 1})
    );
    assert!(calls().await.is_empty());

    // Nobody picked up: on the timeline, but the lead still waits.
    let mut unanswered = call("c1", "no_answer", "no_answer", false);
    unanswered["durationMs"] = json!(0);
    assert_eq!(send(unanswered).await.ok()["applied"], 1);
    assert_eq!(calls().await.len(), 1);
    assert!(!contacted().await);

    let answered = call("c2", "completed", "answered", false);
    assert_eq!(send(answered.clone()).await.ok()["applied"], 1);
    assert_eq!(send(json!([answered])).await.ok()["updated"], 1);
    assert!(contacted().await);
    let found = calls().await;
    assert_eq!(found.len(), 2);
    let last = found
        .iter()
        .find(|c| c["properties"]["callId"] == "c2")
        .unwrap();
    assert_eq!(last["source"], "VOXORA");
    assert_eq!(last["properties"]["durationSeconds"], 95);
    assert!(!last.to_string().contains("secret"));

    for wrong in [
        json!({"callId": "c3", "status": "completed"}),
        json!({"callId": "c3", "status": "completed", "leadId": lead, "personId": lead}),
        json!({"callId": "c3", "status": "completed", "leadId": lead, "startedAt": "noon"}),
        json!({"callId": "", "status": "completed", "leadId": lead}),
    ] {
        send(wrong).await.fails(StatusCode::BAD_REQUEST);
    }

    // After conversion the lead's id still finds them; after erasure nothing does.
    let converted = crm
        .post(&format!("/rest/crm/leads/{lead}/convert"), json!({}))
        .await
        .ok();
    let person = converted["personId"].as_str().unwrap().to_string();
    let later = call("c4", "completed", "escalated", false);
    assert_eq!(send(later).await.ok()["applied"], 1);
    let on_person = crm.timeline("person", &person).await;
    assert!(on_person.iter().any(|i| i["properties"]["callId"] == "c4"));
    crm.db
        .dsr_erase(
            crm.workspace,
            &[person.parse().unwrap()],
            &[("email", &address)],
            "req-v",
        )
        .await
        .unwrap();
    let reply = send(json!({"callId": "c5", "personId": person, "status": "completed"}))
        .await
        .ok();
    assert_eq!(reply["unmatched"], 1);
    let left: i64 = sqlx::query_scalar(&format!(
        "SELECT count(*) FROM {}.\"crm$activity\" WHERE source = 'VOXORA'",
        Db::workspace_schema_name(crm.workspace)
    ))
    .fetch_one(&crm.db.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}
