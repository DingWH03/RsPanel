use super::*;
use rspanel_core::ids::now_ms;
#[tokio::test]
async fn sqlite_migrate_and_crud() {
    let dir = std::env::temp_dir().join(format!("rspanel-storage-test-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("test.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    assert_eq!(store.count_users().await.unwrap(), 0);
    let now = now_ms();
    store
        .create_user("u1", "admin", "Admin", None, "hash", "active")
        .await
        .unwrap();
    store.assign_role("u1", "role-super-admin").await.unwrap();
    assert_eq!(store.count_users().await.unwrap(), 1);
    assert!(
        store
            .user_permissions("u1")
            .await
            .unwrap()
            .contains(&"*".to_string())
    );
    let host = store.get_host("local").await.unwrap().unwrap();
    assert_eq!(host.id, "local");
    store.set_state("setup_token_hash", "abc").await.unwrap();
    assert_eq!(
        store
            .get_state("setup_token_hash")
            .await
            .unwrap()
            .as_deref(),
        Some("abc")
    );
    store
        .create_job(&JobRow {
            id: "j1".into(),
            host_id: "local".into(),
            kind: "host.service.action".into(),
            target_type: Some("service".into()),
            target_id: Some("nginx".into()),
            status: "queued".into(),
            progress: None,
            message: None,
            result_json: None,
            error_json: None,
            created_by: Some("u1".into()),
            created_at: now,
            started_at: None,
            finished_at: None,
            params: serde_json::json!({"unit": "nginx", "action": "restart"}),
            operation_id: Some("op-test".into()),
            fencing_token: Some("fence-test".into()),
            attempt: 1,
            cancel_requested_at: None,
            lease_expires_at: None,
        })
        .await
        .unwrap();
    store.append_job_log("j1", "system", "hello").await.unwrap();
    assert_eq!(store.list_job_logs("j1", 0, 10).await.unwrap().len(), 1);
    // Built-in roles are synced with the current permission contract.
    let roles = store.list_roles().await.unwrap();
    let viewer = roles.iter().find(|r| r.name == "viewer").unwrap();
    assert!(viewer.permissions.contains(&"logs:read".to_string()));
    // Access events are deduplicated by id and support pruning.
    let ev = AccessEventRow {
        id: "ev1".into(),
        ts: now - 10_000,
        host_id: "local".into(),
        kind: "panel_login".into(),
        username: Some("admin".into()),
        source_ip: Some("127.0.0.1".into()),
        source_port: None,
        target: Some("web".into()),
        result: "success".into(),
        session_ref: Some("s1".into()),
        request_id: None,
        detail: Some(serde_json::json!({"method":"password"})),
    };
    assert!(store.insert_access_event(&ev).await.unwrap());
    assert!(!store.insert_access_event(&ev).await.unwrap());
    assert_eq!(
        store
            .list_access_events(10, Some("local"), Some("panel_login"), None)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .list_access_events_range("local", now - 60_000, 100)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .list_access_events_range("local", now + 1, 100)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.prune_access_events_before(now).await.unwrap(), 1);
    assert_eq!(
        store
            .list_access_events(10, None, None, None)
            .await
            .unwrap()
            .len(),
        0
    );
    // Claim / cancel / recovery helpers
    let claimed = store.claim_next_job(60_000).await.unwrap().unwrap();
    assert_eq!(claimed.status, "running");
    assert_eq!(claimed.params["unit"], "nginx");
    let cancelling = store.request_job_cancel("j1").await.unwrap().unwrap();
    assert_eq!(cancelling.status, "cancelling");
    assert!(store.mark_jobs_reconciling().await.unwrap() >= 1);
    let rec = store.list_reconciling_jobs(10).await.unwrap();
    assert_eq!(rec[0].id, "j1");
    store
        .update_job("j1", "succeeded", Some(100), None, None, None)
        .await
        .unwrap();
    assert_eq!(store.prune_job_logs_before(now + 100_000).await.unwrap(), 1);
    assert_eq!(store.prune_jobs_before(now + 100_000).await.unwrap(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn api_tokens_sessions_profile_and_lockout() {
    let dir = std::env::temp_dir().join(format!(
        "rspanel-storage-auth-test-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("auth.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    let now = now_ms();
    store
        .create_user("u2", "alice", "Alice", None, "hash", "active")
        .await
        .unwrap();
    store.assign_role("u2", "role-operator").await.unwrap();
    store
        .create_session(
            "s1",
            "u2",
            "t1",
            "c1",
            now + 60_000,
            now + 60_000,
            None,
            None,
        )
        .await
        .unwrap();
    store
        .create_session(
            "s2",
            "u2",
            "t2",
            "c2",
            now + 60_000,
            now + 60_000,
            None,
            None,
        )
        .await
        .unwrap();
    store.revoke_other_sessions("u2", "s1").await.unwrap();
    let sessions = store.list_sessions("u2").await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "s1");
    assert!(!store.revoke_session_for_user("s2", "u2").await.unwrap());
    assert!(store.revoke_session_for_user("s1", "u2").await.unwrap());

    store
        .update_profile("u2", "Alice Updated", Some("alice@example.test"))
        .await
        .unwrap();
    let u = store.get_user_by_id("u2").await.unwrap().unwrap();
    assert_eq!(u.display_name, "Alice Updated");
    assert_eq!(u.email.as_deref(), Some("alice@example.test"));

    let (count, locked) = store.record_login_failure("u2", 2, 60_000).await.unwrap();
    assert_eq!(count, 1);
    assert!(locked.is_none());
    let (count, locked) = store.record_login_failure("u2", 2, 60_000).await.unwrap();
    assert_eq!(count, 2);
    assert!(locked.is_some());
    let (_, state_locked) = store.get_login_failure_state("u2").await.unwrap();
    assert!(state_locked.is_some());
    store.reset_login_failures("u2").await.unwrap();
    assert_eq!(
        store.get_login_failure_state("u2").await.unwrap(),
        (0, None)
    );

    store
        .create_api_token(
            "tok1",
            "u2",
            "ci",
            "hash1",
            &["host:read".to_string()],
            &serde_json::json!({"type":"all"}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(store.list_api_tokens("u2").await.unwrap().len(), 1);
    assert!(
        store
            .get_api_token_by_hash("tok1", "wrong")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .get_api_token_by_hash("tok1", "hash1")
            .await
            .unwrap()
            .is_some()
    );
    store.touch_api_token("tok1").await.unwrap();
    assert!(
        store.list_api_tokens("u2").await.unwrap()[0]
            .last_used_at
            .is_some()
    );
    assert!(store.revoke_api_token("tok1", "u2").await.unwrap());
    assert!(
        store
            .get_api_token_by_hash("tok1", "hash1")
            .await
            .unwrap()
            .is_none()
    );

    store
        .create_secret(
            "sec1",
            "totp:alice",
            "totp",
            "ct",
            "nonce",
            1,
            "totp:sec1",
            Some("u2"),
        )
        .await
        .unwrap();
    let sec = store.get_secret("sec1").await.unwrap().unwrap();
    assert_eq!(sec.ciphertext, "ct");
    store.set_totp_pending("u2", "sec1").await.unwrap();
    let (enabled, sid, _, _) = store.get_totp_state("u2").await.unwrap();
    assert!(!enabled);
    assert_eq!(sid.as_deref(), Some("sec1"));
    store
        .enable_user_totp("u2", &serde_json::json!(["h1", "h2"]).to_string())
        .await
        .unwrap();
    let (enabled, _, _, _) = store.get_totp_state("u2").await.unwrap();
    assert!(enabled);
    store.set_totp_last_step("u2", 12345).await.unwrap();
    let (_, _, _, step) = store.get_totp_state("u2").await.unwrap();
    assert_eq!(step, Some(12345));
    assert!(store.use_recovery_code("u2", "h1").await.unwrap());
    assert!(!store.use_recovery_code("u2", "h1").await.unwrap());
    assert!(store.use_recovery_code("u2", "h2").await.unwrap());
    store.disable_user_totp("u2").await.unwrap();
    let (enabled, sid, codes, step) = store.get_totp_state("u2").await.unwrap();
    assert!(!enabled);
    assert!(sid.is_none() && codes.is_none() && step.is_none());
    store.delete_secret("sec1").await.unwrap();
    assert!(store.get_secret("sec1").await.unwrap().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migrations_are_idempotent_and_app_stacks_crud() {
    let dir = std::env::temp_dir().join(format!("rspanel-storage-stack-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("stacks.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    // Legacy databases have 0001-0004 already applied; simulated by running
    // migrate again without recreating schema_migrations or tables.
    store.migrate().await.unwrap();
    let now = now_ms();
    let stack = AppStackRow {
        id: "s1".into(),
        host_id: "local".into(),
        name: "demo".into(),
        compose_project: "rp_s1".into(),
        app_template_id: Some("demo".into()),
        app_template_version: Some("1.0.0".into()),
        source: "template".into(),
        status: "installing".into(),
        compose_hash: None,
        health_status: None,
        last_error: None,
        observed: None,
        created_by: Some("u1".into()),
        created_at: now,
        updated_at: now,
        source_id: Some("official".into()),
        source_snapshot_id: Some("snap1".into()),
        template_manifest_sha256: Some("sha256:a".into()),
        template_compose_sha256: Some("sha256:b".into()),
        source_commit: Some("abc".into()),
        compose_yaml: None,
    };
    store.insert_app_stack(&stack).await.unwrap();
    assert_eq!(store.list_app_stacks(Some("local")).await.unwrap().len(), 1);
    assert!(
        store
            .get_app_stack_by_name("local", "demo")
            .await
            .unwrap()
            .is_some()
    );
    let vars = vec![
        AppStackVariableRow {
            stack_id: "s1".into(),
            var_key: "port".into(),
            value: Some(serde_json::json!(8080)),
            secret_id: None,
            updated_at: now,
        },
        AppStackVariableRow {
            stack_id: "s1".into(),
            var_key: "password".into(),
            value: None,
            secret_id: Some("sec1".into()),
            updated_at: now,
        },
    ];
    store
        .replace_app_stack_variables("s1", &vars)
        .await
        .unwrap();
    let listed = store.list_app_stack_variables("s1").await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].secret_id.as_deref(), Some("sec1"));
    let mut updated = stack.clone();
    updated.status = "running".into();
    assert!(store.update_app_stack(&updated).await.unwrap());
    assert_eq!(
        store.get_app_stack("s1").await.unwrap().unwrap().status,
        "running"
    );
    store.delete_app_stack("s1").await.unwrap();
    assert!(store.get_app_stack("s1").await.unwrap().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn metric_rollups_accumulate_query_and_prune() {
    let dir = std::env::temp_dir().join(format!(
        "rspanel-storage-metric-test-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("metric.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    let bucket = 60_000i64;
    let ts = 1_700_000_040_000i64 / bucket * bucket;
    store
        .record_metric_rollup("local", "cpu.usage_pct", "", bucket, ts, 10.0)
        .await
        .unwrap();
    store
        .record_metric_rollup("local", "cpu.usage_pct", "", bucket, ts, 30.0)
        .await
        .unwrap();
    let rows = store
        .query_metric_rollups("local", "cpu.usage_pct", bucket, ts, ts, 100)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].count, 2);
    assert_eq!(rows[0].avg, 20.0);
    assert_eq!(rows[0].min, 10.0);
    assert_eq!(rows[0].max, 30.0);
    assert_eq!(rows[0].last, 30.0);
    assert_eq!(
        store
            .prune_metric_rollups_before(bucket, ts + 1)
            .await
            .unwrap(),
        1
    );
    assert!(
        store
            .query_metric_rollups("local", "cpu.usage_pct", bucket, ts, ts, 100)
            .await
            .unwrap()
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn alert_rules_channels_events_and_deliveries() {
    let dir = std::env::temp_dir().join(format!(
        "rspanel-storage-alert-test-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("alert.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    let now = now_ms();
    let rule = AlertRuleRow {
        id: "rule-1".into(),
        name: "cpu high".into(),
        kind: "metric_threshold".into(),
        host_selector: serde_json::json!({"type":"host","id":"local"}),
        target: serde_json::json!({"metric":"cpu.usage_pct","operator":">","threshold":90.0}),
        severity: "warning".into(),
        channel_ids: vec!["ch-1".into()],
        cooldown_secs: 60,
        enabled: true,
        created_at: now,
        updated_at: now,
    };
    store.insert_alert_rule(&rule).await.unwrap();
    assert_eq!(
        store.get_alert_rule("rule-1").await.unwrap().unwrap().name,
        "cpu high"
    );
    let mut updated = rule.clone();
    updated.name = "cpu very high".into();
    updated.enabled = false;
    assert!(store.update_alert_rule(&updated).await.unwrap());
    let fetched = store.get_alert_rule("rule-1").await.unwrap().unwrap();
    assert_eq!(fetched.name, "cpu very high");
    assert!(!fetched.enabled);

    let channel = AlertChannelRow {
        id: "ch-1".into(),
        name: "hook".into(),
        kind: "webhook".into(),
        config: serde_json::json!({"url":"https://example.com/hook"}),
        config_secret_id: Some("sec-1".into()),
        enabled: true,
        created_at: now,
        updated_at: now,
    };
    store.insert_alert_channel(&channel).await.unwrap();
    let ch = store.get_alert_channel("ch-1").await.unwrap().unwrap();
    assert_eq!(ch.config_secret_id.as_deref(), Some("sec-1"));
    assert_eq!(store.list_alert_channels().await.unwrap().len(), 1);
    let mut ch2 = ch.clone();
    ch2.enabled = false;
    ch2.config_secret_id = None;
    assert!(store.update_alert_channel(&ch2).await.unwrap());
    assert_eq!(
        store
            .get_alert_channel("ch-1")
            .await
            .unwrap()
            .unwrap()
            .config_secret_id,
        None
    );

    for (id, status, severity, host, started) in [
        ("ev-1", "active", "warning", "local", now - 1000),
        ("ev-2", "resolved", "critical", "local", now - 500),
    ] {
        store
            .insert_alert_event(&AlertEventRow {
                id: id.into(),
                rule_id: Some("rule-1".into()),
                host_id: Some(host.into()),
                fingerprint: format!("fp-{id}"),
                severity: severity.into(),
                status: status.into(),
                title: format!("title-{id}"),
                summary: "summary".into(),
                detail: Some(serde_json::json!({"x": 1})),
                started_at: started,
                resolved_at: None,
                last_notified_at: Some(started),
                notify_count: 1,
            })
            .await
            .unwrap();
    }
    let active = store.list_active_alert_events().await.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, "ev-1");
    assert_eq!(active[0].detail.as_ref().unwrap()["x"], 1);
    assert_eq!(
        store
            .list_alert_events_filtered(
                Some("resolved"),
                Some("critical"),
                Some("local"),
                None,
                None,
                10
            )
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(store.ack_alert_event("ev-1").await.unwrap());
    let acked = store.get_alert_event("ev-1").await.unwrap().unwrap();
    assert_eq!(acked.status, "acknowledged");
    assert_eq!(store.list_active_alert_events().await.unwrap().len(), 1);
    store.resolve_alert_event("ev-1", now).await.unwrap();
    assert_eq!(
        store.get_alert_event("ev-1").await.unwrap().unwrap().status,
        "resolved"
    );
    assert!(store.list_active_alert_events().await.unwrap().is_empty());

    store
        .insert_alert_delivery(&AlertDeliveryRow {
            id: "d-1".into(),
            event_id: "ev-1".into(),
            channel_id: "ch-1".into(),
            status: "failed".into(),
            attempt: 1,
            response_code: Some(500),
            error_message: Some("boom".into()),
            created_at: now,
            finished_at: Some(now),
        })
        .await
        .unwrap();
    assert_eq!(store.list_alert_deliveries("ev-1").await.unwrap().len(), 1);
    assert_eq!(store.list_all_alert_deliveries(10).await.unwrap().len(), 1);
    assert!(store.delete_alert_rule("rule-1").await.unwrap());
    assert!(!store.delete_alert_rule("rule-1").await.unwrap());
    assert!(store.delete_alert_channel("ch-1").await.unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn site_versions_state_and_certificates() {
    let dir = std::env::temp_dir().join(format!(
        "rspanel-storage-site-cert-test-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("sitecert.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    let now = now_ms();
    let site = SiteRow {
        id: "site-1".into(),
        host_id: "local".into(),
        name: "demo".into(),
        kind: "static".into(),
        domains: vec!["example.com".into()],
        listen_port: 80,
        root_path: Some("/var/www/demo".into()),
        upstream: None,
        ssl_enabled: false,
        status: "synced".into(),
        last_error: None,
        created_at: now,
        updated_at: now,
    };
    store.insert_site(&site).await.unwrap();
    let mut changed = site.clone();
    changed.status = "drifted".into();
    changed.domains = vec!["example.com".into(), "www.example.com".into()];
    assert!(store.update_site(&changed).await.unwrap());
    let fetched = store.get_site("site-1").await.unwrap().unwrap();
    assert_eq!(fetched.status, "drifted");
    assert_eq!(fetched.domains.len(), 2);
    store
        .set_site_status("site-1", "synced", None)
        .await
        .unwrap();
    assert_eq!(
        store.get_site("site-1").await.unwrap().unwrap().status,
        "synced"
    );

    let state = SiteStateRow {
        site_id: "site-1".into(),
        certificate_id: Some("cert-1".into()),
        options: serde_json::json!({"gzip": true, "proxy_read_timeout": 30}),
        desired_config_hash: Some("hash-a".into()),
        observed_config_hash: Some("hash-b".into()),
        drift: true,
        updated_at: now,
    };
    store.upsert_site_state(&state).await.unwrap();
    let st = store.get_site_state("site-1").await.unwrap().unwrap();
    assert_eq!(st.certificate_id.as_deref(), Some("cert-1"));
    assert_eq!(st.options["gzip"], true);
    assert!(st.drift);

    for v in 1..=2i64 {
        store
            .insert_site_version(&SiteVersionRow {
                id: format!("sv-{v}"),
                site_id: "site-1".into(),
                version: v,
                config_hash: format!("hash-{v}"),
                spec: serde_json::json!({"name":"demo","listen_port":80,"v":v}),
                action: if v == 1 {
                    "create".into()
                } else {
                    "update".into()
                },
                created_by: Some("admin".into()),
                created_at: now + v,
            })
            .await
            .unwrap();
    }
    let versions = store.list_site_versions("site-1", 10).await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].version, 2);
    assert_eq!(
        store
            .get_site_version("site-1", 1)
            .await
            .unwrap()
            .unwrap()
            .spec["v"],
        1
    );

    let cert = CertificateRow {
        id: "cert-1".into(),
        host_id: "local".into(),
        name: "demo-cert".into(),
        domains: vec!["example.com".into(), "*.example.com".into()],
        source: "upload".into(),
        issuer: Some("CN=Example".into()),
        not_before: Some(now),
        not_after: Some(now + 30 * 86_400_000),
        key_secret_id: None,
        acme_config: None,
        auto_renew: false,
        status: "valid".into(),
        observed: Some(serde_json::json!({"fingerprint":"abc","has_private_key":true})),
        created_at: now,
        updated_at: now,
    };
    store.insert_certificate(&cert).await.unwrap();
    assert_eq!(
        store.list_certificates(Some("local")).await.unwrap().len(),
        1
    );
    let mut cert2 = store.get_certificate("cert-1").await.unwrap().unwrap();
    assert_eq!(cert2.domains.len(), 2);
    assert_eq!(cert2.observed.as_ref().unwrap()["has_private_key"], true);
    cert2.auto_renew = true;
    cert2.status = "expiring".into();
    assert!(store.update_certificate(&cert2).await.unwrap());
    assert_eq!(
        store
            .get_certificate("cert-1")
            .await
            .unwrap()
            .unwrap()
            .status,
        "expiring"
    );
    assert!(store.delete_certificate("cert-1").await.unwrap());
    assert!(store.get_certificate("cert-1").await.unwrap().is_none());

    store.delete_site("site-1").await.unwrap();
    assert!(store.get_site_state("site-1").await.unwrap().is_none());
    assert!(
        store
            .list_site_versions("site-1", 10)
            .await
            .unwrap()
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn app_sources_snapshots_and_catalog_cache() {
    let dir = std::env::temp_dir().join(format!(
        "rspanel-storage-appstore-test-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("appstore.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    let now = now_ms();
    let mut src = AppSourceRow {
        id: "official".into(),
        name: "Official".into(),
        kind: "official".into(),
        url: "https://github.com/DingWH03/rspanel-appstore.git".into(),
        git_ref: Some("main".into()),
        trust_mode: "pinned_key".into(),
        pinned_fingerprint: Some("sha256:abc".into()),
        pending_fingerprint: None,
        auth_secret_id: None,
        enabled: true,
        auto_sync: true,
        sync_interval_hours: 24,
        last_sync_at: None,
        last_commit: None,
        last_index_sha256: None,
        last_error: None,
        created_by: None,
        created_at: now,
        updated_at: now,
    };
    store.insert_app_source(&src).await.unwrap();
    assert_eq!(store.list_app_sources().await.unwrap().len(), 1);
    src.last_commit = Some("deadbeef".into());
    src.last_error = Some("x".into());
    assert!(store.update_app_source(&src).await.unwrap());
    assert_eq!(
        store
            .get_app_source("official")
            .await
            .unwrap()
            .unwrap()
            .last_commit
            .as_deref(),
        Some("deadbeef")
    );
    let snap = AppSourceSnapshotRow {
        id: "snap-1".into(),
        source_id: "official".into(),
        commit_sha: "deadbeef".into(),
        index_sha256: "sha256:idx".into(),
        store_meta: serde_json::json!({"store_id":"official"}),
        signature_status: "verified".into(),
        trusted_fingerprint: Some("sha256:abc".into()),
        status: "active".into(),
        error: None,
        fetched_at: now,
        activated_at: Some(now),
    };
    store.insert_app_snapshot(&snap).await.unwrap();
    let mut snap2 = snap.clone();
    snap2.id = "snap-2".into();
    snap2.status = "superseded".into();
    snap2.activated_at = None;
    store.insert_app_snapshot(&snap2).await.unwrap();
    store
        .activate_app_snapshot("official", "snap-1", now + 1)
        .await
        .unwrap();
    let snaps = store.list_app_snapshots("official").await.unwrap();
    assert_eq!(snaps.len(), 2);
    assert!(
        snaps
            .iter()
            .any(|s| s.id == "snap-1" && s.status == "active")
    );
    store
        .insert_app_catalog_row(&AppCatalogCacheRow {
            snapshot_id: "snap-1".into(),
            source_id: "official".into(),
            app_id: "redis".into(),
            version: "1.0.0".into(),
            name: "Redis".into(),
            summary: Some("cache".into()),
            categories: vec!["cache".into()],
            icon_path: Some("templates/redis/1.0.0/icon.svg".into()),
            manifest: serde_json::json!({"id":"redis","version":"1.0.0"}),
            manifest_sha256: "sha256:m".into(),
            compose_sha256: "sha256:c".into(),
            min_rspanel_version: "0.1.0".into(),
            deprecated: false,
            signature_status: "verified".into(),
            synced_at: now,
        })
        .await
        .unwrap();
    let catalog = store
        .list_catalog_cache_active(Some("official"))
        .await
        .unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].app_id, "redis");
    assert_eq!(catalog[0].categories, vec!["cache"]);
    assert!(store.delete_app_source("official").await.unwrap());
    assert!(
        store
            .list_catalog_cache_active(None)
            .await
            .unwrap()
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn database_instances_and_accounts_crud() {
    let dir = std::env::temp_dir().join(format!("rspanel-storage-db-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("dbres.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    store.migrate().await.unwrap();
    let now = now_ms();
    let row = DatabaseInstanceRow {
        id: "d1".into(),
        host_id: "local".into(),
        engine: "postgresql".into(),
        version: None,
        name: "pg-main".into(),
        listen_host: "127.0.0.1".into(),
        port: 5432,
        service_name: Some("postgresql".into()),
        managed: "panel".into(),
        status: "installing".into(),
        admin_user: Some("postgres".into()),
        admin_secret_id: Some("sec-admin".into()),
        config: None,
        observed: None,
        last_checked_at: None,
        last_error: None,
        created_at: now,
        updated_at: now,
        row_version: 1,
    };
    store.insert_database_instance(&row).await.unwrap();
    assert_eq!(
        store
            .list_database_instances(Some("local"))
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .find_database_instance("local", "postgresql", 5432)
            .await
            .unwrap()
            .is_some()
    );
    let mut updated = row.clone();
    updated.status = "running".into();
    updated.version = Some("16".into());
    updated.observed = Some(serde_json::json!({"service_name":"postgresql"}));
    assert!(store.update_database_instance(&updated).await.unwrap());
    let got = store.get_database_instance("d1").await.unwrap().unwrap();
    assert_eq!(got.status, "running");
    assert_eq!(got.row_version, 2);
    let account = DatabaseAccountRow {
        id: "a1".into(),
        instance_id: "d1".into(),
        username: "appuser".into(),
        kind: "user".into(),
        database_name: Some("appdb".into()),
        privileges: Some(serde_json::json!({"host":"localhost","grants":[]})),
        secret_id: Some("sec-user".into()),
        created_at: now,
    };
    store.insert_database_account(&account).await.unwrap();
    let accounts = store.list_database_accounts("d1").await.unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].username, "appuser");
    let mut account2 = account.clone();
    account2.secret_id = Some("sec-user-2".into());
    assert!(store.update_database_account(&account2).await.unwrap());
    assert_eq!(
        store
            .get_database_account("a1")
            .await
            .unwrap()
            .unwrap()
            .secret_id
            .as_deref(),
        Some("sec-user-2")
    );
    assert!(store.delete_database_account("a1").await.unwrap());
    store.insert_database_account(&account).await.unwrap();
    store.delete_database_instance("d1").await.unwrap();
    assert!(store.get_database_instance("d1").await.unwrap().is_none());
    assert!(store.list_database_accounts("d1").await.unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plugin_rows_permissions_and_kv_crud() {
    let dir = std::env::temp_dir().join(format!(
        "rspanel-storage-plugin-test-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("plugins.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    let now = now_ms();
    let row = PluginRow {
        id: "com.example.test".into(),
        name: "Test Plugin".into(),
        version: "1.0.0".into(),
        manifest_json: "{}".into(),
        package_hash: "sha256:abc".into(),
        status: "installed".into(),
        signature_status: "unsigned".into(),
        last_error: None,
        source: "upload".into(),
        permissions: vec!["kv".into()],
        installed_at: now,
        enabled_at: None,
        updated_at: now,
    };
    store.insert_plugin(&row).await.unwrap();
    store
        .replace_plugin_permissions(
            "com.example.test",
            &["kv".into(), "notify".into()],
            Some("u1"),
        )
        .await
        .unwrap();
    let got = store.get_plugin("com.example.test").await.unwrap().unwrap();
    assert_eq!(got.permissions, vec!["kv", "notify"]);
    assert_eq!(got.status, "installed");
    store
        .update_plugin_status("com.example.test", "enabled", None, Some(now))
        .await
        .unwrap();
    let got = store.get_plugin("com.example.test").await.unwrap().unwrap();
    assert_eq!(got.status, "enabled");
    assert_eq!(got.enabled_at, Some(now));
    assert_eq!(store.list_plugins().await.unwrap().len(), 1);

    store
        .set_plugin_kv("com.example.test", "a", "hello")
        .await
        .unwrap();
    store
        .set_plugin_kv("com.example.test", "ab", "world")
        .await
        .unwrap();
    store
        .set_plugin_kv("com.example.test", "a", "hi")
        .await
        .unwrap();
    assert_eq!(
        store
            .get_plugin_kv("com.example.test", "a")
            .await
            .unwrap()
            .as_deref(),
        Some("hi")
    );
    let (count, bytes) = store.plugin_kv_stats("com.example.test").await.unwrap();
    assert_eq!(count, 2);
    assert_eq!(bytes, 7);
    let keys = store
        .list_plugin_kv_keys("com.example.test", "a", 10)
        .await
        .unwrap();
    assert_eq!(keys, vec!["a", "ab"]);
    assert!(
        store
            .delete_plugin_kv("com.example.test", "ab")
            .await
            .unwrap()
    );
    assert_eq!(
        store.plugin_kv_stats("com.example.test").await.unwrap().0,
        1
    );
    store.delete_plugin("com.example.test", true).await.unwrap();
    assert!(
        store
            .get_plugin("com.example.test")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .get_plugin_kv("com.example.test", "a")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn job_policy_limits_and_idempotency_store() {
    let dir = std::env::temp_dir().join(format!(
        "rspanel-storage-policy-test-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("policy.db").display());
    let store = Store::connect(&url, 2).await.unwrap();
    store.migrate().await.unwrap();
    let now = now_ms();
    let make_job = |id: &str, kind: &str, target: &str, created: i64| JobRow {
        id: id.into(),
        host_id: "local".into(),
        kind: kind.into(),
        target_type: Some("service".into()),
        target_id: Some(target.into()),
        status: "queued".into(),
        progress: Some(0),
        message: None,
        result_json: None,
        error_json: None,
        created_by: None,
        created_at: created,
        started_at: None,
        finished_at: None,
        params: serde_json::json!({}),
        operation_id: Some(format!("op-{id}")),
        fencing_token: Some(format!("fence-{id}")),
        attempt: 1,
        cancel_requested_at: None,
        lease_expires_at: Some(0),
    };
    store
        .create_job(&make_job("p1", "app-store.sync", "s1", now))
        .await
        .unwrap();
    store
        .create_job(&make_job("p2", "app-store.sync", "s2", now + 1))
        .await
        .unwrap();
    store
        .create_job(&make_job("p3", "host.service.action", "nginx", now + 2))
        .await
        .unwrap();
    let mut limits = std::collections::HashMap::new();
    limits.insert("app-store.sync".to_string(), 1usize);
    let first = store
        .claim_next_job_with_policy(60_000, &limits, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.id, "p1");
    // app-store.sync is at its kind limit (1); p3 is allowed to run concurrently.
    let second = store
        .claim_next_job_with_policy(60_000, &limits, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.id, "p3");
    assert!(
        store
            .claim_next_job_with_policy(60_000, &limits, 2)
            .await
            .unwrap()
            .is_none()
    );
    // Same target conflict blocks a new action on nginx while p3 is running.
    let mut action = make_job("p4", "host.service.action", "nginx", now + 3);
    action.status = "queued".into();
    store.create_job(&action).await.unwrap();
    store
        .update_job("p1", "succeeded", Some(100), None, None, None)
        .await
        .unwrap();
    let next = store
        .claim_next_job_with_policy(60_000, &limits, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.id, "p2");

    let key = IdempotencyRow {
        user_id: "u1".into(),
        host_id: "local".into(),
        scope: "POST /api/v1/demo".into(),
        idem_key: "k1".into(),
        request_hash: "sha256:abc".into(),
        status_code: Some(201),
        response_body: Some("Ym9keQ==".into()),
        content_type: Some("application/json".into()),
        location: None,
        created_at: now,
        expires_at: now + 60_000,
    };
    assert!(store.put_idempotency_key(&key).await.unwrap());
    assert!(!store.put_idempotency_key(&key).await.unwrap());
    let got = store
        .get_idempotency_key("u1", "local", "POST /api/v1/demo", "k1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.status_code, Some(201));
    assert_eq!(store.prune_idempotency_keys().await.unwrap(), 0);
    store
        .delete_idempotency_key("u1", "local", "POST /api/v1/demo", "k1")
        .await
        .unwrap();
    assert!(
        store
            .get_idempotency_key("u1", "local", "POST /api/v1/demo", "k1")
            .await
            .unwrap()
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
