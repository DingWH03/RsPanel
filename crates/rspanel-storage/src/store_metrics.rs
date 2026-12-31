//! Storage methods: metric rollups.
use crate::*;
use sqlx::Row;

impl Store {
    // ---- metric rollups ----
    pub async fn record_metric_rollup(
        &self,
        host_id: &str,
        metric: &str,
        dimension: &str,
        bucket_ms: i64,
        ts: i64,
        value: f64,
    ) -> Result<()> {
        let row = sqlx::query("SELECT count, avg, min, max FROM metric_rollups WHERE host_id = ? AND metric = ? AND dimension = ? AND bucket_ms = ? AND ts = ?")
            .bind(host_id)
            .bind(metric)
            .bind(dimension)
            .bind(bucket_ms)
            .bind(ts)
            .fetch_optional(&self.pool)
            .await?;
        if let Some(r) = row {
            let old_count: i64 = r.try_get("count")?;
            let old_avg: f64 = r.try_get("avg")?;
            let old_min: f64 = r.try_get("min")?;
            let old_max: f64 = r.try_get("max")?;
            let count = old_count + 1;
            let avg = (old_avg * old_count as f64 + value) / count as f64;
            let min = old_min.min(value);
            let max = old_max.max(value);
            sqlx::query("UPDATE metric_rollups SET count = ?, avg = ?, min = ?, max = ?, last = ? WHERE host_id = ? AND metric = ? AND dimension = ? AND bucket_ms = ? AND ts = ?")
                .bind(count)
                .bind(avg)
                .bind(min)
                .bind(max)
                .bind(value)
                .bind(host_id)
                .bind(metric)
                .bind(dimension)
                .bind(bucket_ms)
                .bind(ts)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("INSERT INTO metric_rollups (host_id, metric, dimension, bucket_ms, ts, count, avg, min, max, last) VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?, ?)")
                .bind(host_id)
                .bind(metric)
                .bind(dimension)
                .bind(bucket_ms)
                .bind(ts)
                .bind(value)
                .bind(value)
                .bind(value)
                .bind(value)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn query_metric_rollups(
        &self,
        host_id: &str,
        metric: &str,
        bucket_ms: i64,
        from_ts: i64,
        to_ts: i64,
        limit: i64,
    ) -> Result<Vec<MetricRollupRow>> {
        let rows = sqlx::query("SELECT metric, dimension, bucket_ms, ts, count, avg, min, max, last FROM metric_rollups WHERE host_id = ? AND metric = ? AND bucket_ms = ? AND ts >= ? AND ts <= ? ORDER BY ts ASC LIMIT ?")
            .bind(host_id)
            .bind(metric)
            .bind(bucket_ms)
            .bind(from_ts)
            .bind(to_ts)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(MetricRollupRow {
                    metric: r.try_get("metric")?,
                    dimension: r.try_get("dimension")?,
                    bucket_ms: r.try_get("bucket_ms")?,
                    ts: r.try_get("ts")?,
                    count: r.try_get("count")?,
                    avg: r.try_get("avg")?,
                    min: r.try_get("min")?,
                    max: r.try_get("max")?,
                    last: r.try_get("last")?,
                })
            })
            .collect()
    }

    pub async fn prune_metric_rollups_before(&self, bucket_ms: i64, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM metric_rollups WHERE bucket_ms = ? AND ts < ?")
            .bind(bucket_ms)
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
}
