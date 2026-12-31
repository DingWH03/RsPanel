//! Storage methods: users / roles.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- users / roles ----
    pub async fn count_users(&self) -> Result<i64> {
        let row = sqlx::query("SELECT COUNT(*) AS c FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<i64, _>("c")?)
    }
    fn map_user(row: &sqlx::any::AnyRow) -> Result<UserRow> {
        Ok(UserRow {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
            email: row.try_get("email")?,
            password_hash: row.try_get("password_hash")?,
            status: row.try_get("status")?,
            totp_enabled: parse_bool_i64(row.try_get::<i64, _>("totp_enabled")?),
            last_login_at: row.try_get("last_login_at")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
    pub async fn create_user(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        email: Option<&str>,
        password_hash: &str,
        status: &str,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO users (id, username, display_name, email, password_hash, status, totp_enabled, created_at, updated_at, version) VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, 1)")
            .bind(id).bind(username).bind(display_name).bind(email).bind(password_hash).bind(status).bind(now).bind(now)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn get_user_by_username(&self, username: &str) -> Result<Option<UserRow>> {
        let row = sqlx::query("SELECT * FROM users WHERE username = ?")
            .bind(username)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_user).transpose()
    }
    pub async fn get_user_by_id(&self, id: &str) -> Result<Option<UserRow>> {
        let row = sqlx::query("SELECT * FROM users WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_user).transpose()
    }
    pub async fn list_users(&self) -> Result<Vec<UserRow>> {
        let rows = sqlx::query("SELECT * FROM users ORDER BY created_at ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_user).collect()
    }
    pub async fn update_last_login(&self, id: &str) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE users SET last_login_at = ?, updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_password(&self, id: &str, password_hash: &str) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE users SET password_hash = ?, updated_at = ?, version = version + 1 WHERE id = ?").bind(password_hash).bind(now).bind(id).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn update_user(
        &self,
        id: &str,
        display_name: &str,
        email: Option<&str>,
        status: &str,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE users SET display_name = ?, email = ?, status = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(display_name).bind(email).bind(status).bind(now).bind(id).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn delete_user(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM user_roles WHERE user_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM users WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_roles(&self) -> Result<Vec<RoleRow>> {
        let rows = sqlx::query("SELECT * FROM roles ORDER BY built_in DESC, name ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(RoleRow {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    description: r.try_get("description")?,
                    built_in: parse_bool_i64(r.try_get::<i64, _>("built_in")?),
                    permissions: serde_json::from_str(&r.try_get::<String, _>("permissions_json")?)
                        .unwrap_or_default(),
                })
            })
            .collect()
    }
    pub async fn create_role(
        &self,
        id: &str,
        name: &str,
        description: &str,
        permissions: &[String],
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO roles (id, name, description, built_in, permissions_json, created_at, updated_at, version) VALUES (?, ?, ?, 0, ?, ?, ?, 1)")
            .bind(id).bind(name).bind(description).bind(serde_json::to_string(permissions).unwrap_or_else(|_| "[]".into())).bind(now).bind(now)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn assign_role(&self, user_id: &str, role_id: &str) -> Result<()> {
        let now = now_ms();
        sqlx::query(
            "DELETE FROM user_roles WHERE user_id = ? AND role_id = ? AND scope_type = 'global'",
        )
        .bind(user_id)
        .bind(role_id)
        .execute(&self.pool)
        .await?;
        sqlx::query("INSERT INTO user_roles (user_id, role_id, scope_type, scope_id, created_at) VALUES (?, ?, 'global', '', ?)")
            .bind(user_id).bind(role_id).bind(now).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn clear_user_roles(&self, user_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM user_roles WHERE user_id = ?")
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn role_bindings(&self, user_id: &str) -> Result<Vec<RoleBindingRow>> {
        let rows = sqlx::query("SELECT r.id AS role_id, r.name AS role_name, ur.scope_type, ur.scope_id, r.permissions_json FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = ?")
            .bind(user_id).fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(RoleBindingRow {
                    role_id: r.try_get("role_id")?,
                    role_name: r.try_get("role_name")?,
                    scope_type: r.try_get("scope_type")?,
                    scope_id: r.try_get("scope_id")?,
                    permissions: serde_json::from_str(&r.try_get::<String, _>("permissions_json")?)
                        .unwrap_or_default(),
                })
            })
            .collect()
    }
    pub async fn user_permissions(&self, user_id: &str) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for b in self.role_bindings(user_id).await? {
            for p in b.permissions {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        Ok(out)
    }
}
