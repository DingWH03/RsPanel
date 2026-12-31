//! Storage methods: app stacks.
use crate::*;
use sqlx::Row;

impl Store {
    // ---- app stacks ----
    fn map_app_stack(r: &sqlx::any::AnyRow) -> Result<AppStackRow> {
        Ok(AppStackRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            name: r.try_get("name")?,
            compose_project: r.try_get("compose_project")?,
            app_template_id: r.try_get("app_template_id")?,
            app_template_version: r.try_get("app_template_version")?,
            source: r.try_get("source")?,
            status: r.try_get("status")?,
            compose_hash: r.try_get("compose_hash")?,
            health_status: r.try_get("health_status")?,
            last_error: r.try_get("last_error")?,
            observed: r
                .try_get::<Option<String>, _>("observed_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            created_by: r.try_get("created_by")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
            source_id: r.try_get("source_id")?,
            source_snapshot_id: r.try_get("source_snapshot_id")?,
            template_manifest_sha256: r.try_get("template_manifest_sha256")?,
            template_compose_sha256: r.try_get("template_compose_sha256")?,
            source_commit: r.try_get("source_commit")?,
            compose_yaml: r.try_get("compose_yaml")?,
        })
    }
    pub async fn list_app_stacks(&self, host_id: Option<&str>) -> Result<Vec<AppStackRow>> {
        let rows = if let Some(host) = host_id {
            sqlx::query("SELECT * FROM app_stacks WHERE host_id = ? ORDER BY created_at DESC")
                .bind(host)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM app_stacks ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_app_stack).collect()
    }
    pub async fn get_app_stack(&self, id: &str) -> Result<Option<AppStackRow>> {
        let row = sqlx::query("SELECT * FROM app_stacks WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_app_stack).transpose()
    }
    pub async fn get_app_stack_by_name(
        &self,
        host_id: &str,
        name: &str,
    ) -> Result<Option<AppStackRow>> {
        let row = sqlx::query("SELECT * FROM app_stacks WHERE host_id = ? AND name = ?")
            .bind(host_id)
            .bind(name)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_app_stack).transpose()
    }
    pub async fn insert_app_stack(&self, s: &AppStackRow) -> Result<()> {
        sqlx::query("INSERT INTO app_stacks (id, host_id, name, compose_project, app_template_id, app_template_version, source, status, compose_hash, health_status, last_error, observed_json, created_by, created_at, updated_at, version, source_id, source_snapshot_id, template_manifest_sha256, template_compose_sha256, source_commit, compose_yaml) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?)")
            .bind(&s.id)
            .bind(&s.host_id)
            .bind(&s.name)
            .bind(&s.compose_project)
            .bind(&s.app_template_id)
            .bind(&s.app_template_version)
            .bind(&s.source)
            .bind(&s.status)
            .bind(&s.compose_hash)
            .bind(&s.health_status)
            .bind(&s.last_error)
            .bind(s.observed.as_ref().map(|v| v.to_string()))
            .bind(&s.created_by)
            .bind(s.created_at)
            .bind(s.updated_at)
            .bind(&s.source_id)
            .bind(&s.source_snapshot_id)
            .bind(&s.template_manifest_sha256)
            .bind(&s.template_compose_sha256)
            .bind(&s.source_commit)
            .bind(&s.compose_yaml)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_app_stack(&self, s: &AppStackRow) -> Result<bool> {
        let res = sqlx::query("UPDATE app_stacks SET name = ?, compose_project = ?, app_template_id = ?, app_template_version = ?, source = ?, status = ?, compose_hash = ?, health_status = ?, last_error = ?, observed_json = ?, source_id = ?, source_snapshot_id = ?, template_manifest_sha256 = ?, template_compose_sha256 = ?, source_commit = ?, compose_yaml = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(&s.name)
            .bind(&s.compose_project)
            .bind(&s.app_template_id)
            .bind(&s.app_template_version)
            .bind(&s.source)
            .bind(&s.status)
            .bind(&s.compose_hash)
            .bind(&s.health_status)
            .bind(&s.last_error)
            .bind(s.observed.as_ref().map(|v| v.to_string()))
            .bind(&s.source_id)
            .bind(&s.source_snapshot_id)
            .bind(&s.template_manifest_sha256)
            .bind(&s.template_compose_sha256)
            .bind(&s.source_commit)
            .bind(&s.compose_yaml)
            .bind(s.updated_at)
            .bind(&s.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_app_stack(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM app_stack_variables WHERE stack_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM app_stacks WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_app_stack_variables(
        &self,
        stack_id: &str,
    ) -> Result<Vec<AppStackVariableRow>> {
        let rows = sqlx::query(
            "SELECT * FROM app_stack_variables WHERE stack_id = ? ORDER BY var_key ASC",
        )
        .bind(stack_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(AppStackVariableRow {
                    stack_id: r.try_get("stack_id")?,
                    var_key: r.try_get("var_key")?,
                    value: r
                        .try_get::<Option<String>, _>("value_json")?
                        .and_then(|s| serde_json::from_str(&s).ok()),
                    secret_id: r.try_get("secret_id")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
    pub async fn replace_app_stack_variables(
        &self,
        stack_id: &str,
        vars: &[AppStackVariableRow],
    ) -> Result<()> {
        sqlx::query("DELETE FROM app_stack_variables WHERE stack_id = ?")
            .bind(stack_id)
            .execute(&self.pool)
            .await?;
        for v in vars {
            sqlx::query("INSERT INTO app_stack_variables (stack_id, var_key, value_json, secret_id, updated_at) VALUES (?, ?, ?, ?, ?)")
                .bind(&v.stack_id)
                .bind(&v.var_key)
                .bind(v.value.as_ref().map(|x| x.to_string()))
                .bind(&v.secret_id)
                .bind(v.updated_at)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
}
