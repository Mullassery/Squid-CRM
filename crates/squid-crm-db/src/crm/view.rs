//! Saved list views (filter, columns, sorting, grouping) and per-member
//! preferences such as the dashboard layout and favourites.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::query::RecordQuery;
use super::{invalid, not_found};
use crate::Db;

pub const PREFERENCES: &[&str] = &["dashboard", "favorites", "recent", "navigation", "columns"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ViewInput {
    pub name: String,
    pub definition: RecordQuery,
    /// Visible to the whole workspace instead of only its owner.
    #[serde(default)]
    pub shared: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ViewPatch {
    pub name: Option<String>,
    pub definition: Option<RecordQuery>,
    pub shared: Option<bool>,
}

const SELECT: &str = "jsonb_build_object('id', v.id, 'name', v.name, 'definition', v.definition,
    'shared', v.visibility = 'WORKSPACE', 'mine', v.created_by_user_workspace_id IS NOT DISTINCT FROM $2 AND $2 IS NOT NULL,
    'updatedAt', v.updated_at)";
/// Shared views, and the member's own.
const VISIBLE: &str = "v.deleted_at IS NULL AND v.definition IS NOT NULL
    AND (v.visibility = 'WORKSPACE' OR v.created_by_user_workspace_id = $2)";

impl Db {
    pub async fn list_saved_views(
        &self,
        workspace_id: Uuid,
        object: &str,
        member: Option<Uuid>,
    ) -> anyhow::Result<Vec<Value>> {
        Ok(sqlx::query_scalar(&format!(
            "SELECT {SELECT} FROM core.views v JOIN core.object_metadata o ON o.id = v.object_metadata_id
              WHERE v.workspace_id = $1 AND o.name_singular = $3 AND {VISIBLE}
              ORDER BY v.visibility = 'WORKSPACE' DESC, lower(v.name), v.id"
        ))
        .bind(workspace_id)
        .bind(member)
        .bind(object)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn get_saved_view(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        member: Option<Uuid>,
    ) -> anyhow::Result<Value> {
        sqlx::query_scalar(&format!(
            "SELECT {SELECT} || jsonb_build_object('object', o.name_singular)
               FROM core.views v JOIN core.object_metadata o ON o.id = v.object_metadata_id
              WHERE v.workspace_id = $1 AND v.id = $3 AND {VISIBLE}"
        ))
        .bind(workspace_id)
        .bind(member)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| not_found("View not found"))
    }

    /// A view that cannot be run is refused when it is saved.
    async fn check_view(
        &self,
        workspace_id: Uuid,
        object: &str,
        name: Option<&str>,
        definition: Option<&RecordQuery>,
    ) -> anyhow::Result<()> {
        if name.is_some_and(|n| n.trim().is_empty() || n.chars().count() > 100) {
            return Err(invalid("The name must be 1-100 characters"));
        }
        if let Some(definition) = definition {
            let probe = RecordQuery {
                limit: Some(1),
                ..definition.clone()
            };
            self.query_records(workspace_id, object, &probe, None)
                .await?;
        }
        Ok(())
    }

    pub async fn create_saved_view(
        &self,
        workspace_id: Uuid,
        object: &str,
        input: &ViewInput,
        member: Option<Uuid>,
    ) -> anyhow::Result<Uuid> {
        if member.is_none() && !input.shared {
            return Err(invalid("An API key can only create shared views"));
        }
        self.check_view(
            workspace_id,
            object,
            Some(&input.name),
            Some(&input.definition),
        )
        .await?;
        self.ensure_standard_metadata(workspace_id).await?;
        sqlx::query_scalar(
            "INSERT INTO core.views (workspace_id, name, object_metadata_id, is_custom, definition, visibility, created_by_user_workspace_id)
             SELECT $1, $3, id, true, $4, $5, $6 FROM core.object_metadata WHERE workspace_id = $1 AND name_singular = $2
             RETURNING id",
        )
        .bind(workspace_id)
        .bind(object)
        .bind(input.name.trim())
        .bind(serde_json::to_value(&input.definition)?)
        .bind(if input.shared { "WORKSPACE" } else { "UNLISTED" })
        .bind(member)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| not_found("Object not found"))
    }

    pub async fn update_saved_view(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        patch: &ViewPatch,
        member: Option<Uuid>,
    ) -> anyhow::Result<()> {
        let view = self.get_saved_view(workspace_id, id, member).await?;
        let object = view["object"].as_str().unwrap_or_default().to_string();
        self.check_view(
            workspace_id,
            &object,
            patch.name.as_deref(),
            patch.definition.as_ref(),
        )
        .await?;
        if patch.shared == Some(false) && view["mine"] != true {
            return Err(invalid("Only its owner can make a view personal"));
        }
        sqlx::query(
            "UPDATE core.views SET name = COALESCE($3, name), definition = COALESCE($4, definition),
                    visibility = COALESCE($5, visibility), updated_at = now()
              WHERE workspace_id = $1 AND id = $2",
        )
        .bind(workspace_id)
        .bind(id)
        .bind(patch.name.as_deref().map(str::trim))
        .bind(patch.definition.as_ref().map(serde_json::to_value).transpose()?)
        .bind(patch.shared.map(|shared| if shared { "WORKSPACE" } else { "UNLISTED" }))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_saved_view(
        &self,
        workspace_id: Uuid,
        id: Uuid,
        member: Option<Uuid>,
    ) -> anyhow::Result<()> {
        self.get_saved_view(workspace_id, id, member).await?;
        sqlx::query("UPDATE core.views SET deleted_at = now() WHERE workspace_id = $1 AND id = $2")
            .bind(workspace_id)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn preference(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<Value>> {
        Ok(sqlx::query_scalar(
            "SELECT value FROM core.member_preferences WHERE workspace_id = $1 AND user_id = $2 AND key = $3",
        )
        .bind(workspace_id)
        .bind(user_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn set_preference(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
        key: &str,
        value: &Value,
    ) -> anyhow::Result<()> {
        if !PREFERENCES.contains(&key) {
            return Err(not_found("No such preference"));
        }
        if value.to_string().len() > 64 * 1024 {
            return Err(invalid("The preference is too large"));
        }
        sqlx::query(
            "INSERT INTO core.member_preferences (workspace_id, user_id, key, value) VALUES ($1, $2, $3, $4)
             ON CONFLICT (workspace_id, user_id, key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
        )
        .bind(workspace_id)
        .bind(user_id)
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
