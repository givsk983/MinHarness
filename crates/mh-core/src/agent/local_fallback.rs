use anyhow::{anyhow, Result};
use chrono::Utc;
use mh_model::{
    is_strict_loopback_url, truncate_error, ModelConfig, ModelProvider, OpenAiCompatProvider,
    ProviderKind,
};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const DEFAULT_LOCAL_FALLBACK_ENDPOINT: &str = "http://127.0.0.1:8080/v1";
pub const DEFAULT_LOCAL_FALLBACK_MODEL: &str = "local-model";
pub const DEFAULT_LOCAL_FALLBACK_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_LOCAL_PROBE_TIMEOUT_MS: u64 = 250;
pub const DEFAULT_LOCAL_HEALTH_CACHE_TTL_SECS: u64 = 15;
pub const DEFAULT_LOCAL_FAILURE_THRESHOLD: u32 = 2;
pub const MAX_LOCAL_PROBE_MODELS: usize = 32;
const MAX_LOCAL_PROBE_BODY_BYTES: usize = 256 * 1024;

fn default_endpoint() -> String {
    DEFAULT_LOCAL_FALLBACK_ENDPOINT.to_string()
}

fn default_model() -> String {
    DEFAULT_LOCAL_FALLBACK_MODEL.to_string()
}

fn default_timeout_secs() -> u64 {
    DEFAULT_LOCAL_FALLBACK_TIMEOUT_SECS
}

fn default_probe_timeout_ms() -> u64 {
    DEFAULT_LOCAL_PROBE_TIMEOUT_MS
}

fn default_health_cache_ttl_secs() -> u64 {
    DEFAULT_LOCAL_HEALTH_CACHE_TTL_SECS
}

fn default_failure_threshold() -> u32 {
    DEFAULT_LOCAL_FAILURE_THRESHOLD
}

/// Configuration for the local OpenAI-compatible fallback model role and fail-closed
/// offline/privacy routing guards.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LocalFallbackConfig {
    /// Enable automatic fallback to this strictly loopback OpenAI-compatible endpoint.
    pub enabled: bool,
    /// Loopback base URL (e.g. `http://127.0.0.1:8080/v1`, `http://localhost:11434/v1`).
    #[serde(default = "default_endpoint")]
    pub endpoint_url: String,
    /// Model name passed to the local OpenAI-compatible endpoint.
    #[serde(default = "default_model")]
    pub model: String,
    /// Optional Bearer API key if the local engine requires authentication.
    #[serde(default)]
    pub api_key: String,
    /// Inference timeout (seconds) for local fallback calls.
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Fast health probe timeout in milliseconds (`50..=5000`).
    #[serde(default = "default_probe_timeout_ms")]
    pub probe_timeout_ms: u64,
    /// Cached probe TTL in seconds (`0` disables caching, max `300`).
    #[serde(default = "default_health_cache_ttl_secs")]
    pub health_cache_ttl_secs: u64,
    /// Consecutive cloud availability failures required to trip the circuit breaker (`1..=20`).
    #[serde(default = "default_failure_threshold")]
    pub failure_threshold: u32,
    /// Hard fail-closed offline switch: block all cloud requests, allow loopback local models only.
    #[serde(default)]
    pub offline_only: bool,
    /// Hard fail-closed privacy switch: block all cloud requests, allow loopback local models only.
    #[serde(default)]
    pub privacy_force_local: bool,
}

impl Default for LocalFallbackConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint_url: default_endpoint(),
            model: default_model(),
            api_key: String::new(),
            timeout_secs: default_timeout_secs(),
            probe_timeout_ms: default_probe_timeout_ms(),
            health_cache_ttl_secs: default_health_cache_ttl_secs(),
            failure_threshold: default_failure_threshold(),
            offline_only: false,
            privacy_force_local: false,
        }
    }
}

impl LocalFallbackConfig {
    pub fn requires_local_only(&self) -> bool {
        self.offline_only || self.privacy_force_local
    }

    pub fn is_configured(&self) -> bool {
        !self.endpoint_url.trim().is_empty() && !self.model.trim().is_empty()
    }

    pub fn is_valid_loopback(&self) -> bool {
        is_strict_loopback_url(&self.endpoint_url)
    }

    pub fn effective_failure_threshold(&self) -> u32 {
        self.failure_threshold.clamp(1, 20)
    }

    pub fn effective_probe_timeout(&self) -> Duration {
        Duration::from_millis(self.probe_timeout_ms.clamp(50, 5_000))
    }

    pub fn effective_cache_ttl(&self) -> Duration {
        Duration::from_secs(self.health_cache_ttl_secs.min(300))
    }

    pub fn recovery_cooldown(&self) -> Duration {
        Duration::from_secs(self.health_cache_ttl_secs.min(300).max(30))
    }

    /// Normalize the configured OpenAI-compatible base URL to its `/models` probe URL.
    /// Returns `None` if the URL fails strict loopback validation.
    pub fn models_probe_url(&self) -> Option<String> {
        if !self.is_valid_loopback() {
            return None;
        }
        let trimmed = self.endpoint_url.trim().trim_end_matches('/');
        let base = if let Some(prefix) = trimmed.strip_suffix("/chat/completions") {
            prefix.trim_end_matches('/')
        } else {
            trimmed
        };
        if base.ends_with("/models") {
            Some(base.to_string())
        } else if base.ends_with("/v1") {
            Some(format!("{}/models", base))
        } else {
            Some(format!("{}/v1/models", base))
        }
    }

    /// Instantiate a strictly loopback `OpenAiCompatProvider` (`no_proxy`, no redirects).
    pub fn build_provider(&self) -> Result<Arc<dyn ModelProvider>> {
        if !self.is_valid_loopback() {
            return Err(anyhow!(
                "local_fallback endpoint_url must be a strict loopback URL (127.0.0.1 / [::1] / localhost), got '{}'",
                self.endpoint_url.trim()
            ));
        }
        let model = self.model.trim();
        if model.is_empty() {
            return Err(anyhow!("local_fallback model cannot be empty"));
        }
        let provider = OpenAiCompatProvider::new(ModelConfig {
            base_url: self.endpoint_url.trim().to_string(),
            model: model.to_string(),
            api_key: self.api_key.trim().to_string(),
            reasoning_effort: "off".to_string(),
            provider_dialect: "generic".to_string(),
            provider_kind: ProviderKind::OpenAiChat,
            api_key_optional: true,
            timeout_secs: self.timeout_secs.max(5),
            ..Default::default()
        })?;
        Ok(Arc::new(provider))
    }
}

/// Snapshot returned by the millisecond-scale local OpenAI-compatible health probe.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalHealthStatus {
    pub endpoint_url: String,
    pub healthy: bool,
    pub latency_ms: u64,
    pub cached: bool,
    pub checked_at_ms: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct CachedProbe {
    probe_url: String,
    auth_key_tag: Option<u64>,
    checked_at: Instant,
    status: LocalHealthStatus,
}

fn auth_key_cache_tag(api_key: &str) -> Option<u64> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        return None;
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    trimmed.hash(&mut hasher);
    Some(hasher.finish())
}

async fn read_bounded_text(mut resp: reqwest::Response, limit: usize) -> String {
    let mut buf = Vec::new();
    while buf.len() < limit {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = limit - buf.len();
                if chunk.len() > remaining {
                    buf.extend_from_slice(&chunk[..remaining]);
                    break;
                }
                buf.extend_from_slice(&chunk);
            }
            _ => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Shared async probe cache preventing repeated localhost probing across steps and sessions.
/// Serializes in-flight probes so concurrent callers share a single fast check.
#[derive(Clone, Default)]
pub struct LocalHealthCache {
    inner: Arc<tokio::sync::Mutex<Option<CachedProbe>>>,
}

fn probe_http_client(timeout: Duration) -> Result<Client> {
    static CLIENTS: OnceLock<Mutex<HashMap<u64, Client>>> = OnceLock::new();
    let key = timeout.as_millis().clamp(50, 5_000) as u64;
    let map_lock = CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map_lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = map.get(&key) {
        return Ok(existing.clone());
    }
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(key))
        .timeout(Duration::from_millis(key))
        .pool_idle_timeout(Duration::from_secs(30))
        .build()?;
    map.insert(key, client.clone());
    Ok(client)
}

fn extract_probe_models(body: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                let t = id.trim();
                if !t.is_empty() && !out.iter().any(|x| x == t) {
                    out.push(t.to_string());
                }
            }
            if out.len() >= MAX_LOCAL_PROBE_MODELS {
                break;
            }
        }
    } else if let Some(arr) = val.get("models").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(name) = item
                .get("name")
                .or_else(|| item.get("id"))
                .and_then(|v| v.as_str())
            {
                let t = name.trim();
                if !t.is_empty() && !out.iter().any(|x| x == t) {
                    out.push(t.to_string());
                }
            }
            if out.len() >= MAX_LOCAL_PROBE_MODELS {
                break;
            }
        }
    }
    out
}

impl LocalHealthCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn invalidate(&self) {
        *self.inner.lock().await = None;
    }

    pub async fn last_status(&self) -> Option<LocalHealthStatus> {
        self.inner.lock().await.as_ref().map(|c| {
            let mut s = c.status.clone();
            s.cached = true;
            s
        })
    }

    /// Probe the local OpenAI-compatible `/models` endpoint with millisecond timeout and TTL caching.
    pub async fn probe(&self, cfg: &LocalFallbackConfig, force_refresh: bool) -> LocalHealthStatus {
        let endpoint_url = cfg.endpoint_url.trim().to_string();
        let Some(probe_url) = cfg.models_probe_url() else {
            return LocalHealthStatus {
                endpoint_url,
                healthy: false,
                latency_ms: 0,
                cached: false,
                checked_at_ms: Utc::now().timestamp_millis(),
                models: Vec::new(),
                error: Some(
                    "local_fallback endpoint_url must be a strict loopback URL (127.0.0.1 / [::1] / localhost)"
                        .to_string(),
                ),
            };
        };

        let ttl = cfg.effective_cache_ttl();
        let trimmed_key = cfg.api_key.trim();
        let has_auth_key = !trimmed_key.is_empty();
        let auth_key_tag = auth_key_cache_tag(trimmed_key);
        let mut guard = self.inner.lock().await;
        if !force_refresh && !ttl.is_zero() {
            if let Some(ref cached) = *guard {
                if cached.probe_url == probe_url
                    && cached.auth_key_tag == auth_key_tag
                    && cached.checked_at.elapsed() < ttl
                {
                    let mut hit = cached.status.clone();
                    hit.cached = true;
                    return hit;
                }
            }
        }

        let timeout = cfg.effective_probe_timeout();
        let started = Instant::now();
        let status = match probe_http_client(timeout) {
            Err(err) => LocalHealthStatus {
                endpoint_url,
                healthy: false,
                latency_ms: started.elapsed().as_millis() as u64,
                cached: false,
                checked_at_ms: Utc::now().timestamp_millis(),
                models: Vec::new(),
                error: Some(truncate_error(&err.to_string())),
            },
            Ok(client) => {
                let mut req = client.get(&probe_url);
                if has_auth_key {
                    req = req.bearer_auth(cfg.api_key.trim());
                }
                match req.send().await {
                    Ok(resp) => {
                        let code = resp.status();
                        let latency_ms = started.elapsed().as_millis() as u64;
                        if code.is_success() {
                            let body = read_bounded_text(resp, MAX_LOCAL_PROBE_BODY_BYTES).await;
                            LocalHealthStatus {
                                endpoint_url,
                                healthy: true,
                                latency_ms,
                                cached: false,
                                checked_at_ms: Utc::now().timestamp_millis(),
                                models: extract_probe_models(&body),
                                error: None,
                            }
                        } else {
                            LocalHealthStatus {
                                endpoint_url,
                                healthy: false,
                                latency_ms,
                                cached: false,
                                checked_at_ms: Utc::now().timestamp_millis(),
                                models: Vec::new(),
                                error: Some(format!("HTTP {}", code.as_u16())),
                            }
                        }
                    }
                    Err(err) => LocalHealthStatus {
                        endpoint_url,
                        healthy: false,
                        latency_ms: started.elapsed().as_millis() as u64,
                        cached: false,
                        checked_at_ms: Utc::now().timestamp_millis(),
                        models: Vec::new(),
                        error: Some(truncate_error(&err.to_string())),
                    },
                }
            }
        };

        if !ttl.is_zero() {
            *guard = Some(CachedProbe {
                probe_url,
                auth_key_tag,
                checked_at: Instant::now(),
                status: status.clone(),
            });
        } else {
            *guard = None;
        }
        status
    }
}

#[derive(Debug, Default)]
struct CloudHealthInner {
    consecutive_failures: u32,
    opened_at: Option<Instant>,
    last_error: Option<String>,
}

/// Shared circuit-breaker tracker counting consecutive cloud availability failures across steps
/// and daemon tasks so transient glitches don't immediately switch models while outages latch cleanly.
#[derive(Debug, Clone, Default)]
pub struct CloudHealthTracker {
    inner: Arc<Mutex<CloudHealthInner>>,
}

impl CloudHealthTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_failure(&self, threshold: u32, error: &str) -> u32 {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.consecutive_failures = g.consecutive_failures.saturating_add(1);
        g.last_error = Some(truncate_error(error));
        if g.consecutive_failures >= threshold.max(1) {
            g.opened_at = Some(Instant::now());
        }
        g.consecutive_failures
    }

    pub fn record_success(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.consecutive_failures = 0;
        g.opened_at = None;
        g.last_error = None;
    }

    pub fn reset(&self) {
        self.record_success();
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .consecutive_failures
    }

    pub fn is_circuit_open(&self, threshold: u32, recovery_cooldown: Duration) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.consecutive_failures < threshold.max(1) {
            return false;
        }
        if !recovery_cooldown.is_zero() {
            if let Some(opened_at) = g.opened_at {
                if opened_at.elapsed() >= recovery_cooldown {
                    return false;
                }
            }
        }
        true
    }

    pub fn snapshot(&self) -> (u32, bool, Option<String>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.consecutive_failures,
            g.opened_at.is_some(),
            g.last_error.clone(),
        )
    }
}

/// Returns true for transport, DNS, offline, timeout, or upstream 5xx/429 errors indicating
/// the cloud endpoint is currently unreachable or unavailable. Does not match auth/schema 4xx
/// or user cancellation errors.
pub fn is_cloud_unavailable_error(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.contains("cancelled") {
        return false;
    }
    const INDICATORS: &[&str] = &[
        "error sending request",
        "connection refused",
        "connection reset",
        "connection closed",
        "connection aborted",
        "network is unreachable",
        "host is unreachable",
        "no route to host",
        "failed to lookup address",
        "dns error",
        "name or service not known",
        "timed out",
        "timeout",
        "deadline has elapsed",
        "broken pipe",
        "unexpected eof",
        "model call failed after",
        "http 429",
        "http 500",
        "http 502",
        "http 503",
        "http 504",
        "bad gateway",
        "service unavailable",
        "gateway timeout",
        "offline",
        "unreachable",
    ];
    if INDICATORS.iter().any(|needle| lower.contains(needle)) {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_models_server(
        status_line: &'static str,
        body: &'static str,
    ) -> (
        String,
        Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_c = hits.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                hits_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    status_line,
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        (format!("http://{}/v1", addr), hits, handle)
    }

    #[test]
    fn validates_strict_loopback_urls_and_normalizes_probe_path() {
        for ok in [
            "http://127.0.0.1:8080",
            "http://127.0.0.1:11434/v1/",
            "http://127.0.0.2:8080/v1/chat/completions",
            "http://localhost:8080/v1",
            "http://LOCALHOST.:8080",
            "http://[::1]:8080/v1",
            "https://127.0.0.1:8443/v1",
        ] {
            assert!(is_strict_loopback_url(ok), "expected loopback: {}", ok);
        }
        for bad in [
            "",
            "https://api.deepseek.com",
            "http://localhost.evil.com:8080/v1",
            "http://127.0.0.1.nip.io:8080/v1",
            "http://user:pass@127.0.0.1:8080/v1",
            "http://@127.0.0.1:8080/v1",
            "http://192.168.1.50:11434/v1",
            "http://10.0.0.5:8080/v1",
            "http://169.254.169.254/latest",
            "http://0.0.0.0:8080/v1",
            "http://[::ffff:127.0.0.1]:8080/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1\\@evil.com/v1",
            "http://evil.com\\@127.0.0.1/v1",
            "http://127.0.0.1:8080?x=1",
            "http://127.0.0.1:8080#frag",
            "file:///etc/passwd",
        ] {
            assert!(!is_strict_loopback_url(bad), "expected rejected: {}", bad);
        }

        let cfg = LocalFallbackConfig {
            endpoint_url: "http://127.0.0.1:8080/v1/chat/completions".into(),
            ..Default::default()
        };
        assert_eq!(
            cfg.models_probe_url().as_deref(),
            Some("http://127.0.0.1:8080/v1/models")
        );
        let cfg_root = LocalFallbackConfig {
            endpoint_url: "http://127.0.0.1:8080".into(),
            ..Default::default()
        };
        assert_eq!(
            cfg_root.models_probe_url().as_deref(),
            Some("http://127.0.0.1:8080/v1/models")
        );
    }

    #[tokio::test]
    async fn probe_caches_health_invalidates_and_rejects_non_loopback() {
        let (url, hits, srv) = spawn_mock_models_server(
            "200 OK",
            r#"{"data":[{"id":"qwen2.5-3b-instruct"},{"id":"phi-4-mini"}]}"#,
        )
        .await;
        let cache = LocalHealthCache::new();
        let cfg = LocalFallbackConfig {
            enabled: true,
            endpoint_url: url,
            model: "qwen2.5-3b-instruct".into(),
            probe_timeout_ms: 500,
            health_cache_ttl_secs: 30,
            ..Default::default()
        };

        let first = cache.probe(&cfg, false).await;
        assert!(first.healthy);
        assert!(!first.cached);
        assert_eq!(first.models, vec!["qwen2.5-3b-instruct", "phi-4-mini"]);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        let second = cache.probe(&cfg, false).await;
        assert!(second.healthy);
        assert!(second.cached);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Changing endpoint bypasses stale cache
        let bad_cfg = LocalFallbackConfig {
            endpoint_url: "https://api.example.com/v1".into(),
            ..cfg.clone()
        };
        let rejected = cache.probe(&bad_cfg, false).await;
        assert!(!rejected.healthy);
        assert!(!rejected.cached);
        assert!(rejected.error.unwrap().contains("strict loopback"));

        // Force refresh probes again
        let refreshed = cache.probe(&cfg, true).await;
        assert!(refreshed.healthy);
        assert!(!refreshed.cached);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);

        // Invalidate forces next probe
        cache.invalidate().await;
        let after_inv = cache.probe(&cfg, false).await;
        assert!(!after_inv.cached);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 3);

        // Changing API key value busts cache even though has_auth_key remains true
        let key1_cfg = LocalFallbackConfig {
            api_key: "key-alpha".into(),
            ..cfg.clone()
        };
        let k1 = cache.probe(&key1_cfg, false).await;
        assert!(!k1.cached);
        let k1_cached = cache.probe(&key1_cfg, false).await;
        assert!(k1_cached.cached);
        let key2_cfg = LocalFallbackConfig {
            api_key: "key-beta".into(),
            ..cfg.clone()
        };
        let k2 = cache.probe(&key2_cfg, false).await;
        assert!(!k2.cached);

        srv.abort();
    }

    #[tokio::test]
    async fn probe_fails_on_redirect_and_non_2xx_and_classifies_cloud_errors() {
        let (redir_url, _hits, srv) = spawn_mock_models_server("302 Found", "{}").await;
        let cache = LocalHealthCache::new();
        let cfg = LocalFallbackConfig {
            enabled: true,
            endpoint_url: redir_url,
            probe_timeout_ms: 500,
            health_cache_ttl_secs: 0,
            ..Default::default()
        };
        let res = cache.probe(&cfg, false).await;
        assert!(!res.healthy);
        assert_eq!(res.error.as_deref(), Some("HTTP 302"));
        srv.abort();

        assert!(is_cloud_unavailable_error(
            "error sending request for url (https://api.deepseek.com)"
        ));
        assert!(is_cloud_unavailable_error(
            "model call failed after 3 attempts: HTTP 503"
        ));
        assert!(is_cloud_unavailable_error(
            "dns error: failed to lookup address information"
        ));
        assert!(!is_cloud_unavailable_error(
            "HTTP 401 unauthorized: invalid api key"
        ));
        assert!(!is_cloud_unavailable_error(
            "HTTP 400 bad request: invalid json schema"
        ));
        assert!(!is_cloud_unavailable_error(
            "cancelled during retry backoff"
        ));
    }

    #[test]
    fn cloud_health_tracker_trips_at_threshold_and_resets() {
        let tracker = CloudHealthTracker::new();
        assert!(!tracker.is_circuit_open(2, Duration::from_secs(30)));
        assert_eq!(tracker.record_failure(2, "timeout #1"), 1);
        assert!(!tracker.is_circuit_open(2, Duration::from_secs(30)));
        assert_eq!(tracker.record_failure(2, "timeout #2"), 2);
        assert!(tracker.is_circuit_open(2, Duration::from_secs(30)));
        assert_eq!(tracker.consecutive_failures(), 2);
        tracker.record_success();
        assert_eq!(tracker.consecutive_failures(), 0);
        assert!(!tracker.is_circuit_open(2, Duration::from_secs(30)));
    }
}
