use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs;
use tokio::sync::Mutex;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpRemoteTool {
    pub server_id: String,
    pub server_name: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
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
        Ok(true)
    }

    pub async fn get_server(&self, id: &str) -> Result<McpServerConfig> {
        let needle = id.trim();
        let servers = self.list_servers().await?;
        servers
            .into_iter()
            .find(|s| s.id == needle)
            .ok_or_else(|| anyhow!("MCP server '{}' not found", needle))
    }

    pub async fn probe_server(&self, cfg: &McpServerConfig) -> Result<Vec<McpRemoteTool>> {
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
        for t in tools_arr {
            let Some(name) = t.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            out.push(McpRemoteTool {
                server_id: cfg.id.clone(),
                server_name: cfg.name.clone(),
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
        Ok(out)
    }

    pub async fn list_tools(&self, server_id: Option<&str>) -> Result<(Vec<McpRemoteTool>, Vec<String>)> {
        let servers = self.list_servers().await?;
        let targets: Vec<McpServerConfig> = match server_id.map(str::trim).filter(|s| !s.is_empty())
        {
            Some(id) => servers
                .into_iter()
                .filter(|s| s.id == id && s.enabled)
                .collect(),
            None => servers.into_iter().filter(|s| s.enabled).collect(),
        };

        let mut tools = Vec::new();
        let mut errors = Vec::new();
        for srv in targets {
            match self.probe_server(&srv).await {
                Ok(mut list) => tools.append(&mut list),
                Err(err) => errors.push(format!("{}: {:#}", srv.id, err)),
            }
        }
        Ok((tools, errors))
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
            })
            .await
            .unwrap();

        let (tools, errs) = store.list_tools(None).await.unwrap();
        assert!(errs.is_empty(), "unexpected mcp probe errs: {:?}", errs);
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "ocr_extract");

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
}
