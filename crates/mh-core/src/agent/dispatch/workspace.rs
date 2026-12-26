use super::{push_tool_result, ActionDispatchStep, DispatchScratch, TurnDispatchCtx};
use crate::agent::AgentRunner;
use crate::events::HarnessEvent;
use crate::memory::{MemoryCategory, SaveMemoryInput};
use crate::skills::{render_skill_for_agent, SaveSkillInput};
use mh_android::GuiAction;
use mh_model::{ChatMessage, ModelProvider, ToolCall};
use std::time::Instant;

impl AgentRunner {
    pub(super) async fn try_dispatch_workspace_action(
        &self,
        tc: &ToolCall,
        action: &GuiAction,
        ctx: &mut TurnDispatchCtx<'_>,
        scratch: &mut DispatchScratch,
    ) -> ActionDispatchStep {
        let session_id = ctx.session_id;
        let step = ctx.step;

        match action {
            GuiAction::ListSkills { query } => {
                let out = if let Some(ref sk_store) = self.skills {
                    let all = sk_store.list_skills().await.unwrap_or_default();
                    let q_lower = query
                        .as_deref()
                        .map(|s| s.trim().to_lowercase())
                        .unwrap_or_default();
                    let filtered: Vec<_> = all
                        .into_iter()
                        .filter(|s| {
                            if q_lower.is_empty() {
                                true
                            } else {
                                s.id.to_lowercase().contains(&q_lower)
                                    || s.name.to_lowercase().contains(&q_lower)
                                    || s.description.to_lowercase().contains(&q_lower)
                                    || s.triggers
                                        .iter()
                                        .any(|t| t.to_lowercase().contains(&q_lower))
                                    || s.tags
                                        .iter()
                                        .any(|t| t.to_lowercase().contains(&q_lower))
                            }
                        })
                        .collect();
                    if filtered.is_empty() {
                        "No matching skills found.".to_string()
                    } else {
                        filtered
                            .iter()
                            .map(|s| {
                                format!(
                                    "- {} | {} (v{}, {}, enabled={}, uses={}): {} [triggers: {}]",
                                    s.id,
                                    s.name,
                                    s.version,
                                    s.stage.label_zh(),
                                    s.enabled,
                                    s.use_count,
                                    s.description,
                                    s.triggers.join(", ")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                } else {
                    "Skills subsystem is not enabled.".to_string()
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: true,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::LoadSkill { skill_id } => {
                let (ok, out) = if let Some(ref sk_store) = self.skills {
                    match sk_store.get_skill(skill_id).await {
                        Ok(skill) => {
                            ctx.activated_skill_ids.insert(skill.meta.id.clone());
                            self.emit(
                                session_id,
                                HarnessEvent::SkillActivated {
                                    step,
                                    skill_id: skill.meta.id.clone(),
                                    skill_name: skill.meta.name.clone(),
                                },
                            )
                            .await;
                            (true, render_skill_for_agent(&skill))
                        }
                        Err(err) => (false, format!("Failed to load skill: {}", err)),
                    }
                } else {
                    (false, "Skills subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::SaveSkill {
                id,
                name,
                description,
                instructions,
                triggers,
                tags,
                change_note,
            } => {
                let (ok, out) = if let Some(ref sk_store) = self.skills {
                    let existed = sk_store.get_skill(id).await.is_ok();
                    match sk_store
                        .save_skill(SaveSkillInput {
                            id: Some(id.clone()),
                            name: name.clone(),
                            description: description.clone(),
                            instructions: instructions.clone(),
                            triggers: triggers.clone(),
                            tags: tags.clone(),
                            enabled: Some(true),
                            change_note: change_note.clone(),
                            source_session_id: Some(session_id.to_string()),
                            bonus_xp: if existed { 20 } else { 25 },
                        })
                        .await
                    {
                        Ok(saved) => {
                            ctx.activated_skill_ids.insert(saved.meta.id.clone());
                            self.emit(
                                session_id,
                                HarnessEvent::SkillCultivated {
                                    skill_id: saved.meta.id.clone(),
                                    skill_name: saved.meta.name.clone(),
                                    version: saved.meta.version,
                                    action: if existed {
                                        "evolved".to_string()
                                    } else {
                                        "created".to_string()
                                    },
                                },
                            )
                            .await;
                            (
                                true,
                                format!(
                                    "Saved skill `{}` ({}) at v{} ({}, XP={}).",
                                    saved.meta.id,
                                    saved.meta.name,
                                    saved.meta.version,
                                    saved.meta.stage.label_zh(),
                                    saved.meta.xp
                                ),
                            )
                        }
                        Err(err) => (false, format!("Failed to save skill: {}", err)),
                    }
                } else {
                    (false, "Skills subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::RecordSkillLesson {
                skill_id,
                lesson,
                kind,
            } => {
                let (ok, out) = if let Some(ref sk_store) = self.skills {
                    match sk_store
                        .add_lesson(skill_id, lesson, kind, Some(session_id.to_string()))
                        .await
                    {
                        Ok(updated) => {
                            self.emit(
                                session_id,
                                HarnessEvent::SkillCultivated {
                                    skill_id: updated.meta.id.clone(),
                                    skill_name: updated.meta.name.clone(),
                                    version: updated.meta.version,
                                    action: "lesson_added".to_string(),
                                },
                            )
                            .await;
                            (
                                true,
                                format!(
                                    "Recorded lesson on skill `{}` (XP={}, {}).",
                                    updated.meta.id,
                                    updated.meta.xp,
                                    updated.meta.stage.label_zh()
                                ),
                            )
                        }
                        Err(err) => (false, format!("Failed to record lesson: {}", err)),
                    }
                } else {
                    (false, "Skills subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::ReadSpilledOutput {
                spill_id,
                query,
                start_line,
                max_lines,
            } => {
                let (ok, out) = match ctx
                    .spill_store
                    .read_slice(
                        session_id,
                        spill_id,
                        query.as_deref(),
                        *start_line,
                        *max_lines,
                    )
                    .await
                {
                    Ok(txt) => (true, txt),
                    Err(err) => (false, format!("Failed to read spilled output: {}", err)),
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::MemorySave {
                category,
                key,
                content,
                tags,
            } => {
                let (ok, out) = if let Some(ref mem_store) =
                    self.memory.as_ref().filter(|_| ctx.memory_active)
                {
                    let cat = MemoryCategory::parse(category);
                    match mem_store
                        .upsert(SaveMemoryInput {
                            category: cat,
                            key: key.clone(),
                            content: content.clone(),
                            tags: tags.clone(),
                            source_session_id: Some(session_id.to_string()),
                            ..Default::default()
                        })
                        .await
                    {
                        Ok(saved) => {
                            self.emit(
                                session_id,
                                HarnessEvent::MemoryUpdated {
                                    action: "saved".to_string(),
                                    memory_id: saved.id.clone(),
                                    category: saved.category.as_str().to_string(),
                                    key: saved.key.clone(),
                                },
                            )
                            .await;
                            (
                                true,
                                format!(
                                    "Saved memory [{}] '{}' (id={}).",
                                    saved.category.as_str(),
                                    saved.key,
                                    saved.id
                                ),
                            )
                        }
                        Err(err) => (false, format!("Failed to save memory: {}", err)),
                    }
                } else {
                    (false, "Memory subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::MemorySearch {
                query,
                category,
                limit,
            } => {
                let (ok, out) = if let Some(ref mem_store) =
                    self.memory.as_ref().filter(|_| ctx.memory_active)
                {
                    let cat = category.as_deref().map(MemoryCategory::parse);
                    match mem_store.list(cat, query.as_deref()).await {
                        Ok(entries) => {
                            let cap = limit.unwrap_or(15).clamp(1, 50);
                            let sliced: Vec<_> = entries.into_iter().take(cap).collect();
                            if sliced.is_empty() {
                                (true, "No matching memories found.".to_string())
                            } else {
                                let formatted = sliced
                                    .iter()
                                    .map(|e| {
                                        format!(
                                            "- [{} | {}] {} (id={}, tags=[{}])",
                                            e.category.as_str(),
                                            e.key,
                                            e.content,
                                            e.id,
                                            e.tags.join(", ")
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                (true, formatted)
                            }
                        }
                        Err(err) => (false, format!("Failed to search memories: {}", err)),
                    }
                } else {
                    (false, "Memory subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::MemoryDelete { id } => {
                let (ok, out) = if let Some(ref mem_store) =
                    self.memory.as_ref().filter(|_| ctx.memory_active)
                {
                    let existing_meta = mem_store.list(None, None).await.ok().and_then(|v| {
                        let lower = id.trim().to_lowercase();
                        v.into_iter()
                            .find(|e| e.id == id.trim() || e.key.to_lowercase() == lower)
                    });
                    match mem_store.delete(id).await {
                        Ok(true) => {
                            let (cat_str, key_str, mem_id) = match existing_meta {
                                Some(e) => (e.category.as_str().to_string(), e.key, e.id),
                                None => ("note".to_string(), id.clone(), id.clone()),
                            };
                            self.emit(
                                session_id,
                                HarnessEvent::MemoryUpdated {
                                    action: "deleted".to_string(),
                                    memory_id: mem_id.clone(),
                                    category: cat_str,
                                    key: key_str,
                                },
                            )
                            .await;
                            (true, format!("Deleted memory '{}'.", mem_id))
                        }
                        Ok(false) => (false, format!("Memory '{}' not found.", id)),
                        Err(err) => (false, format!("Failed to delete memory: {}", err)),
                    }
                } else {
                    (false, "Memory subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::MemoryConsolidate { mode, dry_run } => {
                let t_cons = Instant::now();
                let mode_norm = mode
                    .as_deref()
                    .unwrap_or("local")
                    .trim()
                    .to_ascii_lowercase();
                let (ok, out) = if let Some(ref mem_store) =
                    self.memory.as_ref().filter(|_| ctx.memory_active)
                {
                    match mem_store.maintain(None, *dry_run).await {
                        Ok(maint) => {
                            if mode_norm == "llm" {
                                let candidates = mem_store
                                    .list_for_consolidation(40)
                                    .await
                                    .unwrap_or_default();
                                if candidates.len() < 2 {
                                    (
                                        true,
                                        serde_json::to_string_pretty(&serde_json::json!({
                                            "mode": "llm",
                                            "dry_run": dry_run,
                                            "maintenance": maint,
                                            "consolidation": { "saved_count": 0, "archived_count": 0, "rejected": [] },
                                            "note": "fewer than 2 active non-Device memories to consolidate"
                                        }))
                                        .unwrap_or_default(),
                                    )
                                } else {
                                    let force_local = self.cfg.local_fallback.offline_only
                                        || ctx.offline_only
                                        || self.cfg.local_fallback.privacy_force_local
                                        || ctx.privacy_force_local;
                                    let cons_model: std::result::Result<
                                        std::sync::Arc<dyn ModelProvider>,
                                        String,
                                    > = if force_local && !self.model.is_local_endpoint() {
                                        self.resolve_verified_local_fallback(false)
                                            .await
                                            .map(|(p, _)| p)
                                            .map_err(|e| {
                                                format!(
                                                    "LLM consolidation blocked by offline_only / privacy_force_local: {}",
                                                    e
                                                )
                                            })
                                    } else {
                                        Ok(self.model.clone())
                                    };
                                    match cons_model {
                                        Err(block_msg) => (false, block_msg),
                                        Ok(model_for_cons) => {
                                            match run_llm_memory_consolidation(
                                                model_for_cons.as_ref(),
                                                mem_store,
                                                &candidates,
                                                session_id,
                                                *dry_run,
                                            )
                                            .await
                                            {
                                                Ok(cons) => (
                                                    true,
                                                    serde_json::to_string_pretty(&serde_json::json!({
                                                        "mode": "llm",
                                                        "dry_run": dry_run,
                                                        "maintenance": maint,
                                                        "consolidation": cons
                                                    }))
                                                    .unwrap_or_default(),
                                                ),
                                                Err(err) => (
                                                    false,
                                                    format!(
                                                        "Local maintenance ok ({}), but LLM consolidation failed: {}",
                                                        serde_json::to_string(&maint).unwrap_or_default(),
                                                        err
                                                    ),
                                                ),
                                            }
                                        }
                                    }
                                }
                            } else {
                                (
                                    true,
                                    serde_json::to_string_pretty(&serde_json::json!({
                                        "mode": "local",
                                        "dry_run": dry_run,
                                        "maintenance": maint
                                    }))
                                    .unwrap_or_default(),
                                )
                            }
                        }
                        Err(err) => (false, format!("Failed memory maintenance: {}", err)),
                    }
                } else {
                    (false, "Memory subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: t_cons.elapsed().as_millis() as u64,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::UpdateTodo { items } => {
                let total = items.len();
                let completed = items
                    .iter()
                    .filter(|i| i.status == "done" || i.status == "skipped")
                    .count();
                let active_title = items
                    .iter()
                    .find(|i| i.status == "in_progress")
                    .map(|i| i.title.clone());
                self.emit(
                    session_id,
                    HarnessEvent::TodoUpdated {
                        step,
                        items: items.clone(),
                        completed,
                        total,
                        active_title: active_title.clone(),
                    },
                )
                .await;
                let out = format!(
                    "Updated todo checklist ({}/{} done{}).",
                    completed,
                    total,
                    active_title
                        .as_deref()
                        .map(|t| format!(", current: {}", t))
                        .unwrap_or_default()
                );
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: true,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            _ => ActionDispatchStep::Unhandled,
        }
    }
}

async fn run_llm_memory_consolidation(
    model: &dyn ModelProvider,
    mem_store: &crate::memory::MemoryStore,
    candidates: &[crate::memory::MemoryEntry],
    session_id: &str,
    dry_run: bool,
) -> anyhow::Result<crate::memory::ConsolidationResult> {
    let mut prompt = String::from(
        "You are a memory consolidation engine. Merge redundant/fragmented notes below into concise factual memories and identify superseded IDs to archive.\n\
         Rules:\n\
         1) NEVER include passwords, API keys, tokens, OTP codes, or destructive shell commands.\n\
         2) Preserve pinned entries (never list pinned IDs in archive_ids).\n\
         3) Return ONLY strict JSON: {\"merges\":[{\"category\":\"app|preference|note\",\"key\":\"...\",\"content\":\"...\",\"tags\":[\"...\"],\"importance\":1.0,\"pinned\":false}],\"archive_ids\":[\"id1\"]}\n\n\
         Active Memories:\n",
    );
    for m in candidates {
        prompt.push_str(&format!(
            "- id={} cat={} pinned={} hits={} key={} | {}\n",
            m.id,
            m.category.as_str(),
            m.pinned,
            m.hit_count,
            m.key,
            m.content.replace('\n', " ")
        ));
    }
    let resp = model
        .chat(
            &[
                ChatMessage::system(
                    "Consolidate factual memories into minimal deduplicated entries. Output valid JSON only.",
                ),
                ChatMessage::user(mh_policy::redact_pii_text(&prompt)),
            ],
            &[],
        )
        .await?;
    let raw = resp.content.unwrap_or_default();
    let json_slice = extract_json_object_slice(&raw)
        .ok_or_else(|| anyhow::anyhow!("LLM consolidation did not return JSON"))?;
    let val: serde_json::Value = serde_json::from_str(json_slice)
        .map_err(|e| anyhow::anyhow!("invalid consolidation JSON: {}", e))?;

    let mut merged = Vec::new();
    if let Some(arr) = val.get("merges").and_then(|x| x.as_array()) {
        for item in arr {
            let Some(key) = item.get("key").and_then(|x| x.as_str()) else {
                continue;
            };
            let Some(content) = item.get("content").and_then(|x| x.as_str()) else {
                continue;
            };
            let cat = item
                .get("category")
                .and_then(|x| x.as_str())
                .map(MemoryCategory::parse)
                .unwrap_or(MemoryCategory::Note);
            let tags = item
                .get("tags")
                .and_then(|x| x.as_array())
                .map(|t| {
                    t.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let importance = item
                .get("importance")
                .and_then(|x| x.as_f64())
                .map(|f| f as f32);
            let pinned = item.get("pinned").and_then(|x| x.as_bool());
            merged.push(SaveMemoryInput {
                category: cat,
                key: key.to_string(),
                content: content.to_string(),
                tags,
                source_session_id: Some(session_id.to_string()),
                importance,
                pinned,
            });
        }
    }

    let mut archive_ids = Vec::new();
    if let Some(arr) = val.get("archive_ids").and_then(|x| x.as_array()) {
        for id in arr.iter().filter_map(|x| x.as_str()) {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                archive_ids.push((trimmed.to_string(), None));
            }
        }
    }

    mem_store
        .apply_consolidation(merged, archive_ids, dry_run)
        .await
}

fn extract_json_object_slice(raw: &str) -> Option<&str> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end >= start {
        Some(&raw[start..=end])
    } else {
        None
    }
}
