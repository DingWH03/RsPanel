//! Storage methods: sites.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- sites ----
    pub async fn list_sites(&self, host_id: Option<&str>) -> Result<Vec<SiteRow>> {
        let rows = if let Some(h) = host_id {
            sqlx::query("SELECT * FROM sites WHERE host_id = ? ORDER BY created_at DESC")
                .bind(h)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM sites ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter()
            .map(|r| {
                Ok(SiteRow {
                    id: r.try_get("id")?,
                    host_id: r.try_get("host_id")?,
                    name: r.try_get("name")?,
                    kind: r.try_get("kind")?,
                    domains: serde_json::from_str(&r.try_get::<String, _>("domains_json")?)
                        .unwrap_or_default(),
                    listen_port: r.try_get::<i64, _>("listen_port")? as u16,
                    root_path: r.try_get("root_path")?,
                    upstream: r.try_get("upstream")?,
                    ssl_enabled: parse_bool_i64(r.try_get::<i64, _>("ssl_enabled")?),
                    status: r.try_get("status")?,
                    last_error: r.try_get("last_error")?,
                    created_at: r.try_get("created_at")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
    pub async fn insert_site(&self, s: &SiteRow) -> Result<()> {
        sqlx::query("INSERT INTO sites (id, host_id, name, kind, domains_json, listen_port, root_path, upstream, ssl_enabled, status, last_error, created_at, updated_at, version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)")
            .bind(&s.id).bind(&s.host_id).bind(&s.name).bind(&s.kind).bind(serde_json::to_string(&s.domains).unwrap_or_default())
            .bind(s.listen_port as i64).bind(&s.root_path).bind(&s.upstream).bind(if s.ssl_enabled {1i64} else {0i64})
            .bind(&s.status).bind(&s.last_error).bind(s.created_at).bind(s.updated_at)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn delete_site(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM site_states WHERE site_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM site_versions WHERE site_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM sites WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_site(&self, id: &str) -> Result<Option<SiteRow>> {
        let rows = self.list_sites(None).await?;
        Ok(rows.into_iter().find(|s| s.id == id))
    }

    pub async fn update_site(&self, s: &SiteRow) -> Result<bool> {
        let res = sqlx::query("UPDATE sites SET name = ?, kind = ?, domains_json = ?, listen_port = ?, root_path = ?, upstream = ?, ssl_enabled = ?, status = ?, last_error = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(&s.name)
            .bind(&s.kind)
            .bind(serde_json::to_string(&s.domains).unwrap_or_default())
            .bind(s.listen_port as i64)
            .bind(&s.root_path)
            .bind(&s.upstream)
            .bind(if s.ssl_enabled { 1i64 } else { 0i64 })
            .bind(&s.status)
            .bind(&s.last_error)
            .bind(s.updated_at)
            .bind(&s.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn set_site_status(
        &self,
        id: &str,
        status: &str,
        last_error: Option<&str>,
    ) -> Result<()> {
        sqlx::query("UPDATE sites SET status = ?, last_error = ?, updated_at = ? WHERE id = ?")
            .bind(status)
            .bind(last_error)
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_site_state(&self, site_id: &str) -> Result<Option<SiteStateRow>> {
        let row = sqlx::query("SELECT * FROM site_states WHERE site_id = ?")
            .bind(site_id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SiteStateRow {
                site_id: r.try_get("site_id")?,
                certificate_id: r.try_get("certificate_id")?,
                options: r
                    .try_get::<Option<String>, _>("options_json")?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_else(|| serde_json::json!({})),
                desired_config_hash: r.try_get("desired_config_hash")?,
                observed_config_hash: r.try_get("observed_config_hash")?,
                drift: parse_bool_i64(r.try_get::<i64, _>("drift")?),
                updated_at: r.try_get("updated_at")?,
            })),
        }
    }

    pub async fn upsert_site_state(&self, state: &SiteStateRow) -> Result<()> {
        sqlx::query("DELETE FROM site_states WHERE site_id = ?")
            .bind(&state.site_id)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO site_states (site_id, certificate_id, options_json, desired_config_hash, observed_config_hash, drift, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
            .bind(&state.site_id)
            .bind(&state.certificate_id)
            .bind(state.options.to_string())
            .bind(&state.desired_config_hash)
            .bind(&state.observed_config_hash)
            .bind(if state.drift { 1i64 } else { 0i64 })
            .bind(state.updated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn insert_site_version(&self, v: &SiteVersionRow) -> Result<()> {
        sqlx::query("INSERT INTO site_versions (id, site_id, version, config_hash, spec_json, action, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&v.id)
            .bind(&v.site_id)
            .bind(v.version)
            .bind(&v.config_hash)
            .bind(v.spec.to_string())
            .bind(&v.action)
            .bind(&v.created_by)
            .bind(v.created_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_site_versions(
        &self,
        site_id: &str,
        limit: i64,
    ) -> Result<Vec<SiteVersionRow>> {
        let rows = sqlx::query(
            "SELECT * FROM site_versions WHERE site_id = ? ORDER BY version DESC LIMIT ?",
        )
        .bind(site_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(SiteVersionRow {
                    id: r.try_get("id")?,
                    site_id: r.try_get("site_id")?,
                    version: r.try_get("version")?,
                    config_hash: r.try_get("config_hash")?,
                    spec: serde_json::from_str(&r.try_get::<String, _>("spec_json")?)
                        .unwrap_or_default(),
                    action: r.try_get("action")?,
                    created_by: r.try_get("created_by")?,
                    created_at: r.try_get("created_at")?,
                })
            })
            .collect()
    }

    pub async fn get_site_version(
        &self,
        site_id: &str,
        version: i64,
    ) -> Result<Option<SiteVersionRow>> {
        let row = sqlx::query("SELECT * FROM site_versions WHERE site_id = ? AND version = ?")
            .bind(site_id)
            .bind(version)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SiteVersionRow {
                id: r.try_get("id")?,
                site_id: r.try_get("site_id")?,
                version: r.try_get("version")?,
                config_hash: r.try_get("config_hash")?,
                spec: serde_json::from_str(&r.try_get::<String, _>("spec_json")?)
                    .unwrap_or_default(),
                action: r.try_get("action")?,
                created_by: r.try_get("created_by")?,
                created_at: r.try_get("created_at")?,
            })),
        }
    }

    fn map_certificate(r: &sqlx::any::AnyRow) -> Result<CertificateRow> {
        Ok(CertificateRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            name: r.try_get("name")?,
            domains: serde_json::from_str(&r.try_get::<String, _>("domains_json")?)
                .unwrap_or_default(),
            source: r.try_get("source")?,
            issuer: r.try_get("issuer")?,
            not_before: r.try_get("not_before")?,
            not_after: r.try_get("not_after")?,
            key_secret_id: r.try_get("key_secret_id")?,
            acme_config: r
                .try_get::<Option<String>, _>("acme_config_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            auto_renew: parse_bool_i64(r.try_get::<i64, _>("auto_renew")?),
            status: r.try_get("status")?,
            observed: r
                .try_get::<Option<String>, _>("observed_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }

    pub async fn list_certificates(&self, host_id: Option<&str>) -> Result<Vec<CertificateRow>> {
        let rows = if let Some(h) = host_id {
            sqlx::query("SELECT * FROM certificates WHERE host_id = ? ORDER BY created_at DESC")
                .bind(h)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM certificates ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_certificate).collect()
    }

    pub async fn get_certificate(&self, id: &str) -> Result<Option<CertificateRow>> {
        let row = sqlx::query("SELECT * FROM certificates WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_certificate).transpose()
    }

    pub async fn insert_certificate(&self, c: &CertificateRow) -> Result<()> {
        sqlx::query("INSERT INTO certificates (id, host_id, name, domains_json, source, issuer, not_before, not_after, key_secret_id, acme_config_json, auto_renew, status, observed_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&c.id)
            .bind(&c.host_id)
            .bind(&c.name)
            .bind(serde_json::to_string(&c.domains).unwrap_or_default())
            .bind(&c.source)
            .bind(&c.issuer)
            .bind(c.not_before)
            .bind(c.not_after)
            .bind(&c.key_secret_id)
            .bind(c.acme_config.as_ref().map(|v| v.to_string()))
            .bind(if c.auto_renew { 1i64 } else { 0i64 })
            .bind(&c.status)
            .bind(c.observed.as_ref().map(|v| v.to_string()))
            .bind(c.created_at)
            .bind(c.updated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_certificate(&self, c: &CertificateRow) -> Result<bool> {
        let res = sqlx::query("UPDATE certificates SET name = ?, domains_json = ?, issuer = ?, not_before = ?, not_after = ?, auto_renew = ?, status = ?, observed_json = ?, updated_at = ? WHERE id = ?")
            .bind(&c.name)
            .bind(serde_json::to_string(&c.domains).unwrap_or_default())
            .bind(&c.issuer)
            .bind(c.not_before)
            .bind(c.not_after)
            .bind(if c.auto_renew { 1i64 } else { 0i64 })
            .bind(&c.status)
            .bind(c.observed.as_ref().map(|v| v.to_string()))
            .bind(c.updated_at)
            .bind(&c.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn delete_certificate(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM certificates WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
}
