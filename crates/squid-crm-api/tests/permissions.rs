//! Who may do what: every GraphQL operation against restricted roles, role and
//! API-key administration, invitations, and one workspace against another on
//! every API surface. Needs `TEST_DATABASE_URL` like `integration.rs`.

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use squid_crm_api::{app, AppState};
use squid_crm_core::Config;
use squid_crm_db::Db;
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "super-secret-password";
const NOBODY: &str = "00000000-0000-4000-8000-000000000000";

struct World {
    app: Router,
    db: Db,
    state: AppState,
}

/// A signed-in person: their cookie, workspace, membership and address.
#[derive(Clone)]
struct Seat {
    cookie: String,
    workspace: Uuid,
    member: String,
    email: String,
}

struct Reply {
    status: StatusCode,
    body: Value,
    text: String,
    cookie: Option<String>,
}

impl Reply {
    #[track_caller]
    fn ok(self) -> Value {
        assert!(self.status.is_success(), "{}: {}", self.status, self.text);
        assert!(self.body["errors"].is_null(), "{}", self.text);
        self.body
    }
    /// The refusal, whether REST or GraphQL reported it.
    fn code(&self) -> String {
        match self.body["errors"][0]["extensions"]["code"].as_str() {
            Some(code) => code.to_string(),
            None if self.status.is_success() => "OK".into(),
            None => self.status.as_str().to_string(),
        }
    }
}

fn email(tag: &str) -> String {
    format!("{tag}-{}@example.com", Uuid::new_v4().simple())
}

impl World {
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
        Self {
            app: app(state.clone()),
            db,
            state,
        }
    }

    async fn call(&self, credential: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        let request = match credential {
            "" => request,
            key if key.starts_with("Bearer ") => request.header(header::AUTHORIZATION, key),
            cookie => request.header(header::COOKIE, cookie),
        };
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let response = self
            .app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string());
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            text,
            cookie,
        }
    }

    async fn gql(&self, credential: &str, query: &str, variables: Value) -> Reply {
        self.call(
            credential,
            "POST",
            "/graphql",
            Some(json!({"query": query, "variables": variables})),
        )
        .await
    }

    async fn owner(&self) -> Seat {
        let email = email("owner");
        let reply = self
            .call(
                "",
                "POST",
                "/auth/signup",
                Some(json!({"email": email, "password": PASSWORD, "workspaceName": "Acme"})),
            )
            .await;
        let cookie = reply.cookie.clone().unwrap();
        let workspace = reply.ok()["workspace"]["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        self.db.ensure_standard_metadata(workspace).await.unwrap();
        let member = self.member_id(&cookie, &email).await;
        Seat {
            cookie,
            workspace,
            member,
            email,
        }
    }

    async fn member_id(&self, cookie: &str, email: &str) -> String {
        let members = self
            .gql(
                cookie,
                "{ workspaceMembers { edges { node { id userEmail } } } }",
                json!({}),
            )
            .await
            .ok();
        members["data"]["workspaceMembers"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["node"]["userEmail"] == email)
            .unwrap()["node"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn role(&self, seat: &Seat, label: &str) -> String {
        let roles = self
            .gql(&seat.cookie, "{ getRoles { id label } }", json!({}))
            .await
            .ok();
        roles["data"]["getRoles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["label"] == label)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// A role of its own with exactly these rights: read, update, archive, destroy.
    async fn custom_role(&self, owner: &Seat, label: &str, rights: [bool; 4]) -> String {
        self.gql(
            &owner.cookie,
            "mutation($i: CreateRoleInput!) { createOneRole(createRoleInput: $i) { id } }",
            json!({"i": {"label": label, "canReadAllObjectRecords": rights[0],
                "canUpdateAllObjectRecords": rights[1], "canSoftDeleteAllObjectRecords": rights[2],
                "canDestroyAllObjectRecords": rights[3]}}),
        )
        .await
        .ok()["data"]["createOneRole"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// A second person in the owner's workspace.
    async fn colleague(&self, owner: &Seat, role: &str) -> Seat {
        let email = email("colleague");
        let user = self.db.create_user(&email, "x").await.unwrap();
        self.db
            .add_workspace_member(owner.workspace, user.id, squid_crm_core::Role::Member)
            .await
            .unwrap();
        let (_, token, _) = self
            .state
            .issue_session(user.id, owner.workspace)
            .await
            .unwrap();
        let cookie = format!("{}={token}", owner.cookie.split('=').next().unwrap());
        let member = self.member_id(&owner.cookie, &email).await;
        self.set_role(&owner.cookie, &member, role).await.ok();
        Seat {
            cookie,
            workspace: owner.workspace,
            member,
            email,
        }
    }

    async fn set_role(&self, by: &str, member: &str, role: &str) -> Reply {
        self.gql(
            by,
            "mutation($m: UUID!, $r: UUID!) { updateWorkspaceMemberRole(workspaceMemberId: $m, roleId: $r) { id } }",
            json!({"m": member, "r": role}),
        )
        .await
    }

    async fn create(&self, seat: &Seat, object: &str, values: Value) -> String {
        self.call(
            &seat.cookie,
            "POST",
            &format!("/rest/crm/records/{object}"),
            Some(values),
        )
        .await
        .ok()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn api_key(&self, by: &str, role: &str) -> Reply {
        self.gql(
            by,
            "mutation($i: CreateApiKeyInput!) { createApiKey(input: $i) { id } }",
            json!({"i": {"name": "key", "expiresAt": "2035-01-01T00:00:00Z", "roleId": role}}),
        )
        .await
    }

    async fn api_token(&self, by: &str, key: &str) -> Reply {
        self.gql(
            by,
            "mutation($id: UUID!) { generateApiKeyToken(apiKeyId: $id, expiresAt: \"2035-01-01T00:00:00Z\") { token } }",
            json!({"id": key}),
        )
        .await
    }
}

/// Every GraphQL operation on records, by the right it needs.
fn record_operations(person: &str, task: &str, target: &str) -> Vec<(&'static str, String)> {
    let some = format!("filter: {{ id: {{ eq: \"{person}\" }} }}");
    let link = format!("filter: {{ id: {{ eq: \"{target}\" }} }}");
    let new_link = format!("{{ taskId: \"{task}\", targetPersonId: \"{person}\" }}");
    let new_note_link = format!("{{ noteId: \"{NOBODY}\", targetPersonId: \"{person}\" }}");
    let mut all = vec![
        ("read", "{ search(searchInput: \"Ada\", limit: 5) { edges { node { label } } } }".to_string()),
        ("read", "{ people { totalCount } }".into()),
        ("read", "{ companies { totalCount } }".into()),
        ("read", "{ opportunities { totalCount } }".into()),
        ("read", "{ tasks { totalCount } }".into()),
        ("read", "{ notes { totalCount } }".into()),
        ("read", "{ taskTargets { totalCount } }".into()),
        ("read", "{ noteTargets { totalCount } }".into()),
        ("read", format!("{{ task(filter: {{ id: {{ eq: \"{task}\" }} }}) {{ id }} }}")),
        ("read", format!("{{ note(filter: {{ id: {{ eq: \"{NOBODY}\" }} }}) {{ id }} }}")),
        ("read", format!("{{ taskTarget(filter: {{ id: {{ eq: \"{target}\" }} }}) {{ id }} }}")),
        ("read", format!("{{ noteTarget(filter: {{ id: {{ eq: \"{NOBODY}\" }} }}) {{ id }} }}")),
        ("update", "mutation { createPeople(data: [{ name: { firstName: \"Eve\", lastName: \"X\" } }]) { id } }".into()),
        ("update", format!("mutation {{ updatePeople(data: {{ jobTitle: \"Owned\" }}, {some}) {{ id }} }}")),
        ("update", format!("mutation {{ restorePeople({some}) {{ id }} }}")),
        ("archive", format!("mutation {{ deletePeople({some}) {{ id }} }}")),
        ("destroy", format!("mutation {{ destroyPeople({some}) {{ id }} }}")),
        ("update", format!("mutation {{ createTaskTargets(data: [{new_link}]) {{ id }} }}")),
        ("update", format!("mutation {{ updateTaskTargets(data: {{ targetPersonId: \"{person}\" }}, {link}) {{ id }} }}")),
        ("update", format!("mutation {{ restoreTaskTargets({link}) {{ id }} }}")),
        ("archive", format!("mutation {{ deleteTaskTargets({link}) {{ id }} }}")),
        ("destroy", format!("mutation {{ destroyTaskTargets({link}) {{ id }} }}")),
        ("destroy", format!("mutation {{ destroyTaskTarget(id: \"{target}\") {{ id }} }}")),
        ("update", format!("mutation {{ createNoteTargets(data: [{new_note_link}]) {{ id }} }}")),
        ("update", format!("mutation {{ updateNoteTargets(data: {{ targetPersonId: \"{person}\" }}, {link}) {{ id }} }}")),
        ("archive", format!("mutation {{ deleteNoteTargets({link}) {{ id }} }}")),
        ("destroy", format!("mutation {{ destroyNoteTargets({link}) {{ id }} }}")),
        ("destroy", format!("mutation {{ destroyNoteTarget(id: \"{target}\") {{ id }} }}")),
    ];
    for name in ["Person", "Company", "Opportunity", "Task", "Note"] {
        all.push((
            "archive",
            format!("mutation {{ delete{name}(id: \"{NOBODY}\") {{ id }} }}"),
        ));
        all.push((
            "destroy",
            format!("mutation {{ destroy{name}(id: \"{NOBODY}\") {{ id }} }}"),
        ));
        all.push((
            "update",
            format!("mutation {{ restore{name}(id: \"{NOBODY}\") {{ id }} }}"),
        ));
    }
    all
}

#[tokio::test]
async fn graphql_records_respect_every_right_of_a_role() {
    let world = World::new().await;
    let owner = world.owner().await;
    let person = world
        .create(&owner, "person", json!({"firstName": "Ada"}))
        .await;
    let task = world
        .gql(
            &owner.cookie,
            "mutation { createTask(data: { title: \"Call\" }) { id } }",
            json!({}),
        )
        .await
        .ok()["data"]["createTask"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let target = world
        .gql(
            &owner.cookie,
            "mutation($t: UUID!, $p: UUID!) { createTaskTarget(data: { taskId: $t, targetPersonId: $p }) { id } }",
            json!({"t": task, "p": person}),
        )
        .await
        .ok()["data"]["createTaskTarget"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let rights = ["read", "update", "archive", "destroy"];
    let mut wrong = Vec::new();
    for (index, missing) in rights.iter().enumerate() {
        let mut granted = [true; 4];
        granted[index] = false;
        let role = world
            .custom_role(&owner, &format!("No {missing}"), granted)
            .await;
        let seat = world.colleague(&owner, &role).await;
        for (needs, query) in record_operations(&person, &task, &target) {
            // Only the refusals: what is allowed would change the records.
            if needs == *missing {
                let code = world.gql(&seat.cookie, &query, json!({})).await.code();
                if code != "FORBIDDEN" {
                    wrong.push(format!("without {missing}: {code}: {query}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "allowed or misreported:\n{}",
        wrong.join("\n")
    );

    // Each operation is real: the owner is never refused, and each query parses.
    for (_, query) in record_operations(&person, &task, &target) {
        let reply = world.gql(&owner.cookie, &query, json!({})).await;
        assert!(
            reply.body["errors"].is_null()
                || reply.body["errors"][0]["extensions"]["code"].is_string(),
            "{query}: {}",
            reply.text
        );
        assert_ne!(reply.code(), "FORBIDDEN", "{query}");
    }
}

#[tokio::test]
async fn members_cannot_reach_keys_secrets_or_the_data_model() {
    let world = World::new().await;
    let owner = world.owner().await;
    let (admin_role, member_role) = (
        world.role(&owner, "Admin").await,
        world.role(&owner, "Member").await,
    );
    let member = world.colleague(&owner, &member_role).await;
    let key = world.api_key(&owner.cookie, &admin_role).await.ok()["data"]["createApiKey"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    world
        .gql(
            &owner.cookie,
            "mutation($i: CreateWebhookInput!) { createWebhook(input: $i) { id } }",
            json!({"i": {"targetUrl": "https://example.com/hook", "operations": ["*"], "secret": "signing-secret"}}),
        )
        .await
        .ok();

    // Taking over an administrator's key would make the member one.
    assert_eq!(
        world.api_token(&member.cookie, &key).await.code(),
        "FORBIDDEN"
    );
    assert_eq!(
        world.api_key(&member.cookie, &admin_role).await.code(),
        "FORBIDDEN"
    );
    for query in [
        format!("mutation {{ revokeApiKey(input: {{ id: \"{key}\" }}) {{ id }} }}"),
        "{ apiKeys { id } }".into(),
        format!("{{ apiKey(input: {{ id: \"{key}\" }}) {{ id }} }}"),
        "{ webhooks { id secret } }".into(),
        format!("{{ webhook(id: \"{NOBODY}\") {{ secret }} }}"),
        format!("mutation {{ deleteOneIndex(input: {{ id: \"{NOBODY}\" }}) {{ id }} }}"),
        format!("mutation {{ createOneIndex(input: {{ index: {{ objectMetadataId: \"{NOBODY}\", fields: [{{ fieldMetadataId: \"{NOBODY}\" }}] }} }}) {{ id }} }}"),
        "mutation { createOneRole(createRoleInput: { label: \"Mine\" }) { id } }".into(),
    ] {
        let reply = world.gql(&member.cookie, &query, json!({})).await;
        assert_eq!(reply.code(), "FORBIDDEN", "{query}: {}", reply.text);
    }
}

#[tokio::test]
async fn nobody_can_raise_their_own_role() {
    let world = World::new().await;
    let owner = world.owner().await;
    let (owner_role, admin_role, member_role) = (
        world.role(&owner, "Owner").await,
        world.role(&owner, "Admin").await,
        world.role(&owner, "Member").await,
    );
    let admin = world.colleague(&owner, &admin_role).await;
    let member = world.colleague(&owner, &member_role).await;
    let set = |by: &Seat, who: &Seat, role: &str| {
        let (by, who, role) = (by.cookie.clone(), who.member.clone(), role.to_string());
        let world = &world;
        async move { world.set_role(&by, &who, &role).await.code() }
    };
    assert_eq!(set(&member, &member, &admin_role).await, "FORBIDDEN");
    assert_eq!(set(&admin, &admin, &owner_role).await, "FORBIDDEN");
    assert_eq!(set(&admin, &owner, &member_role).await, "FORBIDDEN");
    assert_eq!(
        world.api_key(&admin.cookie, &owner_role).await.code(),
        "FORBIDDEN"
    );
    // An owner's key is out of an administrator's reach too.
    let key = world.api_key(&owner.cookie, &owner_role).await.ok()["data"]["createApiKey"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        world.api_token(&admin.cookie, &key).await.code(),
        "FORBIDDEN"
    );
    // A role that does not exist is an error, not the caller's own role.
    assert_eq!(
        world.api_key(&owner.cookie, NOBODY).await.code(),
        "NOT_FOUND"
    );

    // A workspace keeps an owner, also when two leave at once.
    assert_eq!(set(&owner, &owner, &admin_role).await, "CONFLICT");
    assert_eq!(set(&owner, &admin, &owner_role).await, "OK");
    let (a, b) = tokio::join!(
        set(&owner, &owner, &member_role),
        set(&admin, &admin, &member_role)
    );
    let mut both = [a, b];
    both.sort();
    assert_eq!(both, ["CONFLICT", "OK"]);
}

#[tokio::test]
async fn a_role_in_use_cannot_be_deleted() {
    let world = World::new().await;
    let owner = world.owner().await;
    let role = world
        .custom_role(&owner, "Reader", [true, false, false, false])
        .await;
    let reader = world.colleague(&owner, &role).await;
    let delete = "mutation($r: UUID!) { deleteOneRole(roleId: $r) }";
    // Its holders would fall back to Member, which may change records.
    let refused = world.gql(&owner.cookie, delete, json!({"r": role})).await;
    assert_eq!(refused.code(), "CONFLICT", "{}", refused.text);
    let create = json!({"firstName": "Eve"});
    let reply = world
        .call(
            &reader.cookie,
            "POST",
            "/rest/crm/records/person",
            Some(create),
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);

    let member = world.role(&owner, "Member").await;
    world
        .set_role(&owner.cookie, &reader.member, &member)
        .await
        .ok();
    world
        .gql(&owner.cookie, delete, json!({"r": role}))
        .await
        .ok();
}

#[tokio::test]
async fn people_are_invited_join_once_and_can_leave() {
    let world = World::new().await;
    let (owner, other) = (world.owner().await, world.owner().await);
    let (owner_role, admin_role, member_role) = (
        world.role(&owner, "Owner").await,
        world.role(&owner, "Admin").await,
        world.role(&owner, "Member").await,
    );
    let member = world.colleague(&owner, &member_role).await;
    let admin = world.colleague(&owner, &admin_role).await;
    let address = email("invited");
    let invite = |by: &Seat, email: &str, role: &str| {
        let (by, body) = (by.cookie.clone(), json!({"email": email, "roleId": role}));
        let world = &world;
        async move {
            world
                .call(&by, "POST", "/rest/crm/invitations", Some(body))
                .await
        }
    };
    let post = |path: &'static str, body: Value| {
        let world = &world;
        async move { world.call("", "POST", path, Some(body)).await }
    };

    assert_eq!(invite(&member, &address, &member_role).await.code(), "403");
    assert_eq!(invite(&admin, &address, &owner_role).await.code(), "403");
    assert_eq!(invite(&other, &address, &member_role).await.code(), "404");
    assert_eq!(
        invite(&owner, &member.email, &member_role).await.code(),
        "409"
    );
    let token = |reply: Value| {
        let link = reply["link"].as_str().unwrap().to_string();
        link.split_once("/invite#").unwrap().1.to_string()
    };
    let first = token(invite(&owner, &address, &member_role).await.ok());
    // Inviting again replaces the link.
    let second = token(
        invite(&admin, &address.to_uppercase(), &member_role)
            .await
            .ok(),
    );
    assert_eq!(
        post("/auth/invitations/lookup", json!({"token": first}))
            .await
            .code(),
        "404"
    );
    let seen = post("/auth/invitations/lookup", json!({"token": second}))
        .await
        .ok();
    assert_eq!(
        (&seen["email"], &seen["workspaceName"], &seen["hasAccount"]),
        (&json!(address), &json!("Acme"), &json!(false))
    );
    // The list never carries the token, and other workspaces do not see it.
    let list = world
        .call(&owner.cookie, "GET", "/rest/crm/invitations", None)
        .await;
    assert!(!list.text.contains(&second));
    let id = list.ok()["invitations"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/rest/crm/invitations/{id}");
    assert_eq!(
        world
            .call(&other.cookie, "DELETE", &path, None)
            .await
            .code(),
        "404"
    );

    let accept = json!({"token": second, "password": PASSWORD});
    assert_eq!(
        post(
            "/auth/invitations/accept",
            json!({"token": second, "password": "short"})
        )
        .await
        .code(),
        "400"
    );
    let (one, two) = tokio::join!(
        post("/auth/invitations/accept", accept.clone()),
        post("/auth/invitations/accept", accept.clone())
    );
    let joined: Vec<_> = [one, two]
        .into_iter()
        .filter(|r| r.status.is_success())
        .collect();
    assert_eq!(joined.len(), 1, "an invitation works once");
    let cookie = joined[0].cookie.clone().unwrap();
    let config = world
        .call(&cookie, "GET", "/rest/crm/config", None)
        .await
        .ok();
    assert_eq!(
        (&config["can"]["update"], &config["can"]["configure"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(post("/auth/invitations/accept", accept).await.code(), "404");

    // An account belongs to one workspace, and the attempt does not use up the link.
    let elsewhere = world.role(&other, "Member").await;
    let theirs = token(invite(&other, &address, &elsewhere).await.ok());
    let accept = json!({"token": theirs, "password": PASSWORD});
    assert_eq!(
        post("/auth/invitations/accept", accept.clone())
            .await
            .code(),
        "409"
    );

    // Leaving signs them out at once; then they may join the other workspace,
    // with the password they already have.
    let who = world.member_id(&owner.cookie, &address).await;
    let path = format!("/rest/crm/members/{who}");
    assert_eq!(
        world
            .call(&member.cookie, "DELETE", &path, None)
            .await
            .code(),
        "403"
    );
    assert_eq!(
        world
            .call(&other.cookie, "DELETE", &path, None)
            .await
            .code(),
        "404"
    );
    world.call(&admin.cookie, "DELETE", &path, None).await.ok();
    assert_eq!(
        world
            .call(&cookie, "GET", "/rest/people", None)
            .await
            .code(),
        "403"
    );
    let wrong = json!({"token": theirs, "password": "not-the-password"});
    assert_eq!(post("/auth/invitations/accept", wrong).await.code(), "401");
    post("/auth/invitations/accept", accept).await.ok();

    let last = format!("/rest/crm/members/{}", owner.member);
    assert_eq!(
        world
            .call(&admin.cookie, "DELETE", &last, None)
            .await
            .code(),
        "403"
    );
    assert_eq!(
        world
            .call(&owner.cookie, "DELETE", &last, None)
            .await
            .code(),
        "409"
    );
}

async fn custom_object(world: &World, seat: &Seat, name: &str) -> String {
    world
        .gql(
            &seat.cookie,
            "mutation($i: CreateOneObjectInput!) { createOneObject(input: $i) { id } }",
            json!({"i": {"object": {"nameSingular": name, "namePlural": format!("{name}s"),
                "labelSingular": name, "labelPlural": format!("{name}s")}}}),
        )
        .await
        .ok()["data"]["createOneObject"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn custom_field(world: &World, seat: &Seat, object: &str, kind: &str, name: &str) -> String {
    world
        .gql(
            &seat.cookie,
            "mutation($i: CreateOneFieldMetadataInput!) { createOneField(input: $i) { id } }",
            json!({"i": {"field": {"type": kind, "name": name, "label": name, "objectMetadataId": object}}}),
        )
        .await
        .ok()["data"]["createOneField"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Everything one workspace holds is unreachable and unchangeable from another.
#[tokio::test]
async fn no_api_surface_crosses_workspaces() {
    const MARK: &str = "Zanzibar";
    let world = World::new().await;
    let (a, b) = (world.owner().await, world.owner().await);
    let mut ids = std::collections::BTreeMap::new();
    for (object, values) in [
        ("person", json!({"firstName": MARK, "email": email("mark")})),
        ("company", json!({"name": MARK})),
        ("opportunity", json!({"name": MARK})),
        ("task", json!({"title": MARK})),
        ("note", json!({"title": MARK})),
        ("lead", json!({"firstName": MARK})),
    ] {
        ids.insert(object, world.create(&a, object, values).await);
    }
    let object = custom_object(&world, &a, "vessel").await;
    let field = custom_field(&world, &a, &object, "TEXT", "berth").await;
    let vessel = world
        .call(
            &a.cookie,
            "POST",
            "/rest/vessels",
            Some(json!({"name": MARK, "berth": MARK})),
        )
        .await
        .ok()["data"]["createVessel"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let audience = world
        .call(
            &a.cookie,
            "POST",
            "/api/v1/audiences",
            Some(json!({"name": MARK, "filter": {"FirstName": {"Eq": MARK}}})),
        )
        .await;
    let links = world
        .gql(
            &a.cookie,
            "mutation($t: UUID!, $n: UUID!, $p: UUID!) {
                createTaskTarget(data: { taskId: $t, targetPersonId: $p }) { id }
                createNoteTarget(data: { noteId: $n, targetPersonId: $p }) { id } }",
            json!({"t": ids["task"], "n": ids["note"], "p": ids["person"]}),
        )
        .await
        .ok();
    let task_target = links["data"]["createTaskTarget"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let note_target = links["data"]["createNoteTarget"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let role = world.custom_role(&a, MARK, [true; 4]).await;
    let key = world.api_key(&a.cookie, &role).await.ok()["data"]["createApiKey"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let hook = world
        .gql(
            &a.cookie,
            "mutation { createWebhook(input: { targetUrl: \"https://example.com/zanzibar\", operations: [\"none\"], secret: \"s\" }) { id } }",
            json!({}),
        )
        .await
        .ok()["data"]["createWebhook"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let pipeline = world
        .call(&a.cookie, "GET", "/rest/crm/pipelines", None)
        .await
        .ok();
    let stage = pipeline["pipelines"][0]["stages"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let pipeline = pipeline["pipelines"][0]["id"].as_str().unwrap().to_string();
    let snapshot = || async {
        let mut all = Vec::new();
        for (object, id) in &ids {
            let path = format!("/rest/crm/records/{object}/{id}");
            all.push(world.call(&a.cookie, "GET", &path, None).await.ok());
        }
        let path = format!("/rest/vessels/{vessel}");
        all.push(world.call(&a.cookie, "GET", &path, None).await.ok());
        for path in [
            "/rest/crm/pipelines",
            "/rest/taskTargets",
            "/rest/noteTargets",
        ] {
            all.push(world.call(&a.cookie, "GET", path, None).await.ok());
        }
        all.push(
            world
                .gql(
                    &a.cookie,
                    "{ getRoles { id label } apiKeys { id revokedAt updatedAt } webhooks { id targetUrl } workspaceMembers { edges { node { id } } } }",
                    json!({}),
                )
                .await
                .ok(),
        );
        all
    };
    let before = snapshot().await;

    // Through REST: each address that names something of A's.
    let mut rest: Vec<(&str, String, Option<Value>)> = Vec::new();
    for (object, id) in &ids {
        let record = format!("/rest/crm/records/{object}/{id}");
        rest.push(("GET", record.clone(), None));
        let name = if ["person", "lead"].contains(object) {
            "firstName"
        } else if ["task", "note"].contains(object) {
            "title"
        } else {
            "name"
        };
        rest.push(("PATCH", record.clone(), Some(json!({name: "Hijacked"}))));
        rest.push(("DELETE", record.clone(), None));
        rest.push(("DELETE", format!("{record}?permanent=true"), None));
    }
    for (plural, id, change) in [
        ("people", &ids["person"], json!({"jobTitle": "Hijacked"})),
        ("companies", &ids["company"], json!({"name": "Hijacked"})),
        (
            "opportunities",
            &ids["opportunity"],
            json!({"name": "Hijacked"}),
        ),
        ("tasks", &ids["task"], json!({"title": "Hijacked"})),
        ("notes", &ids["note"], json!({"title": "Hijacked"})),
        ("taskTargets", &task_target, json!({"targetPersonId": null})),
        ("noteTargets", &note_target, json!({"targetPersonId": null})),
        ("vessels", &vessel, json!({"berth": "Hijacked"})),
    ] {
        rest.push(("GET", format!("/rest/{plural}/{id}"), None));
        rest.push(("PATCH", format!("/rest/{plural}/{id}"), Some(change)));
        rest.push((
            "DELETE",
            format!("/rest/{plural}/{id}?soft_delete=true"),
            None,
        ));
        rest.push(("DELETE", format!("/rest/{plural}/{id}"), None));
    }
    rest.push(("GET", format!("/rest/crm/pipelines/{pipeline}/board"), None));
    rest.push((
        "PATCH",
        format!("/rest/crm/pipelines/{pipeline}"),
        Some(json!({"name": "Hijacked"})),
    ));
    rest.push(("DELETE", format!("/rest/crm/pipelines/{pipeline}"), None));
    rest.push((
        "PATCH",
        format!("/rest/crm/stages/{stage}"),
        Some(json!({"name": "Hijacked"})),
    ));
    rest.push((
        "POST",
        format!("/rest/crm/leads/{}/convert", ids["lead"]),
        Some(json!({})),
    ));
    rest.push(("DELETE", format!("/rest/crm/members/{}", a.member), None));
    let audience = audience.ok()["id"].as_str().unwrap().to_string();
    for path in ["", "/members", "/exports"] {
        rest.push(("GET", format!("/api/v1/audiences/{audience}{path}"), None));
    }
    rest.push((
        "PATCH",
        format!("/api/v1/audiences/{audience}"),
        Some(json!({"name": "Hijacked"})),
    ));
    rest.push(("DELETE", format!("/api/v1/audiences/{audience}"), None));
    for (method, path, body) in rest {
        let reply = world.call(&b.cookie, method, &path, body).await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{method} {path}: {}",
            reply.text
        );
    }

    // Through GraphQL: a refusal, nothing found, or an empty result.
    let (person, task) = (&ids["person"], &ids["task"]);
    for query in [
        format!("{{ person(filter: {{ id: {{ eq: \"{person}\" }} }}) {{ id }} }}"),
        format!("{{ task(filter: {{ id: {{ eq: \"{task}\" }} }}) {{ id }} }}"),
        format!("{{ taskTarget(filter: {{ id: {{ eq: \"{task_target}\" }} }}) {{ id }} }}"),
        format!("{{ search(searchInput: \"{MARK}\", limit: 10) {{ edges {{ node {{ recordId }} }} }} }}"),
        format!("{{ object(id: \"{object}\") {{ id }} }}"),
        format!("{{ field(id: \"{field}\") {{ id }} }}"),
        format!("{{ webhook(id: \"{hook}\") {{ id secret }} }}"),
        format!("{{ apiKey(input: {{ id: \"{key}\" }}) {{ id }} }}"),
        format!("{{ getRole(id: \"{role}\") {{ id }} }}"),
        "{ people { edges { node { id } } } companies { edges { node { id } } } opportunities { edges { node { id } } } tasks { edges { node { id } } } notes { edges { node { id } } } webhooks { id } apiKeys { id } }".into(),
        format!("mutation {{ updatePeople(data: {{ jobTitle: \"Hijacked\" }}, filter: {{ id: {{ eq: \"{person}\" }} }}) {{ id }} }}"),
        format!("mutation {{ destroyPeople(filter: {{ id: {{ eq: \"{person}\" }} }}) {{ id }} }}"),
        format!("mutation {{ destroyTask(id: \"{task}\") {{ id }} }}"),
        format!("mutation {{ destroyTaskTargets(filter: {{ id: {{ eq: \"{task_target}\" }} }}) {{ id }} }}"),
        format!("mutation {{ deleteOneObject(input: {{ id: \"{object}\" }}) {{ id }} }}"),
        format!("mutation {{ deleteOneField(input: {{ id: \"{field}\" }}) {{ id }} }}"),
        format!("mutation {{ deleteOneRole(roleId: \"{role}\") }}"),
        format!("mutation {{ generateApiKeyToken(apiKeyId: \"{key}\", expiresAt: \"2035-01-01T00:00:00Z\") {{ token }} }}"),
        format!("mutation {{ revokeApiKey(input: {{ id: \"{key}\" }}) {{ id }} }}"),
        format!("mutation {{ deleteWebhook(id: \"{hook}\") {{ id }} }}"),
        format!("mutation {{ updateWorkspaceMemberRole(workspaceMemberId: \"{}\", roleId: \"{role}\") {{ id }} }}", a.member),
    ] {
        let reply = world.gql(&b.cookie, &query, json!({})).await;
        for id in ids.values().chain([&vessel, &object, &field, &task_target, &key, &hook, &role]) {
            assert!(!reply.body["data"].to_string().contains(id.as_str()), "{query}: {}", reply.text);
        }
        if !reply.body["errors"].is_null() {
            // A typo in the query would pass for a refusal.
            assert_eq!(reply.code(), "NOT_FOUND", "{query}: {}", reply.text);
        }
    }

    // B's own lists, reports and exports know nothing of A's records.
    for path in [
        "/rest/people",
        "/rest/companies",
        "/rest/opportunities",
        "/rest/tasks",
        "/rest/notes",
        "/rest/people/export",
        "/rest/companies/export",
        "/rest/opportunities/export",
        "/rest/taskTargets",
        "/rest/noteTargets",
        "/api/v1/audiences",
        "/rest/crm/dashboard",
        "/rest/crm/activities",
        "/rest/crm/data-quality",
        "/rest/crm/duplicates/person",
        "/rest/crm/pipelines",
        "/rest/crm/config",
        "/rest/people/groupBy?group_by=[{\"jobTitle\":true}]",
    ] {
        let path = path
            .replace('[', "%5B")
            .replace(']', "%5D")
            .replace('{', "%7B")
            .replace('}', "%7D")
            .replace('"', "%22");
        let reply = world.call(&b.cookie, "GET", &path, None).await;
        assert!(
            reply.status.is_success(),
            "{path}: {} {}",
            reply.status,
            reply.text
        );
        assert!(!reply.text.contains(MARK), "{path}: {}", reply.text);
    }
    assert_eq!(
        world
            .call(&b.cookie, "GET", "/rest/vessels", None)
            .await
            .code(),
        "404"
    );
    assert_eq!(snapshot().await, before, "A's workspace changed");
}

/// A custom object from definition to deletion, on REST and GraphQL alike.
#[tokio::test]
async fn a_custom_object_lives_and_dies_cleanly() {
    let world = World::new().await;
    let owner = world.owner().await;
    let call = |method: &'static str, path: String, body: Option<Value>| {
        let (world, cookie) = (&world, owner.cookie.clone());
        async move { world.call(&cookie, method, &path, body).await }
    };
    let gql = |query: &'static str, variables: Value| {
        let (world, cookie) = (&world, owner.cookie.clone());
        async move { world.gql(&cookie, query, variables).await }
    };
    let object = custom_object(&world, &owner, "contract").await;
    let fields = [
        ("NUMBER", "seats"),
        ("BOOLEAN", "signed"),
        ("DATE_TIME", "startsAt"),
        ("TEXT", "terms"),
    ];
    let mut made = Vec::new();
    for (kind, name) in fields {
        made.push(custom_field(&world, &owner, &object, kind, name).await);
    }
    let values = json!({"name": "Acme 2026", "seats": 40, "signed": false, "startsAt": "2026-03-01T00:00:00Z", "terms": "Net 30"});
    let id = call("POST", "/rest/contracts".into(), Some(values))
        .await
        .ok()["data"]["createContract"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/rest/contracts/{id}");

    // Both APIs read what the other wrote.
    gql(
        "mutation($id: UUID!, $d: JSON!) { updateCustomObjectRecord(objectNameSingular: \"contract\", id: $id, data: $d) }",
        json!({"id": id, "d": {"seats": 55, "signed": true}}),
    )
    .await
    .ok();
    let rest = call("GET", path.clone(), None).await.ok()["data"]["contract"].clone();
    assert_eq!(
        (rest["seats"].as_f64(), &rest["signed"], &rest["terms"]),
        (Some(55.0), &json!(true), &json!("Net 30"))
    );
    let read =
        "query($id: UUID!) { customObjectRecord(objectNameSingular: \"contract\", id: $id) }";
    let graphql = gql(read, json!({"id": id})).await.ok()["data"]["customObjectRecord"].clone();
    assert_eq!(graphql, rest);

    // Dropping a field drops its values; the others stay.
    gql(
        "mutation($id: UUID!) { deleteOneField(input: { id: $id }) { id } }",
        json!({"id": made[3]}),
    )
    .await
    .ok();
    let rest = call("GET", path.clone(), None).await.ok()["data"]["contract"].clone();
    assert!(rest.get("terms").is_none_or(Value::is_null), "{rest}");
    assert_eq!(rest["seats"].as_f64(), Some(55.0));
    custom_field(&world, &owner, &object, "NUMBER", "terms").await;
    let rest = call("GET", path.clone(), None).await.ok()["data"]["contract"].clone();
    assert!(rest["terms"].is_null(), "an old value came back: {rest}");

    // Archived records leave the list; deleted ones are gone.
    call("DELETE", format!("{path}?soft_delete=true"), None)
        .await
        .ok();
    assert_eq!(
        call("GET", "/rest/contracts".into(), None).await.ok()["totalCount"],
        0
    );
    let other = call(
        "POST",
        "/rest/contracts".into(),
        Some(json!({"name": "Second"})),
    )
    .await
    .ok()["data"]["createContract"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    call("DELETE", format!("/rest/contracts/{other}"), None)
        .await
        .ok();
    assert_eq!(
        call("GET", format!("/rest/contracts/{other}"), None)
            .await
            .code(),
        "404"
    );

    // Deleting the object removes its routes, and its name can be used again,
    // without the old records or columns.
    gql(
        "mutation($id: UUID!) { deleteOneObject(input: { id: $id }) { id } }",
        json!({"id": object}),
    )
    .await
    .ok();
    assert_eq!(
        call("GET", "/rest/contracts".into(), None).await.code(),
        "404"
    );
    assert_eq!(gql(read, json!({"id": id})).await.code(), "NOT_FOUND");
    let again = custom_object(&world, &owner, "contract").await;
    assert_ne!(again, object);
    assert_eq!(
        call("GET", "/rest/contracts".into(), None).await.ok()["totalCount"],
        0
    );
    custom_field(&world, &owner, &again, "TEXT", "seats").await;
    let fresh = call(
        "POST",
        "/rest/contracts".into(),
        Some(json!({"name": "New", "seats": "window"})),
    )
    .await
    .ok();
    assert_eq!(fresh["data"]["createContract"]["seats"], "window");
}

/// The whole sales path for someone who was invited: a lead comes in, is worked,
/// becomes a deal, moves through a stage that asks for details, and is won. The
/// REST, GraphQL and CRM APIs and the reports agree on it.
#[tokio::test]
async fn a_lead_becomes_a_won_deal() {
    let world = World::new().await;
    let owner = world.owner().await;
    let role = world.role(&owner, "Member").await;
    let seller = world.colleague(&owner, &role).await;
    let call = |method: &'static str, path: String, body: Option<Value>| {
        let (world, cookie) = (&world, seller.cookie.clone());
        async move { world.call(&cookie, method, &path, body).await }
    };
    let pipelines = call("GET", "/rest/crm/pipelines".into(), None).await.ok();
    let stage = |name: &str| {
        pipelines["pipelines"][0]["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name || s["kind"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (proposal, won) = (stage("Proposal"), stage("WON"));
    let path = format!("/rest/crm/stages/{proposal}");
    world
        .call(
            &owner.cookie,
            "PATCH",
            &path,
            Some(json!({"requiredFields": ["amount"]})),
        )
        .await
        .ok();

    let lead = world
        .create(&seller, "lead", json!({"firstName": "Lin", "lastName": "Wu", "email": email("lin"), "companyName": "Wu Trading", "ownerId": seller.member}))
        .await;
    call(
        "PATCH",
        format!("/rest/crm/records/lead/{lead}"),
        Some(json!({"status": "CONTACTED"})),
    )
    .await
    .ok();
    call(
        "POST",
        "/rest/crm/activities".into(),
        Some(
            json!({"kind": "CALL", "title": "Intro", "targets": [{"object": "lead", "id": lead}]}),
        ),
    )
    .await
    .ok();
    let done = call(
        "POST",
        format!("/rest/crm/leads/{lead}/convert"),
        Some(json!({"opportunity": {"name": "Wu rollout"}})),
    )
    .await
    .ok();
    let deal = done["opportunityId"].as_str().unwrap().to_string();

    // The stage's fields are asked for on every API, and a refusal changes nothing.
    let rest_path = format!("/rest/opportunities/{deal}");
    let board = format!("/rest/crm/opportunities/{deal}/move");
    let set = "mutation($id: UUID!, $d: UpdateOpportunityInputGql!) { updateOpportunity(id: $id, data: $d) { id stage } }";
    assert_eq!(
        call("POST", board.clone(), Some(json!({"stageId": proposal})))
            .await
            .code(),
        "409"
    );
    assert_eq!(
        call(
            "PATCH",
            rest_path.clone(),
            Some(json!({"stage": "PROPOSAL", "name": "Renamed"}))
        )
        .await
        .code(),
        "409"
    );
    let gql = world
        .gql(
            &seller.cookie,
            set,
            json!({"id": deal, "d": {"stage": "PROPOSAL"}}),
        )
        .await;
    assert_eq!(gql.code(), "CONFLICT", "{}", gql.text);
    let created = call(
        "POST",
        "/rest/opportunities".into(),
        Some(json!({"name": "Shortcut", "stage": "PROPOSAL"})),
    )
    .await;
    assert_eq!(created.code(), "409", "{}", created.text);
    let list = call("GET", "/rest/opportunities".into(), None).await.ok();
    assert_eq!(
        (
            &list["totalCount"],
            &list["data"]["opportunities"][0]["name"]
        ),
        (&json!(1), &json!("Wu rollout"))
    );

    let amount = json!({"amountMicros": 9_000_000, "currencyCode": "SGD"});
    call(
        "PATCH",
        rest_path.clone(),
        Some(json!({"stage": "PROPOSAL", "amount": amount})),
    )
    .await
    .ok();
    call("POST", board, Some(json!({"stageId": won})))
        .await
        .ok();

    let crm = call("GET", format!("/rest/crm/records/opportunity/{deal}"), None)
        .await
        .ok();
    assert_eq!(
        (&crm["fields"]["stageId"], &crm["fields"]["companyId"]),
        (&json!(won), &done["companyId"])
    );
    let rest = call("GET", rest_path, None).await.ok()["data"]["opportunity"].clone();
    assert_eq!(
        (&rest["stage"], &rest["amount"]["amountMicros"].as_i64()),
        (&json!("CUSTOMER"), &Some(9_000_000))
    );
    let gql = world
        .gql(&seller.cookie, "query($id: UUID!) { opportunity(filter: { id: { eq: $id } }) { stage companyId pointOfContactId } }", json!({"id": deal}))
        .await
        .ok()["data"]["opportunity"]
        .clone();
    assert_eq!(
        gql,
        json!({"stage": "CUSTOMER", "companyId": done["companyId"], "pointOfContactId": done["personId"]})
    );
    let history = call(
        "GET",
        format!("/rest/crm/opportunities/{deal}/history"),
        None,
    )
    .await;
    assert!(history.text.contains("\"Proposal\""), "{}", history.text);
}
