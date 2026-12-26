use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebSearchConfig {
    /// `duckduckgo` (default no-key fallback) | `tavily` | `brave` | `searxng`
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub api_key: String,
    /// Required only when `provider = "searxng"`, e.g. `https://search.example.com`
    #[serde(default)]
    pub endpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebSearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

const MAX_FETCH_BYTES: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

async fn verify_url_ssrf(
    raw_url: &str,
) -> Result<(String, Option<(String, Vec<std::net::SocketAddr>)>)> {
    let normalized = mh_policy::validate_outbound_url(raw_url).map_err(|e| anyhow!(e))?;
    let parsed = reqwest::Url::parse(&normalized)
        .with_context(|| format!("invalid URL '{}'", normalized))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("URL '{}' is missing host", normalized))?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| anyhow!("URL '{}' has unknown port", normalized))?;

    let trimmed_host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = trimmed_host.parse::<std::net::IpAddr>() {
        if mh_policy::is_forbidden_ssrf_ip(ip) {
            return Err(anyhow!("SSRF protection blocked private/local IP {}", ip));
        }
        return Ok((normalized, None));
    }

    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((trimmed_host, port))
        .await
        .with_context(|| format!("DNS resolution failed for '{}'", trimmed_host))?
        .collect();
    if addrs.is_empty() {
        return Err(anyhow!(
            "DNS resolution returned no addresses for '{}'",
            trimmed_host
        ));
    }
    for addr in &addrs {
        if mh_policy::is_forbidden_ssrf_ip(addr.ip()) {
            return Err(anyhow!(
                "SSRF protection blocked host '{}' resolving to private/local IP {}",
                trimmed_host,
                addr.ip()
            ));
        }
    }
    Ok((normalized, Some((trimmed_host.to_string(), addrs))))
}

/// Fetch an external HTTP(S) web page with SSRF validation (initial URL + DNS pinning + redirect hops),
/// HTML stripping, and clean whitespace normalization.
pub async fn web_fetch(raw_url: &str, max_chars: usize) -> Result<String> {
    let (mut current_url, mut pinned_dns) = verify_url_ssrf(raw_url).await?;
    let resp = {
        let mut hops = 0usize;
        loop {
            let mut builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .user_agent("MinHarness/0.5 (Android Personal Terminal)");
            if let Some((host, addrs)) = pinned_dns.take() {
                builder = builder.resolve_to_addrs(&host, &addrs);
            }
            let client = builder.build()?;
            let r = client
                .get(&current_url)
                .header("Accept", "text/html,application/xhtml+xml,text/plain,application/json;q=0.9,*/*;q=0.5")
                .send()
                .await
                .with_context(|| format!("failed to fetch {}", current_url))?;
            if r.status().is_redirection() {
                if hops >= MAX_REDIRECTS {
                    return Err(anyhow!("too many redirects fetching {}", raw_url));
                }
                let loc = r
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| anyhow!("redirect missing Location header"))?;
                let base = reqwest::Url::parse(&current_url)?;
                let next = base.join(loc)?.to_string();
                let (next_url, next_dns) = verify_url_ssrf(&next).await?;
                current_url = next_url;
                pinned_dns = next_dns;
                hops += 1;
                continue;
            }
            break r;
        }
    };

    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/plain")
        .to_string();
    let bytes = resp.bytes().await?;
    let capped = if bytes.len() > MAX_FETCH_BYTES {
        &bytes[..MAX_FETCH_BYTES]
    } else {
        &bytes[..]
    };
    let raw_body = String::from_utf8_lossy(capped).to_string();
    let limit = max_chars.clamp(500, 100_000);

    let cleaned = if content_type.to_ascii_lowercase().contains("html")
        || raw_body.trim_start().starts_with('<')
    {
        strip_html_to_text(&raw_body)
    } else {
        raw_body
    };
    let clipped: String = cleaned.chars().take(limit).collect();
    let truncated_note = if cleaned.chars().count() > limit {
        "\n...[truncated]"
    } else {
        ""
    };
    Ok(format!(
        "URL: {}\nHTTP: {} ({})\n\n{}{}",
        current_url,
        status.as_u16(),
        content_type,
        clipped,
        truncated_note
    ))
}

/// Web search supporting configurable provider (`tavily`, `brave`, `searxng`) with zero-key DuckDuckGo HTML fallback.
pub async fn web_search(query: &str, count: u32, cfg: &WebSearchConfig) -> Result<String> {
    let q = query.trim();
    if q.is_empty() {
        return Err(anyhow!("search query cannot be empty"));
    }
    let limit = count.clamp(1, 10) as usize;
    let provider = cfg.provider.trim().to_ascii_lowercase();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("Mozilla/5.0 (Linux; Android 15) MinHarness/0.5")
        .build()?;

    let hits = if provider == "tavily" && !cfg.api_key.trim().is_empty() {
        search_tavily(&client, q, limit, cfg.api_key.trim()).await?
    } else if provider == "brave" && !cfg.api_key.trim().is_empty() {
        search_brave(&client, q, limit, cfg.api_key.trim()).await?
    } else if provider == "searxng" && !cfg.endpoint.trim().is_empty() {
        search_searxng(q, limit, cfg.endpoint.trim()).await?
    } else {
        search_duckduckgo(&client, q, limit).await?
    };

    if hits.is_empty() {
        return Ok(format!(
            "No search results found for '{}'. Try another phrasing or fetch a direct URL via web_fetch.",
            q
        ));
    }

    let mut out = format!("Web Search Results for '{}':\n", q);
    for (idx, h) in hits.iter().enumerate() {
        out.push_str(&format!("\n{}. {}\n   URL: {}", idx + 1, h.title, h.url));
        if !h.snippet.is_empty() {
            out.push_str(&format!("\n   {}", h.snippet));
        }
        out.push('\n');
    }
    Ok(out)
}

async fn search_tavily(
    client: &reqwest::Client,
    query: &str,
    limit: usize,
    api_key: &str,
) -> Result<Vec<WebSearchHit>> {
    let resp = client
        .post("https://api.tavily.com/search")
        .json(&serde_json::json!({
            "api_key": api_key,
            "query": query,
            "max_results": limit,
            "search_depth": "basic"
        }))
        .send()
        .await?;
    let status = resp.status();
    let v: Value = resp.json().await?;
    if !status.is_success() {
        return Err(anyhow!("Tavily error {}: {}", status.as_u16(), v));
    }
    let items = v
        .get("results")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .take(limit)
        .filter_map(|item| {
            let title = item.get("title")?.as_str()?.trim().to_string();
            let url = item.get("url")?.as_str()?.trim().to_string();
            let snippet = item
                .get("content")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(WebSearchHit {
                title,
                url,
                snippet,
            })
        })
        .collect())
}

async fn search_brave(
    client: &reqwest::Client,
    query: &str,
    limit: usize,
    api_key: &str,
) -> Result<Vec<WebSearchHit>> {
    let resp = client
        .get("https://api.search.brave.com/res/v1/web/search")
        .query(&[("q", query), ("count", &limit.to_string())])
        .header("X-Subscription-Token", api_key)
        .header("Accept", "application/json")
        .send()
        .await?;
    let status = resp.status();
    let v: Value = resp.json().await?;
    if !status.is_success() {
        return Err(anyhow!("Brave search error {}: {}", status.as_u16(), v));
    }
    let items = v
        .get("web")
        .and_then(|w| w.get("results"))
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .take(limit)
        .filter_map(|item| {
            let title = item.get("title")?.as_str()?.trim().to_string();
            let url = item.get("url")?.as_str()?.trim().to_string();
            let snippet = item
                .get("description")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(WebSearchHit {
                title,
                url,
                snippet,
            })
        })
        .collect())
}

async fn search_searxng(
    query: &str,
    limit: usize,
    endpoint: &str,
) -> Result<Vec<WebSearchHit>> {
    let trimmed = endpoint.trim();
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(anyhow!("SearXNG endpoint contains invalid characters"));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .with_context(|| format!("invalid SearXNG endpoint '{}'", trimmed))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(anyhow!(
            "SearXNG endpoint must use http:// or https:// (got '{}')",
            parsed.scheme()
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(anyhow!(
            "SearXNG endpoint must not contain embedded credentials"
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("SearXNG endpoint is missing host"))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if matches!(host.as_str(), "localhost" | "ip6-localhost" | "ip6-loopback") {
        return Err(anyhow!("SearXNG endpoint blocks loopback host '{}'", host));
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if ip.is_loopback() || ip.is_unspecified() {
            return Err(anyhow!(
                "SearXNG endpoint blocks loopback/unspecified IP {}",
                ip
            ));
        }
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .user_agent("Mozilla/5.0 (Linux; Android 15) MinHarness/0.5")
        .build()?;

    let base = trimmed.trim_end_matches('/');
    let search_url = if base.ends_with("/search") {
        base.to_string()
    } else {
        format!("{}/search", base)
    };
    let resp = client
        .get(&search_url)
        .query(&[("q", query), ("format", "json")])
        .send()
        .await?;
    let status = resp.status();
    let v: Value = resp.json().await?;
    if !status.is_success() {
        return Err(anyhow!("SearXNG error {}: {}", status.as_u16(), v));
    }
    let items = v
        .get("results")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .take(limit)
        .filter_map(|item| {
            let title = item.get("title")?.as_str()?.trim().to_string();
            let url = item.get("url")?.as_str()?.trim().to_string();
            let snippet = item
                .get("content")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(WebSearchHit {
                title,
                url,
                snippet,
            })
        })
        .collect())
}

async fn search_duckduckgo(
    client: &reqwest::Client,
    query: &str,
    limit: usize,
) -> Result<Vec<WebSearchHit>> {
    let resp = client
        .get("https://html.duckduckgo.com/html/")
        .query(&[("q", query)])
        .send()
        .await?;
    let status = resp.status();
    let html = resp.text().await?;
    if !status.is_success() {
        return Err(anyhow!("DuckDuckGo returned HTTP {}", status.as_u16()));
    }
    Ok(parse_duckduckgo_html(&html, limit))
}

/// Remove `<script>/<style>/<noscript>/<svg>`, strip tags, decode HTML entities, and normalize blank lines.
pub fn strip_html_to_text(html: &str) -> String {
    let mut no_blocks = html.to_string();
    for tag in ["script", "style", "noscript", "svg", "head"] {
        no_blocks = remove_html_block(&no_blocks, tag);
    }

    let mut plain = String::with_capacity(no_blocks.len() / 2);
    let mut in_tag = false;
    let mut tag_buf = String::new();
    for ch in no_blocks.chars() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let t = tag_buf.trim().to_ascii_lowercase();
                let name = t.trim_start_matches('/').split_whitespace().next().unwrap_or("");
                if matches!(
                    name,
                    "p" | "div" | "br" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                        | "section" | "article" | "blockquote" | "pre"
                ) {
                    if !plain.ends_with('\n') {
                        plain.push('\n');
                    }
                }
                tag_buf.clear();
            } else if tag_buf.len() < 64 {
                tag_buf.push(ch);
            }
            continue;
        }
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
        } else {
            plain.push(ch);
        }
    }

    let decoded = decode_html_entities(&plain);
    let mut out = String::with_capacity(decoded.len());
    let mut blank_run = 0usize;
    for line in decoded.lines() {
        let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !out.is_empty() {
                out.push('\n');
            }
        } else {
            blank_run = 0;
            out.push_str(&collapsed);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

fn remove_html_block(input: &str, tag: &str) -> String {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);
    let mut cur = input.to_string();
    loop {
        let lower = cur.to_ascii_lowercase();
        let Some(start) = lower.find(&open) else {
            break;
        };
        // Ensure boundary after `<tag` (space, `>`, or `/`)
        let after_idx = start + open.len();
        let next_ch = cur.as_bytes().get(after_idx).copied();
        if !matches!(next_ch, Some(b' ') | Some(b'>') | Some(b'\t') | Some(b'\n') | Some(b'\r')) {
            // Skip past false prefix match safely
            let mut next = String::with_capacity(cur.len());
            next.push_str(&cur[..after_idx]);
            let rest = remove_html_block(&cur[after_idx..], tag);
            next.push_str(&rest);
            return next;
        }
        if let Some(rel_end) = lower[after_idx..].find(&close) {
            let end = after_idx + rel_end + close.len();
            let mut rebuilt = String::with_capacity(cur.len());
            rebuilt.push_str(&cur[..start]);
            rebuilt.push(' ');
            rebuilt.push_str(&cur[end..]);
            cur = rebuilt;
        } else {
            cur.truncate(start);
            break;
        }
    }
    cur
}

fn decode_html_entities(s: &str) -> String {
    let mut out = s
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
    // Decode basic numeric entities &#NNN; / &#xHHH;
    let mut res = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(pos) = rest.find("&#") {
        res.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        if let Some(semi) = after.find(';') {
            if semi > 0 && semi <= 10 {
                let code = &after[..semi];
                let ch_opt = if let Some(hex) = code.strip_prefix('x').or_else(|| code.strip_prefix('X')) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else {
                    code.parse::<u32>().ok().and_then(char::from_u32)
                };
                if let Some(ch) = ch_opt {
                    res.push(ch);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        res.push_str("&#");
        rest = after;
    }
    res.push_str(rest);
    out = res;
    out
}

/// Parse DuckDuckGo HTML search results (`class="result__a"` + `class="result__snippet"`).
pub fn parse_duckduckgo_html(html: &str, limit: usize) -> Vec<WebSearchHit> {
    let mut hits = Vec::new();
    let mut cursor = 0usize;
    while hits.len() < limit {
        let Some(rel_a) = html[cursor..].find("result__a") else {
            break;
        };
        let marker_pos = cursor + rel_a;
        let anchor_start = html[..marker_pos].rfind("<a").unwrap_or(marker_pos);
        let Some(tag_end_rel) = html[anchor_start..].find('>') else {
            cursor = marker_pos + 9;
            continue;
        };
        let tag_attrs = &html[anchor_start..anchor_start + tag_end_rel];
        let body_start = anchor_start + tag_end_rel + 1;
        let Some(close_rel) = html[body_start..].find("</a>") else {
            cursor = body_start;
            continue;
        };
        let raw_title = &html[body_start..body_start + close_rel];
        let title = strip_html_to_text(raw_title);
        let raw_href = extract_attr(tag_attrs, "href").unwrap_or_default();
        let url = unwrap_ddg_redirect(&decode_html_entities(&raw_href));

        let next_cursor = body_start + close_rel + 4;
        let window_end = html[next_cursor..]
            .find("result__a")
            .map(|x| next_cursor + x)
            .unwrap_or(html.len())
            .min(next_cursor + 2048);
        let snippet_slice = &html[next_cursor..window_end];
        let snippet = if let Some(sn_idx) = snippet_slice.find("result__snippet") {
            if let Some(gt) = snippet_slice[sn_idx..].find('>') {
                let s_start = sn_idx + gt + 1;
                let s_end = snippet_slice[s_start..]
                    .find("</a>")
                    .or_else(|| snippet_slice[s_start..].find("</div>"))
                    .map(|e| s_start + e)
                    .unwrap_or(snippet_slice.len());
                strip_html_to_text(&snippet_slice[s_start..s_end])
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        if !title.is_empty() && !url.is_empty() {
            hits.push(WebSearchHit {
                title,
                url,
                snippet,
            });
        }
        cursor = next_cursor;
    }
    hits
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{}=\"", attr);
    if let Some(start) = tag.find(&needle) {
        let val_start = start + needle.len();
        if let Some(end) = tag[val_start..].find('"') {
            return Some(tag[val_start..val_start + end].to_string());
        }
    }
    let needle_sq = format!("{}='", attr);
    if let Some(start) = tag.find(&needle_sq) {
        let val_start = start + needle_sq.len();
        if let Some(end) = tag[val_start..].find('\'') {
            return Some(tag[val_start..val_start + end].to_string());
        }
    }
    None
}

fn unwrap_ddg_redirect(raw_href: &str) -> String {
    let trimmed = raw_href.trim();
    let full = if trimmed.starts_with("//") {
        format!("https:{}", trimmed)
    } else {
        trimmed.to_string()
    };
    if let Ok(parsed) = reqwest::Url::parse(&full) {
        for (k, v) in parsed.query_pairs() {
            if k == "uddg" && !v.trim().is_empty() {
                return v.into_owned();
            }
        }
    }
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_html_removes_scripts_styles_and_decodes_entities() {
        let html = r#"
        <html><head><title>Ignored Head</title><style>body{color:red}</style></head>
        <body>
            <h1>Rust &amp; Android</h1>
            <script>alert("secret_xss");</script>
            <p>Hello&nbsp;<b>World</b> &#x2192; &#65;!</p>
        </body></html>"#;
        let txt = strip_html_to_text(html);
        assert!(txt.contains("Rust & Android"));
        assert!(txt.contains("Hello World → A!"));
        assert!(!txt.contains("secret_xss"));
        assert!(!txt.contains("color:red"));
        assert!(!txt.contains("Ignored Head"));
    }

    #[test]
    fn parse_duckduckgo_html_extracts_results_and_unwraps_uddg() {
        let html = r#"
        <div class="result">
          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Frust-lang.org%2F&amp;rut=1">The Rust Language</a>
          <a class="result__snippet">Systems programming &amp; memory safety.</a>
        </div>
        <div class="result">
          <a class="result__a" href="https://example.com/docs">Example Docs</a>
          <div class="result__snippet">Clean docs preview</div>
        </div>"#;
        let hits = parse_duckduckgo_html(html, 5);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "The Rust Language");
        assert_eq!(hits[0].url, "https://rust-lang.org/");
        assert_eq!(hits[0].snippet, "Systems programming & memory safety.");
        assert_eq!(hits[1].url, "https://example.com/docs");
        assert_eq!(hits[1].snippet, "Clean docs preview");
    }

    #[tokio::test]
    async fn web_fetch_blocks_ssrf_loopback_and_private_targets_before_connecting() {
        for bad in [
            "http://127.0.0.1:18080/api/status",
            "http://localhost/secret",
            "http://[::1]:18080/",
            "http://169.254.169.254/latest/meta-data/",
            "http://192.168.1.1/admin",
            "file:///etc/passwd",
        ] {
            let err = web_fetch(bad, 4000).await.unwrap_err().to_string();
            assert!(
                err.to_ascii_lowercase().contains("ssrf")
                    || err.to_ascii_lowercase().contains("http")
                    || err.to_ascii_lowercase().contains("blocked"),
                "expected SSRF/scheme block for '{}', got: {}",
                bad,
                err
            );
        }
    }

    #[test]
    fn strip_html_preserves_paragraphs_and_normalizes_whitespace() {
        let html = "<article><h2>Section   One</h2><p>Line   alpha</p><div>Line\t\tbeta</div><svg><path d='M0'/></svg></article>";
        let txt = strip_html_to_text(html);
        assert!(txt.contains("Section One"), "got: {}", txt);
        assert!(txt.contains("Line alpha"), "got: {}", txt);
        assert!(txt.contains("Line beta"), "got: {}", txt);
        assert!(!txt.contains("M0"));
    }

    #[test]
    fn parse_duckduckgo_html_respects_limit_and_handles_empty() {
        assert!(parse_duckduckgo_html("<html><body>no hits</body></html>", 5).is_empty());
        let html = r#"
        <a class="result__a" href="https://a.example">One</a><div class="result__snippet">S1</div>
        <a class="result__a" href="https://b.example">Two</a><div class="result__snippet">S2</div>
        <a class="result__a" href="https://c.example">Three</a><div class="result__snippet">S3</div>
        "#;
        let hits = parse_duckduckgo_html(html, 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "One");
        assert_eq!(hits[1].title, "Two");
    }
}
