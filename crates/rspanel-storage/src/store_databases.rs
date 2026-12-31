//! Storage methods: database instances / accounts.
use crate::*;
use sqlx::Row;

impl Store {
    // ---- database instances / accounts ----
    fn map_database_instance(r: &sqlx::any::AnyRow) -> Result<DatabaseInstanceRow> {
        Ok(DatabaseInstanceRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            engine: r.try_get("engine")?,
            version: r.try_get("version")?,
            name: r.try_get("name")?,
            listen_host: r.try_get("listen_host")?,
            port: r.try_get::<i64, _>("port")? as u16,
            service_name: r.try_get("service_name")?,
            managed: r.try_get("managed")?,
            status: r.try_get("status")?,
            admin_user: r.try_get("admin_user")?,
            admin_secret_id: r.try_get("admin_secret_id")?,
            config: r
                .try_get::<Option<String>, _>("config_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            observed: r
                .try_get::<Option<String>, _>("observed_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            last_checked_at: r.try_get("last_checked_at")?,
            last_error: r.try_get("last_error")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
            row_version: r.try_get("row_version")?,
        })
    }

    pub async fn list_database_instances(
        &self,
        host_id: Option<&str>,
    ) -> Result<Vec<DatabaseInstanceRow>> {
        let rows = if let Some(host) = host_id {
            sqlx::query(
                "SELECT * FROM database_instances WHERE host_id = ? ORDER BY created_at DESC",
            )
            .bind(host)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query("SELECT * FROM database_instances ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_database_instance).collect()
    }
    pub async fn get_database_instance(&self, id: &str) -> Result<Option<DatabaseInstanceRow>> {
        let row = sqlx::query("SELECT * FROM database_instances WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_database_instance).transpose()
    }
    pub async fn find_database_instance(
        &self,
        host_id: &str,
        engine: &str,
        port: u16,
    ) -> Result<Option<DatabaseInstanceRow>> {
        let row = sqlx::query(
            "SELECT * FROM database_instances WHERE host_id = ? AND engine = ? AND port = ?",
        )
        .bind(host_id)
        .bind(engine)
        .bind(port as i64)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(Self::map_database_instance).transpose()
    }
    pub async fn insert_database_instance(&self, d: &DatabaseInstanceRow) -> Result<()> {
        sqlx::query("INSERT INTO database_instances (id, host_id, engine, version, name, listen_host, port, service_name, managed, status, admin_user, admin_secret_id, config_json, observed_json, last_checked_at, last_error, created_at, updated_at, row_version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&d.id)
            .bind(&d.host_id)
            .bind(&d.engine)
            .bind(&d.version)
            .bind(&d.name)
            .bind(&d.listen_host)
            .bind(d.port as i64)
            .bind(&d.service_name)
            .bind(&d.managed)
            .bind(&d.status)
            .bind(&d.admin_user)
            .bind(&d.admin_secret_id)
            .bind(d.config.as_ref().map(|v| v.to_string()))
            .bind(d.observed.as_ref().map(|v| v.to_string()))
            .bind(d.last_checked_at)
            .bind(&d.last_error)
            .bind(d.created_at)
            .bind(d.updated_at)
            .bind(d.row_version)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_database_instance(&self, d: &DatabaseInstanceRow) -> Result<bool> {
        let res = sqlx::query("UPDATE database_instances SET engine = ?, version = ?, name = ?, listen_host = ?, port = ?, service_name = ?, managed = ?, status = ?, admin_user = ?, admin_secret_id = ?, config_json = ?, observed_json = ?, last_checked_at = ?, last_error = ?, updated_at = ?, row_version = row_version + 1 WHERE id = ?")
            .bind(&d.engine)
            .bind(&d.version)
            .bind(&d.name)
            .bind(&d.listen_host)
            .bind(d.port as i64)
            .bind(&d.service_name)
            .bind(&d.managed)
            .bind(&d.status)
            .bind(&d.admin_user)
            .bind(&d.admin_secret_id)
            .bind(d.config.as_ref().map(|v| v.to_string()))
            .bind(d.observed.as_ref().map(|v| v.to_string()))
            .bind(d.last_checked_at)
            .bind(&d.last_error)
            .bind(d.updated_at)
            .bind(&d.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_database_instance(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM database_accounts WHERE instance_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM database_instances WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    fn map_database_account(r: &sqlx::any::AnyRow) -> Result<DatabaseAccountRow> {
        Ok(DatabaseAccountRow {
            id: r.try_get("id")?,
            instance_id: r.try_get("instance_id")?,
            username: r.try_get("username")?,
            kind: r.try_get("kind")?,
            database_name: r.try_get("database_name")?,
            privileges: r
                .try_get::<Option<String>, _>("privileges_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            secret_id: r.try_get("secret_id")?,
            created_at: r.try_get("created_at")?,
        })
    }
    pub async fn list_database_accounts(
        &self,
        instance_id: &str,
    ) -> Result<Vec<DatabaseAccountRow>> {
        let rows = sqlx::query(
            "SELECT * FROM database_accounts WHERE instance_id = ? ORDER BY created_at ASC",
        )
        .bind(instance_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_database_account).collect()
    }
    pub async fn get_database_account(&self, id: &str) -> Result<Option<DatabaseAccountRow>> {
        let row = sqlx::query("SELECT * FROM database_accounts WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_database_account).transpose()
    }
    pub async fn insert_database_account(&self, a: &DatabaseAccountRow) -> Result<()> {
        sqlx::query("INSERT INTO database_accounts (id, instance_id, username, kind, database_name, privileges_json, secret_id, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&a.id)
            .bind(&a.instance_id)
            .bind(&a.username)
            .bind(&a.kind)
            .bind(&a.database_name)
            .bind(a.privileges.as_ref().map(|v| v.to_string()))
            .bind(&a.secret_id)
            .bind(a.created_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_database_account(&self, a: &DatabaseAccountRow) -> Result<bool> {
        let res = sqlx::query(
            "UPDATE database_accounts SET username = ?, kind = ?, database_name = ?, privileges_json = ?, secret_id = ? WHERE id = ?",
        )
        .bind(&a.username)
        .bind(&a.kind)
        .bind(&a.database_name)
        .bind(a.privileges.as_ref().map(|v| v.to_string()))
        .bind(&a.secret_id)
        .bind(&a.id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_database_account(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM database_accounts WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
}
