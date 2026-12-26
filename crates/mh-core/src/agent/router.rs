use super::model_likely_supports_vision;
use crate::subagent::ModelFactory;
use mh_model::{sanitize_tool_call_history, ChatMessage, ContentPart, MessageContent, ModelProvider};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::warn;

pub const LONG_CHAIN_REPLAN_INTERVAL: u32 = 6;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Primary,
    Planner,
    Executor,
    Vision,
    LocalFallback,
}

impl ModelRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Planner => "planner",
            Self::Executor => "executor",
            Self::Vision => "vision",
            Self::LocalFallback => "local_fallback",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StepRoutingInput {
    pub local_step: u32,
    pub has_pending_image: bool,
    pub is_visual_fallback: bool,
    pub effective_stuck: u32,
    pub stuck_threshold: u32,
    pub consecutive_action_errors: u32,
    pub user_steered_since_last_step: bool,
    pub last_step_was_complex_tool: bool,
    pub steps_since_planner: u32,
    pub force_local_reason: Option<&'static str>,
    pub primary_is_local: bool,
    pub local_fallback_available: bool,
    pub cloud_circuit_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub role: ModelRole,
    pub model_spec: Option<String>,
    pub reason: &'static str,
    pub blocked: bool,
}

pub struct ModelRouter {
    planner_spec: String,
    executor_spec: String,
    vision_spec: String,
    primary_model_name: String,
    cache: HashMap<String, Arc<dyn ModelProvider>>,
}

impl ModelRouter {
    pub fn new(
        planner_spec: &str,
        executor_spec: &str,
        vision_spec: &str,
        primary_model_name: &str,
    ) -> Self {
        Self {
            planner_spec: planner_spec.trim().to_string(),
            executor_spec: executor_spec.trim().to_string(),
            vision_spec: vision_spec.trim().to_string(),
            primary_model_name: primary_model_name.trim().to_string(),
            cache: HashMap::new(),
        }
    }

    pub fn is_heterogeneous(&self) -> bool {
        !self.planner_spec.is_empty() || !self.executor_spec.is_empty()
    }

    pub fn decide(&self, input: &StepRoutingInput) -> RouteDecision {
        if let Some(policy_reason) = input.force_local_reason {
            if input.primary_is_local {
                return RouteDecision {
                    role: ModelRole::Primary,
                    model_spec: None,
                    reason: policy_reason,
                    blocked: false,
                };
            }
            if input.local_fallback_available {
                return RouteDecision {
                    role: ModelRole::LocalFallback,
                    model_spec: None,
                    reason: policy_reason,
                    blocked: false,
                };
            }
            return RouteDecision {
                role: ModelRole::LocalFallback,
                model_spec: None,
                reason: "local_only_blocked",
                blocked: true,
            };
        }

        if input.cloud_circuit_open && !input.primary_is_local && input.local_fallback_available {
            return RouteDecision {
                role: ModelRole::LocalFallback,
                model_spec: None,
                reason: "cloud_circuit_open_fallback",
                blocked: false,
            };
        }

        if !self.is_heterogeneous() && self.vision_spec.is_empty() {
            return RouteDecision {
                role: ModelRole::Primary,
                model_spec: None,
                reason: "single_model_default",
                blocked: false,
            };
        }

        if input.has_pending_image && !self.vision_spec.is_empty() {
            if input.is_visual_fallback
                || self.is_heterogeneous()
                || !model_likely_supports_vision(&self.primary_model_name)
            {
                return RouteDecision {
                    role: ModelRole::Vision,
                    model_spec: Some(self.vision_spec.clone()),
                    reason: "visual_input_vision_eye",
                    blocked: false,
                };
            }
            return RouteDecision {
                role: ModelRole::Primary,
                model_spec: None,
                reason: "primary_multimodal_first",
                blocked: false,
            };
        }

        if !self.is_heterogeneous() {
            return RouteDecision {
                role: ModelRole::Primary,
                model_spec: None,
                reason: "single_model_default",
                blocked: false,
            };
        }

        let (needs_planner, reason) = if input.local_step <= 1 {
            (true, "initial_planning")
        } else if input.user_steered_since_last_step {
            (true, "user_steer_replan")
        } else if input.effective_stuck >= input.stuck_threshold.max(1) {
            (true, "stuck_escalation")
        } else if input.consecutive_action_errors >= 2 {
            (true, "consecutive_action_errors")
        } else if input.last_step_was_complex_tool {
            (true, "complex_tool_analysis")
        } else if input.steps_since_planner >= LONG_CHAIN_REPLAN_INTERVAL {
            (true, "long_chain_checkpoint")
        } else {
            (false, "routine_execution")
        };

        if needs_planner {
            RouteDecision {
                role: ModelRole::Planner,
                model_spec: if !self.planner_spec.is_empty() {
                    Some(self.planner_spec.clone())
                } else {
                    None
                },
                reason,
                blocked: false,
            }
        } else {
            RouteDecision {
                role: ModelRole::Executor,
                model_spec: if !self.executor_spec.is_empty() {
                    Some(self.executor_spec.clone())
                } else {
                    None
                },
                reason,
                blocked: false,
            }
        }
    }

    pub fn resolve_provider(
        &mut self,
        decision: &RouteDecision,
        primary: &Arc<dyn ModelProvider>,
        factory: Option<&ModelFactory>,
    ) -> (Arc<dyn ModelProvider>, ModelRole, &'static str) {
        let Some(ref spec) = decision.model_spec else {
            return (primary.clone(), decision.role, decision.reason);
        };
        if let Some(cached) = self.cache.get(spec) {
            return (cached.clone(), decision.role, decision.reason);
        }
        let Some(make) = factory else {
            warn!(
                role = decision.role.as_str(),
                model_spec = %spec,
                "model_factory unavailable for routed role; falling back to primary model"
            );
            return (primary.clone(), ModelRole::Primary, "route_fallback_primary");
        };
        match make(spec) {
            Ok(prov) => {
                self.cache.insert(spec.clone(), prov.clone());
                (prov, decision.role, decision.reason)
            }
            Err(err) => {
                warn!(
                    role = decision.role.as_str(),
                    model_spec = %spec,
                    error = %err,
                    "failed building routed model provider; falling back to primary model"
                );
                (primary.clone(), ModelRole::Primary, "route_fallback_primary")
            }
        }
    }

    pub fn resolve_vision_fallback(
        &mut self,
        factory: Option<&ModelFactory>,
    ) -> Option<Arc<dyn ModelProvider>> {
        if self.vision_spec.is_empty() {
            return None;
        }
        if let Some(cached) = self.cache.get(&self.vision_spec) {
            return Some(cached.clone());
        }
        let prov = factory.and_then(|f| f(&self.vision_spec).ok())?;
        self.cache.insert(self.vision_spec.clone(), prov.clone());
        Some(prov)
    }
}

/// Inspects only user messages AFTER the last assistant response so historical multimodal
/// messages from earlier steps do not force Vision routing forever.
pub fn has_pending_user_image(messages: &[ChatMessage]) -> bool {
    let start_idx = messages
        .iter()
        .rposition(|m| m.role == "assistant")
        .map(|i| i + 1)
        .unwrap_or(0);
    messages[start_idx..].iter().any(|m| {
        m.role == "user"
            && matches!(
                &m.content,
                Some(MessageContent::Parts(parts))
                    if parts
                        .iter()
                        .any(|p| matches!(p, ContentPart::ImageUrl { .. }))
            )
    })
}

pub fn is_complex_tool_name(name: &str) -> bool {
    matches!(
        name,
        "pilot_analyze_apk"
            | "pilot_deploy_script"
            | "dev_read_file"
            | "dev_build_apk"
            | "dev_inspect_app"
            | "probe_forensics"
            | "memory_consolidate"
            | "delegate_subagent"
            | "create_ksu_module"
    )
}

/// Prepare a model-specific view of `messages` while keeping `messages[0]` (system prompt)
/// strictly byte-for-byte immutable for KV Prefix Cache stability:
/// - Strips `reasoning_content` emitted by any model other than `target_model`.
/// - When `!target_supports_vision`, replaces already-seen historical `ImageUrl` parts
///   (before the last assistant message) with a compact text placeholder so text-only
///   Executor/Planner endpoints never reject a session after a Vision step.
/// - Runs `sanitize_tool_call_history` to guarantee valid assistant/tool pairing.
pub fn prepare_messages_for_model(
    messages: &[ChatMessage],
    assistant_origins: &HashMap<usize, String>,
    target_model: &str,
    target_supports_vision: bool,
) -> Vec<ChatMessage> {
    let mut working = messages.to_vec();
    let last_assistant_idx = working.iter().rposition(|m| m.role == "assistant");

    for (idx, msg) in working.iter_mut().enumerate().skip(1) {
        if msg.role == "assistant" && msg.reasoning_content.is_some() {
            let same_origin = assistant_origins
                .get(&idx)
                .map(|orig| orig == target_model)
                .unwrap_or(false);
            if !same_origin {
                msg.reasoning_content = None;
            }
        }

        if !target_supports_vision
            && msg.role == "user"
            && last_assistant_idx.is_some_and(|la| idx < la)
        {
            if let Some(MessageContent::Parts(parts)) = &msg.content {
                if parts
                    .iter()
                    .any(|p| matches!(p, ContentPart::ImageUrl { .. }))
                {
                    let text_only = parts
                        .iter()
                        .filter_map(|p| match p {
                            ContentPart::Text { text } => Some(text.as_str()),
                            ContentPart::ImageUrl { .. } => {
                                Some("[historical image omitted for text-only model]")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    msg.content = Some(MessageContent::Text(text_only));
                }
            }
        }
    }

    sanitize_tool_call_history(&working)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mh_model::{FunctionCall, ModelResponse, TokenUsage, ToolCall, ToolDefinition};

    struct DummyModel(&'static str);

    #[async_trait::async_trait]
    impl ModelProvider for DummyModel {
        fn model_name(&self) -> &str {
            self.0
        }
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[ToolDefinition],
        ) -> anyhow::Result<ModelResponse> {
            Ok(ModelResponse {
                content: Some("ok".into()),
                reasoning_content: None,
                tool_calls: vec![],
                usage: TokenUsage::default(),
            })
        }
    }

    #[test]
    fn m1_router_degrades_to_primary_when_unconfigured() {
        let mut router = ModelRouter::new("", "", "", "deepseek-flash");
        assert!(!router.is_heterogeneous());

        for local_step in [1u32, 2, 7] {
            let d = router.decide(&StepRoutingInput {
                local_step,
                effective_stuck: if local_step == 7 { 3 } else { 0 },
                stuck_threshold: 2,
                ..Default::default()
            });
            assert_eq!(d.role, ModelRole::Primary);
            assert!(d.model_spec.is_none());
            assert_eq!(d.reason, "single_model_default");
        }

        let primary: Arc<dyn ModelProvider> = Arc::new(DummyModel("deepseek-flash"));
        let (prov, role, _) = router.resolve_provider(
            &RouteDecision {
                role: ModelRole::Primary,
                model_spec: None,
                reason: "single_model_default",
                blocked: false,
            },
            &primary,
            None,
        );
        assert_eq!(prov.model_name(), "deepseek-flash");
        assert_eq!(role, ModelRole::Primary);
    }

    #[test]
    fn m1_router_state_machine_planner_executor_vision_transitions() {
        let router = ModelRouter::new(
            "deepseek:deepseek-v4-pro",
            "deepseek:deepseek-flash",
            "gemini:gemini-4-neon",
            "deepseek-flash",
        );
        assert!(router.is_heterogeneous());

        // Step 1 -> Planner (initial planning)
        let d1 = router.decide(&StepRoutingInput {
            local_step: 1,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(d1.role, ModelRole::Planner);
        assert_eq!(d1.model_spec.as_deref(), Some("deepseek:deepseek-v4-pro"));
        assert_eq!(d1.reason, "initial_planning");

        // Step 2 routine -> Executor
        let d2 = router.decide(&StepRoutingInput {
            local_step: 2,
            stuck_threshold: 2,
            steps_since_planner: 1,
            ..Default::default()
        });
        assert_eq!(d2.role, ModelRole::Executor);
        assert_eq!(d2.model_spec.as_deref(), Some("deepseek:deepseek-flash"));
        assert_eq!(d2.reason, "routine_execution");

        // Pending image -> Vision
        let dv = router.decide(&StepRoutingInput {
            local_step: 3,
            has_pending_image: true,
            is_visual_fallback: true,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(dv.role, ModelRole::Vision);
        assert_eq!(dv.model_spec.as_deref(), Some("gemini:gemini-4-neon"));
        assert_eq!(dv.reason, "visual_input_vision_eye");

        // Stuck -> Planner
        let ds = router.decide(&StepRoutingInput {
            local_step: 4,
            effective_stuck: 2,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(ds.role, ModelRole::Planner);
        assert_eq!(ds.reason, "stuck_escalation");

        // User steer -> Planner
        let du = router.decide(&StepRoutingInput {
            local_step: 5,
            user_steered_since_last_step: true,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(du.role, ModelRole::Planner);
        assert_eq!(du.reason, "user_steer_replan");

        // Consecutive action errors -> Planner
        let de = router.decide(&StepRoutingInput {
            local_step: 5,
            consecutive_action_errors: 2,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(de.role, ModelRole::Planner);
        assert_eq!(de.reason, "consecutive_action_errors");

        // Complex tool output -> Planner
        let dc = router.decide(&StepRoutingInput {
            local_step: 5,
            last_step_was_complex_tool: true,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(dc.role, ModelRole::Planner);
        assert_eq!(dc.reason, "complex_tool_analysis");

        // Long chain checkpoint -> Planner
        let dl = router.decide(&StepRoutingInput {
            local_step: 8,
            steps_since_planner: LONG_CHAIN_REPLAN_INTERVAL,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(dl.role, ModelRole::Planner);
        assert_eq!(dl.reason, "long_chain_checkpoint");
    }

    #[test]
    fn m1_router_partial_role_config_falls_back_to_primary_for_unset_role() {
        let only_exec = ModelRouter::new("", "deepseek-flash", "", "deepseek-v4-pro");
        let p = only_exec.decide(&StepRoutingInput {
            local_step: 1,
            stuck_threshold: 2,
            ..Default::default()
        });
        assert_eq!(p.role, ModelRole::Planner);
        assert!(p.model_spec.is_none());

        let e = only_exec.decide(&StepRoutingInput {
            local_step: 2,
            stuck_threshold: 2,
            steps_since_planner: 1,
            ..Default::default()
        });
        assert_eq!(e.role, ModelRole::Executor);
        assert_eq!(e.model_spec.as_deref(), Some("deepseek-flash"));
    }

    #[test]
    fn m1_prepare_messages_preserves_prefix_strips_foreign_reasoning_and_historical_images() {
        let sys_text = "IMMUTABLE SYSTEM PROMPT";
        let msgs = vec![
            ChatMessage::system(sys_text),
            ChatMessage::user("goal"),
            ChatMessage::assistant(
                None,
                Some("planner deep thought".into()),
                Some(vec![ToolCall {
                    id: "c1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "inspect_screen_visual".into(),
                        arguments: "{}".into(),
                    },
                }]),
            ),
            ChatMessage::tool_result("c1", "captured"),
            ChatMessage::user_with_image("see screenshot", "image/jpeg", "QUFB"),
            ChatMessage::assistant(
                None,
                Some("vision eye thought".into()),
                Some(vec![ToolCall {
                    id: "c2".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "tap".into(),
                        arguments: r#"{"element_id":3}"#.into(),
                    },
                }]),
            ),
            ChatMessage::tool_result("c2", "tapped"),
        ];

        let mut origins = HashMap::new();
        origins.insert(2usize, "deepseek-v4-pro".to_string());
        origins.insert(5usize, "gemini-4-neon".to_string());

        assert!(
            !has_pending_user_image(&msgs),
            "image before last assistant message is historical, not pending"
        );

        let prep_exec = prepare_messages_for_model(&msgs, &origins, "deepseek-flash", false);
        assert_eq!(
            prep_exec[0].content.as_ref().and_then(|c| c.as_text()),
            Some(sys_text)
        );
        assert!(prep_exec[2].reasoning_content.is_none());
        assert!(prep_exec[5].reasoning_content.is_none());
        match prep_exec[4].content.as_ref().unwrap() {
            MessageContent::Text(t) => {
                assert!(t.contains("see screenshot"));
                assert!(t.contains("[historical image omitted for text-only model]"));
            }
            MessageContent::Parts(_) => panic!("historical image must be stripped for text-only model"),
        }

        // Same model keeps its own reasoning_content, foreign model's is stripped
        let prep_planner = prepare_messages_for_model(&msgs, &origins, "deepseek-v4-pro", false);
        assert_eq!(
            prep_planner[2].reasoning_content.as_deref(),
            Some("planner deep thought")
        );
        assert!(prep_planner[5].reasoning_content.is_none());
    }

    #[test]
    fn v055_m1_router_local_only_and_circuit_breaker_decisions() {
        let router = ModelRouter::new(
            "deepseek:deepseek-v4-pro",
            "deepseek:deepseek-flash",
            "gemini:gemini-4-neon",
            "deepseek-flash",
        );

        // 1. privacy_force_local with cloud primary & healthy local_fallback -> LocalFallback
        let d_priv = router.decide(&StepRoutingInput {
            local_step: 1,
            has_pending_image: true,
            force_local_reason: Some("privacy_force_local"),
            primary_is_local: false,
            local_fallback_available: true,
            ..Default::default()
        });
        assert_eq!(d_priv.role, ModelRole::LocalFallback);
        assert_eq!(d_priv.reason, "privacy_force_local");
        assert!(!d_priv.blocked);

        // 2. offline_only with cloud primary & NO local_fallback -> fail-closed blocked
        let d_block = router.decide(&StepRoutingInput {
            local_step: 1,
            force_local_reason: Some("offline_only_local"),
            primary_is_local: false,
            local_fallback_available: false,
            ..Default::default()
        });
        assert!(d_block.blocked);
        assert_eq!(d_block.reason, "local_only_blocked");

        // 3. force_local with local primary skips cloud planner/executor/vision
        let d_primary_local = router.decide(&StepRoutingInput {
            local_step: 1,
            has_pending_image: true,
            force_local_reason: Some("privacy_force_local"),
            primary_is_local: true,
            local_fallback_available: false,
            ..Default::default()
        });
        assert_eq!(d_primary_local.role, ModelRole::Primary);
        assert!(!d_primary_local.blocked);

        // 4. cloud circuit open routes directly to LocalFallback when available
        let d_cb = router.decide(&StepRoutingInput {
            local_step: 2,
            cloud_circuit_open: true,
            primary_is_local: false,
            local_fallback_available: true,
            ..Default::default()
        });
        assert_eq!(d_cb.role, ModelRole::LocalFallback);
        assert_eq!(d_cb.reason, "cloud_circuit_open_fallback");
        assert!(!d_cb.blocked);
    }
}
