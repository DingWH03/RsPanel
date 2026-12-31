//! Storage methods: API tokens.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- API tokens ----
    fn map_api_token(r: &sqlx::any::AnyRow) -> Result<ApiTokenRow> {
        Ok(ApiTokenRow {
            id: r.try_get("id")?,
            user_id: r.try_get("user_id")?,
            name: r.try_get("name")?,
            scopes: serde_json::from_str(&r.try_get::<String, _>("scopes_json")?)
                .unwrap_or_default(),
            host_scope: serde_json::from_str(&r.try_get::<String, _>("host_scope_json")?)
                .unwrap_or(serde_json::json!({"type":"all"})),
            created_at: r.try_get("created_at")?,
            last_used_at: r.try_get("last_used_at")?,
            expires_at: r.try_get("expires_at")?,
            revoked_at: r.try_get("revoked_at")?,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn create_api_token(
        &self,
        id: &str,
        user_id: &str,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        host_scope: &serde_json::Value,
        expires_at: Option<i64>,
    ) -> Result<()> {
        sqlx::query("INSERT INTO api_tokens (id, user_id, name, token_hash, scopes_json, host_scope_json, created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id)
            .bind(user_id)
            .bind(name)
            .bind(token_hash)
            .bind(serde_json::to_string(scopes).unwrap_or_else(|_| "[]".into()))
            .bind(serde_json::to_string(host_scope).unwrap_or_else(|_| "{\"type\":\"all\"}".into()))
            .bind(now_ms())
            .bind(expires_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_api_tokens(&self, user_id: &str) -> Result<Vec<ApiTokenRow>> {
        let rows =
            sqlx::query("SELECT * FROM api_tokens WHERE user_id = ? ORDER BY created_at DESC")
                .bind(user_id)
                .fetch_all(&self.pool)
                .await?;
        rows.iter().map(Self::map_api_token).collect()
    }
    pub async fn get_api_token_by_hash(
        &self,
        id: &str,
        token_hash: &str,
    ) -> Result<Option<ApiTokenRow>> {
        let row = sqlx::query(
            "SELECT * FROM api_tokens WHERE id = ? AND token_hash = ? AND revoked_at IS NULL",
        )
        .bind(id)
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(Self::map_api_token).transpose()
    }
    pub async fn touch_api_token(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_api_token(&self, id: &str, user_id: &str) -> Result<bool> {
        let res = sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
}
