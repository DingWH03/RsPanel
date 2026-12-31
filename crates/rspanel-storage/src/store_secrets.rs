//! Storage methods: encrypted secrets / TOTP.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- encrypted secrets / TOTP ----
    #[allow(clippy::too_many_arguments)]
    pub async fn create_secret(
        &self,
        id: &str,
        name: &str,
        kind: &str,
        ciphertext: &str,
        nonce: &str,
        key_version: i64,
        aad: &str,
        created_by: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO secrets (id, name, kind, ciphertext, nonce, key_version, aad, created_at, updated_at, created_by) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id)
            .bind(name)
            .bind(kind)
            .bind(ciphertext)
            .bind(nonce)
            .bind(key_version)
            .bind(aad)
            .bind(now)
            .bind(now)
            .bind(created_by)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn get_secret(&self, id: &str) -> Result<Option<SecretRow>> {
        let row = sqlx::query(
            "SELECT id, kind, ciphertext, nonce, key_version, aad FROM secrets WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SecretRow {
                id: r.try_get("id")?,
                kind: r.try_get("kind")?,
                ciphertext: r.try_get("ciphertext")?,
                nonce: r.try_get("nonce")?,
                key_version: r.try_get("key_version")?,
                aad: r.try_get("aad")?,
            })),
        }
    }
    pub async fn delete_secret(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM secrets WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn set_totp_pending(&self, user_id: &str, secret_id: &str) -> Result<()> {
        sqlx::query("UPDATE users SET totp_secret_secret_id = ?, totp_enabled = 0, recovery_codes_hash = NULL, totp_last_used_step = NULL, updated_at = ? WHERE id = ?")
            .bind(secret_id)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn enable_user_totp(&self, user_id: &str, recovery_hashes_json: &str) -> Result<()> {
        sqlx::query("UPDATE users SET totp_enabled = 1, recovery_codes_hash = ?, updated_at = ? WHERE id = ?")
            .bind(recovery_hashes_json)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn disable_user_totp(&self, user_id: &str) -> Result<()> {
        sqlx::query("UPDATE users SET totp_enabled = 0, totp_secret_secret_id = NULL, recovery_codes_hash = NULL, totp_last_used_step = NULL, updated_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn get_totp_state(
        &self,
        user_id: &str,
    ) -> Result<(bool, Option<String>, Option<String>, Option<i64>)> {
        let row = sqlx::query("SELECT totp_enabled, totp_secret_secret_id, recovery_codes_hash, totp_last_used_step FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok((false, None, None, None)),
            Some(r) => Ok((
                r.try_get::<i64, _>("totp_enabled").unwrap_or(0) != 0,
                r.try_get("totp_secret_secret_id")?,
                r.try_get("recovery_codes_hash")?,
                r.try_get("totp_last_used_step")?,
            )),
        }
    }
    pub async fn set_totp_last_step(&self, user_id: &str, step: i64) -> Result<()> {
        sqlx::query("UPDATE users SET totp_last_used_step = ? WHERE id = ?")
            .bind(step)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn use_recovery_code(&self, user_id: &str, hash: &str) -> Result<bool> {
        let row = sqlx::query("SELECT recovery_codes_hash FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let raw: Option<String> = row.try_get("recovery_codes_hash")?;
        let Some(raw) = raw else {
            return Ok(false);
        };
        let mut hashes: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        let Some(pos) = hashes.iter().position(|h| h == hash) else {
            return Ok(false);
        };
        hashes.remove(pos);
        sqlx::query("UPDATE users SET recovery_codes_hash = ?, updated_at = ? WHERE id = ?")
            .bind(serde_json::to_string(&hashes).unwrap_or_else(|_| "[]".into()))
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(true)
    }
}
