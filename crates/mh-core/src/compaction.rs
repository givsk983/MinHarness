use crate::events::HarnessEvent;
use crate::spill::take_head_chars;
use crate::trajectory::TrajectoryStore;
use anyhow::Result;
use chrono::Utc;
use mh_model::{sanitize_tool_call_history, ChatMessage, ModelProvider};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Result of a prefix-cache-safe checkpoint compaction pass.
#[derive(Debug, Clone)]
pub struct CompactionOutcome {
    pub compaction_id: String,
    pub strategy: String,
    pub compacted_messages: usize,
    pub before_chars: usize,
    pub after_chars: usize,
    pub saved_chars: usize,
    pub summary: String,
}

pub fn total_context_chars(messages: &[ChatMessage]) -> usize {
    messages.iter().map(|m| m.approx_chars()).sum()
}

/// Find the latest cut index preserving `protect_tail` recent messages without splitting
/// an `assistant(tool_calls)` message from its matching `tool` response messages.
pub fn find_balanced_cut_index(messages: &[ChatMessage], protect_tail: usize) -> Option<usize> {
    if messages.len() <= protect_tail + 2 {
        return None;
    }

    let mut cut = messages.len().saturating_sub(protect_tail);
    while cut > 2 {
        let at_tool = messages[cut].role == "tool";
        let prev_is_dangling_tool_caller = messages[cut - 1].role == "assistant"
            && messages[cut - 1]
                .tool_calls
                .as_ref()
                .is_some_and(|v| !v.is_empty());
        if at_tool || prev_is_dangling_tool_caller {
            cut -= 1;
        } else {
            break;
        }
    }

    if cut <= 2 {
        return None;
    }
    Some(cut)
}

/// Build a structured deterministic summary of `messages[1..cut_idx]` when LLM compaction is
/// unavailable or skipped.
pub fn build_deterministic_summary(slice: &[ChatMessage]) -> String {
    let mut goals: Vec<String> = Vec::new();
    let mut prior_checkpoints: Vec<String> = Vec::new();
    let mut tool_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut screen_headers: Vec<String> = Vec::new();
    let mut notable_results: Vec<String> = Vec::new();

    for msg in slice {
        let text = msg
            .content
            .as_ref()
            .map(|c| c.combined_text())
            .unwrap_or_default();

        match msg.role.as_str() {
            "user" => {
                if let Some(start) = text.find("<compaction_checkpoint") {
                    if let Some(body_start) = text[start..].find('>') {
                        let inner = &text[start + body_start + 1..];
                        let body = inner
                            .split("</compaction_checkpoint>")
                            .next()
                            .unwrap_or(inner)
                            .trim();
                        if !body.is_empty() {
                            prior_checkpoints.push(take_head_chars(body, 1200).to_string());
                        }
                    }
                } else {
                    let clean = text
                        .split("<screen_observation>")
                        .next()
                        .unwrap_or(&text)
                        .trim();
                    if !clean.is_empty()
                        && !clean.starts_with("Please invoke a concrete tool call")
                        && !clean.starts_with("[Auto Visual Fallback")
                    {
                        goals.push(take_head_chars(&clean.replace('\n', " "), 220).to_string());
                    }
                }
            }
            "assistant" => {
                if let Some(ref tcs) = msg.tool_calls {
                    for tc in tcs {
                        *tool_counts.entry(tc.function.name.clone()).or_insert(0) += 1;
                    }
                }
            }
            "tool" => {
                if let Some(start) = text.find("<screen_observation>") {
                    if let Some(hdr) = text[start..].lines().find(|l| l.starts_with("[Screen]")) {
                        let h = hdr.trim().to_string();
                        if screen_headers.last() != Some(&h) {
                            screen_headers.push(h);
                        }
                    }
                    let prefix = text[..start].trim();
                    if !prefix.is_empty()
                        && (prefix.contains("BLOCKED")
                            || prefix.contains("REJECTED")
                            || prefix.contains("error")
                            || prefix.contains("Action error"))
                    {
                        notable_results
                            .push(take_head_chars(&prefix.replace('\n', " "), 200).to_string());
                    }
                } else {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        notable_results
                            .push(take_head_chars(&trimmed.replace('\n', " "), 240).to_string());
                    }
                }
            }
            _ => {}
        }
    }

    let mut out = String::new();
    if !prior_checkpoints.is_empty() {
        out.push_str("### Prior Checkpoint\n");
        out.push_str(prior_checkpoints.last().unwrap());
        out.push('\n');
    }
    if !goals.is_empty() {
        out.push_str("### User Goals & Instructions\n");
        for g in goals.into_iter().take(6) {
            out.push_str(&format!("- {}\n", g));
        }
    }
    if !tool_counts.is_empty() {
        out.push_str("### Executed Tool Counts\n");
        let summary_items: Vec<String> = tool_counts
            .into_iter()
            .map(|(k, v)| format!("{}×{}", k, v))
            .collect();
        out.push_str(&summary_items.join(", "));
        out.push('\n');
    }
    if !screen_headers.is_empty() {
        out.push_str("### Screen Trajectory\n");
        let keep_start = screen_headers.len().saturating_sub(10);
        for hdr in &screen_headers[keep_start..] {
            out.push_str(&format!("- {}\n", hdr));
        }
    }
    if !notable_results.is_empty() {
        out.push_str("### Key Tool Outputs & Findings\n");
        let keep_start = notable_results.len().saturating_sub(12);
        for res in &notable_results[keep_start..] {
            out.push_str(&format!("- {}\n", res));
        }
    }
    if out.trim().is_empty() {
        out = "Earlier steps were compacted into this checkpoint.".to_string();
    }
    out.trim().to_string()
}

pub fn compact_messages_deterministic(
    messages: &mut Vec<ChatMessage>,
    max_context_chars: usize,
    protect_tail: usize,
    force: bool,
) -> Option<CompactionOutcome> {
    let before_chars = total_context_chars(messages);
    if !force && (max_context_chars == 0 || before_chars <= max_context_chars) {
        return None;
    }

    let cut_idx = find_balanced_cut_index(messages, protect_tail)?;
    let mut history = messages[1..cut_idx].to_vec();
    crate::privacy::filter_messages(&mut history, true);
    let summary = build_deterministic_summary(&history);
    apply_checkpoint(
        messages,
        cut_idx,
        before_chars,
        summary,
        "deterministic_checkpoint",
        force,
    )
}

/// Prefix-cache-safe checkpoint compaction (`@deepseek-ai/dsh-compaction-basic` style):
/// leaves history untouched below threshold, then replaces `messages[1..cut_idx]` with a single
/// structured `<compaction_checkpoint>` user message on a balanced tool-call boundary.
pub async fn compact_messages_with_model(
    messages: &mut Vec<ChatMessage>,
    model: &dyn ModelProvider,
    max_context_chars: usize,
    protect_tail: usize,
    force: bool,
) -> Option<CompactionOutcome> {
    let before_chars = total_context_chars(messages);
    if !force && (max_context_chars == 0 || before_chars <= max_context_chars) {
        return None;
    }

    let cut_idx = find_balanced_cut_index(messages, protect_tail)?;
    // A checkpoint is a durable record. Filter before truncation, including
    // the deterministic fallback and legacy sessions compacted manually.
    let mut history = messages[1..cut_idx].to_vec();
    crate::privacy::filter_messages(&mut history, true);
    let transcript = render_compact_transcript(&history, 24_000);

    let llm_req = vec![
        ChatMessage::system(
            "You are a precise conversation checkpoint summarizer for an Android AI automation agent. \
             Summarize the provided historical execution trace into a concise, factual Markdown checkpoint \
             covering: (1) User Goal, (2) Completed Actions & Outcomes, (3) Discovered Facts (package names, \
             class/method names, spill IDs, paths, device metrics), and (4) Current State / Remaining Steps. \
             Preserve exact identifiers verbatim. Do NOT call any tools.",
        ),
        ChatMessage::user(transcript),
    ];

    let (summary, strategy) = match model.chat(&llm_req, &[]).await {
        Ok(resp) if resp.tool_calls.is_empty() => {
            let text = resp.content.unwrap_or_default().trim().to_string();
            if text.chars().count() >= 40 {
                (mh_policy::redact_record_text(&text), "llm_checkpoint")
            } else {
                (
                    build_deterministic_summary(&history),
                    "deterministic_checkpoint",
                )
            }
        }
        _ => (
            build_deterministic_summary(&history),
            "deterministic_checkpoint",
        ),
    };

    apply_checkpoint(messages, cut_idx, before_chars, summary, strategy, force)
}

fn apply_checkpoint(
    messages: &mut Vec<ChatMessage>,
    cut_idx: usize,
    before_chars: usize,
    summary: String,
    strategy: &str,
    force: bool,
) -> Option<CompactionOutcome> {
    let compaction_id = format!("cmp_{}", &Uuid::new_v4().simple().to_string()[..8]);
    let compacted_messages = cut_idx.saturating_sub(1);
    let checkpoint_msg = ChatMessage::user(format!(
        "<compaction_checkpoint id=\"{}\">\n{}\n</compaction_checkpoint>",
        compaction_id, summary
    ));

    let mut rebuilt = Vec::with_capacity(messages.len() - compacted_messages + 1);
    rebuilt.push(messages[0].clone());
    rebuilt.push(checkpoint_msg);
    rebuilt.extend(messages[cut_idx..].iter().cloned());

    let sanitized = sanitize_tool_call_history(&rebuilt);
    let after_chars = total_context_chars(&sanitized);
    if !force && after_chars >= before_chars {
        return None;
    }

    *messages = sanitized;
    Some(CompactionOutcome {
        compaction_id,
        strategy: strategy.to_string(),
        compacted_messages,
        before_chars,
        after_chars,
        saved_chars: before_chars.saturating_sub(after_chars),
        summary,
    })
}

/// Manually compact a persisted session's `state.json` (used by `/compact` CLI & Web API)
/// and record a `ContextCompacted` event into its append-only trajectory log.
pub async fn compact_session_state(
    store: &TrajectoryStore,
    model: Option<&dyn ModelProvider>,
    session_id: &str,
) -> Result<Option<CompactionOutcome>> {
    let _lock = store.lock_session(session_id, false)?;
    let mut meta = store.read_meta(session_id).await?;
    let mut state = store.load_conversation_state(session_id).await?;
    anyhow::ensure!(
        state.session_id == session_id
            && state.total_steps == meta.total_steps
            && state.turns == meta.turns,
        "session state mismatch"
    );
    let outcome = match model {
        Some(m) => compact_messages_with_model(&mut state.messages, m, 0, 8, true).await,
        None => compact_messages_deterministic(&mut state.messages, 0, 8, true),
    };
    let Some(outcome) = outcome else {
        return Ok(None);
    };

    store.save_conversation_state(&state).await?;
    meta.updated_at = Utc::now();
    if state.total_steps > 0 {
        store
            .append_step_checkpoint(session_id, &crate::trajectory::StepCheckpoint {
                step: state.total_steps,
                turn: state.turns,
                saved_at: meta.updated_at,
                messages: state.messages.clone(),
            })
            .await?;
    }
    store.write_meta(&meta).await?;
    store
        .append_event(&TrajectoryStore::make_event(
            session_id,
            HarnessEvent::ContextCompacted {
                step: state.total_steps,
                compacted_messages: outcome.compacted_messages,
                saved_chars: outcome.saved_chars,
                compaction_id: Some(outcome.compaction_id.clone()),
                strategy: Some(outcome.strategy.clone()),
            },
        ))
        .await?;

    Ok(Some(outcome))
}

fn render_compact_transcript(slice: &[ChatMessage], max_chars: usize) -> String {
    let mut out = String::new();
    for msg in slice {
        let text = msg
            .content
            .as_ref()
            .map(|c| c.combined_text())
            .unwrap_or_default();
        let line = match msg.role.as_str() {
            "user" => {
                let head = text.split("<screen_observation>").next().unwrap_or(&text).trim();
                format!("USER: {}\n", take_head_chars(head, 600))
            }
            "assistant" => {
                let calls = msg
                    .tool_calls
                    .as_ref()
                    .map(|tcs| {
                        tcs.iter()
                            .map(|t| format!("{}({})", t.function.name, take_head_chars(&t.function.arguments, 160)))
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .unwrap_or_default();
                format!(
                    "ASSISTANT: {} [tools: {}]\n",
                    take_head_chars(text.trim(), 400),
                    calls
                )
            }
            "tool" => {
                if let Some(start) = text.find("<screen_observation>") {
                    let prefix = text[..start].trim();
                    let hdr = text[start..]
                        .lines()
                        .find(|l| l.starts_with("[Screen]"))
                        .unwrap_or("[Screen]");
                    format!("TOOL: {} | {}\n", take_head_chars(prefix, 220), hdr)
                } else {
                    format!("TOOL: {}\n", take_head_chars(text.trim(), 500))
                }
            }
            other => format!("{}: {}\n", other.to_uppercase(), take_head_chars(text.trim(), 300)),
        };

        if out.chars().count() + line.chars().count() > max_chars {
            out.push_str("\n...[transcript truncated for summarizer]...\n");
            break;
        }
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use mh_model::{FunctionCall, ModelResponse, TokenUsage, ToolCall, ToolDefinition};

    fn make_pair(i: usize, big_screen: bool) -> (ChatMessage, ChatMessage) {
        let tc = ToolCall {
            id: format!("call_{}", i),
            kind: "function".into(),
            function: FunctionCall {
                name: "tap".into(),
                arguments: format!(r#"{{"element_id":{}}}"#, i),
            },
        };
        let asst = ChatMessage::assistant(None, None, Some(vec![tc]));
        let body = if big_screen {
            format!(
                "Result: ok\n\nUpdated Screen State:\n<screen_observation>\n[Screen] 1080x2400 | App: pkg/.Act{}\n{}\n</screen_observation>",
                i,
                "[1] TextView \"long text item\"\n".repeat(35)
            )
        } else {
            format!("Result: ok step {}", i)
        };
        let tool = ChatMessage::tool_result(format!("call_{}", i), body);
        (asst, tool)
    }

    fn assert_valid_pairs(messages: &[ChatMessage]) {
        let mut i = 0;
        while i < messages.len() {
            let m = &messages[i];
            if m.role == "assistant" {
                if let Some(ref tcs) = m.tool_calls {
                    let mut j = i + 1;
                    let mut got = Vec::new();
                    while j < messages.len() && messages[j].role == "tool" {
                        got.push(messages[j].tool_call_id.as_deref().unwrap());
                        j += 1;
                    }
                    let expected: Vec<&str> = tcs.iter().map(|t| t.id.as_str()).collect();
                    assert_eq!(got, expected);
                    i = j;
                    continue;
                }
            }
            assert_ne!(m.role, "tool", "orphaned tool at {}", i);
            i += 1;
        }
    }

    struct LlmSummaryMock {
        fail: bool,
    }

    #[async_trait]
    impl ModelProvider for LlmSummaryMock {
        fn model_name(&self) -> &str {
            "mock-summarizer"
        }

        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[ToolDefinition],
        ) -> anyhow::Result<ModelResponse> {
            if self.fail {
                anyhow::bail!("network timeout");
            }
            Ok(ModelResponse {
                content: Some(
                    "### Goal\nInspect pkg/.Act and tap items.\n### State\nCompleted initial 8 taps successfully."
                        .into(),
                ),
                reasoning_content: None,
                tool_calls: vec![],
                usage: TokenUsage::default(),
            })
        }
    }

    #[test]
    fn preserves_prefix_below_threshold_and_cuts_cleanly_above() {
        let mut msgs = vec![
            ChatMessage::system("IMMUTABLE SYSTEM PROMPT"),
            ChatMessage::user("User Goal: test prefix cache"),
        ];
        for i in 0..10 {
            let (a, t) = make_pair(i, true);
            msgs.push(a);
            msgs.push(t);
        }
        let snapshot_before = serde_json::to_string(&msgs).unwrap();
        assert!(compact_messages_deterministic(&mut msgs, 500_000, 6, false).is_none());
        assert_eq!(serde_json::to_string(&msgs).unwrap(), snapshot_before);

        // Odd protect_tail (5) tests tool-call boundary alignment backward so pairs are never split
        let outcome = compact_messages_deterministic(&mut msgs, 2000, 5, false)
            .expect("should compact over budget");
        assert_eq!(outcome.strategy, "deterministic_checkpoint");
        assert!(outcome.saved_chars > 2000);
        assert_eq!(
            msgs[0].content.as_ref().unwrap().as_text(),
            Some("IMMUTABLE SYSTEM PROMPT")
        );
        assert!(msgs[1]
            .content
            .as_ref()
            .unwrap()
            .combined_text()
            .contains(&format!("<compaction_checkpoint id=\"{}\">", outcome.compaction_id)));
        assert_valid_pairs(&msgs);

        // Second compaction handles existing checkpoint cleanly
        for i in 10..20 {
            let (a, t) = make_pair(i, true);
            msgs.push(a);
            msgs.push(t);
        }
        let outcome2 = compact_messages_deterministic(&mut msgs, 2000, 6, false).unwrap();
        assert!(outcome2.saved_chars > 2000);
        assert!(msgs[1]
            .content
            .as_ref()
            .unwrap()
            .combined_text()
            .contains("Prior Checkpoint"));
        assert_valid_pairs(&msgs);
    }

    #[tokio::test]
    async fn uses_llm_summary_and_falls_back_cleanly() {
        let mut msgs = vec![ChatMessage::system("sys"), ChatMessage::user("goal")];
        for i in 0..8 {
            let (a, t) = make_pair(i, true);
            msgs.push(a);
            msgs.push(t);
        }

        let mut msgs_ok = msgs.clone();
        let out_ok = compact_messages_with_model(
            &mut msgs_ok,
            &LlmSummaryMock { fail: false },
            1500,
            4,
            false,
        )
        .await
        .unwrap();
        assert_eq!(out_ok.strategy, "llm_checkpoint");
        assert!(out_ok.summary.contains("Completed initial 8 taps"));
        assert_valid_pairs(&msgs_ok);

        let mut msgs_fb = msgs;
        let out_fb = compact_messages_with_model(
            &mut msgs_fb,
            &LlmSummaryMock { fail: true },
            1500,
            4,
            false,
        )
        .await
        .unwrap();
        assert_eq!(out_fb.strategy, "deterministic_checkpoint");
        assert_valid_pairs(&msgs_fb);
    }
}
