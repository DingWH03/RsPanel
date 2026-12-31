//! Storage methods: access / monitoring events (panel login, SSH connections).
use crate::*;
use sqlx::Row;

impl Store {
    // ---- access / monitoring events (panel login, SSH connections) ----
    pub async fn insert_access_event(&self, row: &AccessEventRow) -> Result<bool> {
        let exists = sqlx::query("SELECT id FROM access_events WHERE id = ?")
            .bind(&row.id)
            .fetch_optional(&self.pool)
            .await?;
        if exists.is_some() {
            return Ok(false);
        }
        sqlx::query("INSERT INTO access_events (id, ts, host_id, kind, username, source_ip, source_port, target, result, session_ref, request_id, detail_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&row.id)
            .bind(row.ts)
            .bind(&row.host_id)
            .bind(&row.kind)
            .bind(&row.username)
            .bind(&row.source_ip)
            .bind(row.source_port)
            .bind(&row.target)
            .bind(&row.result)
            .bind(&row.session_ref)
            .bind(&row.request_id)
            .bind(row.detail.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()))
            .execute(&self.pool)
            .await?;
        Ok(true)
    }

    pub async fn insert_access_events(&self, rows: &[AccessEventRow]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut tx = self.pool.begin().await?;
        let mut inserted = 0usize;
        for row in rows {
            let exists = sqlx::query("SELECT id FROM access_events WHERE id = ?")
                .bind(&row.id)
                .fetch_optional(&mut *tx)
                .await?;
            if exists.is_some() {
                continue;
            }
            sqlx::query("INSERT INTO access_events (id, ts, host_id, kind, username, source_ip, source_port, target, result, session_ref, request_id, detail_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .bind(&row.id)
                .bind(row.ts)
                .bind(&row.host_id)
                .bind(&row.kind)
                .bind(&row.username)
                .bind(&row.source_ip)
                .bind(row.source_port)
                .bind(&row.target)
                .bind(&row.result)
                .bind(&row.session_ref)
                .bind(&row.request_id)
                .bind(row.detail.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()))
                .execute(&mut *tx)
                .await?;
            inserted += 1;
        }
        tx.commit().await?;
        Ok(inserted)
    }

    pub async fn list_access_events(
        &self,
        limit: i64,
        host_id: Option<&str>,
        kind: Option<&str>,
        username: Option<&str>,
    ) -> Result<Vec<AccessEventRow>> {
        let mut sql = String::from("SELECT * FROM access_events WHERE 1 = 1");
        if host_id.is_some() {
            sql.push_str(" AND host_id = ?");
        }
        if kind.is_some() {
            sql.push_str(" AND kind = ?");
        }
        if username.is_some() {
            sql.push_str(" AND username = ?");
        }
        sql.push_str(" ORDER BY ts DESC LIMIT ?");
        let mut q = sqlx::query(&sql);
        if let Some(h) = host_id {
            q = q.bind(h);
        }
        if let Some(k) = kind {
            q = q.bind(k);
        }
        if let Some(u) = username {
            q = q.bind(u);
        }
        q = q.bind(limit);
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(AccessEventRow {
                    id: r.try_get("id")?,
                    ts: r.try_get("ts")?,
                    host_id: r.try_get("host_id")?,
                    kind: r.try_get("kind")?,
                    username: r.try_get("username")?,
                    source_ip: r.try_get("source_ip")?,
                    source_port: r.try_get("source_port")?,
                    target: r.try_get("target")?,
                    result: r.try_get("result")?,
                    session_ref: r.try_get("session_ref")?,
                    request_id: r.try_get("request_id")?,
                    detail: json_opt(r.try_get("detail_json")?),
                })
            })
            .collect()
    }

    pub async fn prune_audit_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM audit_logs WHERE ts < ?")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
    pub async fn prune_job_logs_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM job_logs WHERE ts < ?")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
    pub async fn prune_jobs_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM jobs WHERE created_at < ? AND status IN ('succeeded', 'failed', 'cancelled')")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
    pub async fn list_access_events_range(
        &self,
        host_id: &str,
        from_ts: i64,
        limit: i64,
    ) -> Result<Vec<AccessEventRow>> {
        let rows = sqlx::query(
            "SELECT * FROM access_events WHERE host_id = ? AND ts >= ? ORDER BY ts DESC LIMIT ?",
        )
        .bind(host_id)
        .bind(from_ts)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(AccessEventRow {
                    id: r.try_get("id")?,
                    ts: r.try_get("ts")?,
                    host_id: r.try_get("host_id")?,
                    kind: r.try_get("kind")?,
                    username: r.try_get("username")?,
                    source_ip: r.try_get("source_ip")?,
                    source_port: r.try_get("source_port")?,
                    target: r.try_get("target")?,
                    result: r.try_get("result")?,
                    session_ref: r.try_get("session_ref")?,
                    request_id: r.try_get("request_id")?,
                    detail: json_opt(r.try_get("detail_json")?),
                })
            })
            .collect()
    }

    pub async fn prune_access_events_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM access_events WHERE ts < ?")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
}
