//! Storage methods: hosts.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- hosts ----
    pub async fn list_hosts(&self) -> Result<Vec<HostRow>> {
        let rows = sqlx::query("SELECT * FROM hosts ORDER BY id ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(HostRow {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    status: r.try_get("status")?,
                    transport: r.try_get("transport")?,
                    os_info: json_opt(r.try_get("os_info_json")?),
                    agent_version: r.try_get("agent_version")?,
                    last_seen_at: r.try_get("last_seen_at")?,
                    host_group_id: r.try_get("host_group_id")?,
                })
            })
            .collect()
    }
    pub async fn get_host(&self, id: &str) -> Result<Option<HostRow>> {
        Ok(self.list_hosts().await?.into_iter().find(|h| h.id == id))
    }
    pub async fn update_host_status(
        &self,
        id: &str,
        status: &str,
        os_info: Option<&serde_json::Value>,
        agent_version: Option<&str>,
        last_seen_at: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE hosts SET status = ?, os_info_json = ?, agent_version = ?, last_seen_at = ?, updated_at = ? WHERE id = ?")
            .bind(status).bind(os_info.map(|v| serde_json::to_string(v).unwrap_or_default()))
            .bind(agent_version).bind(last_seen_at).bind(now_ms()).bind(id)
            .execute(&self.pool).await?;
        Ok(())
    }
}
