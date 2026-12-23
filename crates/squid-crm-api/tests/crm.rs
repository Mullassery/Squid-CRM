//! CRM workspace tests: timeline, leads, pipelines, views, reports, imports
//! and what other systems are sent. Needs `TEST_DATABASE_URL` like
//! `integration.rs`.

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use squid_crm_api::{app, AppState};
use squid_crm_core::{Config, Role};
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
        "DROP TABLE {s}.lead;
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
