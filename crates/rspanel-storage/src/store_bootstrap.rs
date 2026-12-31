//! Storage methods: bootstrap state.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- bootstrap state ----
    pub async fn get_state(&self, key: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT value FROM bootstrap_state WHERE state_key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => Ok(Some(r.try_get::<String, _>("value")?)),
            None => Ok(None),
        }
    }
    pub async fn set_state(&self, key: &str, value: &str) -> Result<()> {
        let now = now_ms();
        // Portable delete+insert (avoids dialect-specific upsert).
        sqlx::query("DELETE FROM bootstrap_state WHERE state_key = ?")
            .bind(key)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO bootstrap_state (state_key, value, updated_at) VALUES (?, ?, ?)")
            .bind(key)
            .bind(value)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn delete_state(&self, key: &str) -> Result<()> {
        sqlx::query("DELETE FROM bootstrap_state WHERE state_key = ?")
            .bind(key)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
