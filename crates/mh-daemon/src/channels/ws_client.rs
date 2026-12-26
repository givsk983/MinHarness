use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use rustls_pki_types::ServerName;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::WebSocketStream;

/// Underlying stream for `ws://` (plain TCP), `wss://` (rustls+ring TLS), and in-memory duplex test streams.
pub enum WsStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    #[cfg(test)]
    Duplex(tokio::io::DuplexStream),
}

impl AsyncRead for WsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
            #[cfg(test)]
            Self::Duplex(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for WsStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
            #[cfg(test)]
            Self::Duplex(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
            #[cfg(test)]
            Self::Duplex(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
            #[cfg(test)]
            Self::Duplex(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HttpReq {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout_secs: u64,
}

impl HttpReq {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_string(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_secs: 30,
        }
    }

    pub fn post_json(url: impl Into<String>, val: &serde_json::Value) -> Self {
        Self::json_req("POST", url, val)
    }

    pub fn put_json(url: impl Into<String>, val: &serde_json::Value) -> Self {
        Self::json_req("PUT", url, val)
    }

    fn json_req(method: &str, url: impl Into<String>, val: &serde_json::Value) -> Self {
        let body = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            method: method.to_string(),
            url: url.into(),
            headers: vec![(
                "content-type".to_string(),
                "application/json; charset=utf-8".to_string(),
            )],
            body,
            timeout_secs: 30,
        }
    }

    pub fn post_raw(
        url: impl Into<String>,
        content_type: impl Into<String>,
        body: Vec<u8>,
    ) -> Self {
        Self {
            method: "POST".to_string(),
            url: url.into(),
            headers: vec![("content-type".to_string(), content_type.into())],
            body,
            timeout_secs: 30,
        }
    }

    pub fn with_bearer(mut self, token: &str) -> Self {
        self.headers.push((
            "authorization".to_string(),
            format!("Bearer {}", token.trim()),
        ));
        self
    }

    pub fn with_header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub fn with_timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }
}

#[derive(Debug, Clone)]
pub struct HttpResp {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HttpResp {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body)
            .with_context(|| format!("invalid JSON response (HTTP {})", self.status))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[async_trait]
pub trait ChannelTransport: Send + Sync {
    async fn http(&self, req: HttpReq) -> Result<HttpResp>;
    async fn connect_ws(&self, url: &str) -> Result<WebSocketStream<WsStream>>;
}

pub struct ReqwestChannelTransport {
    client: reqwest::Client,
}

impl ReqwestChannelTransport {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(45))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }
}

#[async_trait]
impl ChannelTransport for ReqwestChannelTransport {
    async fn http(&self, req: HttpReq) -> Result<HttpResp> {
        let method = reqwest::Method::from_bytes(req.method.as_bytes())
            .with_context(|| format!("invalid HTTP method '{}'", req.method))?;
        let mut builder = self
            .client
            .request(method, &req.url)
            .timeout(Duration::from_secs(req.timeout_secs.max(5)));
        for (k, v) in req.headers {
            builder = builder.header(k, v);
        }
        if !req.body.is_empty() {
            builder = builder.body(req.body);
        }
        let resp = builder.send().await?;
        let status = resp.status().as_u16();
        let body = resp.bytes().await?.to_vec();
        Ok(HttpResp { status, body })
    }

    async fn connect_ws(&self, url: &str) -> Result<WebSocketStream<WsStream>> {
        connect_ws(url).await
    }
}

/// Connect to a `ws://` or `wss://` endpoint without introducing extra TLS stacks.
pub async fn connect_ws(url_str: &str) -> Result<WebSocketStream<WsStream>> {
    let parsed =
        url::Url::parse(url_str).with_context(|| format!("invalid WebSocket URL '{}'", url_str))?;
    let scheme = parsed.scheme();
    if scheme != "ws" && scheme != "wss" {
        return Err(anyhow!("unsupported WebSocket scheme '{}'", scheme));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("WebSocket URL missing host"))?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| anyhow!("WebSocket URL missing port"))?;
    let addr = format!("{}:{}", host, port);

    let tcp = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(&addr))
        .await
        .map_err(|_| anyhow!("TCP connect timeout for {}", addr))?
        .with_context(|| format!("TCP connect failed for {}", addr))?;
    let _ = tcp.set_nodelay(true);

    let stream = if scheme == "wss" {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .context("failed to select TLS protocol versions")?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(tls_cfg));
        let clean_host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let server_name = ServerName::try_from(clean_host)
            .map_err(|_| anyhow!("invalid TLS server name '{}'", host))?;
        let tls =
            tokio::time::timeout(Duration::from_secs(15), connector.connect(server_name, tcp))
                .await
                .map_err(|_| anyhow!("TLS handshake timeout for {}", host))?
                .with_context(|| format!("TLS handshake failed for {}", host))?;
        WsStream::Tls(Box::new(tls))
    } else {
        WsStream::Plain(tcp)
    };

    let (ws_stream, _) = tokio_tungstenite::client_async(url_str, stream)
        .await
        .with_context(|| format!("WebSocket handshake failed for {}", url_str))?;
    Ok(ws_stream)
}

/// Build a zero-dependency `multipart/form-data` request body for image uploads.
pub fn build_multipart_image_body(
    fields: &[(&str, &str)],
    file_field: &str,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> (String, Vec<u8>) {
    let boundary = format!("----MinHarnessBoundary{}", uuid::Uuid::new_v4().simple());
    let mut body = Vec::with_capacity(bytes.len() + 512);
    for (k, v) in fields {
        let safe_k = k.replace(['\r', '\n', '"'], "_");
        body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                boundary, safe_k, v
            )
            .as_bytes(),
        );
    }
    let safe_field = file_field.replace(['\r', '\n', '"'], "_");
    let safe_name = filename.replace(['\r', '\n', '"', '/'], "_");
    body.extend_from_slice(
        format!(
            "--{}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
            boundary, safe_field, safe_name, mime
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());
    (format!("multipart/form-data; boundary={}", boundary), body)
}

/// RFC 3986 unreserved percent-encoding for URL path segments (avoids `+` for spaces).
pub fn percent_encode_path_segment(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// Split UTF-8 text into chunks of at most `max_chars` Unicode scalar values,
/// preferring newline boundaries when available.
pub fn split_text_chunks(text: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 || text.is_empty() {
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![text.to_string()]
        };
    }
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let total_chars = rest.chars().count();
        if total_chars <= max_chars {
            chunks.push(rest.to_string());
            break;
        }
        let hard_byte = rest
            .char_indices()
            .nth(max_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(rest.len());
        let slice = &rest[..hard_byte];
        let split_byte = slice
            .rfind('\n')
            .filter(|&idx| idx > hard_byte / 2)
            .map(|idx| idx + 1)
            .unwrap_or(hard_byte);
        chunks.push(rest[..split_byte].to_string());
        rest = &rest[split_byte..];
    }
    chunks
}

pub fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' => out.push_str("<br/>"),
            _ => out.push(ch),
        }
    }
    out
}
