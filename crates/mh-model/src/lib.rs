pub mod anthropic;
pub mod discovery;
pub mod gemini;
pub mod openai_chat;
pub mod openai_responses;
pub mod types;

pub use anthropic::AnthropicProvider;
pub use discovery::{
    detect_local_codex_auth_path, extract_chatgpt_account_id_from_jwt, extract_codex_model_ids,
    fetch_provider_models, filter_and_rank_models, load_codex_auth_from_path,
    parse_codex_auth_json, CodexAuthImport,
};
pub use gemini::GeminiProvider;
pub use openai_chat::OpenAiCompatProvider;
pub use openai_responses::OpenAiResponsesProvider;
pub use types::{
    default_provider_profiles, is_legacy_default_model_list, is_local_url,
    is_openai_reasoning_family, is_strict_loopback_url, legacy_default_provider_models, normalize_provider_dialect,
    normalize_reasoning_effort, sanitize_tool_call_history, truncate_error, ChatMessage,
    ContentPart, DeltaSink, FunctionCall, FunctionDefinition, ImageUrlPart, MessageContent,
    ModelConfig, ModelProvider, ModelResponse, ProviderDialect, ProviderKind, ProviderProfile,
    RetryInfo, RetrySink, StreamDelta, TokenUsage, ToolCall, ToolDefinition,
    INTERRUPTED_TOOL_RESULT,
};

use anyhow::Result;
use std::sync::Arc;

/// Unified factory that instantiates the proper wire-protocol provider (`OpenAiCompatProvider`,
/// `OpenAiResponsesProvider` / Codex OAuth, `AnthropicProvider`, or `GeminiProvider`).
pub fn build_provider(cfg: ModelConfig) -> Result<Arc<dyn ModelProvider>> {
    match cfg.provider_kind {
        ProviderKind::OpenAiChat => Ok(Arc::new(OpenAiCompatProvider::new(cfg)?)),
        ProviderKind::OpenAiResponses | ProviderKind::CodexOauth => {
            Ok(Arc::new(OpenAiResponsesProvider::new(cfg)?))
        }
        ProviderKind::Anthropic => Ok(Arc::new(AnthropicProvider::new(cfg)?)),
        ProviderKind::Gemini => Ok(Arc::new(GeminiProvider::new(cfg)?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use serde_json::json;

    #[test]
    fn normalizes_deepseek_endpoint_urls() {
        let p1 = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.deepseek.com".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            p1.endpoint(),
            "https://api.deepseek.com/v1/chat/completions"
        );

        let p2 = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.deepseek.com/v1/".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            p2.endpoint(),
            "https://api.deepseek.com/v1/chat/completions"
        );
    }

    #[test]
    fn truncates_multibyte_utf8_errors_without_panicking() {
        let chinese_err = "错误".repeat(150);
        let truncated = truncate_error(&chinese_err);
        assert!(truncated.ends_with("..."));
        assert!(truncated.len() <= 503);
    }

    #[test]
    fn serializes_deepseek_thinking_depth_and_openai_reasoning_correctly() {
        let msgs = vec![
            ChatMessage::user("turn 1"),
            ChatMessage::assistant(Some("ok".into()), Some("old thought".into()), None),
            ChatMessage::user("turn 2"),
            ChatMessage::assistant(None, Some("active thought".into()), None),
        ];

        let p_ds = OpenAiCompatProvider::new(ModelConfig {
            model: "deepseek-flash".into(),
            reasoning_effort: "low".into(),
            ..Default::default()
        })
        .unwrap();
        let req_ds = p_ds.build_request(&msgs, &[], false);
        assert!(req_ds.messages[1].reasoning_content.is_none());
        assert_eq!(
            req_ds.messages[3].reasoning_content.as_deref(),
            Some("active thought")
        );
        let v_ds = serde_json::to_value(&req_ds).unwrap();
        assert_eq!(v_ds["thinking"]["type"], "enabled");
        assert_eq!(v_ds["reasoning_effort"], "low");

        let p_oai = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.openai.com/v1".into(),
            model: "o3-mini".into(),
            reasoning_effort: "high".into(),
            ..Default::default()
        })
        .unwrap();
        let req_oai = p_oai.build_request(&msgs, &[], true);
        assert!(req_oai.messages[3].reasoning_content.is_none());
        let v_oai = serde_json::to_value(&req_oai).unwrap();
        assert!(v_oai.get("thinking").is_none());
        assert_eq!(v_oai["reasoning_effort"], "high");
        assert_eq!(v_oai["stream"], true);
    }

    #[test]
    fn serializes_multimodal_user_message() {
        let msg = ChatMessage::user_with_image("look", "image/jpeg", "AAAA");
        let v = serde_json::to_value(&msg).unwrap();
        assert_eq!(v["role"], "user");
        assert_eq!(v["content"][0]["type"], "text");
        assert_eq!(v["content"][1]["type"], "image_url");
        assert_eq!(
            v["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,AAAA"
        );
    }

    #[test]
    fn builds_codex_responses_request_and_parses_tool_calls() {
        let provider = OpenAiResponsesProvider::new(ModelConfig {
            base_url: "https://chatgpt.com/backend-api/codex".into(),
            model: "gpt-5.3-codex".into(),
            provider_kind: ProviderKind::CodexOauth,
            reasoning_effort: "max".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            provider.endpoint(),
            "https://chatgpt.com/backend-api/codex/responses"
        );

        let msgs = vec![
            ChatMessage::system("You are MinHarness."),
            ChatMessage::user("Tap settings"),
            ChatMessage::assistant(
                None,
                None,
                Some(vec![ToolCall {
                    id: "call_1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "tap".into(),
                        arguments: r#"{"element_id":3}"#.into(),
                    },
                }]),
            ),
            ChatMessage::tool_result("call_1", "Result: tapped"),
        ];
        let tools = vec![ToolDefinition {
            kind: "function".into(),
            function: FunctionDefinition {
                name: "tap".into(),
                description: "Tap element".into(),
                parameters: json!({"type":"object","properties":{"element_id":{"type":"integer"}}}),
            },
        }];

        let req = provider.build_request_json(&msgs, &tools, true);
        assert_eq!(req["model"], "gpt-5.3-codex");
        assert_eq!(req["instructions"], "You are MinHarness.");
        assert_eq!(req["store"], false);
        assert_eq!(req["tools"][0]["name"], "tap");
        assert_eq!(req["input"][1]["type"], "function_call");
        assert_eq!(req["input"][2]["type"], "function_call_output");
        assert_eq!(req["reasoning"]["effort"], "high");

        let sample_resp = json!({
            "output": [
                {"type":"reasoning","summary":[{"type":"summary_text","text":"checked screen"}]},
                {"type":"function_call","call_id":"call_9","name":"done","arguments":"{\"summary\":\"ok\"}"}
            ],
            "usage": {"input_tokens": 200, "output_tokens": 30, "total_tokens": 230, "input_tokens_details": {"cached_tokens": 120}}
        });
        let parsed =
            openai_responses::parse_responses_json(&sample_resp.to_string()).unwrap();
        assert_eq!(parsed.reasoning_content.as_deref(), Some("checked screen"));
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].function.name, "done");
        assert_eq!(parsed.usage.prompt_cache_hit_tokens, 120);
    }

    #[test]
    fn parses_codex_auth_json_and_extracts_jwt_account_id() {
        let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"alg":"RS256","typ":"JWT"}"#);
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
            r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"acct_test_123"}}"#,
        );
        let fake_jwt = format!("{}.{}.sig", header, payload);
        let raw_auth = json!({
            "tokens": {
                "access_token": fake_jwt,
                "refresh_token": "rt_abc"
            }
        })
        .to_string();

        let imported = parse_codex_auth_json(&raw_auth).unwrap();
        assert_eq!(imported.account_id.as_deref(), Some("acct_test_123"));
        assert_eq!(imported.refresh_token.as_deref(), Some("rt_abc"));
    }

    #[test]
    fn builds_anthropic_request_coalescing_user_and_tool_results() {
        let provider = AnthropicProvider::new(ModelConfig {
            base_url: "https://api.anthropic.com".into(),
            model: "claude-sonnet-4-5".into(),
            provider_kind: ProviderKind::Anthropic,
            reasoning_effort: "low".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(provider.endpoint(), "https://api.anthropic.com/v1/messages");

        let msgs = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("hi"),
            ChatMessage::assistant(
                None,
                None,
                Some(vec![ToolCall {
                    id: "toolu_1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "tap".into(),
                        arguments: r#"{"element_id":1}"#.into(),
                    },
                }]),
            ),
            ChatMessage::tool_result("toolu_1", "ok"),
            ChatMessage::user_with_image("screenshot", "image/jpeg", "AAAA"),
        ];
        let req = provider.build_request_json(&msgs, &[], false);
        assert_eq!(req["system"], "sys");
        assert_eq!(req["thinking"]["type"], "enabled");
        assert_eq!(req["messages"].as_array().unwrap().len(), 3);
        assert_eq!(req["messages"][2]["role"], "user");
        assert_eq!(req["messages"][2]["content"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn builds_gemini_request_with_sanitized_schema_and_function_response_name() {
        let provider = GeminiProvider::new(ModelConfig {
            base_url: "https://generativelanguage.googleapis.com".into(),
            model: "gemini-2.5-flash".into(),
            provider_kind: ProviderKind::Gemini,
            reasoning_effort: "high".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            provider.endpoint(true),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
        );

        let msgs = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("go"),
            ChatMessage::assistant(
                None,
                None,
                Some(vec![ToolCall {
                    id: "c1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "launch_app".into(),
                        arguments: r#"{"query":"微信"}"#.into(),
                    },
                }]),
            ),
            ChatMessage::tool_result("c1", "launched"),
        ];
        let tools = vec![ToolDefinition {
            kind: "function".into(),
            function: FunctionDefinition {
                name: "launch_app".into(),
                description: "Launch app".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "default": "settings", "minLength": 1 }
                    },
                    "required": ["query"]
                }),
            },
        }];

        let req = provider.build_request_json(&msgs, &tools);
        let q_prop = &req["tools"][0]["functionDeclarations"][0]["parameters"]["properties"]["query"];
        assert!(q_prop.get("default").is_none());
        assert!(q_prop.get("minLength").is_none());
        assert_eq!(
            req["contents"][2]["parts"][0]["functionResponse"]["name"],
            "launch_app"
        );
        assert_eq!(
            req["generationConfig"]["thinkingConfig"]["includeThoughts"],
            true
        );
    }

    #[test]
    fn openai_chat_uses_max_completion_tokens_for_gpt6_and_reasoning_models() {
        let msgs = vec![ChatMessage::user("hi")];
        let p_gpt6 = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-6.1-sol".into(),
            reasoning_effort: "high".into(),
            ..Default::default()
        })
        .unwrap();
        let v_high = serde_json::to_value(p_gpt6.build_request(&msgs, &[], false)).unwrap();
        assert!(v_high.get("max_tokens").is_none());
        assert!(v_high["max_completion_tokens"].as_u64().unwrap() >= 8192);
        assert!(v_high.get("temperature").is_none());
        assert_eq!(v_high["reasoning_effort"], "high");

        let p_gpt6_off = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-6.1-sol".into(),
            reasoning_effort: "off".into(),
            ..Default::default()
        })
        .unwrap();
        let v_off = serde_json::to_value(p_gpt6_off.build_request(&msgs, &[], false)).unwrap();
        assert!(v_off.get("max_tokens").is_none());
        assert!(v_off["max_completion_tokens"].as_u64().unwrap() >= 4096);
        assert!(v_off.get("temperature").is_none());
        assert!(v_off.get("reasoning_effort").is_none());

        let p_o3 = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.openai.com/v1".into(),
            model: "o3-mini".into(),
            reasoning_effort: "low".into(),
            ..Default::default()
        })
        .unwrap();
        let v_o3 = serde_json::to_value(p_o3.build_request(&msgs, &[], false)).unwrap();
        assert!(v_o3.get("max_tokens").is_none());
        assert!(v_o3["max_completion_tokens"].as_u64().unwrap() >= 4096);
        assert!(v_o3.get("temperature").is_none());
        assert_eq!(v_o3["reasoning_effort"], "low");
    }

    #[test]
    fn gemini_uses_thinking_level_for_v3_and_v4_and_budget_for_v25() {
        let msgs = vec![ChatMessage::user("hi")];

        let p4_max = GeminiProvider::new(ModelConfig {
            model: "gemini-4-hydrogen".into(),
            provider_kind: ProviderKind::Gemini,
            reasoning_effort: "max".into(),
            ..Default::default()
        })
        .unwrap();
        let v4_max = p4_max.build_request_json(&msgs, &[]);
        assert_eq!(
            v4_max["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "xhigh"
        );
        assert_eq!(
            v4_max["generationConfig"]["thinkingConfig"]["includeThoughts"],
            true
        );
        assert!(v4_max["generationConfig"]["thinkingConfig"]
            .get("thinkingBudget")
            .is_none());

        let p4_off = GeminiProvider::new(ModelConfig {
            model: "gemini-4-hydrogen".into(),
            provider_kind: ProviderKind::Gemini,
            reasoning_effort: "off".into(),
            ..Default::default()
        })
        .unwrap();
        let v4_off = p4_off.build_request_json(&msgs, &[]);
        assert_eq!(
            v4_off["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "minimal"
        );
        assert!(v4_off["generationConfig"]["thinkingConfig"]
            .get("thinkingBudget")
            .is_none());

        let p3_off = GeminiProvider::new(ModelConfig {
            model: "gemini-3.1-pro-preview".into(),
            provider_kind: ProviderKind::Gemini,
            reasoning_effort: "off".into(),
            ..Default::default()
        })
        .unwrap();
        let v3_off = p3_off.build_request_json(&msgs, &[]);
        assert_eq!(
            v3_off["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "low"
        );

        let p3_max = GeminiProvider::new(ModelConfig {
            model: "gemini-3.1-pro-preview".into(),
            provider_kind: ProviderKind::Gemini,
            reasoning_effort: "max".into(),
            ..Default::default()
        })
        .unwrap();
        let v3_max = p3_max.build_request_json(&msgs, &[]);
        assert_eq!(
            v3_max["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "high"
        );

        let p25 = GeminiProvider::new(ModelConfig {
            model: "gemini-2.5-flash".into(),
            provider_kind: ProviderKind::Gemini,
            reasoning_effort: "low".into(),
            ..Default::default()
        })
        .unwrap();
        let v25 = p25.build_request_json(&msgs, &[]);
        assert_eq!(
            v25["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            1024
        );
    }

    #[test]
    fn anthropic_uses_adaptive_thinking_for_claude_5x_and_legacy_for_45() {
        let msgs = vec![ChatMessage::user("hi")];

        let p5_max = AnthropicProvider::new(ModelConfig {
            model: "claude-sonnet-5-5".into(),
            provider_kind: ProviderKind::Anthropic,
            reasoning_effort: "max".into(),
            ..Default::default()
        })
        .unwrap();
        let v5_max = p5_max.build_request_json(&msgs, &[], false);
        assert_eq!(v5_max["thinking"]["type"], "adaptive");
        assert!(v5_max["thinking"].get("budget_tokens").is_none());
        assert_eq!(v5_max["output_config"]["effort"], "max");
        assert!(v5_max.get("temperature").is_none());

        let p5_off = AnthropicProvider::new(ModelConfig {
            model: "claude-sonnet-5-5".into(),
            provider_kind: ProviderKind::Anthropic,
            reasoning_effort: "off".into(),
            ..Default::default()
        })
        .unwrap();
        let v5_off = p5_off.build_request_json(&msgs, &[], false);
        assert!(v5_off.get("thinking").is_none());
        assert_eq!(v5_off["output_config"]["effort"], "low");
        assert!(v5_off.get("temperature").is_none());

        let p45 = AnthropicProvider::new(ModelConfig {
            model: "claude-sonnet-4-5".into(),
            provider_kind: ProviderKind::Anthropic,
            reasoning_effort: "high".into(),
            ..Default::default()
        })
        .unwrap();
        let v45 = p45.build_request_json(&msgs, &[], false);
        assert_eq!(v45["thinking"]["type"], "enabled");
        assert_eq!(v45["thinking"]["budget_tokens"], 6144);
    }

    #[test]
    fn filters_non_chat_models_ranks_latest_first_and_parses_codex_slugs() {
        let openai_models = filter_and_rank_models(
            ProviderKind::OpenAiChat,
            vec![
                "text-embedding-3-large".into(),
                "whisper-1".into(),
                "tts-1".into(),
                "dall-e-3".into(),
                "gpt-image-2.6".into(),
                "gpt-4o".into(),
                "gpt-6.2-astra".into(),
            ],
        );
        assert_eq!(openai_models, vec!["gpt-6.2-astra", "gpt-4o"]);

        let claude_models = filter_and_rank_models(
            ProviderKind::Anthropic,
            vec![
                "claude-3-7-sonnet-latest".into(),
                "claude-sonnet-5-5".into(),
            ],
        );
        assert_eq!(
            claude_models,
            vec!["claude-sonnet-5-5", "claude-3-7-sonnet-latest"]
        );

        let gemini_models = filter_and_rank_models(
            ProviderKind::Gemini,
            vec![
                "imagen-3".into(),
                "veo-2".into(),
                "gemini-2.5-flash".into(),
                "gemini-4-hydrogen".into(),
            ],
        );
        assert_eq!(
            gemini_models,
            vec!["gemini-4-hydrogen", "gemini-2.5-flash"]
        );

        let custom_models = filter_and_rank_models(
            ProviderKind::OpenAiChat,
            vec!["my-custom-embed-or-tts-alias-tts-1".into()],
        );
        assert_eq!(custom_models, vec!["my-custom-embed-or-tts-alias-tts-1"]);

        let codex_json = json!({
            "models": [
                { "slug": "gpt-6.2-sol" },
                { "slug": "gpt-6.2-astra" }
            ]
        });
        assert_eq!(
            extract_codex_model_ids(&codex_json),
            vec!["gpt-6.2-sol", "gpt-6.2-astra"]
        );
    }

    #[test]
    fn sanitizes_dangling_and_interleaved_tool_call_histories() {
        let tc1 = ToolCall {
            id: "call_1".into(),
            kind: "function".into(),
            function: FunctionCall {
                name: "inspect_screen_visual".into(),
                arguments: r#"{"reason":"check"}"#.into(),
            },
        };
        let tc2 = ToolCall {
            id: "call_2".into(),
            kind: "function".into(),
            function: FunctionCall {
                name: "tap".into(),
                arguments: r#"{"element_id":1}"#.into(),
            },
        };
        let tc3 = ToolCall {
            id: "call_3".into(),
            kind: "function".into(),
            function: FunctionCall {
                name: "shell".into(),
                arguments: r#"{"command":"ls"}"#.into(),
            },
        };

        let corrupted = vec![
            ChatMessage::system("sys"),
            ChatMessage::tool_result("orphan_0", "should be dropped"),
            ChatMessage::user("goal"),
            // Interleaved user_with_image between tool(call_1) and tool(call_2)
            ChatMessage::assistant(None, None, Some(vec![tc1, tc2])),
            ChatMessage::tool_result("call_1", "vis ok"),
            ChatMessage::user_with_image("screenshot", "image/jpeg", "AAAA"),
            ChatMessage::tool_result("call_2", "tap ok"),
            // Dangling assistant(tool_calls) interrupted before tool_result, followed by user "?"
            ChatMessage::assistant(None, None, Some(vec![tc3])),
            ChatMessage::user("?"),
        ];

        let fixed = sanitize_tool_call_history(&corrupted);
        let roles: Vec<&str> = fixed.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(
            roles,
            vec![
                "system",
                "user",
                "assistant",
                "tool",
                "tool",
                "user",
                "assistant",
                "tool",
                "user"
            ]
        );
        assert_eq!(fixed[3].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(fixed[4].tool_call_id.as_deref(), Some("call_2"));
        assert_eq!(fixed[7].tool_call_id.as_deref(), Some("call_3"));
        assert_eq!(
            fixed[7].content.as_ref().and_then(|c| c.as_text()),
            Some(INTERRUPTED_TOOL_RESULT)
        );
        assert_eq!(fixed[8].content.as_ref().and_then(|c| c.as_text()), Some("?"));

        // Verify OpenAiCompatProvider also applies sanitization on build_request
        let provider = OpenAiCompatProvider::new(ModelConfig::default()).unwrap();
        let req = provider.build_request(&corrupted, &[], false);
        assert_eq!(req.messages.len(), fixed.len());
        assert_eq!(req.messages[7].role, "tool");
        assert_eq!(req.messages[7].tool_call_id.as_deref(), Some("call_3"));
    }
}
