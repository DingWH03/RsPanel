//! Storage methods: idempotency keys for mutating HTTP requests.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

#[derive(Debug, Clone)]
pub struct IdempotencyRow {
    pub user_id: String,
    pub host_id: String,
    pub scope: String,
    pub idem_key: String,
    pub request_hash: String,
    pub status_code: Option<i64>,
    pub response_body: Option<String>,
    pub content_type: Option<String>,
    pub location: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
}

impl Store {
    pub async fn get_idempotency_key(
        &self,
        user_id: &str,
        host_id: &str,
        scope: &str,
        idem_key: &str,
    ) -> Result<Option<IdempotencyRow>> {
        let row = sqlx::query(
            "SELECT * FROM idempotency_keys WHERE user_id = ? AND host_id = ? AND scope = ? AND idem_key = ?",
        )
        .bind(user_id)
        .bind(host_id)
        .bind(scope)
        .bind(idem_key)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some(r) => Ok(Some(IdempotencyRow {
                user_id: r.try_get("user_id")?,
                host_id: r.try_get("host_id")?,
                scope: r.try_get("scope")?,
                idem_key: r.try_get("idem_key")?,
                request_hash: r.try_get("request_hash")?,
                status_code: r.try_get("status_code")?,
                response_body: r.try_get("response_body")?,
                content_type: r.try_get("content_type")?,
                location: r.try_get("location")?,
                created_at: r.try_get("created_at")?,
                expires_at: r.try_get("expires_at")?,
            })),
            None => Ok(None),
        }
    }

    pub async fn put_idempotency_key(&self, row: &IdempotencyRow) -> Result<bool> {
        match sqlx::query(
            "INSERT INTO idempotency_keys (user_id, host_id, scope, idem_key, request_hash, status_code, response_body, content_type, location, created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&row.user_id)
        .bind(&row.host_id)
        .bind(&row.scope)
        .bind(&row.idem_key)
        .bind(&row.request_hash)
        .bind(row.status_code)
        .bind(&row.response_body)
        .bind(&row.content_type)
        .bind(&row.location)
        .bind(row.created_at)
        .bind(row.expires_at)
        .execute(&self.pool)
        .await
        {
            Ok(_) => Ok(true),
            Err(e) => {
                if self
                    .get_idempotency_key(&row.user_id, &row.host_id, &row.scope, &row.idem_key)
                    .await?
                    .is_some()
                {
                    Ok(false)
                } else {
                    Err(e.into())
                }
            }
        }
    }

    pub async fn delete_idempotency_key(
        &self,
        user_id: &str,
        host_id: &str,
        scope: &str,
        idem_key: &str,
    ) -> Result<()> {
        sqlx::query(
            "DELETE FROM idempotency_keys WHERE user_id = ? AND host_id = ? AND scope = ? AND idem_key = ?",
        )
        .bind(user_id)
        .bind(host_id)
        .bind(scope)
        .bind(idem_key)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn prune_idempotency_keys(&self) -> Result<u64> {
        let res = sqlx::query("DELETE FROM idempotency_keys WHERE expires_at < ?")
            .bind(now_ms())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
}
