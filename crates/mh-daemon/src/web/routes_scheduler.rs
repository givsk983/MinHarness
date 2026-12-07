use super::state::WebState;
use crate::scheduler_runner::{handle_sentinel_event, run_due_cron_tick};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use mh_scheduler::{SentinelEvent, UpsertJobInput};
use serde::Deserialize;
use std::sync::Arc;

pub(super) async fn list_scheduler_jobs_handler(
    State(st): State<Arc<WebState>>,
) -> impl IntoResponse {
    match st.scheduler.list_jobs().await {
        Ok(jobs) => {
            let next_wake_at_ms = st
                .scheduler
                .next_cron_wake_time()
                .await
                .ok()
                .flatten()
                .map(|t| t.timestamp_millis());
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "jobs": jobs,
                    "next_wake_at_ms": next_wake_at_ms
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn upsert_scheduler_job_handler(
    State(st): State<Arc<WebState>>,
    Json(input): Json<UpsertJobInput>,
) -> impl IntoResponse {
    if let Some(violation) = mh_policy::audit_persisted_text(&input.prompt)
        .or_else(|| mh_policy::audit_persisted_text(&input.name))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": violation })),
        );
    }
    match st.scheduler.upsert_job(input).await {
        Ok(job) => {
            st.scheduler_notify.notify_one();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "job": job })),
            )
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_scheduler_job_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.scheduler.delete_job(&id).await {
        Ok(true) => {
            st.scheduler_notify.notify_one();
            (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "job not found" })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct ToggleJobReq {
    enabled: bool,
}

pub(super) async fn toggle_scheduler_job_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<ToggleJobReq>,
) -> impl IntoResponse {
    match st.scheduler.toggle_job(&id, req.enabled).await {
        Ok(job) => {
            st.scheduler_notify.notify_one();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "job": job })),
            )
        }
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct ListRunsQuery {
    job_id: Option<String>,
    limit: Option<usize>,
}

pub(super) async fn list_scheduler_runs_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<ListRunsQuery>,
) -> impl IntoResponse {
    match st
        .scheduler
        .list_runs(q.job_id.as_deref(), q.limit.unwrap_or(40))
        .await
    {
        Ok(runs) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "runs": runs })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn scheduler_tick_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match run_due_cron_tick(&st).await {
        Ok(triggered_count) => {
            st.scheduler_notify.notify_one();
            let next_wake_at_ms = st
                .scheduler
                .next_cron_wake_time()
                .await
                .ok()
                .flatten()
                .map(|t| t.timestamp_millis());
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "triggered_count": triggered_count,
                    "next_wake_at_ms": next_wake_at_ms
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn sentinel_event_handler(
    State(st): State<Arc<WebState>>,
    Json(ev): Json<SentinelEvent>,
) -> impl IntoResponse {
    match handle_sentinel_event(&st, ev).await {
        Ok(summary) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "matched_count": summary.matched_count,
                "matched_job_ids": summary.matched_job_ids,
                "dropped_reason": summary.dropped_reason,
                "skipped_guards": summary.skipped_guards
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}
