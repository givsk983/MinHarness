use super::state::WebState;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use mh_core::{
    compact_session_state, events::HarnessEvent, MemoryCategory, SaveMemoryInput, SaveSkillInput,
    SkillCultivator, SkillMacro, SkillMeta, TrajectoryStore,
};
use mh_model::build_provider;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

// === Skill Workshop & Self-Cultivation Handlers ===

#[derive(Serialize)]
struct SkillMetaView {
    #[serde(flatten)]
    meta: SkillMeta,
    level: u8,
    stage_label: String,
    success_rate: u32,
}

fn to_skill_meta_view(m: SkillMeta) -> SkillMetaView {
    let level = m.stage.level();
    let stage_label = m.stage.label_zh().to_string();
    let success_rate = m.success_rate_percent();
    SkillMetaView {
        meta: m,
        level,
        stage_label,
        success_rate,
    }
}

pub(super) async fn list_skills_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.skills.list_skills().await {
        Ok(list) => {
            let views: Vec<SkillMetaView> = list.into_iter().map(to_skill_meta_view).collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "skills": views })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn get_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.get_skill(&id).await {
        Ok(skill) => {
            let md = st
                .skills
                .export_skill_md(&skill.meta.id)
                .await
                .unwrap_or_default();
            let macro_def = st.skills.get_macro(&skill.meta.id).await.ok().flatten();
            let can_crystallize = skill.meta.stage.level() >= 3;
            let view = to_skill_meta_view(skill.meta);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skill": view,
                    "instructions": skill.instructions,
                    "skill_md": md,
                    "macro": macro_def,
                    "can_crystallize": can_crystallize
                })),
            )
        }
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn save_skill_handler(
    State(st): State<Arc<WebState>>,
    Json(input): Json<SaveSkillInput>,
) -> impl IntoResponse {
    match st.skills.save_skill(input).await {
        Ok(saved) => {
            let ev = TrajectoryStore::make_event(
                "skill_workshop",
                HarnessEvent::SkillCultivated {
                    skill_id: saved.meta.id.clone(),
                    skill_name: saved.meta.name.clone(),
                    version: saved.meta.version,
                    action: if saved.meta.version == 1 {
                        "created".to_string()
                    } else {
                        "evolved".to_string()
                    },
                },
            );
            let _ = st.events_tx.send(ev);
            let view = to_skill_meta_view(saved.meta);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skill": view,
                    "instructions": saved.instructions
                })),
            )
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.delete_skill(&id).await {
        Ok(deleted) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "deleted": deleted })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct ToggleSkillReq {
    enabled: bool,
}

pub(super) async fn toggle_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<ToggleSkillReq>,
) -> impl IntoResponse {
    match st.skills.set_enabled(&id, req.enabled).await {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "skill": to_skill_meta_view(s.meta) })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct AddLessonReq {
    lesson: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

pub(super) async fn add_skill_lesson_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<AddLessonReq>,
) -> impl IntoResponse {
    let kind = req.kind.as_deref().unwrap_or("user_feedback");
    match st
        .skills
        .add_lesson(&id, &req.lesson, kind, req.session_id)
        .await
    {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "skill": to_skill_meta_view(s.meta),
                "instructions": s.instructions
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct RollbackSkillReq {
    version: u32,
}

pub(super) async fn rollback_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<RollbackSkillReq>,
) -> impl IntoResponse {
    match st.skills.rollback_skill(&id, req.version).await {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "skill": to_skill_meta_view(s.meta),
                "instructions": s.instructions
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn export_skill_md_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.export_skill_md(&id).await {
        Ok(md) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "skill_md": md })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct ImportSkillMdReq {
    skill_md: String,
    id: Option<String>,
}

pub(super) async fn import_skill_md_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<ImportSkillMdReq>,
) -> impl IntoResponse {
    match st
        .skills
        .import_skill_md(&req.skill_md, req.id.as_deref())
        .await
    {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "skill": to_skill_meta_view(s.meta),
                "instructions": s.instructions
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct CrystallizeMacroReq {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    allow_early: bool,
}

#[derive(Deserialize)]
pub(super) struct ToggleMacroReq {
    enabled: bool,
}

pub(super) async fn get_skill_macro_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.get_skill(&id).await {
        Ok(skill) => {
            let macro_def = st.skills.get_macro(&skill.meta.id).await.ok().flatten();
            let sessions = st
                .store
                .list_sessions()
                .await
                .unwrap_or_default()
                .into_iter()
                .take(10)
                .map(|s| {
                    serde_json::json!({
                        "session_id": s.session_id,
                        "task": s.task,
                        "status": s.status,
                        "total_steps": s.total_steps
                    })
                })
                .collect::<Vec<_>>();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skill": to_skill_meta_view(skill.meta),
                    "macro": macro_def,
                    "recent_sessions": sessions
                })),
            )
        }
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn save_skill_macro_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(macro_def): Json<SkillMacro>,
) -> impl IntoResponse {
    match st.skills.save_macro(&id, macro_def).await {
        Ok(saved) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "macro": saved })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_skill_macro_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.delete_macro(&id).await {
        Ok(deleted) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "deleted": deleted })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn crystallize_skill_macro_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<CrystallizeMacroReq>,
) -> impl IntoResponse {
    match st
        .skills
        .crystallize_macro_from_session(&id, &st.store, req.session_id.as_deref(), req.allow_early)
        .await
    {
        Ok(macro_def) => {
            let ev = TrajectoryStore::make_event(
                "skill_workshop",
                HarnessEvent::SkillCultivated {
                    skill_id: id.clone(),
                    skill_name: id.clone(),
                    version: macro_def.version,
                    action: "macro_crystallized".to_string(),
                },
            );
            let _ = st.events_tx.send(ev);
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "macro": macro_def })),
            )
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn toggle_skill_macro_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<ToggleMacroReq>,
) -> impl IntoResponse {
    match st.skills.set_macro_enabled(&id, req.enabled).await {
        Ok(macro_def) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "macro": macro_def })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct CultivateSkillReq {
    session_id: Option<String>,
    target_skill_id: Option<String>,
    goal: Option<String>,
    feedback: Option<String>,
    name_hint: Option<String>,
    provider_id: Option<String>,
    model: Option<String>,
}

pub(super) async fn cultivate_skill_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<CultivateSkillReq>,
) -> impl IntoResponse {
    let model_cfg = {
        let cfg = st.cfg.read().await;
        cfg.resolve_model_config(req.provider_id.as_deref(), req.model.as_deref(), None)
    };
    let model = match build_provider(model_cfg) {
        Ok(m) => m,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            );
        }
    };

    let res = if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        SkillCultivator::cultivate_from_session(
            model,
            &st.store,
            &st.skills,
            sid,
            req.target_skill_id.as_deref(),
            req.feedback.as_deref().or(req.goal.as_deref()),
            req.name_hint.as_deref(),
        )
        .await
    } else if let Some(goal) = req
        .goal
        .as_deref()
        .or(req.feedback.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        SkillCultivator::cultivate_from_goal(
            model,
            &st.skills,
            goal,
            req.feedback
                .as_deref()
                .filter(|f| req.goal.as_deref() != Some(*f)),
            req.target_skill_id.as_deref(),
        )
        .await
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                serde_json::json!({ "ok": false, "error": "please provide session_id or goal/feedback" }),
            ),
        );
    };

    match res {
        Ok(skill) => {
            let ev = TrajectoryStore::make_event(
                req.session_id.as_deref().unwrap_or("skill_workshop"),
                HarnessEvent::SkillCultivated {
                    skill_id: skill.meta.id.clone(),
                    skill_name: skill.meta.name.clone(),
                    version: skill.meta.version,
                    action: if skill.meta.version == 1 {
                        "created".to_string()
                    } else {
                        "evolved".to_string()
                    },
                },
            );
            let _ = st.events_tx.send(ev);
            let view = to_skill_meta_view(skill.meta);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skill": view,
                    "instructions": skill.instructions
                })),
            )
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

// === Sessions, Memories & Background Jobs ===

pub(super) async fn list_sessions_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.store.list_sessions().await {
        Ok(sessions) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "sessions": sessions })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn get_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.load_events(&id).await {
        Ok(events) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "events": events })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.delete_session(&id).await {
        Ok(deleted) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "deleted": deleted })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn audit_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.audit_session(&id).await {
        Ok(audit) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "audit": audit })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct PruneReq {
    max_sessions: Option<usize>,
    max_total_mb: Option<u64>,
}

pub(super) async fn prune_sessions_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PruneReq>,
) -> impl IntoResponse {
    let cfg_max = st.cfg.read().await.agent.max_sessions;
    let max_s = req.max_sessions.unwrap_or(cfg_max);
    let max_bytes = req.max_total_mb.unwrap_or(512) * 1024 * 1024;
    match st.store.prune_sessions(max_s, max_bytes).await {
        Ok((deleted, freed_bytes)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "deleted": deleted,
                "freed_bytes": freed_bytes
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct MemoryListQuery {
    category: Option<String>,
    q: Option<String>,
}

pub(super) async fn list_memories_handler(
    State(st): State<Arc<WebState>>,
    Query(query): Query<MemoryListQuery>,
) -> impl IntoResponse {
    let cat = query
        .category
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(MemoryCategory::parse);
    match st.memory.list(cat, query.q.as_deref()).await {
        Ok(memories) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "memories": memories })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct SaveMemoryReq {
    #[serde(default)]
    category: Option<String>,
    key: String,
    content: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    importance: Option<f32>,
    #[serde(default)]
    pinned: Option<bool>,
}

pub(super) async fn save_memory_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<SaveMemoryReq>,
) -> impl IntoResponse {
    if req.key.trim().is_empty() || req.content.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "key and content are required" })),
        );
    }
    if let Some(violation) = mh_policy::audit_persisted_text(&req.content)
        .or_else(|| mh_policy::audit_persisted_text(&req.key))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": violation })),
        );
    }

    let category = req
        .category
        .as_deref()
        .map(MemoryCategory::parse)
        .unwrap_or(MemoryCategory::Note);
    match st
        .memory
        .upsert(SaveMemoryInput {
            category,
            key: req.key,
            content: req.content,
            tags: req.tags,
            source_session_id: None,
            importance: req.importance,
            pinned: req.pinned,
        })
        .await
    {
        Ok(entry) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "memory": entry })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_memory_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.memory.delete(&id).await {
        Ok(true) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "deleted": true })),
        ),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "memory not found" })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn maintain_memories_handler(
    State(st): State<Arc<WebState>>,
) -> impl IntoResponse {
    match st.memory.maintain(None, false).await {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "report": report })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn list_session_checkpoints_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.list_checkpoint_steps(&id).await {
        Ok(steps) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "steps": steps })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
struct ForkSessionReq {
    step: Option<u32>,
}

pub(super) async fn fork_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> impl IntoResponse {
    let req: ForkSessionReq = if body.iter().all(|b| b.is_ascii_whitespace()) {
        ForkSessionReq::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(
                        serde_json::json!({ "ok": false, "error": format!("invalid JSON: {}", err) }),
                    ),
                );
            }
        }
    };

    match st.store.fork_session(&id, req.step).await {
        Ok(meta) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "session": meta })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn compact_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if st.running_tasks.read().await.contains_key(&id) {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "ok": false,
                "error": "cannot compact an actively running session"
            })),
        );
    }

    let cfg = st.cfg.read().await.clone();
    let model_opt = if cfg.active_provider().is_some_and(|p| p.has_credentials()) {
        build_provider(cfg.to_model_config()).ok()
    } else {
        None
    };

    match compact_session_state(&st.store, model_opt.as_deref(), &id).await {
        Ok(Some(outcome)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "compacted": true,
                "compaction_id": outcome.compaction_id,
                "strategy": outcome.strategy,
                "compacted_messages": outcome.compacted_messages,
                "before_chars": outcome.before_chars,
                "after_chars": outcome.after_chars,
                "saved_chars": outcome.saved_chars,
            })),
        ),
        Ok(None) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "compacted": false,
                "reason": "session history too short to compact"
            })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn list_jobs_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let mut jobs = st.jobs.list().await;
    for job in &mut jobs {
        job.label = mh_policy::redact_record_text(&job.label);
        job.output = mh_policy::redact_record_text(&job.output);
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "jobs": jobs })),
    )
}

pub(super) async fn cancel_job_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.jobs.cancel(&id).await {
        Ok(true) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "cancelled": true })),
        ),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "job not found or already finished" })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}
