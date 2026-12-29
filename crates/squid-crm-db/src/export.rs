//! Every record of a standard object, for exports.
//!
//! One statement reads them all, so changes made meanwhile neither repeat nor
//! skip a record, and records are handed over as they arrive rather than held
//! in memory together. The callback must not wait on the database: a
//! connection is in use until the last record.

use futures_util::TryStreamExt;
use sqlx::postgres::PgRow;
use squid_crm_core::{Company, FilterExpr, Note, Opportunity, Person, Task};
use uuid::Uuid;

use crate::{assert_valid_schema, bind_filter, compile_filter, Db};

impl Db {
    async fn export_rows(
        &self,
        workspace_id: Uuid,
        columns: &str,
        table: &str,
        order: &str,
        filter: Option<&FilterExpr>,
        mut each: impl FnMut(&PgRow) + Send,
    ) -> anyhow::Result<()> {
        let schema = Self::workspace_schema_name(workspace_id);
        assert_valid_schema(&schema)?;
        let filter = filter.map(|filter| compile_filter(filter, &schema, 1));
        let filter_sql = filter
            .as_ref()
            .map(|filter| format!(" AND ({})", filter.sql))
            .unwrap_or_default();
        let sql = format!(
            "SELECT {columns} FROM {schema}.{table}
             WHERE deleted_at IS NULL{filter_sql} ORDER BY {order}"
        );
        let mut query = sqlx::query(&sql);
        if let Some(filter) = &filter {
            query = bind_filter(query, &filter.binds);
        }
        let mut rows = query.fetch(&self.pool);
        while let Some(row) = rows.try_next().await? {
            each(&row);
        }
        Ok(())
    }

    pub async fn export_people(
        &self,
        workspace_id: Uuid,
        filter: Option<&FilterExpr>,
        mut each: impl FnMut(Person) + Send,
    ) -> anyhow::Result<()> {
        self.export_rows(
            workspace_id,
            crate::PERSON_SELECT,
            "person",
            "created_at, id",
            filter,
            |row| each(crate::row_to_person(row)),
        )
        .await
    }

    pub async fn export_companies(
        &self,
        workspace_id: Uuid,
        mut each: impl FnMut(Company) + Send,
    ) -> anyhow::Result<()> {
        self.ensure_workspace_company_table(workspace_id).await?;
        self.export_rows(
            workspace_id,
            crate::COMPANY_SELECT,
            "company",
            "name NULLS LAST, created_at, id",
            None,
            |row| each(crate::row_to_company(row)),
        )
        .await
    }

    pub async fn export_opportunities(
        &self,
        workspace_id: Uuid,
        mut each: impl FnMut(Opportunity) + Send,
    ) -> anyhow::Result<()> {
        self.ensure_workspace_opportunity_table(workspace_id)
            .await?;
        self.export_rows(
            workspace_id,
            crate::OPPORTUNITY_SELECT,
            "opportunity",
            "name NULLS LAST, created_at, id",
            None,
            |row| each(crate::row_to_opportunity(row)),
        )
        .await
    }

    pub async fn export_tasks(
        &self,
        workspace_id: Uuid,
        mut each: impl FnMut(Task) + Send,
    ) -> anyhow::Result<()> {
        self.ensure_workspace_task_table(workspace_id).await?;
        self.export_rows(
            workspace_id,
            crate::TASK_SELECT,
            "task",
            "position, created_at, id",
            None,
            |row| each(crate::row_to_task(row)),
        )
        .await
    }

    pub async fn export_notes(
        &self,
        workspace_id: Uuid,
        mut each: impl FnMut(Note) + Send,
    ) -> anyhow::Result<()> {
        self.ensure_workspace_note_table(workspace_id).await?;
        self.export_rows(
            workspace_id,
            crate::NOTE_SELECT,
            "note",
            "position, created_at, id",
            None,
            |row| each(crate::row_to_note(row)),
        )
        .await
    }
}
