//! Who belongs to a workspace: invitations, joining and leaving.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::crm::{invalid, not_found, CrmError};
use crate::{legacy_role, Db};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    pub id: Uuid,
    pub email: String,
    pub role_id: Uuid,
    pub role_label: String,
    pub workspace_name: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

type Row = (
    Uuid,
    String,
    Uuid,
    String,
    String,
    DateTime<Utc>,
    DateTime<Utc>,
);

impl From<Row> for Invitation {
    fn from(row: Row) -> Self {
        let (id, email, role_id, role_label, workspace_name, created_at, expires_at) = row;
        Self {
            id,
            email,
            role_id,
            role_label,
            workspace_name,
            created_at,
            expires_at,
        }
    }
}

const INVITATION: &str =
    "SELECT i.id, i.email, i.role_id, r.label AS role_label, w.display_name AS workspace_name,
            i.created_at, i.expires_at
       FROM core.workspace_invitations i
       JOIN core.roles r ON r.id = i.role_id
       JOIN core.workspaces w ON w.id = i.workspace_id";

/// Refuse to demote or remove an owner unless an owner asks, or the last one.
/// Holds the workspace until the transaction ends, so two cannot leave at once.
pub(crate) async fn check_owner_leaves(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    member_id: Uuid,
    by_owner: bool,
) -> anyhow::Result<()> {
    sqlx::query("SELECT 1 FROM core.workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(workspace_id)
        .execute(&mut **tx)
        .await?;
    let owners: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM core.workspace_members WHERE workspace_id = $1 AND role = 'OWNER'",
    )
    .bind(workspace_id)
    .fetch_all(&mut **tx)
    .await?;
    if !owners.contains(&member_id) {
        return Ok(());
    }
    if !by_owner {
        return Err(CrmError::Forbidden("Only an owner can change another owner".into()).into());
    }
    if owners.len() == 1 {
        return Err(CrmError::Conflict(
            "A workspace needs an owner; make someone else one first".into(),
        )
        .into());
    }
    Ok(())
}

impl Db {
    pub async fn workspace_has_owner(&self, workspace_id: Uuid) -> anyhow::Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM core.workspace_members WHERE workspace_id = $1 AND role = 'OWNER')",
        )
        .bind(workspace_id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn list_invitations(&self, workspace_id: Uuid) -> anyhow::Result<Vec<Invitation>> {
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "{INVITATION} WHERE i.workspace_id = $1 AND i.accepted_at IS NULL ORDER BY i.created_at DESC"
        ))
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Invite an address, replacing an open invitation to it.
    pub async fn create_invitation(
        &self,
        workspace_id: Uuid,
        invited_by: Option<Uuid>,
        email: &str,
        role_id: Uuid,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> anyhow::Result<Invitation> {
        let mut tx = self.pool.begin().await?;
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id
                             WHERE m.workspace_id = $1 AND lower(u.email) = lower($2))",
        )
        .bind(workspace_id)
        .bind(email)
        .fetch_one(&mut *tx)
        .await?;
        if member {
            return Err(CrmError::Conflict("This person is already a member".into()).into());
        }
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO core.workspace_invitations
                (workspace_id, email, role_id, token_hash, invited_by, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (workspace_id, lower(email)) WHERE accepted_at IS NULL DO UPDATE
                SET role_id = EXCLUDED.role_id, token_hash = EXCLUDED.token_hash,
                    invited_by = EXCLUDED.invited_by, expires_at = EXCLUDED.expires_at,
                    created_at = now()
             RETURNING id",
        )
        .bind(workspace_id)
        .bind(email)
        .bind(role_id)
        .bind(token_hash)
        .bind(invited_by)
        .bind(expires_at)
        .fetch_one(&mut *tx)
        .await?;
        let invitation: Row = sqlx::query_as(&format!("{INVITATION} WHERE i.id = $1"))
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(invitation.into())
    }

    pub async fn delete_invitation(&self, workspace_id: Uuid, id: Uuid) -> anyhow::Result<bool> {
        let gone = sqlx::query(
            "DELETE FROM core.workspace_invitations
              WHERE workspace_id = $1 AND id = $2 AND accepted_at IS NULL",
        )
        .bind(workspace_id)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(gone.rows_affected() > 0)
    }

    pub async fn find_invitation(&self, token_hash: &str) -> anyhow::Result<Option<Invitation>> {
        let row: Option<Row> = sqlx::query_as(&format!(
            "{INVITATION} WHERE i.token_hash = $1 AND i.accepted_at IS NULL AND i.expires_at > now()"
        ))
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    /// Use an invitation once: join as `user`, or as a new user with
    /// `password_hash`. Returns (user, workspace).
    pub async fn accept_invitation(
        &self,
        token_hash: &str,
        user: Option<Uuid>,
        password_hash: Option<&str>,
    ) -> anyhow::Result<(Uuid, Uuid)> {
        let mut tx = self.pool.begin().await?;
        let claimed: Option<(Uuid, String, Uuid)> = sqlx::query_as(
            "UPDATE core.workspace_invitations SET accepted_at = now()
              WHERE token_hash = $1 AND accepted_at IS NULL AND expires_at > now()
              RETURNING workspace_id, email, role_id",
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await?;
        let (workspace_id, email, role_id) =
            claimed.ok_or_else(|| not_found("This invitation is no longer valid"))?;
        let user = match (user, password_hash) {
            (Some(user), _) => user,
            (None, Some(hash)) => sqlx::query_scalar(
                "INSERT INTO core.users (email, password_hash) VALUES ($1, $2)
                 ON CONFLICT DO NOTHING RETURNING id",
            )
            .bind(&email)
            .bind(hash)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| CrmError::Conflict("This account was just created; try again".into()))?,
            (None, None) => return Err(invalid("A password is required")),
        };
        // A user has one workspace; the lock keeps two invitations from both adding one.
        sqlx::query("SELECT 1 FROM core.users WHERE id = $1 FOR UPDATE")
            .bind(user)
            .execute(&mut *tx)
            .await?;
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM core.workspace_members WHERE user_id = $1)",
        )
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
        if taken {
            return Err(CrmError::Conflict(
                "This account already belongs to a workspace; an account can belong to one".into(),
            )
            .into());
        }
        let label: String = sqlx::query_scalar("SELECT label FROM core.roles WHERE id = $1")
            .bind(role_id)
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO core.workspace_members (workspace_id, user_id, role, role_id)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(workspace_id)
        .bind(user)
        .bind(legacy_role(&label).as_str())
        .bind(role_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok((user, workspace_id))
    }

    /// Take someone out of a workspace and sign them out of it.
    pub async fn remove_member(
        &self,
        workspace_id: Uuid,
        member_id: Uuid,
        by_owner: bool,
    ) -> anyhow::Result<bool> {
        let mut tx = self.pool.begin().await?;
        check_owner_leaves(&mut tx, workspace_id, member_id, by_owner).await?;
        let user: Option<Uuid> = sqlx::query_scalar(
            "DELETE FROM core.workspace_members WHERE workspace_id = $1 AND id = $2 RETURNING user_id",
        )
        .bind(workspace_id)
        .bind(member_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(user) = user else {
            return Ok(false);
        };
        // Refresh tokens go with their session.
        sqlx::query("DELETE FROM core.user_sessions WHERE workspace_id = $1 AND user_id = $2")
            .bind(workspace_id)
            .bind(user)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }
}
