//! Storage methods: app store sources / snapshots / cache.
use crate::*;
use sqlx::Row;

impl Store {
    // ---- app store sources / snapshots / cache ----
    fn map_app_source(r: &sqlx::any::AnyRow) -> Result<AppSourceRow> {
        Ok(AppSourceRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            kind: r.try_get("kind")?,
            url: r.try_get("url")?,
            git_ref: r.try_get("git_ref")?,
            trust_mode: r.try_get("trust_mode")?,
            pinned_fingerprint: r.try_get("pinned_fingerprint")?,
            pending_fingerprint: r.try_get("pending_fingerprint")?,
            auth_secret_id: r.try_get("auth_secret_id")?,
            enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
            auto_sync: parse_bool_i64(r.try_get::<i64, _>("auto_sync")?),
            sync_interval_hours: r.try_get("sync_interval_hours")?,
            last_sync_at: r.try_get("last_sync_at")?,
            last_commit: r.try_get("last_commit")?,
            last_index_sha256: r.try_get("last_index_sha256")?,
            last_error: r.try_get("last_error")?,
            created_by: r.try_get("created_by")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }
    pub async fn list_app_sources(&self) -> Result<Vec<AppSourceRow>> {
        let rows = sqlx::query("SELECT * FROM app_sources ORDER BY CASE WHEN kind = 'official' THEN 0 ELSE 1 END, name ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_app_source).collect()
    }
    pub async fn get_app_source(&self, id: &str) -> Result<Option<AppSourceRow>> {
        let row = sqlx::query("SELECT * FROM app_sources WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_app_source).transpose()
    }
    pub async fn insert_app_source(&self, s: &AppSourceRow) -> Result<()> {
        sqlx::query("INSERT INTO app_sources (id, name, kind, url, git_ref, trust_mode, pinned_fingerprint, pending_fingerprint, auth_secret_id, enabled, auto_sync, sync_interval_hours, last_sync_at, last_commit, last_index_sha256, last_error, created_by, created_at, updated_at, version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)")
            .bind(&s.id)
            .bind(&s.name)
            .bind(&s.kind)
            .bind(&s.url)
            .bind(&s.git_ref)
            .bind(&s.trust_mode)
            .bind(&s.pinned_fingerprint)
            .bind(&s.pending_fingerprint)
            .bind(&s.auth_secret_id)
            .bind(if s.enabled { 1i64 } else { 0i64 })
            .bind(if s.auto_sync { 1i64 } else { 0i64 })
            .bind(s.sync_interval_hours)
            .bind(s.last_sync_at)
            .bind(&s.last_commit)
            .bind(&s.last_index_sha256)
            .bind(&s.last_error)
            .bind(&s.created_by)
            .bind(s.created_at)
            .bind(s.updated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_app_source(&self, s: &AppSourceRow) -> Result<bool> {
        let res = sqlx::query("UPDATE app_sources SET name = ?, url = ?, git_ref = ?, trust_mode = ?, pinned_fingerprint = ?, pending_fingerprint = ?, auth_secret_id = ?, enabled = ?, auto_sync = ?, sync_interval_hours = ?, last_sync_at = ?, last_commit = ?, last_index_sha256 = ?, last_error = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(&s.name)
            .bind(&s.url)
            .bind(&s.git_ref)
            .bind(&s.trust_mode)
            .bind(&s.pinned_fingerprint)
            .bind(&s.pending_fingerprint)
            .bind(&s.auth_secret_id)
            .bind(if s.enabled { 1i64 } else { 0i64 })
            .bind(if s.auto_sync { 1i64 } else { 0i64 })
            .bind(s.sync_interval_hours)
            .bind(s.last_sync_at)
            .bind(&s.last_commit)
            .bind(&s.last_index_sha256)
            .bind(&s.last_error)
            .bind(s.updated_at)
            .bind(&s.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_app_source(&self, id: &str) -> Result<bool> {
        sqlx::query("DELETE FROM app_catalog_cache WHERE source_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM app_source_snapshots WHERE source_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        let res = sqlx::query("DELETE FROM app_sources WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    fn map_app_snapshot(r: &sqlx::any::AnyRow) -> Result<AppSourceSnapshotRow> {
        Ok(AppSourceSnapshotRow {
            id: r.try_get("id")?,
            source_id: r.try_get("source_id")?,
            commit_sha: r.try_get("commit_sha")?,
            index_sha256: r.try_get("index_sha256")?,
            store_meta: serde_json::from_str(&r.try_get::<String, _>("store_meta_json")?)
                .unwrap_or_default(),
            signature_status: r.try_get("signature_status")?,
            trusted_fingerprint: r.try_get("trusted_fingerprint")?,
            status: r.try_get("status")?,
            error: r.try_get("error")?,
            fetched_at: r.try_get("fetched_at")?,
            activated_at: r.try_get("activated_at")?,
        })
    }
    pub async fn insert_app_snapshot(&self, s: &AppSourceSnapshotRow) -> Result<()> {
        sqlx::query("INSERT INTO app_source_snapshots (id, source_id, commit_sha, index_sha256, store_meta_json, signature_status, trusted_fingerprint, status, error, fetched_at, activated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&s.id)
            .bind(&s.source_id)
            .bind(&s.commit_sha)
            .bind(&s.index_sha256)
            .bind(s.store_meta.to_string())
            .bind(&s.signature_status)
            .bind(&s.trusted_fingerprint)
            .bind(&s.status)
            .bind(&s.error)
            .bind(s.fetched_at)
            .bind(s.activated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_app_snapshots(&self, source_id: &str) -> Result<Vec<AppSourceSnapshotRow>> {
        let rows = sqlx::query(
            "SELECT * FROM app_source_snapshots WHERE source_id = ? ORDER BY fetched_at DESC",
        )
        .bind(source_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_app_snapshot).collect()
    }
    pub async fn activate_app_snapshot(
        &self,
        source_id: &str,
        snapshot_id: &str,
        now: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE app_source_snapshots SET status = 'superseded' WHERE source_id = ? AND status = 'active' AND id <> ?")
            .bind(source_id)
            .bind(snapshot_id)
            .execute(&self.pool)
            .await?;
        sqlx::query(
            "UPDATE app_source_snapshots SET status = 'active', activated_at = ? WHERE id = ?",
        )
        .bind(now)
        .bind(snapshot_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    pub async fn delete_app_snapshot(&self, id: &str) -> Result<bool> {
        sqlx::query("DELETE FROM app_catalog_cache WHERE snapshot_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        let res = sqlx::query("DELETE FROM app_source_snapshots WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn has_active_app_sync_job(&self, source_id: &str) -> Result<bool> {
        let row = sqlx::query("SELECT COUNT(*) AS cnt FROM jobs WHERE kind = 'app-store.sync' AND target_id = ? AND status IN ('queued', 'running', 'reconciling', 'cancelling')")
            .bind(source_id)
            .fetch_one(&self.pool)
            .await?;
        let cnt: i64 = row.try_get("cnt")?;
        Ok(cnt > 0)
    }

    pub async fn insert_app_catalog_row(&self, r: &AppCatalogCacheRow) -> Result<()> {
        sqlx::query("INSERT INTO app_catalog_cache (snapshot_id, source_id, app_id, version, name, summary, categories_json, icon_path, manifest_json, manifest_sha256, compose_sha256, min_rspanel_version, deprecated, signature_status, synced_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&r.snapshot_id)
            .bind(&r.source_id)
            .bind(&r.app_id)
            .bind(&r.version)
            .bind(&r.name)
            .bind(&r.summary)
            .bind(serde_json::to_string(&r.categories).unwrap_or_default())
            .bind(&r.icon_path)
            .bind(r.manifest.to_string())
            .bind(&r.manifest_sha256)
            .bind(&r.compose_sha256)
            .bind(&r.min_rspanel_version)
            .bind(if r.deprecated { 1i64 } else { 0i64 })
            .bind(&r.signature_status)
            .bind(r.synced_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_catalog_cache_active(
        &self,
        source_id: Option<&str>,
    ) -> Result<Vec<AppCatalogCacheRow>> {
        let sql = if source_id.is_some() {
            "SELECT c.* FROM app_catalog_cache c JOIN app_source_snapshots s ON c.snapshot_id = s.id AND s.status = 'active' JOIN app_sources src ON src.id = c.source_id AND src.enabled = 1 WHERE c.source_id = ? ORDER BY c.app_id ASC, c.version DESC"
        } else {
            "SELECT c.* FROM app_catalog_cache c JOIN app_source_snapshots s ON c.snapshot_id = s.id AND s.status = 'active' JOIN app_sources src ON src.id = c.source_id AND src.enabled = 1 ORDER BY c.app_id ASC, c.version DESC"
        };
        let mut q = sqlx::query(sql);
        if let Some(id) = source_id {
            q = q.bind(id);
        }
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(AppCatalogCacheRow {
                    snapshot_id: r.try_get("snapshot_id")?,
                    source_id: r.try_get("source_id")?,
                    app_id: r.try_get("app_id")?,
                    version: r.try_get("version")?,
                    name: r.try_get("name")?,
                    summary: r.try_get("summary")?,
                    categories: serde_json::from_str(&r.try_get::<String, _>("categories_json")?)
                        .unwrap_or_default(),
                    icon_path: r.try_get("icon_path")?,
                    manifest: serde_json::from_str(&r.try_get::<String, _>("manifest_json")?)
                        .unwrap_or_default(),
                    manifest_sha256: r.try_get("manifest_sha256")?,
                    compose_sha256: r.try_get("compose_sha256")?,
                    min_rspanel_version: r.try_get("min_rspanel_version")?,
                    deprecated: parse_bool_i64(r.try_get::<i64, _>("deprecated")?),
                    signature_status: r.try_get("signature_status")?,
                    synced_at: r.try_get("synced_at")?,
                })
            })
            .collect()
    }

    pub async fn get_catalog_cache_row(
        &self,
        snapshot_id: &str,
        app_id: &str,
        version: &str,
    ) -> Result<Option<AppCatalogCacheRow>> {
        let row = sqlx::query(
            "SELECT * FROM app_catalog_cache WHERE snapshot_id = ? AND app_id = ? AND version = ?",
        )
        .bind(snapshot_id)
        .bind(app_id)
        .bind(version)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(AppCatalogCacheRow {
                snapshot_id: r.try_get("snapshot_id")?,
                source_id: r.try_get("source_id")?,
                app_id: r.try_get("app_id")?,
                version: r.try_get("version")?,
                name: r.try_get("name")?,
                summary: r.try_get("summary")?,
                categories: serde_json::from_str(&r.try_get::<String, _>("categories_json")?)
                    .unwrap_or_default(),
                icon_path: r.try_get("icon_path")?,
                manifest: serde_json::from_str(&r.try_get::<String, _>("manifest_json")?)
                    .unwrap_or_default(),
                manifest_sha256: r.try_get("manifest_sha256")?,
                compose_sha256: r.try_get("compose_sha256")?,
                min_rspanel_version: r.try_get("min_rspanel_version")?,
                deprecated: parse_bool_i64(r.try_get::<i64, _>("deprecated")?),
                signature_status: r.try_get("signature_status")?,
                synced_at: r.try_get("synced_at")?,
            })),
        }
    }
}
