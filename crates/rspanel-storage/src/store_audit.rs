//! Storage methods: audit.
use crate::*;
use sqlx::Row;

impl Store {
    // ---- audit ----
    pub async fn insert_audit(&self, row: &AuditRow) -> Result<()> {
        sqlx::query("INSERT INTO audit_logs (id, ts, host_id, actor_type, actor_id, actor_name, action, resource_type, resource_id, result, error_code, source_ip, request_id, job_id, detail_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&row.id).bind(row.ts).bind(&row.host_id).bind(&row.actor_type).bind(&row.actor_id).bind(&row.actor_name)
            .bind(&row.action).bind(&row.resource_type).bind(&row.resource_id).bind(&row.result).bind(&row.error_code)
            .bind(&row.source_ip).bind(&row.request_id).bind(&row.job_id)
            .bind(row.detail.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()))
            .execute(&self.pool).await?;
        Ok(())
    }
    fn map_audit(r: &sqlx::any::AnyRow) -> Result<AuditRow> {
        Ok(AuditRow {
            id: r.try_get("id")?,
            ts: r.try_get("ts")?,
            host_id: r.try_get("host_id")?,
            actor_type: r.try_get("actor_type")?,
            actor_id: r.try_get("actor_id")?,
            actor_name: r.try_get("actor_name")?,
            action: r.try_get("action")?,
            resource_type: r.try_get("resource_type")?,
            resource_id: r.try_get("resource_id")?,
            result: r.try_get("result")?,
            error_code: r.try_get("error_code")?,
            source_ip: r.try_get("source_ip")?,
            request_id: r.try_get("request_id")?,
            job_id: r.try_get("job_id")?,
            detail: json_opt(r.try_get("detail_json")?),
        })
    }

    pub async fn list_audit(
        &self,
        limit: i64,
        host_id: Option<&str>,
        action: Option<&str>,
    ) -> Result<Vec<AuditRow>> {
        self.list_audit_filtered(limit, host_id, action, None, None, None, None)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn list_audit_filtered(
        &self,
        limit: i64,
        host_id: Option<&str>,
        action: Option<&str>,
        actor: Option<&str>,
        result: Option<&str>,
        from_ts: Option<i64>,
        to_ts: Option<i64>,
    ) -> Result<Vec<AuditRow>> {
        let mut sql = String::from("SELECT * FROM audit_logs WHERE 1 = 1");
        if host_id.is_some() {
            sql.push_str(" AND host_id = ?");
        }
        if action.is_some() {
            sql.push_str(" AND action = ?");
        }
        if actor.is_some() {
            sql.push_str(" AND actor_name = ?");
        }
        if result.is_some() {
            sql.push_str(" AND result = ?");
        }
        if from_ts.is_some() {
            sql.push_str(" AND ts >= ?");
        }
        if to_ts.is_some() {
            sql.push_str(" AND ts <= ?");
        }
        sql.push_str(" ORDER BY ts DESC LIMIT ?");
        let mut q = sqlx::query(&sql);
        if let Some(v) = host_id {
            q = q.bind(v);
        }
        if let Some(v) = action {
            q = q.bind(v);
        }
        if let Some(v) = actor {
            q = q.bind(v);
        }
        if let Some(v) = result {
            q = q.bind(v);
        }
        if let Some(v) = from_ts {
            q = q.bind(v);
        }
        if let Some(v) = to_ts {
            q = q.bind(v);
        }
        q = q.bind(limit);
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter().map(Self::map_audit).collect()
    }
}
