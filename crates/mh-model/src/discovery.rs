use crate::types::{pooled_http_client, truncate_error, ProviderKind, ProviderProfile};
use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Parsed Codex CLI / ChatGPT OAuth credentials extracted from `~/.codex/auth.json` or pasted JSON/token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodexAuthImport {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub account_id: Option<String>,
    pub openai_api_key: Option<String>,
    pub source_label: String,
}

/// Auto-detect local Codex CLI `auth.json` path (supports `CODEX_AUTH_PATH`, `~/.codex/auth.json`,
/// `$CODEX_HOME/auth.json`, and Termux home on rooted Android).
pub fn detect_local_codex_auth_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("CODEX_AUTH_PATH") {
        let pb = PathBuf::from(p.trim());
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(ch) = std::env::var("CODEX_HOME") {
        let pb = PathBuf::from(ch.trim()).join("auth.json");
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let pb = PathBuf::from(home).join(".codex/auth.json");
        if pb.is_file() {
            return Some(pb);
        }
    }
    // Common Android / Termux paths when running on rooted phone
    for candidate in [
        "/data/data/com.termux/files/home/.codex/auth.json",
        "/sdcard/Download/codex_auth.json",
        "/sdcard/Download/MinHarness/codex_auth.json",
    ] {
        let pb = PathBuf::from(candidate);
        if pb.is_file() {
            return Some(pb);
        }
    }
    None
}

/// Parse Codex `auth.json` content OR a bare JWT access token.
pub fn parse_codex_auth_json(raw: &str) -> Result<CodexAuthImport> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Codex auth content is empty"));
    }

    // Allow pasting a raw JWT access token directly
    if !trimmed.starts_with('{') {
        let acct = extract_chatgpt_account_id_from_jwt(trimmed);
        return Ok(CodexAuthImport {
            access_token: trimmed.to_string(),
            refresh_token: None,
            account_id: acct,
            openai_api_key: None,
            source_label: "raw_token".to_string(),
        });
    }

    let v: Value = serde_json::from_str(trimmed).context("invalid Codex auth.json JSON")?;
    let tokens = v.get("tokens");

    let access_token = tokens
        .and_then(|t| t.get("access_token"))
        .and_then(|s| s.as_str())
        .or_else(|| v.get("access_token").and_then(|s| s.as_str()))
        .unwrap_or("")
        .trim()
        .to_string();

    let refresh_token = tokens
        .and_then(|t| t.get("refresh_token"))
        .and_then(|s| s.as_str())
        .or_else(|| v.get("refresh_token").and_then(|s| s.as_str()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut account_id = tokens
        .and_then(|t| t.get("account_id"))
        .and_then(|s| s.as_str())
        .or_else(|| v.get("account_id").and_then(|s| s.as_str()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let openai_api_key = v
        .get("OPENAI_API_KEY")
        .and_then(|s| s.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if account_id.is_none() && !access_token.is_empty() {
        account_id = extract_chatgpt_account_id_from_jwt(&access_token);
    }

    if access_token.is_empty() && refresh_token.is_none() && openai_api_key.is_none() {
        return Err(anyhow!(
            "auth.json contains neither tokens.access_token / refresh_token nor OPENAI_API_KEY"
        ));
    }

    Ok(CodexAuthImport {
        access_token,
        refresh_token,
        account_id,
        openai_api_key,
        source_label: "auth_json".to_string(),
    })
}

pub fn load_codex_auth_from_path(path: Option<&Path>) -> Result<(CodexAuthImport, PathBuf)> {
    let target = match path {
        Some(p) => p.to_path_buf(),
        None => detect_local_codex_auth_path().ok_or_else(|| {
            anyhow!(
                "未在本机找到 Codex auth.json（已检查 ~/.codex/auth.json、Termux 及 /sdcard/Download/codex_auth.json），可手动粘贴 auth.json 内容导入"
            )
        })?,
    };
    let raw = std::fs::read_to_string(&target)
        .with_context(|| format!("failed to read Codex auth file {}", target.display()))?;
    let mut parsed = parse_codex_auth_json(&raw)?;
    parsed.source_label = target.display().to_string();
    Ok((parsed, target))
}

/// Extract `chatgpt_account_id` from the middle payload segment of an OpenAI OAuth JWT (without external JWT deps).
pub fn extract_chatgpt_account_id_from_jwt(jwt: &str) -> Option<String> {
    let payload_b64 = jwt.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64))
        .ok()?;
    let v: Value = serde_json::from_slice(&decoded).ok()?;
    v.get("https://api.openai.com/auth")
        .and_then(|a| a.get("chatgpt_account_id"))
        .and_then(|s| s.as_str())
        .or_else(|| v.get("chatgpt_account_id").and_then(|s| s.as_str()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Dynamically fetch available models from a provider's live API (OpenAI `/models`, Ollama `/api/tags`,
/// Anthropic `/v1/models`, Gemini `/v1beta/models`).
pub async fn fetch_provider_models(profile: &ProviderProfile) -> Result<Vec<String>> {
    if profile.kind == ProviderKind::CodexOauth {
        return Ok(if profile.models.is_empty() {
            vec![
                "gpt-5.3-codex".to_string(),
                "gpt-5.2-codex".to_string(),
                "gpt-5.1-codex".to_string(),
                "gpt-5.1-codex-mini".to_string(),
                "gpt-5-codex".to_string(),
            ]
        } else {
            profile.models.clone()
        });
    }

    let http = pooled_http_client(20)?;
    let trimmed = profile.base_url.trim().trim_end_matches('/');

    match profile.kind {
        ProviderKind::Gemini => {
            let prefix = if trimmed.ends_with("/v1beta") || trimmed.ends_with("/v1") {
                trimmed.to_string()
            } else {
                format!("{}/v1beta", trimmed)
            };
            let url = format!("{}/models?pageSize=100", prefix);
            let resp = http
                .get(&url)
                .header("x-goog-api-key", profile.api_key.trim())
                .send()
                .await
                .with_context(|| format!("failed to fetch Gemini models from {}", url))?;
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return Err(anyhow!("Gemini models API HTTP error: {}", truncate_error(&txt)));
            }
            let v: Value = resp.json().await?;
            let mut models: Vec<String> = v
                .get("models")
                .and_then(|m| m.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let supported = item
                                .get("supportedGenerationMethods")
                                .and_then(|m| m.as_array())
                                .map(|methods| {
                                    methods
                                        .iter()
                                        .any(|x| x.as_str() == Some("generateContent"))
                                })
                                .unwrap_or(true);
                            if !supported {
                                return None;
                            }
                            item.get("name")
                                .and_then(|s| s.as_str())
                                .map(|n| n.trim_start_matches("models/").to_string())
                        })
                        .collect()
                })
                .unwrap_or_default();
            models.sort();
            models.dedup();
            Ok(models)
        }
        ProviderKind::Anthropic => {
            let url = if trimmed.ends_with("/v1") {
                format!("{}/models", trimmed)
            } else {
                format!("{}/v1/models", trimmed)
            };
            let resp = http
                .get(&url)
                .header("x-api-key", profile.api_key.trim())
                .header("anthropic-version", "2023-06-01")
                .send()
                .await
                .with_context(|| format!("failed to fetch Anthropic models from {}", url))?;
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return Err(anyhow!(
                    "Anthropic models API HTTP error: {}",
                    truncate_error(&txt)
                ));
            }
            let v: Value = resp.json().await?;
            let mut models = extract_openai_style_model_ids(&v);
            models.sort();
            models.dedup();
            Ok(models)
        }
        ProviderKind::OpenAiChat | ProviderKind::OpenAiResponses | ProviderKind::CodexOauth => {
            // Try OpenAI-compatible `/v1/models` first
            let models_url = if trimmed.ends_with("/v1") {
                format!("{}/models", trimmed)
            } else if trimmed.ends_with("/models") {
                trimmed.to_string()
            } else {
                format!("{}/v1/models", trimmed)
            };
            let mut req = http.get(&models_url);
            if !profile.api_key.trim().is_empty() {
                req = req.bearer_auth(profile.api_key.trim());
            }
            if let Ok(resp) = req.send().await {
                if resp.status().is_success() {
                    if let Ok(v) = resp.json::<Value>().await {
                        let mut models = extract_openai_style_model_ids(&v);
                        if !models.is_empty() {
                            models.sort();
                            models.dedup();
                            return Ok(models);
                        }
                    }
                }
            }

            // Fallback for Ollama native `/api/tags`
            let ollama_base = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
            let tags_url = format!("{}/api/tags", ollama_base);
            let resp = http
                .get(&tags_url)
                .send()
                .await
                .with_context(|| format!("failed to fetch models from {}", models_url))?;
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return Err(anyhow!("models API failed: {}", truncate_error(&txt)));
            }
            let v: Value = resp.json().await?;
            let mut models: Vec<String> = v
                .get("models")
                .and_then(|m| m.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.get("name").and_then(|s| s.as_str()).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            models.sort();
            models.dedup();
            Ok(models)
        }
    }
}

fn extract_openai_style_model_ids(v: &Value) -> Vec<String> {
    v.get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.get("id").and_then(|s| s.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}
