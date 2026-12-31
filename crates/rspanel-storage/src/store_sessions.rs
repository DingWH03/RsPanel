//! Storage methods: sessions.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- sessions ----
    #[allow(clippy::too_many_arguments)]
    pub async fn create_session(
        &self,
        id: &str,
        user_id: &str,
        token_hash: &str,
        csrf_hash: &str,
        expires_at: i64,
        idle_expires_at: i64,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO sessions (id, user_id, token_hash, csrf_hash, created_at, last_seen_at, expires_at, idle_expires_at, ip, user_agent) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id).bind(user_id).bind(token_hash).bind(csrf_hash).bind(now).bind(now).bind(expires_at).bind(idle_expires_at).bind(ip).bind(user_agent)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn get_session_by_token_hash(&self, token_hash: &str) -> Result<Option<SessionRow>> {
        let row = sqlx::query("SELECT * FROM sessions WHERE token_hash = ? AND revoked_at IS NULL")
            .bind(token_hash)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SessionRow {
                id: r.try_get("id")?,
                user_id: r.try_get("user_id")?,
                csrf_hash: r.try_get("csrf_hash")?,
                created_at: r.try_get("created_at")?,
                last_seen_at: r.try_get("last_seen_at")?,
                expires_at: r.try_get("expires_at")?,
                idle_expires_at: r.try_get("idle_expires_at")?,
                ip: r.try_get("ip")?,
                user_agent: r.try_get("user_agent")?,
            })),
        }
    }
    pub async fn touch_session(&self, id: &str, idle_expires_at: i64) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE sessions SET last_seen_at = ?, idle_expires_at = ? WHERE id = ?")
            .bind(now)
            .bind(idle_expires_at)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_session_csrf(&self, id: &str, csrf_hash: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET csrf_hash = ? WHERE id = ?")
            .bind(csrf_hash)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_session(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_user_sessions(&self, user_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE user_id = ?")
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_sessions(&self, user_id: &str) -> Result<Vec<SessionRow>> {
        let rows = sqlx::query("SELECT * FROM sessions WHERE user_id = ? AND revoked_at IS NULL ORDER BY created_at DESC")
            .bind(user_id).fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(SessionRow {
                    id: r.try_get("id")?,
                    user_id: r.try_get("user_id")?,
                    csrf_hash: r.try_get("csrf_hash")?,
                    created_at: r.try_get("created_at")?,
                    last_seen_at: r.try_get("last_seen_at")?,
                    expires_at: r.try_get("expires_at")?,
                    idle_expires_at: r.try_get("idle_expires_at")?,
                    ip: r.try_get("ip")?,
                    user_agent: r.try_get("user_agent")?,
                })
            })
            .collect()
    }

    pub async fn revoke_other_sessions(&self, user_id: &str, keep_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND id <> ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(user_id)
            .bind(keep_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_session_for_user(&self, id: &str, user_id: &str) -> Result<bool> {
        let res = sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn update_profile(
        &self,
        user_id: &str,
        display_name: &str,
        email: Option<&str>,
    ) -> Result<()> {
        sqlx::query("UPDATE users SET display_name = ?, email = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(display_name)
            .bind(email)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_login_failure_state(&self, user_id: &str) -> Result<(i64, Option<i64>)> {
        let row = sqlx::query("SELECT failed_login_count, locked_until FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => Ok((
                r.try_get::<i64, _>("failed_login_count").unwrap_or(0),
                r.try_get::<Option<i64>, _>("locked_until").ok().flatten(),
            )),
            None => Ok((0, None)),
        }
    }
    pub async fn record_login_failure(
        &self,
        user_id: &str,
        threshold: i64,
        lock_ms: i64,
    ) -> Result<(i64, Option<i64>)> {
        let (count, _) = self.get_login_failure_state(user_id).await?;
        let next = count + 1;
        let locked_until = if next >= threshold {
            Some(now_ms() + lock_ms)
        } else {
            None
        };
        sqlx::query("UPDATE users SET failed_login_count = ?, locked_until = ?, updated_at = ? WHERE id = ?")
            .bind(next)
            .bind(locked_until)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok((next, locked_until))
    }
    pub async fn reset_login_failures(&self, user_id: &str) -> Result<()> {
        sqlx::query("UPDATE users SET failed_login_count = 0, locked_until = NULL, updated_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
