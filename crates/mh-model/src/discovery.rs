use crate::types::{pooled_http_client, truncate_error, ProviderKind, ProviderProfile};
use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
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

/// Dynamically fetch available models from a provider's live API (OpenAI `/models`,
/// Codex OAuth `/backend-api/codex/models`, Ollama `/api/tags`, Anthropic `/v1/models`,
/// Gemini `/v1beta/models`).
pub async fn fetch_provider_models(profile: &ProviderProfile) -> Result<Vec<String>> {
    let http = pooled_http_client(20)?;
    let trimmed = profile.base_url.trim().trim_end_matches('/');

    match profile.kind {
        ProviderKind::CodexOauth => {
            let mut token = profile.api_key.trim().to_string();
            let mut acct = if profile.account_id.trim().is_empty() {
                None
            } else {
                Some(profile.account_id.trim().to_string())
            };

            if token.is_empty() {
                let auth_path = if !profile.auth_file.trim().is_empty() {
                    Some(PathBuf::from(profile.auth_file.trim()))
                } else {
                    detect_local_codex_auth_path()
                };
                if let Some(pb) = auth_path {
                    if let Ok((imp, _)) = load_codex_auth_from_path(Some(&pb)) {
                        if !imp.access_token.trim().is_empty() {
                            token = imp.access_token;
                        }
                        if acct.is_none() {
                            acct = imp.account_id;
                        }
                    }
                }
            }
            if acct.is_none() && !token.is_empty() {
                acct = extract_chatgpt_account_id_from_jwt(&token);
            }
            if token.is_empty() {
                return Err(anyhow!(
                    "未配置 Codex OAuth 凭证，请先导入 ~/.codex/auth.json 或粘贴凭证"
                ));
            }

            let base = if trimmed.is_empty() {
                "https://chatgpt.com/backend-api/codex"
            } else {
                trimmed
                    .strip_suffix("/responses")
                    .or_else(|| trimmed.strip_suffix("/models"))
                    .unwrap_or(trimmed)
            };
            let url = format!("{}/models?client_version=0.165.0", base);
            let mut req = http
                .get(&url)
                .bearer_auth(&token)
                .header("originator", "codex_cli_rs");
            if let Some(ref a) = acct {
                req = req.header("chatgpt-account-id", a);
            }
            for (k, v) in &profile.extra_headers {
                if !k.trim().is_empty() && !v.trim().is_empty() {
                    req = req.header(k.trim(), v.trim());
                }
            }
            let resp = req
                .send()
                .await
                .with_context(|| format!("failed to fetch Codex models from {}", url))?;
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return Err(anyhow!(
                    "Codex models API HTTP error: {}",
                    truncate_error(&txt)
                ));
            }
            let v: Value = resp.json().await?;
            let raw = extract_codex_model_ids(&v);
            let models = filter_and_rank_models(ProviderKind::CodexOauth, raw);
            if models.is_empty() {
                return Err(anyhow!("Codex models API returned empty model list"));
            }
            Ok(models)
        }
        ProviderKind::Gemini => {
            let prefix = if trimmed.ends_with("/v1beta") || trimmed.ends_with("/v1") {
                trimmed.to_string()
            } else {
                format!("{}/v1beta", trimmed)
            };
            let url = format!("{}/models?pageSize=100", prefix);
            let mut req = http
                .get(&url)
                .header("x-goog-api-key", profile.api_key.trim());
            for (k, v) in &profile.extra_headers {
                if !k.trim().is_empty() && !v.trim().is_empty() {
                    req = req.header(k.trim(), v.trim());
                }
            }
            let resp = req
                .send()
                .await
                .with_context(|| format!("failed to fetch Gemini models from {}", url))?;
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return Err(anyhow!("Gemini models API HTTP error: {}", truncate_error(&txt)));
            }
            let v: Value = resp.json().await?;
            let raw: Vec<String> = v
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
            Ok(filter_and_rank_models(ProviderKind::Gemini, raw))
        }
        ProviderKind::Anthropic => {
            let url = if trimmed.ends_with("/v1") {
                format!("{}/models", trimmed)
            } else {
                format!("{}/v1/models", trimmed)
            };
            let mut req = http
                .get(&url)
                .header("x-api-key", profile.api_key.trim())
                .header("anthropic-version", "2023-06-01");
            for (k, v) in &profile.extra_headers {
                if !k.trim().is_empty() && !v.trim().is_empty() {
                    req = req.header(k.trim(), v.trim());
                }
            }
            let resp = req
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
            let raw = extract_openai_style_model_ids(&v);
            Ok(filter_and_rank_models(ProviderKind::Anthropic, raw))
        }
        ProviderKind::OpenAiChat | ProviderKind::OpenAiResponses => {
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
            for (k, v) in &profile.extra_headers {
                if !k.trim().is_empty() && !v.trim().is_empty() {
                    req = req.header(k.trim(), v.trim());
                }
            }
            if let Ok(resp) = req.send().await {
                if resp.status().is_success() {
                    if let Ok(v) = resp.json::<Value>().await {
                        let raw = extract_openai_style_model_ids(&v);
                        if !raw.is_empty() {
                            return Ok(filter_and_rank_models(profile.kind, raw));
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
            let raw: Vec<String> = v
                .get("models")
                .and_then(|m| m.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.get("name").and_then(|s| s.as_str()).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Ok(filter_and_rank_models(profile.kind, raw))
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

/// Extract model identifiers from Codex `/backend-api/codex/models` responses (`models[].slug`),
/// falling back to standard OpenAI `{ "data": [{ "id": ... }] }` arrays.
pub fn extract_codex_model_ids(v: &Value) -> Vec<String> {
    let codex_ids: Vec<String> = v
        .get("models")
        .and_then(|m| m.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.get("slug")
                        .or_else(|| item.get("id"))
                        .or_else(|| item.get("name"))
                        .and_then(|s| s.as_str())
                        .map(String::from)
                })
                .collect()
        })
        .unwrap_or_default();
    if !codex_ids.is_empty() {
        codex_ids
    } else {
        extract_openai_style_model_ids(v)
    }
}

fn is_non_chat_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    const EXCLUDED_SUBSTRS: &[&str] = &[
        "embedding",
        "embed-",
        "text-embedding",
        "tts-",
        "whisper",
        "dall-e",
        "moderation",
        "babbage",
        "davinci",
        "curie",
        "sora",
        "imagen",
        "veo-",
        "lyria",
        "aqa",
        "realtime",
        "transcribe",
        "gpt-image",
        "gpt-audio",
        "-audio-",
        "diarize",
        "-live",
    ];
    if EXCLUDED_SUBSTRS.iter().any(|s| lower.contains(s)) {
        return true;
    }
    base == "ada" || base.starts_with("ada-") || base.contains("-ada")
}

fn has_date_suffix(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    for i in 0..bytes.len() {
        if i + 5 <= bytes.len() && &bytes[i..i + 4] == b"-202" && bytes[i + 4].is_ascii_digit() {
            return true;
        }
        if i + 8 <= bytes.len()
            && &bytes[i..i + 3] == b"202"
            && bytes[i + 3..i + 8].iter().all(|b| b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn model_rank_score(kind: ProviderKind, id: &str) -> i32 {
    let lower = id.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);

    let mut score = if base.starts_with("gpt-7") {
        1100
    } else if base.starts_with("gpt-6") {
        1000
    } else if base.starts_with("gpt-5") {
        850
    } else if base.starts_with("o4") {
        750
    } else if base.starts_with("o3") {
        720
    } else if base.starts_with("o1") {
        680
    } else if base.starts_with("gpt-4.1") {
        650
    } else if base.starts_with("gpt-4o") {
        600
    } else if base.starts_with("gpt-4") {
        500
    } else if base.starts_with("gpt-3.5") {
        300
    } else if base.contains("claude-fable") {
        980
    } else if base.contains("claude-opus-5") || (base.contains("claude-5") && base.contains("opus"))
    {
        970
    } else if base.contains("claude-sonnet-5")
        || (base.contains("claude-5") && base.contains("sonnet"))
    {
        960
    } else if base.contains("claude-haiku-5")
        || (base.contains("claude-5") && base.contains("haiku"))
    {
        920
    } else if base.contains("claude-")
        && (base.contains("-4-9")
            || base.contains("-4.9")
            || base.contains("-4-8")
            || base.contains("-4.8")
            || base.contains("-4-7")
            || base.contains("-4.7"))
    {
        860
    } else if base.contains("claude-")
        && (base.contains("-4-6")
            || base.contains("-4.6")
            || base.contains("-4-5")
            || base.contains("-4.5"))
    {
        820
    } else if base.contains("claude-")
        && (base.contains("-4-") || base.contains("-4.") || base.ends_with("-4"))
    {
        760
    } else if base.contains("claude-3-7") || base.contains("claude-3.7") {
        650
    } else if base.contains("claude-3") {
        500
    } else if base.starts_with("gemini-4") {
        1000
    } else if base.starts_with("gemini-3.8") {
        920
    } else if base.starts_with("gemini-3") {
        850
    } else if base.starts_with("gemini-2.5") {
        700
    } else if base.starts_with("gemini-2.0") {
        550
    } else if base.starts_with("gemini-1.5") {
        400
    } else if base.starts_with("deepseek-flash") {
        980
    } else if base.starts_with("deepseek-v4") {
        960
    } else if base.starts_with("deepseek-r1") {
        750
    } else if base.starts_with("deepseek-v3") {
        700
    } else if base.starts_with("qwen3") {
        800
    } else if base.starts_with("qwen2.5") {
        700
    } else {
        100
    };

    if has_date_suffix(&lower) {
        score -= 25;
    }
    if lower.contains("-preview") || lower.contains("-exp") || lower.contains(":free") {
        score -= 10;
    }
    if matches!(
        kind,
        ProviderKind::OpenAiResponses | ProviderKind::CodexOauth
    ) && base.contains("codex")
    {
        score += 20;
    }
    score
}

/// Filter out non-chat/non-agent models (embeddings, TTS, image/video generators, etc.)
/// and rank newer flagship generations first, capped at 60 entries.
pub fn filter_and_rank_models(kind: ProviderKind, raw: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut deduped = Vec::new();
    for item in raw {
        let trimmed = item.trim().to_string();
        if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
            deduped.push(trimmed);
        }
    }

    let mut filtered: Vec<String> = deduped
        .iter()
        .filter(|id| !is_non_chat_model(id))
        .cloned()
        .collect();
    if filtered.is_empty() {
        filtered = deduped;
    }

    filtered.sort_by(|a, b| {
        let sa = model_rank_score(kind, a);
        let sb = model_rank_score(kind, b);
        sb.cmp(&sa).then_with(|| b.cmp(a))
    });
    filtered.truncate(60);
    filtered
}
