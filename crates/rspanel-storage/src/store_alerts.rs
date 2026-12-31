//! Storage methods: alerts.
use crate::*;
use sqlx::Row;

impl Store {
    // ---- alerts ----
    pub async fn list_alert_rules(&self) -> Result<Vec<AlertRuleRow>> {
        let rows = sqlx::query("SELECT * FROM alert_rules ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(AlertRuleRow {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    kind: r.try_get("kind")?,
                    host_selector: serde_json::from_str(
                        &r.try_get::<String, _>("host_selector_json")?,
                    )
                    .unwrap_or_default(),
                    target: serde_json::from_str(&r.try_get::<String, _>("target_json")?)
                        .unwrap_or_default(),
                    severity: r.try_get("severity")?,
                    channel_ids: serde_json::from_str(&r.try_get::<String, _>("channel_ids_json")?)
                        .unwrap_or_default(),
                    cooldown_secs: r.try_get("cooldown_secs")?,
                    enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
                    created_at: r.try_get("created_at")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
    pub async fn insert_alert_rule(&self, rule: &AlertRuleRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_rules (id, name, kind, host_selector_json, target_json, severity, channel_ids_json, cooldown_secs, enabled, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&rule.id).bind(&rule.name).bind(&rule.kind).bind(serde_json::to_string(&rule.host_selector).unwrap_or_default())
            .bind(serde_json::to_string(&rule.target).unwrap_or_default()).bind(&rule.severity)
            .bind(serde_json::to_string(&rule.channel_ids).unwrap_or_default()).bind(rule.cooldown_secs)
            .bind(if rule.enabled {1i64} else {0i64}).bind(rule.created_at).bind(rule.updated_at)
            .execute(&self.pool).await?;
        Ok(())
    }
    fn map_alert_rule(r: &sqlx::any::AnyRow) -> Result<AlertRuleRow> {
        Ok(AlertRuleRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            kind: r.try_get("kind")?,
            host_selector: serde_json::from_str(&r.try_get::<String, _>("host_selector_json")?)
                .unwrap_or_default(),
            target: serde_json::from_str(&r.try_get::<String, _>("target_json")?)
                .unwrap_or_default(),
            severity: r.try_get("severity")?,
            channel_ids: serde_json::from_str(&r.try_get::<String, _>("channel_ids_json")?)
                .unwrap_or_default(),
            cooldown_secs: r.try_get("cooldown_secs")?,
            enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }
    pub async fn get_alert_rule(&self, id: &str) -> Result<Option<AlertRuleRow>> {
        let row = sqlx::query("SELECT * FROM alert_rules WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_rule).transpose()
    }
    pub async fn update_alert_rule(&self, rule: &AlertRuleRow) -> Result<bool> {
        let res = sqlx::query("UPDATE alert_rules SET name = ?, kind = ?, host_selector_json = ?, target_json = ?, severity = ?, channel_ids_json = ?, cooldown_secs = ?, enabled = ?, updated_at = ? WHERE id = ?")
            .bind(&rule.name)
            .bind(&rule.kind)
            .bind(serde_json::to_string(&rule.host_selector).unwrap_or_default())
            .bind(serde_json::to_string(&rule.target).unwrap_or_default())
            .bind(&rule.severity)
            .bind(serde_json::to_string(&rule.channel_ids).unwrap_or_default())
            .bind(rule.cooldown_secs)
            .bind(if rule.enabled { 1i64 } else { 0i64 })
            .bind(rule.updated_at)
            .bind(&rule.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_alert_rule(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM alert_rules WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    fn map_alert_channel(r: &sqlx::any::AnyRow) -> Result<AlertChannelRow> {
        Ok(AlertChannelRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            kind: r.try_get("kind")?,
            config: serde_json::from_str(&r.try_get::<String, _>("config_json")?)
                .unwrap_or_default(),
            config_secret_id: r.try_get("config_secret_id")?,
            enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }
    pub async fn list_alert_channels(&self) -> Result<Vec<AlertChannelRow>> {
        let rows = sqlx::query("SELECT * FROM alert_channels ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_alert_channel).collect()
    }
    pub async fn insert_alert_channel(&self, c: &AlertChannelRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_channels (id, name, kind, config_json, config_secret_id, enabled, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&c.id).bind(&c.name).bind(&c.kind).bind(serde_json::to_string(&c.config).unwrap_or_default())
            .bind(&c.config_secret_id)
            .bind(if c.enabled {1i64} else {0i64}).bind(c.created_at).bind(c.updated_at)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn update_alert_channel(&self, c: &AlertChannelRow) -> Result<bool> {
        let res = sqlx::query("UPDATE alert_channels SET name = ?, kind = ?, config_json = ?, config_secret_id = ?, enabled = ?, updated_at = ? WHERE id = ?")
            .bind(&c.name)
            .bind(&c.kind)
            .bind(serde_json::to_string(&c.config).unwrap_or_default())
            .bind(&c.config_secret_id)
            .bind(if c.enabled { 1i64 } else { 0i64 })
            .bind(c.updated_at)
            .bind(&c.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_alert_channel(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM alert_channels WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    fn map_alert_event(r: &sqlx::any::AnyRow) -> Result<AlertEventRow> {
        Ok(AlertEventRow {
            id: r.try_get("id")?,
            rule_id: r.try_get("rule_id")?,
            host_id: r.try_get("host_id")?,
            fingerprint: r.try_get("fingerprint")?,
            severity: r.try_get("severity")?,
            status: r.try_get("status")?,
            title: r.try_get("title")?,
            summary: r.try_get("summary")?,
            detail: json_opt(r.try_get("detail_json")?),
            started_at: r.try_get("started_at")?,
            resolved_at: r.try_get("resolved_at")?,
            last_notified_at: r.try_get("last_notified_at")?,
            notify_count: r.try_get("notify_count")?,
        })
    }
    pub async fn list_alert_events(&self) -> Result<Vec<AlertEventRow>> {
        let rows = sqlx::query("SELECT * FROM alert_events ORDER BY started_at DESC LIMIT 200")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_alert_event).collect()
    }
    pub async fn list_active_alert_events(&self) -> Result<Vec<AlertEventRow>> {
        let rows = sqlx::query(
            "SELECT * FROM alert_events WHERE status IN ('active', 'acknowledged') ORDER BY started_at ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_alert_event).collect()
    }
    pub async fn list_alert_events_filtered(
        &self,
        status: Option<&str>,
        severity: Option<&str>,
        host_id: Option<&str>,
        from_ts: Option<i64>,
        to_ts: Option<i64>,
        limit: i64,
    ) -> Result<Vec<AlertEventRow>> {
        let mut sql = String::from("SELECT * FROM alert_events WHERE 1 = 1");
        if status.is_some() {
            sql.push_str(" AND status = ?");
        }
        if severity.is_some() {
            sql.push_str(" AND severity = ?");
        }
        if host_id.is_some() {
            sql.push_str(" AND host_id = ?");
        }
        if from_ts.is_some() {
            sql.push_str(" AND started_at >= ?");
        }
        if to_ts.is_some() {
            sql.push_str(" AND started_at <= ?");
        }
        sql.push_str(" ORDER BY started_at DESC LIMIT ?");
        let mut q = sqlx::query(&sql);
        if let Some(v) = status {
            q = q.bind(v);
        }
        if let Some(v) = severity {
            q = q.bind(v);
        }
        if let Some(v) = host_id {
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
        rows.iter().map(Self::map_alert_event).collect()
    }
    pub async fn get_alert_event(&self, id: &str) -> Result<Option<AlertEventRow>> {
        let row = sqlx::query("SELECT * FROM alert_events WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_event).transpose()
    }
    pub async fn get_active_alert_event(&self, fingerprint: &str) -> Result<Option<AlertEventRow>> {
        let row = sqlx::query("SELECT * FROM alert_events WHERE fingerprint = ? AND status IN ('active', 'acknowledged') ORDER BY started_at DESC LIMIT 1")
            .bind(fingerprint)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_event).transpose()
    }
    pub async fn ack_alert_event(&self, id: &str) -> Result<bool> {
        let res = sqlx::query(
            "UPDATE alert_events SET status = 'acknowledged' WHERE id = ? AND status = 'active'",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn insert_alert_event(&self, e: &AlertEventRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_events (id, rule_id, host_id, fingerprint, severity, status, title, summary, detail_json, started_at, resolved_at, last_notified_at, notify_count) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&e.id)
            .bind(&e.rule_id)
            .bind(&e.host_id)
            .bind(&e.fingerprint)
            .bind(&e.severity)
            .bind(&e.status)
            .bind(&e.title)
            .bind(&e.summary)
            .bind(e.detail.as_ref().map(|v| v.to_string()))
            .bind(e.started_at)
            .bind(e.resolved_at)
            .bind(e.last_notified_at)
            .bind(e.notify_count)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_alert_event_notified(
        &self,
        id: &str,
        last_notified_at: i64,
        notify_count: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE alert_events SET last_notified_at = ?, notify_count = ? WHERE id = ?")
            .bind(last_notified_at)
            .bind(notify_count)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn resolve_alert_event(&self, id: &str, resolved_at: i64) -> Result<()> {
        sqlx::query("UPDATE alert_events SET status = 'resolved', resolved_at = ? WHERE id = ? AND status IN ('active', 'acknowledged')")
            .bind(resolved_at)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn get_alert_channel(&self, id: &str) -> Result<Option<AlertChannelRow>> {
        let row = sqlx::query("SELECT * FROM alert_channels WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_channel).transpose()
    }
    pub async fn insert_alert_delivery(&self, d: &AlertDeliveryRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_deliveries (id, event_id, channel_id, status, attempt, response_code, error_message, created_at, finished_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&d.id)
            .bind(&d.event_id)
            .bind(&d.channel_id)
            .bind(&d.status)
            .bind(d.attempt)
            .bind(d.response_code)
            .bind(&d.error_message)
            .bind(d.created_at)
            .bind(d.finished_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_alert_deliveries(&self, event_id: &str) -> Result<Vec<AlertDeliveryRow>> {
        let rows = sqlx::query(
            "SELECT * FROM alert_deliveries WHERE event_id = ? ORDER BY created_at ASC",
        )
        .bind(event_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(AlertDeliveryRow {
                    id: r.try_get("id")?,
                    event_id: r.try_get("event_id")?,
                    channel_id: r.try_get("channel_id")?,
                    status: r.try_get("status")?,
                    attempt: r.try_get("attempt")?,
                    response_code: r.try_get("response_code")?,
                    error_message: r.try_get("error_message")?,
                    created_at: r.try_get("created_at")?,
                    finished_at: r.try_get("finished_at")?,
                })
            })
            .collect()
    }
    pub async fn list_all_alert_deliveries(&self, limit: i64) -> Result<Vec<AlertDeliveryRow>> {
        let rows = sqlx::query("SELECT * FROM alert_deliveries ORDER BY created_at DESC LIMIT ?")
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(AlertDeliveryRow {
                    id: r.try_get("id")?,
                    event_id: r.try_get("event_id")?,
                    channel_id: r.try_get("channel_id")?,
                    status: r.try_get("status")?,
                    attempt: r.try_get("attempt")?,
                    response_code: r.try_get("response_code")?,
                    error_message: r.try_get("error_message")?,
                    created_at: r.try_get("created_at")?,
                    finished_at: r.try_get("finished_at")?,
                })
            })
            .collect()
    }
    pub async fn latest_metric_rollup(&self, host_id: &str, metric: &str) -> Result<Option<f64>> {
        let row = sqlx::query("SELECT last FROM metric_rollups WHERE host_id = ? AND metric = ? ORDER BY ts DESC LIMIT 1")
            .bind(host_id)
            .bind(metric)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(r.try_get::<f64, _>("last")?)),
        }
    }

    pub async fn list_certificate_expiries(
        &self,
        host_id: &str,
    ) -> Result<Vec<CertificateExpiryRow>> {
        let rows = sqlx::query("SELECT id, host_id, name, not_after FROM certificates WHERE host_id = ? AND not_after IS NOT NULL ORDER BY not_after ASC")
            .bind(host_id)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(CertificateExpiryRow {
                    id: r.try_get("id")?,
                    host_id: r.try_get("host_id")?,
                    name: r.try_get("name")?,
                    not_after: r.try_get("not_after")?,
                })
            })
            .collect()
    }
}
