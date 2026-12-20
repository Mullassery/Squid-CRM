//! Who is making the current change.
//!
//! Timeline events and stage history are written by database triggers, which
//! read the `squid.actor` setting of their connection. The API opens an actor
//! scope around every state-changing request, authentication fills it in, and
//! the pool copies it onto each connection the request acquires. Because every
//! acquire inside a scope overwrites the setting, a connection never carries
//! the previous request's actor into another request's writes.

use std::future::Future;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sqlx::PgConnection;
use uuid::Uuid;

tokio::task_local! {
    static ACTOR: Arc<Mutex<Option<Value>>>;
}

/// Run `future` with an (initially unknown) actor.
pub async fn scope<F: Future>(future: F) -> F::Output {
    ACTOR.scope(Arc::new(Mutex::new(None)), future).await
}

/// Record the authenticated caller. Does nothing outside a scope.
pub fn set(user_id: Option<Uuid>, api_key_id: Option<Uuid>) {
    let actor = match (user_id, api_key_id) {
        (Some(id), _) => json!({"type": "USER", "id": id}),
        (None, Some(id)) => json!({"type": "API_KEY", "id": id}),
        (None, None) => return,
    };
    let _ = ACTOR.try_with(|cell| {
        if let Ok(mut cell) = cell.lock() {
            *cell = Some(actor);
        }
    });
}

/// Copy the scope's actor onto a connection that is about to be used.
pub(crate) async fn apply(conn: &mut PgConnection) -> sqlx::Result<()> {
    let Ok(actor) = ACTOR.try_with(|cell| cell.lock().ok().and_then(|cell| cell.clone())) else {
        return Ok(());
    };
    sqlx::query("SELECT set_config('squid.actor', $1, false)")
        .bind(actor.map(|actor| actor.to_string()).unwrap_or_default())
        .execute(conn)
        .await?;
    Ok(())
}
