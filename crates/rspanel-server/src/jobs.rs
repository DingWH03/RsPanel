//! Persistent Job scheduler: queue claiming, execution, cancellation and restart reconciliation.
use crate::state::AppState;
use rspanel_core::ids::now_ms;
use rspanel_proto::EventEnvelope;
use rspanel_storage::JobRow;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tracing::{info, warn};

pub fn spawn(state: Arc<AppState>) {
    tokio::spawn(async move {
        recover(&state).await;
        let reconcile_state = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            loop {
                tick.tick().await;
                reconcile(&reconcile_state).await;
            }
        });
        let sem = Arc::new(Semaphore::new(8));
        let limits = job_kind_limits();
        let mut tick = tokio::time::interval(Duration::from_millis(400));
        loop {
            tick.tick().await;
            let Ok(permit) = sem.clone().acquire_owned().await else {
                break;
            };
            match state
                .store
                .claim_next_job_with_policy(300_000, &limits, 2)
                .await
            {
                Ok(Some(job)) => {
                    let st = state.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        execute(&st, job).await;
                    });
                }
                Ok(None) => drop(permit),
                Err(e) => {
                    drop(permit);
                    warn!("job claim failed: {e}");
                }
            }
        }
    });
}

/// Per-kind concurrency limits (default 2). Same-target conflicts are enforced separately.
fn job_kind_limits() -> std::collections::HashMap<String, usize> {
    [
        ("containers.image.pull", 2),
        ("sites.cert_issue", 2),
        ("app-store.sync", 1),
        ("app-stack.apply", 2),
        ("app-stack.action", 2),
        ("databases.install", 2),
        ("components.install", 2),
        ("host.service.action", 4),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

async fn recover(state: &AppState) {
    match state.store.mark_jobs_reconciling().await {
        Ok(n) if n > 0 => info!(count = n, "moved unfinished jobs to reconciling"),
        Ok(_) => {}
        Err(e) => warn!("job recovery failed: {e}"),
    }
}

fn publish(state: &AppState, event_type: &str, payload: Value) {
    state.events.publish(EventEnvelope {
        topic: "job".into(),
        event_type: event_type.into(),
        ts: now_ms(),
        payload,
    });
}

async fn log_line(state: &AppState, job: &JobRow, stream: &str, line: &str) {
    match state.store.append_job_log(&job.id, stream, line).await {
        Ok(seq) => publish(
            state,
            "job.log",
            json!({
                "job_id": job.id,
                "host_id": job.host_id,
                "seq": seq,
                "stream": stream,
                "line": line
            }),
        ),
        Err(e) => warn!("append job log failed: {e}"),
    }
}

async fn finish_cancelled(state: &AppState, job: &JobRow) {
    log_line(state, job, "system", "cancelled by user").await;
    let _ = state
        .store
        .update_job(
            &job.id,
            "cancelled",
            Some(100),
            Some("cancelled by user"),
            None,
            None,
        )
        .await;
    publish(
        state,
        "job.finished",
        json!({
            "job_id": job.id,
            "host_id": job.host_id,
            "kind": job.kind,
            "status": "cancelled",
            "message": "cancelled by user"
        }),
    );
}

async fn execute(state: &AppState, job: JobRow) {
    publish(
        state,
        "job.started",
        json!({
            "job_id": job.id,
            "host_id": job.host_id,
            "kind": job.kind,
            "status": "running"
        }),
    );
    let _ = state
        .store
        .update_job(&job.id, "running", Some(10), Some("executing"), None, None)
        .await;
    publish(
        state,
        "job.progress",
        json!({
            "job_id": job.id,
            "host_id": job.host_id,
            "progress": 10,
            "message": "executing"
        }),
    );
    log_line(state, &job, "system", &format!("starting {}", job.kind)).await;

    let cancelled_before = state
        .store
        .get_job(&job.id)
        .await
        .ok()
        .flatten()
        .map(|j| j.cancel_requested_at.is_some() || j.status == "cancelling")
        .unwrap_or(false);
    if cancelled_before {
        finish_cancelled(state, &job).await;
        return;
    }

    let result: Result<Value, Value> = match job.kind.as_str() {
        "host.service.action" => state
            .agent
            .call_with_meta(
                "host.service.action",
                job.params.clone(),
                Some(&job.id),
                job.operation_id.as_deref(),
                job.fencing_token.as_deref(),
            )
            .await
            .map_err(|e| json!({"code": e.code(), "message": e.to_string()})),
        "app-store.sync" => crate::appstore::execute_sync_job(state, &job).await,
        "app-stack.apply" => crate::appstacks::execute_apply_job(state, &job).await,
        "app-stack.action" => crate::appstacks::execute_action_job(state, &job).await,
        "sites.cert_issue" => crate::acme::execute_cert_issue_job(state, &job).await,
        "databases.install" => crate::databases::execute_install_job(state, &job).await,
        "containers.image.pull" => {
            let image = job
                .params
                .get("image")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            state
                .agent
                .with_timeout(Duration::from_secs(900))
                .call_with_meta(
                    "containers.pull",
                    json!({"image": image}),
                    Some(&job.id),
                    job.operation_id.as_deref(),
                    job.fencing_token.as_deref(),
                )
                .await
                .map(|v| {
                    json!({
                        "image": image,
                        "message": format!("image pulled: {image}"),
                        "output": v.get("output").and_then(Value::as_str).map(|s| s.chars().take(500).collect::<String>())
                    })
                })
                .map_err(|e| json!({"code": e.code(), "message": e.to_string()}))
        }
        "components.install" => state
            .agent
            .with_timeout(Duration::from_secs(900))
            .call_with_meta(
                "components.install",
                job.params.clone(),
                Some(&job.id),
                job.operation_id.as_deref(),
                job.fencing_token.as_deref(),
            )
            .await
            .map_err(|e| json!({"code": e.code(), "message": e.to_string()})),
        other => Err(json!({
            "code": "unknown_job_kind",
            "message": format!("no executor registered for job kind '{other}'")
        })),
    };

    let cancel_requested = state
        .store
        .get_job(&job.id)
        .await
        .ok()
        .flatten()
        .map(|j| j.cancel_requested_at.is_some() || j.status == "cancelling")
        .unwrap_or(false);
    if cancel_requested {
        finish_cancelled(state, &job).await;
        return;
    }

    match result {
        Ok(value) => {
            let note = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("completed")
                .to_string();
            log_line(state, &job, "system", &note).await;
            let _ = state
                .store
                .update_job(
                    &job.id,
                    "succeeded",
                    Some(100),
                    Some(&note),
                    Some(&value),
                    None,
                )
                .await;
            publish(
                state,
                "job.progress",
                json!({
                    "job_id": job.id,
                    "host_id": job.host_id,
                    "progress": 100,
                    "message": note
                }),
            );
            publish(
                state,
                "job.finished",
                json!({
                    "job_id": job.id,
                    "host_id": job.host_id,
                    "kind": job.kind,
                    "status": "succeeded",
                    "message": note
                }),
            );
        }
        Err(err) => {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("job failed")
                .to_string();
            log_line(state, &job, "system", &format!("failed: {msg}")).await;
            let _ = state
                .store
                .update_job(&job.id, "failed", Some(100), Some(&msg), None, Some(&err))
                .await;
            publish(
                state,
                "job.progress",
                json!({
                    "job_id": job.id,
                    "host_id": job.host_id,
                    "progress": 100,
                    "message": msg
                }),
            );
            publish(
                state,
                "job.finished",
                json!({
                    "job_id": job.id,
                    "host_id": job.host_id,
                    "kind": job.kind,
                    "status": "failed",
                    "message": msg,
                    "error": err
                }),
            );
        }
    }
}

async fn reconcile(state: &AppState) {
    let jobs = match state.store.list_reconciling_jobs(20).await {
        Ok(j) => j,
        Err(e) => {
            warn!("list reconciling jobs failed: {e}");
            return;
        }
    };
    for job in jobs {
        let Some(op_id) = job.operation_id.as_deref() else {
            finalize_reconcile_failure(state, &job, "reconcile_missing", "job has no operation_id")
                .await;
            continue;
        };
        let value = match state
            .agent
            .call("operations.status", json!({ "operation_id": op_id }))
            .await
        {
            Ok(v) => v,
            Err(_) => continue,
        };
        let op_state = value.get("state").and_then(Value::as_str).unwrap_or("");
        let cancel_requested = job.cancel_requested_at.is_some();
        match op_state {
            "started" => continue,
            "succeeded" => {
                if cancel_requested {
                    finish_cancelled(state, &job).await;
                } else {
                    let result = value.get("result").cloned();
                    let _ = state
                        .store
                        .update_job(
                            &job.id,
                            "succeeded",
                            Some(100),
                            Some("reconciled: succeeded"),
                            result.as_ref(),
                            None,
                        )
                        .await;
                    publish(
                        state,
                        "job.finished",
                        json!({
                            "job_id": job.id,
                            "host_id": job.host_id,
                            "kind": job.kind,
                            "status": "succeeded",
                            "message": "reconciled: succeeded"
                        }),
                    );
                }
            }
            "failed" => {
                if cancel_requested {
                    finish_cancelled(state, &job).await;
                } else {
                    let err = value.get("result").cloned().unwrap_or_else(
                        || json!({"code": "agent_operation_failed", "message": "operation failed"}),
                    );
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("reconciled: failed")
                        .to_string();
                    let _ = state
                        .store
                        .update_job(
                            &job.id,
                            "failed",
                            Some(100),
                            Some("reconciled: failed"),
                            None,
                            Some(&err),
                        )
                        .await;
                    publish(
                        state,
                        "job.finished",
                        json!({
                            "job_id": job.id,
                            "host_id": job.host_id,
                            "kind": job.kind,
                            "status": "failed",
                            "message": msg
                        }),
                    );
                }
            }
            _ => {
                finalize_reconcile_failure(
                    state,
                    &job,
                    "reconcile_not_found",
                    "agent has no matching operation record",
                )
                .await;
            }
        }
    }
}

async fn finalize_reconcile_failure(state: &AppState, job: &JobRow, code: &str, detail: &str) {
    let err = json!({"code": code, "message": detail});
    let _ = state
        .store
        .update_job(
            &job.id,
            "failed",
            Some(100),
            Some("reconciliation failed"),
            None,
            Some(&err),
        )
        .await;
    publish(
        state,
        "job.finished",
        json!({
            "job_id": job.id,
            "host_id": job.host_id,
            "kind": job.kind,
            "status": "failed",
            "message": detail,
            "error": err
        }),
    );
}
