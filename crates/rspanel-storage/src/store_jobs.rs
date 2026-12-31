//! Storage methods: jobs.
use crate::*;
use rspanel_core::ids::now_ms;
use sqlx::Row;

impl Store {
    // ---- jobs ----
    fn map_job(r: &sqlx::any::AnyRow) -> Result<JobRow> {
        Ok(JobRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            kind: r.try_get("kind")?,
            target_type: r.try_get("target_type")?,
            target_id: r.try_get("target_id")?,
            status: r.try_get("status")?,
            progress: r.try_get("progress")?,
            message: r.try_get("message")?,
            result_json: json_opt(r.try_get("result_json")?),
            error_json: json_opt(r.try_get("error_json")?),
            created_by: r.try_get("created_by")?,
            created_at: r.try_get("created_at")?,
            started_at: r.try_get("started_at")?,
            finished_at: r.try_get("finished_at")?,
            params: json_opt(r.try_get("params_json")?).unwrap_or(serde_json::Value::Null),
            operation_id: r.try_get("operation_id")?,
            fencing_token: r.try_get("fencing_token")?,
            attempt: r.try_get::<i64, _>("attempt").unwrap_or(1),
            cancel_requested_at: r.try_get("cancel_requested_at")?,
            lease_expires_at: r.try_get("lease_expires_at")?,
        })
    }

    pub async fn create_job(&self, job: &JobRow) -> Result<()> {
        sqlx::query("INSERT INTO jobs (id, host_id, kind, target_type, target_id, status, attempt, operation_id, fencing_token, progress, message, params_json, created_by, created_at, lease_expires_at, cancel_requested_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&job.id)
            .bind(&job.host_id)
            .bind(&job.kind)
            .bind(&job.target_type)
            .bind(&job.target_id)
            .bind(&job.status)
            .bind(job.attempt.max(1))
            .bind(&job.operation_id)
            .bind(&job.fencing_token)
            .bind(job.progress)
            .bind(&job.message)
            .bind(serde_json::to_string(&job.params).unwrap_or_else(|_| "{}".into()))
            .bind(&job.created_by)
            .bind(job.created_at)
            .bind(job.lease_expires_at)
            .bind(job.cancel_requested_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_job(
        &self,
        id: &str,
        status: &str,
        progress: Option<i64>,
        message: Option<&str>,
        result: Option<&serde_json::Value>,
        error: Option<&serde_json::Value>,
    ) -> Result<()> {
        let now = now_ms();
        let finished = if matches!(status, "succeeded" | "failed" | "cancelled") {
            Some(now)
        } else {
            None
        };
        let started = if status == "running" { Some(now) } else { None };
        sqlx::query("UPDATE jobs SET status = ?, progress = COALESCE(?, progress), message = COALESCE(?, message), result_json = COALESCE(?, result_json), error_json = COALESCE(?, error_json), started_at = COALESCE(started_at, ?), finished_at = COALESCE(?, finished_at) WHERE id = ?")
            .bind(status).bind(progress).bind(message)
            .bind(result.map(|v| serde_json::to_string(v).unwrap_or_default()))
            .bind(error.map(|v| serde_json::to_string(v).unwrap_or_default()))
            .bind(started).bind(finished).bind(id)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn get_job(&self, id: &str) -> Result<Option<JobRow>> {
        let row = sqlx::query("SELECT * FROM jobs WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_job).transpose()
    }
    pub async fn list_jobs(&self, limit: i64, host_id: Option<&str>) -> Result<Vec<JobRow>> {
        let rows = if let Some(h) = host_id {
            sqlx::query("SELECT * FROM jobs WHERE host_id = ? ORDER BY created_at DESC LIMIT ?")
                .bind(h)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM jobs ORDER BY created_at DESC LIMIT ?")
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_job).collect()
    }

    /// Atomically claim the oldest queued job for execution.
    pub async fn claim_next_job(&self, lease_ms: i64) -> Result<Option<JobRow>> {
        for _ in 0..4 {
            let row = sqlx::query(
                "SELECT * FROM jobs WHERE status = 'queued' ORDER BY created_at ASC LIMIT 1",
            )
            .fetch_optional(&self.pool)
            .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let job = Self::map_job(&row)?;
            let now = now_ms();
            let res = sqlx::query("UPDATE jobs SET status = 'running', started_at = COALESCE(started_at, ?), lease_expires_at = ?, attempt = attempt + 1, message = COALESCE(message, 'running') WHERE id = ? AND status = 'queued'")
                .bind(now)
                .bind(now + lease_ms.max(1000))
                .bind(&job.id)
                .execute(&self.pool)
                .await?;
            if res.rows_affected() == 1 {
                return self.get_job(&job.id).await;
            }
        }
        Ok(None)
    }

    /// Claim the oldest queued job that fits per-kind concurrency limits and does not
    /// conflict on the same `(host_id, target_type, target_id)` with a running job.
    pub async fn claim_next_job_with_policy(
        &self,
        lease_ms: i64,
        kind_limits: &std::collections::HashMap<String, usize>,
        default_limit: usize,
    ) -> Result<Option<JobRow>> {
        let running = sqlx::query(
            "SELECT host_id, kind, target_type, target_id FROM jobs WHERE status IN ('running', 'cancelling')",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut running_by_kind: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let mut running_targets: std::collections::HashSet<(String, String, String)> =
            std::collections::HashSet::new();
        for r in &running {
            let kind: String = r.try_get("kind")?;
            *running_by_kind.entry(kind).or_insert(0) += 1;
            let host: String = r.try_get("host_id")?;
            let tt: Option<String> = r.try_get("target_type")?;
            let ti: Option<String> = r.try_get("target_id")?;
            if let (Some(tt), Some(ti)) = (tt, ti) {
                running_targets.insert((host, tt, ti));
            }
        }
        let queued = sqlx::query(
            "SELECT * FROM jobs WHERE status = 'queued' ORDER BY created_at ASC LIMIT 200",
        )
        .fetch_all(&self.pool)
        .await?;
        for row in &queued {
            let job = Self::map_job(row)?;
            let limit = *kind_limits.get(&job.kind).unwrap_or(&default_limit).max(&1);
            if running_by_kind.get(&job.kind).copied().unwrap_or(0) >= limit {
                continue;
            }
            if let (Some(tt), Some(ti)) = (&job.target_type, &job.target_id)
                && running_targets.contains(&(job.host_id.clone(), tt.clone(), ti.clone()))
            {
                continue;
            }
            let now = now_ms();
            let res = sqlx::query("UPDATE jobs SET status = 'running', started_at = COALESCE(started_at, ?), lease_expires_at = ?, attempt = attempt + 1, message = COALESCE(message, 'running') WHERE id = ? AND status = 'queued'")
                .bind(now)
                .bind(now + lease_ms.max(1000))
                .bind(&job.id)
                .execute(&self.pool)
                .await?;
            if res.rows_affected() == 1 {
                return self.get_job(&job.id).await;
            }
        }
        Ok(None)
    }

    /// Request cancellation: queued jobs become cancelled immediately; running ones
    /// become cancelling and are finalized by the scheduler after the current step.
    pub async fn request_job_cancel(&self, id: &str) -> Result<Option<JobRow>> {
        let Some(job) = self.get_job(id).await? else {
            return Ok(None);
        };
        if matches!(job.status.as_str(), "succeeded" | "failed" | "cancelled") {
            return Ok(Some(job));
        }
        let now = now_ms();
        if job.status == "queued" {
            sqlx::query("UPDATE jobs SET status = 'cancelled', cancel_requested_at = ?, finished_at = ?, message = 'cancelled before start' WHERE id = ? AND status = 'queued'")
                .bind(now)
                .bind(now)
                .bind(id)
                .execute(&self.pool)
                .await?;
        } else if job.status == "running" || job.status == "cancelling" {
            sqlx::query("UPDATE jobs SET status = 'cancelling', cancel_requested_at = ? WHERE id = ? AND status IN ('running', 'cancelling')")
                .bind(now)
                .bind(id)
                .execute(&self.pool)
                .await?;
        } else {
            // reconciling: remember cancellation; reconciliation finalizes it.
            sqlx::query(
                "UPDATE jobs SET cancel_requested_at = ? WHERE id = ? AND status = 'reconciling'",
            )
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        }
        self.get_job(id).await
    }

    /// On server startup, transition unfinished running/cancelling jobs to reconciling.
    pub async fn mark_jobs_reconciling(&self) -> Result<u64> {
        let res = sqlx::query("UPDATE jobs SET status = 'reconciling', lease_expires_at = NULL, message = 'reconciling after server restart' WHERE status IN ('running', 'cancelling')")
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn list_reconciling_jobs(&self, limit: i64) -> Result<Vec<JobRow>> {
        let rows = sqlx::query(
            "SELECT * FROM jobs WHERE status = 'reconciling' ORDER BY created_at ASC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_job).collect()
    }

    pub async fn append_job_log(&self, job_id: &str, stream: &str, line: &str) -> Result<i64> {
        let row = sqlx::query("SELECT COALESCE(MAX(seq), 0) AS m FROM job_logs WHERE job_id = ?")
            .bind(job_id)
            .fetch_one(&self.pool)
            .await?;
        let seq = row.try_get::<i64, _>("m")? + 1;
        sqlx::query("INSERT INTO job_logs (job_id, seq, ts, stream, line) VALUES (?, ?, ?, ?, ?)")
            .bind(job_id)
            .bind(seq)
            .bind(now_ms())
            .bind(stream)
            .bind(line)
            .execute(&self.pool)
            .await?;
        Ok(seq)
    }
    pub async fn list_job_logs(
        &self,
        job_id: &str,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<JobLogRow>> {
        let rows = sqlx::query(
            "SELECT * FROM job_logs WHERE job_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?",
        )
        .bind(job_id)
        .bind(after_seq)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(JobLogRow {
                    seq: r.try_get("seq")?,
                    ts: r.try_get("ts")?,
                    stream: r.try_get("stream")?,
                    line: r.try_get("line")?,
                })
            })
            .collect()
    }
}
