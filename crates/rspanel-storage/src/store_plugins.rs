//! Storage methods: plugins.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- plugins ----
    async fn plugin_permissions(&self, id: &str) -> Result<Vec<String>> {
        let perm_rows = sqlx::query(
            "SELECT permission FROM plugin_permissions WHERE plugin_id = ? ORDER BY permission ASC",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let mut permissions = Vec::new();
        for pr in perm_rows {
            permissions.push(pr.try_get::<String, _>("permission")?);
        }
        Ok(permissions)
    }

    fn plugin_from_row(&self, r: sqlx::any::AnyRow, permissions: Vec<String>) -> Result<PluginRow> {
        Ok(PluginRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            version: r.try_get("version")?,
            manifest_json: r.try_get("manifest_json")?,
            package_hash: r.try_get("package_hash")?,
            status: r.try_get("status")?,
            signature_status: r.try_get("signature_status")?,
            last_error: r.try_get("last_error")?,
            source: r.try_get("source")?,
            permissions,
            installed_at: r.try_get("installed_at")?,
            enabled_at: r.try_get("enabled_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }

    pub async fn list_plugins(&self) -> Result<Vec<PluginRow>> {
        let rows = sqlx::query("SELECT * FROM plugins ORDER BY name ASC")
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::new();
        for r in rows {
            let id: String = r.try_get("id")?;
            let permissions = self.plugin_permissions(&id).await?;
            out.push(self.plugin_from_row(r, permissions)?);
        }
        Ok(out)
    }

    pub async fn get_plugin(&self, id: &str) -> Result<Option<PluginRow>> {
        let row = sqlx::query("SELECT * FROM plugins WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => {
                let permissions = self.plugin_permissions(id).await?;
                Ok(Some(self.plugin_from_row(r, permissions)?))
            }
            None => Ok(None),
        }
    }

    pub async fn insert_plugin(&self, row: &PluginRow) -> Result<()> {
        sqlx::query("INSERT INTO plugins (id, name, version, manifest_json, package_hash, signature_status, status, installed_at, updated_at, enabled_at, last_error, source) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&row.id)
            .bind(&row.name)
            .bind(&row.version)
            .bind(&row.manifest_json)
            .bind(&row.package_hash)
            .bind(&row.signature_status)
            .bind(&row.status)
            .bind(row.installed_at)
            .bind(row.updated_at)
            .bind(row.enabled_at)
            .bind(&row.last_error)
            .bind(&row.source)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_plugin_metadata(&self, row: &PluginRow) -> Result<()> {
        sqlx::query("UPDATE plugins SET name = ?, version = ?, manifest_json = ?, package_hash = ?, signature_status = ?, status = ?, last_error = ?, source = ?, enabled_at = ?, updated_at = ? WHERE id = ?")
            .bind(&row.name)
            .bind(&row.version)
            .bind(&row.manifest_json)
            .bind(&row.package_hash)
            .bind(&row.signature_status)
            .bind(&row.status)
            .bind(&row.last_error)
            .bind(&row.source)
            .bind(row.enabled_at)
            .bind(row.updated_at)
            .bind(&row.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_plugin_status(
        &self,
        id: &str,
        status: &str,
        last_error: Option<&str>,
        enabled_at: Option<i64>,
    ) -> Result<()> {
        sqlx::query("UPDATE plugins SET status = ?, last_error = ?, enabled_at = ?, updated_at = ? WHERE id = ?")
            .bind(status)
            .bind(last_error)
            .bind(enabled_at)
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn replace_plugin_permissions(
        &self,
        plugin_id: &str,
        permissions: &[String],
        granted_by: Option<&str>,
    ) -> Result<()> {
        sqlx::query("DELETE FROM plugin_permissions WHERE plugin_id = ?")
            .bind(plugin_id)
            .execute(&self.pool)
            .await?;
        let now = now_ms();
        for p in permissions {
            sqlx::query("INSERT INTO plugin_permissions (plugin_id, permission, granted_by, granted_at) VALUES (?, ?, ?, ?)")
                .bind(plugin_id)
                .bind(p)
                .bind(granted_by)
                .bind(now)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn delete_plugin(&self, id: &str, purge_data: bool) -> Result<()> {
        sqlx::query("DELETE FROM plugin_permissions WHERE plugin_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        if purge_data {
            sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = ?")
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        sqlx::query("DELETE FROM plugins WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_plugin_kv(&self, plugin_id: &str, key: &str) -> Result<Option<String>> {
        let row =
            sqlx::query("SELECT value_json FROM plugin_kv WHERE plugin_id = ? AND kv_key = ?")
                .bind(plugin_id)
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        match row {
            Some(r) => Ok(Some(r.try_get("value_json")?)),
            None => Ok(None),
        }
    }

    pub async fn plugin_kv_stats(&self, plugin_id: &str) -> Result<(i64, i64)> {
        let row = sqlx::query("SELECT COUNT(*) AS cnt, COALESCE(SUM(LENGTH(value_json)), 0) AS bytes FROM plugin_kv WHERE plugin_id = ?")
            .bind(plugin_id)
            .fetch_one(&self.pool)
            .await?;
        let cnt: i64 = row.try_get("cnt")?;
        let bytes: i64 = row.try_get("bytes")?;
        Ok((cnt, bytes))
    }

    pub async fn set_plugin_kv(&self, plugin_id: &str, key: &str, value: &str) -> Result<()> {
        let exists = sqlx::query("SELECT 1 FROM plugin_kv WHERE plugin_id = ? AND kv_key = ?")
            .bind(plugin_id)
            .bind(key)
            .fetch_optional(&self.pool)
            .await?
            .is_some();
        if exists {
            sqlx::query("UPDATE plugin_kv SET value_json = ?, updated_at = ? WHERE plugin_id = ? AND kv_key = ?")
                .bind(value)
                .bind(now_ms())
                .bind(plugin_id)
                .bind(key)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("INSERT INTO plugin_kv (plugin_id, kv_key, value_json, updated_at) VALUES (?, ?, ?, ?)")
                .bind(plugin_id)
                .bind(key)
                .bind(value)
                .bind(now_ms())
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn delete_plugin_kv(&self, plugin_id: &str, key: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = ? AND kv_key = ?")
            .bind(plugin_id)
            .bind(key)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_plugin_kv_keys(
        &self,
        plugin_id: &str,
        prefix: &str,
        limit: i64,
    ) -> Result<Vec<String>> {
        let pattern = format!("{}%", prefix.replace('%', "\\%").replace('_', "\\_"));
        let rows = sqlx::query("SELECT kv_key FROM plugin_kv WHERE plugin_id = ? AND kv_key LIKE ? ESCAPE '\\' ORDER BY kv_key ASC LIMIT ?")
            .bind(plugin_id)
            .bind(pattern)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.try_get("kv_key")?);
        }
        Ok(out)
    }
}
