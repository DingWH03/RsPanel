//! Storage methods: settings.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- settings ----
    pub async fn get_setting(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let row = sqlx::query("SELECT value_json FROM settings WHERE setting_key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row
            .and_then(|r| r.try_get::<String, _>("value_json").ok())
            .and_then(|s| serde_json::from_str(&s).ok()))
    }
    pub async fn set_setting(
        &self,
        key: &str,
        value: &serde_json::Value,
        updated_by: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("DELETE FROM settings WHERE setting_key = ?")
            .bind(key)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO settings (setting_key, value_json, updated_at, updated_by) VALUES (?, ?, ?, ?)")
            .bind(key).bind(serde_json::to_string(value).unwrap_or_default()).bind(now).bind(updated_by)
            .execute(&self.pool).await?;
        Ok(())
    }
}
