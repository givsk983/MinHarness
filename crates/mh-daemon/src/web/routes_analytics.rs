use super::state::WebState;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use mh_core::{
    builtin_model_rates, compute_analytics_report, AnalyticsWindow, ModelRate, SchedulerUsageInput,
};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Deserialize)]
pub(super) struct AnalyticsSummaryQuery {
    range: Option<String>,
    tz_offset_mins: Option<i32>,
}

pub(super) async fn analytics_summary_handler(
    State(st): State<Arc<WebState>>,
    Query(query): Query<AnalyticsSummaryQuery>,
) -> impl IntoResponse {
    let window = AnalyticsWindow::parse(query.range.as_deref());
    let pricing = st.pricing.load();
    let sched_runs: Vec<SchedulerUsageInput> = st
        .scheduler
        .list_runs(None, 500)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|r| SchedulerUsageInput {
            session_id: r.session_id,
            trigger_source: r.trigger_source,
            status: r.status,
            started_at: r.started_at,
            tokens_used: r.tokens_used,
        })
        .collect();

    match compute_analytics_report(
        &st.store,
        &pricing,
        window,
        query.tz_offset_mins,
        &sched_runs,
        chrono::Utc::now(),
    )
    .await
    {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "report": report,
                "pricing": pricing
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn get_analytics_pricing_handler(
    State(st): State<Arc<WebState>>,
) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "pricing": st.pricing.load(),
            "builtin_rates": builtin_model_rates()
        })),
    )
}

#[derive(Deserialize)]
pub(super) struct UpdatePricingReq {
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    usd_to_cny: Option<f64>,
    #[serde(default)]
    monthly_budget_usd: Option<f64>,
    #[serde(default)]
    clear_budget: Option<bool>,
    #[serde(default)]
    custom_rates: Option<Vec<ModelRate>>,
    #[serde(default)]
    upsert_rate: Option<ModelRate>,
    #[serde(default)]
    delete_pattern: Option<String>,
}

pub(super) async fn update_analytics_pricing_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<UpdatePricingReq>,
) -> impl IntoResponse {
    let mut cfg = st.pricing.load();
    if let Some(cur) = req.currency {
        cfg.currency = cur;
    }
    if let Some(fx) = req.usd_to_cny {
        cfg.usd_to_cny = fx;
    }
    if req.clear_budget.unwrap_or(false) {
        cfg.monthly_budget_usd = None;
    } else if let Some(budget) = req.monthly_budget_usd {
        cfg.monthly_budget_usd = if budget == 0.0 { None } else { Some(budget) };
    }
    if let Some(rates) = req.custom_rates {
        cfg.custom_rates = rates;
    }
    if let Some(rate) = req.upsert_rate {
        match rate.validate_and_normalize() {
            Ok(norm) => {
                if let Some(existing) = cfg
                    .custom_rates
                    .iter_mut()
                    .find(|r| r.pattern.eq_ignore_ascii_case(&norm.pattern))
                {
                    *existing = norm;
                } else {
                    cfg.custom_rates.push(norm);
                }
            }
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
                );
            }
        }
    }
    if let Some(pat) = req.delete_pattern {
        let target = pat.trim();
        cfg.custom_rates
            .retain(|r| !r.pattern.eq_ignore_ascii_case(target));
    }

    match st.pricing.save(&cfg) {
        Ok(saved) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "pricing": saved })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_analytics_rate_handler(
    State(st): State<Arc<WebState>>,
    Path(pattern): Path<String>,
) -> impl IntoResponse {
    match st.pricing.delete_rate(&pattern) {
        Ok((saved, deleted)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "deleted": deleted,
                "pricing": saved
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}
