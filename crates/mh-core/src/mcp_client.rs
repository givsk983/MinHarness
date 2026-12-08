use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::fs;
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinSet;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const TOOL_CACHE_TTL: Duration = Duration::from_secs(120);

fn default_true() -> bool {
    true
}

fn default_mcp_timeout() -> u64 {
    20
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    #[serde(default)]
    pub bearer_token: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_mcp_timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub tool_allowlist: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpRemoteTool {
    pub server_id: String,
    pub server_name: String,
    #[serde(default)]
    pub server_group: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpProbeReport {
    pub server_id: String,
    pub server_name: String,
    pub group: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub ok: bool,
    pub latency_ms: u64,
    pub tools_count: usize,
    pub filtered_out_count: usize,
    #[serde(default)]
    pub tools: Vec<McpRemoteTool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub probed_at_ms: i64,
}

#[derive(Debug, Clone)]
struct CachedMcpTools {
    tools: Vec<McpRemoteTool>,
    cached_at: Instant,
    probed_at_ms: i64,
    latency_ms: u64,
}

pub fn effective_group_label(group: &str) -> &str {
    let g = group.trim();
    if g.is_empty() {
        "server"
    } else {
        g
    }
}

pub fn normalize_group_label(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    clean
}

pub fn normalize_tags(raw: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in raw {
        let t = item.trim();
        if t.is_empty() {
            continue;
        }
        let clipped: String = t.chars().take(32).collect();
        let key = clipped.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(clipped);
            if out.len() >= 16 {
                break;
            }
        }
    }
    out
}

fn normalize_tool_allowlist(raw: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in raw {
        let t = item.trim();
        if t.is_empty() {
            continue;
        }
        let clipped: String = t.chars().take(128).collect();
        if seen.insert(clipped.clone()) {
            out.push(clipped);
            if out.len() >= 128 {
                break;
            }
        }
    }
    out
}

/// Check whether `tool_name` passes `allowlist` (empty allowlist allows all tools; supports `*` and `prefix*`).
pub fn is_tool_allowed(allowlist: &[String], tool_name: &str) -> bool {
    if allowlist.is_empty() {
        return true;
    }
    let name = tool_name.trim();
    if name.is_empty() {
        return false;
    }
    allowlist.iter().any(|raw| {
        let pat = raw.trim();
        if pat.is_empty() {
            false
        } else if pat == "*" {
            true
        } else if let Some(prefix) = pat.strip_suffix('*') {
            name.starts_with(prefix)
        } else {
            name == pat
        }
    })
}

fn server_matches_filters(
    cfg: &McpServerConfig,
    server_id: Option<&str>,
    group: Option<&str>,
    tag: Option<&str>,
) -> bool {
    if let Some(id) = server_id.map(str::trim).filter(|s| !s.is_empty()) {
        if cfg.id != id {
            return false;
        }
    }
    if let Some(g) = group.map(str::trim).filter(|s| !s.is_empty()) {
        let eff = effective_group_label(&cfg.group);
        if !eff.eq_ignore_ascii_case(g) {
            return false;
        }
    }
    if let Some(t) = tag.map(str::trim).filter(|s| !s.is_empty()) {
        if !cfg.tags.iter().any(|ct| ct.eq_ignore_ascii_case(t)) {
            return false;
        }
    }
    true
}

/// Pluggable HTTP JSON-RPC transport for [`McpClientStore`].
#[async_trait]
pub trait McpHttpTransport: Send + Sync {
    /// Post a JSON-RPC payload to `cfg.endpoint` and return `(http_status, content_type, body)`.
    async fn post_jsonrpc(&self, cfg: &McpServerConfig, payload: &Value) -> Result<(u16, String, String)>;
}

/// Default reqwest-based HTTP transport for external MCP servers.
#[derive(Clone)]
pub struct ReqwestMcpTransport {
    client: Client,
}

impl ReqwestMcpTransport {
    pub fn new() -> Self {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { client }
    }
}

impl Default for ReqwestMcpTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl McpHttpTransport for ReqwestMcpTransport {
    async fn post_jsonrpc(&self, cfg: &McpServerConfig, payload: &Value) -> Result<(u16, String, String)> {
        let mut req = self
            .client
            .post(&cfg.endpoint)
            .timeout(Duration::from_secs(cfg.timeout_secs.max(3)))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");

        if !cfg.bearer_token.trim().is_empty() {
            req = req.bearer_auth(cfg.bearer_token.trim());
        }
        for (k, v) in &cfg.headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let resp = req
            .json(payload)
            .send()
            .await
            .with_context(|| format!("HTTP request to {} failed", cfg.endpoint))?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let body = resp.text().await?;
        Ok((status, content_type, body))
    }
}

/// Persistent external MCP Client & Fleet Manager (`@deepseek-ai/dsh-mcp-client` / `mcp-manager`).
/// Connects MinHarness to remote HTTP/SSE JSON-RPC 2.0 MCP servers (PC tools, DeepSeek-OCR-2, HomeAssistant, etc.).
#[derive(Clone)]
pub struct McpClientStore {
    file_path: PathBuf,
    lock: Arc<Mutex<()>>,
    transport: Arc<dyn McpHttpTransport>,
    cache: Arc<RwLock<HashMap<String, CachedMcpTools>>>,
}

impl std::fmt::Debug for McpClientStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpClientStore")
            .field("file_path", &self.file_path)
            .finish()
    }
}

impl McpClientStore {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self::with_transport(root_dir, Arc::new(ReqwestMcpTransport::new()))
    }

    /// Create an [`McpClientStore`] backed by a custom [`McpHttpTransport`] (useful for tests).
    pub fn with_transport(root_dir: impl AsRef<Path>, transport: Arc<dyn McpHttpTransport>) -> Self {
        Self {
            file_path: root_dir.as_ref().join("mcp_servers.json"),
            lock: Arc::new(Mutex::new(())),
            transport,
            cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    async fn read_all_locked(&self) -> Result<Vec<McpServerConfig>> {
        if !self.file_path.exists() {
            return Ok(Vec::new());
        }
        let bytes = fs::read(&self.file_path)
            .await
            .with_context(|| format!("failed to read {}", self.file_path.display()))?;
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let servers: Vec<McpServerConfig> = serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {}", self.file_path.display()))?;
        Ok(servers)
    }

    async fn write_all_locked(&self, servers: &[McpServerConfig]) -> Result<()> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).await?;
        }
        let tmp_path = self.file_path.with_extension("json.tmp");
        let data = serde_json::to_vec_pretty(servers)?;
        fs::write(&tmp_path, data).await?;
        fs::rename(&tmp_path, &self.file_path).await?;
        Ok(())
    }

    pub async fn list_servers(&self) -> Result<Vec<McpServerConfig>> {
        let _guard = self.lock.lock().await;
        let mut servers = self.read_all_locked().await?;
        servers.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(servers)
    }

    pub async fn upsert_server(&self, mut cfg: McpServerConfig) -> Result<McpServerConfig> {
        cfg.id = cfg.id.trim().to_string();
        if cfg.id.len() < 2
            || cfg.id.len() > 48
            || !cfg
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(anyhow!(
                "invalid MCP server id '{}' (2..48 chars, [a-zA-Z0-9_-])",
                cfg.id
            ));
        }
        cfg.endpoint = cfg.endpoint.trim().to_string();
        if !(cfg.endpoint.starts_with("http://") || cfg.endpoint.starts_with("https://")) {
            return Err(anyhow!(
                "invalid MCP endpoint '{}' (must start with http:// or https://)",
                cfg.endpoint
            ));
        }
        if cfg.name.trim().is_empty() {
            cfg.name = cfg.id.clone();
        } else {
            cfg.name = cfg.name.trim().to_string();
        }
        cfg.timeout_secs = cfg.timeout_secs.clamp(3, 180);
        cfg.group = normalize_group_label(&cfg.group);
        cfg.tags = normalize_tags(cfg.tags);
        cfg.tool_allowlist = normalize_tool_allowlist(cfg.tool_allowlist);

        let _guard = self.lock.lock().await;
        let mut servers = self.read_all_locked().await?;
        if let Some(existing) = servers.iter_mut().find(|s| s.id == cfg.id) {
            if cfg.bearer_token.trim().is_empty() && !existing.bearer_token.is_empty() {
                cfg.bearer_token = existing.bearer_token.clone();
            }
            *existing = cfg.clone();
        } else {
            servers.push(cfg.clone());
        }
        self.write_all_locked(&servers).await?;
        self.cache.write().await.remove(&cfg.id);
        Ok(cfg)
    }

    pub async fn delete_server(&self, id: &str) -> Result<bool> {
        let needle = id.trim();
        let _guard = self.lock.lock().await;
        let mut servers = self.read_all_locked().await?;
        let before = servers.len();
        servers.retain(|s| s.id != needle);
        if servers.len() == before {
            return Ok(false);
        }
        self.write_all_locked(&servers).await?;
        self.cache.write().await.remove(needle);
        Ok(true)
    }

    pub async fn cached_status(&self, server_id: &str) -> Option<(i64, u64, usize)> {
        let guard = self.cache.read().await;
        guard
            .get(server_id.trim())
            .map(|c| (c.probed_at_ms, c.latency_ms, c.tools.len()))
    }

    pub async fn get_server(&self, id: &str) -> Result<McpServerConfig> {
        let needle = id.trim();
        let servers = self.list_servers().await?;
        servers
            .into_iter()
            .find(|s| s.id == needle)
            .ok_or_else(|| anyhow!("MCP server '{}' not found", needle))
    }

    pub async fn probe_server_detailed(&self, cfg: &McpServerConfig) -> McpProbeReport {
        let t0 = Instant::now();
        let probed_at_ms = Utc::now().timestamp_millis();
        let eff_group = effective_group_label(&cfg.group).to_string();

        let res: Result<(Vec<McpRemoteTool>, usize)> = async {
            let _init = self
                .send_jsonrpc(
                    cfg,
                    json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "initialize",
                        "params": {
                            "protocolVersion": MCP_PROTOCOL_VERSION,
                            "capabilities": {},
                            "clientInfo": { "name": "MinHarness", "version": env!("CARGO_PKG_VERSION") }
                        }
                    }),
                )
                .await
                .with_context(|| format!("MCP initialize failed for '{}'", cfg.id))?;

            let list_resp = self
                .send_jsonrpc(
                    cfg,
                    json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/list",
                        "params": {}
                    }),
                )
                .await
                .with_context(|| format!("MCP tools/list failed for '{}'", cfg.id))?;

            let tools_arr = list_resp
                .get("result")
                .and_then(|r| r.get("tools"))
                .and_then(|t| t.as_array())
                .ok_or_else(|| anyhow!("MCP server '{}' returned invalid tools/list payload", cfg.id))?;

            let mut out = Vec::with_capacity(tools_arr.len());
            let mut filtered_out = 0usize;
            for t in tools_arr {
                let Some(name) = t.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !is_tool_allowed(&cfg.tool_allowlist, name) {
                    filtered_out += 1;
                    continue;
                }
                out.push(McpRemoteTool {
                    server_id: cfg.id.clone(),
                    server_name: cfg.name.clone(),
                    server_group: eff_group.clone(),
                    name: name.to_string(),
                    description: t
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    input_schema: t
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object" })),
                });
            }
            Ok((out, filtered_out))
        }
        .await;

        let latency_ms = t0.elapsed().as_millis() as u64;
        match res {
            Ok((tools, filtered_out_count)) => {
                let tools_count = tools.len();
                self.cache.write().await.insert(
                    cfg.id.clone(),
                    CachedMcpTools {
                        tools: tools.clone(),
                        cached_at: Instant::now(),
                        probed_at_ms,
                        latency_ms,
                    },
                );
                McpProbeReport {
                    server_id: cfg.id.clone(),
                    server_name: cfg.name.clone(),
                    group: eff_group,
                    tags: cfg.tags.clone(),
                    ok: true,
                    latency_ms,
                    tools_count,
                    filtered_out_count,
                    tools,
                    error: None,
                    probed_at_ms,
                }
            }
            Err(err) => McpProbeReport {
                server_id: cfg.id.clone(),
                server_name: cfg.name.clone(),
                group: eff_group,
                tags: cfg.tags.clone(),
                ok: false,
                latency_ms,
                tools_count: 0,
                filtered_out_count: 0,
                tools: Vec::new(),
                error: Some(format!("{:#}", err)),
                probed_at_ms,
            },
        }
    }

    pub async fn probe_server(&self, cfg: &McpServerConfig) -> Result<Vec<McpRemoteTool>> {
        let report = self.probe_server_detailed(cfg).await;
        if report.ok {
            Ok(report.tools)
        } else {
            Err(anyhow!(report
                .error
                .unwrap_or_else(|| format!("MCP probe failed for '{}'", cfg.id))))
        }
    }

    pub async fn probe_fleet(
        &self,
        group: Option<&str>,
        tag: Option<&str>,
    ) -> Result<Vec<McpProbeReport>> {
        let servers = self.list_servers().await?;
        let targets: Vec<McpServerConfig> = servers
            .into_iter()
            .filter(|s| s.enabled && server_matches_filters(s, None, group, tag))
            .collect();

        let mut join_set = JoinSet::new();
        for srv in targets {
            let store = self.clone();
            join_set.spawn(async move { store.probe_server_detailed(&srv).await });
        }

        let mut reports = Vec::new();
        while let Some(res) = join_set.join_next().await {
            if let Ok(report) = res {
                reports.push(report);
            }
        }
        reports.sort_by(|a, b| a.server_id.cmp(&b.server_id));
        Ok(reports)
    }

    pub async fn list_tools_filtered(
        &self,
        server_id: Option<&str>,
        group: Option<&str>,
        tag: Option<&str>,
        force_refresh: bool,
    ) -> Result<(Vec<McpRemoteTool>, Vec<String>)> {
        let servers = self.list_servers().await?;
        let targets: Vec<McpServerConfig> = servers
            .into_iter()
            .filter(|s| s.enabled && server_matches_filters(s, server_id, group, tag))
            .collect();

        let mut tools = Vec::new();
        let mut errors = Vec::new();
        let mut to_probe = Vec::new();

        if force_refresh {
            to_probe = targets;
        } else {
            let cache_guard = self.cache.read().await;
            for srv in targets {
                if let Some(entry) = cache_guard.get(&srv.id) {
                    if entry.cached_at.elapsed() < TOOL_CACHE_TTL {
                        tools.extend(entry.tools.clone());
                        continue;
                    }
                }
                to_probe.push(srv);
            }
        }

        if !to_probe.is_empty() {
            let mut join_set = JoinSet::new();
            for srv in to_probe {
                let store = self.clone();
                join_set.spawn(async move { store.probe_server_detailed(&srv).await });
            }
            while let Some(res) = join_set.join_next().await {
                if let Ok(report) = res {
                    if report.ok {
                        tools.extend(report.tools);
                    } else if let Some(err) = report.error {
                        errors.push(format!("{}: {}", report.server_id, err));
                    }
                }
            }
        }

        tools.sort_by(|a, b| a.server_id.cmp(&b.server_id).then_with(|| a.name.cmp(&b.name)));
        errors.sort();
        Ok((tools, errors))
    }

    pub async fn list_tools(&self, server_id: Option<&str>) -> Result<(Vec<McpRemoteTool>, Vec<String>)> {
        self.list_tools_filtered(server_id, None, None, false).await
    }

    pub async fn call_tool(
        &self,
        server_id: &str,
        tool_name: &str,
        arguments: Value,
    ) -> Result<String> {
        let cfg = self.get_server(server_id).await?;
        if !cfg.enabled {
            return Err(anyhow!("MCP server '{}' is disabled", cfg.id));
        }
        if !is_tool_allowed(&cfg.tool_allowlist, tool_name) {
            return Err(anyhow!(
                "MCP tool '{}' is not allowed by tool_allowlist for server '{}'",
                tool_name,
                cfg.id
            ));
        }
        let resp = self
            .send_jsonrpc(
                &cfg,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": tool_name,
                        "arguments": arguments
                    }
                }),
            )
            .await?;

        if let Some(err) = resp.get("error") {
            return Err(anyhow!("MCP error from '{}': {}", cfg.id, err));
        }

        let result = resp.get("result").cloned().unwrap_or(Value::Null);
        let is_err = result
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let extracted = if let Some(arr) = result.get("content").and_then(|c| c.as_array()) {
            let texts: Vec<String> = arr
                .iter()
                .filter_map(|item| {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        Some(t.to_string())
                    } else {
                        Some(item.to_string())
                    }
                })
                .collect();
            if texts.is_empty() {
                serde_json::to_string_pretty(&result)?
            } else {
                texts.join("\n")
            }
        } else {
            serde_json::to_string_pretty(&result)?
        };

        if is_err {
            Err(anyhow!("MCP tool '{}' error: {}", tool_name, extracted))
        } else {
            Ok(extracted)
        }
    }

    async fn send_jsonrpc(&self, cfg: &McpServerConfig, payload: Value) -> Result<Value> {
        let (status, content_type, body) = self.transport.post_jsonrpc(cfg, &payload).await?;
        if !(200..300).contains(&status) {
            return Err(anyhow!(
                "MCP HTTP {} from {}: {}",
                status,
                cfg.endpoint,
                body.chars().take(300).collect::<String>()
            ));
        }

        parse_json_or_sse_response(&content_type, &body)
    }
}

fn parse_json_or_sse_response(content_type: &str, body: &str) -> Result<Value> {
    let trimmed = body.trim();
    if content_type.contains("text/event-stream") || trimmed.starts_with("data:") || trimmed.starts_with("event:") {
        let mut last_json: Option<Value> = None;
        for line in trimmed.lines() {
            let l = line.trim();
            if let Some(data) = l.strip_prefix("data:") {
                let d = data.trim();
                if d.is_empty() || d == "[DONE]" {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(d) {
                    last_json = Some(v);
                }
            }
        }
        return last_json.ok_or_else(|| anyhow!("empty SSE payload from MCP server"));
    }

    serde_json::from_str::<Value>(trimmed).with_context(|| "invalid JSON-RPC response from MCP server")
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct MockMcpTransport {
        expected_token: String,
    }

    #[async_trait]
    impl McpHttpTransport for MockMcpTransport {
        async fn post_jsonrpc(&self, cfg: &McpServerConfig, payload: &Value) -> Result<(u16, String, String)> {
            if cfg.bearer_token.trim() != self.expected_token {
                return Ok((401, "text/plain".into(), "unauthorized".into()));
            }
            let id = payload.get("id").cloned().unwrap_or(json!(1));
            let method = payload.get("method").and_then(|v| v.as_str()).unwrap_or("");
            match method {
                "initialize" => {
                    let body = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "protocolVersion": MCP_PROTOCOL_VERSION }
                    });
                    Ok((200, "application/json".into(), body.to_string()))
                }
                "tools/list" => {
                    let sse_payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [
                                {
                                    "name": "ocr_extract",
                                    "description": "Extract text via DeepSeek-OCR-2",
                                    "inputSchema": { "type": "object" }
                                },
                                {
                                    "name": "bad_tool",
                                    "description": "Always fails with isError",
                                    "inputSchema": { "type": "object" }
                                }
                            ]
                        }
                    });
                    let sse = format!("event: message\ndata: {}\n\ndata: [DONE]\n\n", sse_payload);
                    Ok((200, "text/event-stream".into(), sse))
                }
                "tools/call" => {
                    let name = payload["params"]["name"].as_str().unwrap_or("");
                    if name == "bad_tool" {
                        let body = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "isError": true,
                                "content": [{ "type": "text", "text": "simulated tool failure" }]
                            }
                        });
                        return Ok((200, "application/json".into(), body.to_string()));
                    }
                    let txt = payload["params"]["arguments"]["image_hint"].as_str().unwrap_or("none");
                    let body = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": format!("called {} with {}", name, txt)
                            }]
                        }
                    });
                    Ok((200, "application/json".into(), body.to_string()))
                }
                _ => {
                    let body = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "not found" } });
                    Ok((200, "application/json".into(), body.to_string()))
                }
            }
        }
    }

    #[tokio::test]
    async fn registers_probes_lists_and_calls_external_mcp_server() {
        let tmp = std::env::temp_dir().join(format!("mh_mcp_cli_{}", Uuid::new_v4()));
        let store = McpClientStore::with_transport(
            &tmp,
            Arc::new(MockMcpTransport {
                expected_token: "secret123".into(),
            }),
        );

        let saved = store
            .upsert_server(McpServerConfig {
                id: "ocr_remote".into(),
                name: "DeepSeek-OCR-2 Service".into(),
                endpoint: "https://mock.local/mcp".into(),
                bearer_token: "wrong_token".into(),
                headers: HashMap::new(),
                enabled: true,
                timeout_secs: 10,
                description: "Remote OCR helper".into(),
                group: "server".into(),
                tags: vec!["ocr".into()],
                tool_allowlist: Vec::new(),
            })
            .await
            .unwrap();
        assert_eq!(saved.id, "ocr_remote");

        let (tools_unauth, errs_unauth) = store.list_tools(None).await.unwrap();
        assert!(tools_unauth.is_empty());
        assert_eq!(errs_unauth.len(), 1);
        assert!(errs_unauth[0].contains("401"));

        store
            .upsert_server(McpServerConfig {
                id: "ocr_remote".into(),
                name: "DeepSeek-OCR-2 Service".into(),
                endpoint: "https://mock.local/mcp".into(),
                bearer_token: "secret123".into(),
                headers: HashMap::new(),
                enabled: true,
                timeout_secs: 10,
                description: "Remote OCR helper".into(),
                group: "server".into(),
                tags: vec!["ocr".into()],
                tool_allowlist: Vec::new(),
            })
            .await
            .unwrap();

        let (tools, errs) = store.list_tools(None).await.unwrap();
        assert!(errs.is_empty(), "unexpected mcp probe errs: {:?}", errs);
        assert_eq!(tools.len(), 2);
        assert!(tools.iter().any(|t| t.name == "ocr_extract"));
        assert!(tools.iter().any(|t| t.name == "bad_tool"));

        let res = store
            .call_tool("ocr_remote", "ocr_extract", json!({ "image_hint": "bios_menu" }))
            .await
            .unwrap();
        assert_eq!(res, "called ocr_extract with bios_menu");

        let err = store
            .call_tool("ocr_remote", "bad_tool", json!({}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("simulated tool failure"));

        assert!(store.delete_server("ocr_remote").await.unwrap());
        assert!(store.list_servers().await.unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    struct CountingFleetTransport {
        probe_calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl McpHttpTransport for CountingFleetTransport {
        async fn post_jsonrpc(
            &self,
            cfg: &McpServerConfig,
            payload: &Value,
        ) -> Result<(u16, String, String)> {
            if cfg.id == "offline_nas" {
                return Err(anyhow!("connection refused"));
            }
            let id = payload.get("id").cloned().unwrap_or(json!(1));
            let method = payload.get("method").and_then(|v| v.as_str()).unwrap_or("");
            match method {
                "initialize" => Ok((
                    200,
                    "application/json".into(),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "protocolVersion": MCP_PROTOCOL_VERSION }
                    })
                    .to_string(),
                )),
                "tools/list" => {
                    self.probe_calls
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let tools = if cfg.id == "desktop_mac" {
                        json!([
                            { "name": "fs_read", "description": "Read file", "inputSchema": { "type": "object" } },
                            { "name": "fs_list", "description": "List dir", "inputSchema": { "type": "object" } },
                            { "name": "shell_danger", "description": "Run local shell", "inputSchema": { "type": "object" } }
                        ])
                    } else {
                        json!([
                            { "name": "nas_status", "description": "NAS health", "inputSchema": { "type": "object" } }
                        ])
                    };
                    Ok((
                        200,
                        "application/json".into(),
                        json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools } }).to_string(),
                    ))
                }
                "tools/call" => {
                    let name = payload["params"]["name"].as_str().unwrap_or("");
                    Ok((
                        200,
                        "application/json".into(),
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "content": [{ "type": "text", "text": format!("ok:{}", name) }] }
                        })
                        .to_string(),
                    ))
                }
                _ => Ok((404, "text/plain".into(), "not found".into())),
            }
        }
    }

    #[tokio::test]
    async fn m2_mcp_fleet_groups_tags_allowlist_cache_and_probe() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tmp = std::env::temp_dir().join(format!("mh_mcp_m2_{}", Uuid::new_v4()));
        let transport = Arc::new(CountingFleetTransport {
            probe_calls: AtomicUsize::new(0),
        });
        let store = McpClientStore::with_transport(&tmp, transport.clone());

        store
            .upsert_server(McpServerConfig {
                id: "desktop_mac".into(),
                name: "Mac Studio".into(),
                endpoint: "https://desktop.local/mcp".into(),
                bearer_token: String::new(),
                headers: HashMap::new(),
                enabled: true,
                timeout_secs: 10,
                description: "Desktop dev tools".into(),
                group: "Desktop".into(),
                tags: vec!["macos".into(), "work".into(), "MACOS".into()],
                tool_allowlist: vec!["fs_*".into()],
            })
            .await
            .unwrap();

        store
            .upsert_server(McpServerConfig {
                id: "nas_synology".into(),
                name: "Home NAS".into(),
                endpoint: "https://nas.local/mcp".into(),
                bearer_token: String::new(),
                headers: HashMap::new(),
                enabled: true,
                timeout_secs: 10,
                description: "NAS tools".into(),
                group: "nas".into(),
                tags: vec!["storage".into()],
                tool_allowlist: vec![],
            })
            .await
            .unwrap();

        store
            .upsert_server(McpServerConfig {
                id: "offline_nas".into(),
                name: "Offline NAS".into(),
                endpoint: "https://offline.local/mcp".into(),
                bearer_token: String::new(),
                headers: HashMap::new(),
                enabled: true,
                timeout_secs: 5,
                description: "Unreachable node".into(),
                group: "nas".into(),
                tags: vec!["backup".into()],
                tool_allowlist: vec![],
            })
            .await
            .unwrap();

        // 1. Group filter & allowlist filter on probe_server
        let (desktop_tools, desktop_errs) = store
            .list_tools_filtered(None, Some("desktop"), None, false)
            .await
            .unwrap();
        assert!(desktop_errs.is_empty());
        assert_eq!(desktop_tools.len(), 2);
        assert!(desktop_tools.iter().all(|t| t.name.starts_with("fs_") && t.server_group == "desktop"));
        assert_eq!(transport.probe_calls.load(Ordering::SeqCst), 1);

        // 2. Second query hits TTL cache without re-probing transport
        let (cached_tools, _) = store
            .list_tools_filtered(None, None, Some("work"), false)
            .await
            .unwrap();
        assert_eq!(cached_tools.len(), 2);
        assert_eq!(transport.probe_calls.load(Ordering::SeqCst), 1);
        assert!(store.cached_status("desktop_mac").await.is_some());

        // 3. Force refresh triggers live probe again
        let _ = store
            .list_tools_filtered(Some("desktop_mac"), None, None, true)
            .await
            .unwrap();
        assert_eq!(transport.probe_calls.load(Ordering::SeqCst), 2);

        // 4. call_tool enforces tool_allowlist
        let ok_call = store.call_tool("desktop_mac", "fs_read", json!({})).await.unwrap();
        assert_eq!(ok_call, "ok:fs_read");
        let denied_call = store
            .call_tool("desktop_mac", "shell_danger", json!({}))
            .await
            .unwrap_err();
        assert!(denied_call.to_string().contains("tool_allowlist"));

        // 5. probe_fleet handles mixed online/offline NAS nodes gracefully
        let nas_reports = store.probe_fleet(Some("nas"), None).await.unwrap();
        assert_eq!(nas_reports.len(), 2);
        let online_rep = nas_reports.iter().find(|r| r.server_id == "nas_synology").unwrap();
        let offline_rep = nas_reports.iter().find(|r| r.server_id == "offline_nas").unwrap();
        assert!(online_rep.ok);
        assert_eq!(online_rep.tools_count, 1);
        assert!(!offline_rep.ok);
        assert!(offline_rep.error.as_deref().unwrap_or("").contains("connection refused"));

        // 6. Legacy JSON without new fields deserializes cleanly
        let legacy: McpServerConfig = serde_json::from_str(
            r#"{"id":"legacy1","name":"Legacy","endpoint":"http://127.0.0.1:9000/mcp"}"#,
        )
        .unwrap();
        assert_eq!(legacy.group, "");
        assert!(legacy.tags.is_empty());
        assert!(legacy.tool_allowlist.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
