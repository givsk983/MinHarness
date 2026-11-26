pub mod anthropic;
pub mod discovery;
pub mod gemini;
pub mod openai_chat;
pub mod openai_responses;
pub mod types;

pub use anthropic::AnthropicProvider;
pub use discovery::{
    detect_local_codex_auth_path, extract_chatgpt_account_id_from_jwt, fetch_provider_models,
    load_codex_auth_from_path, parse_codex_auth_json, CodexAuthImport,
};
pub use gemini::GeminiProvider;
pub use openai_chat::OpenAiCompatProvider;
pub use openai_responses::OpenAiResponsesProvider;
pub use types::{
    default_provider_profiles, is_local_url, normalize_provider_dialect,
    normalize_reasoning_effort, truncate_error, ChatMessage, ContentPart, DeltaSink, FunctionCall,
    FunctionDefinition, ImageUrlPart, MessageContent, ModelConfig, ModelProvider, ModelResponse,
    ProviderDialect, ProviderKind, ProviderProfile, RetryInfo, RetrySink, StreamDelta, TokenUsage,
    ToolCall, ToolDefinition,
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
}
