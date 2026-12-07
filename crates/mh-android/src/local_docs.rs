use crate::dex_analyzer::{list_zip_entry_names, read_zip_entry_bytes};
use anyhow::{anyhow, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

const MAX_DOC_READ_BYTES: usize = 8 * 1024 * 1024;
const MAX_SCAN_FILES: usize = 600;
const MAX_SCAN_DEPTH: usize = 4;

pub fn default_local_docs_allowlist() -> Vec<String> {
    vec![
        "/sdcard/Documents".to_string(),
        "/sdcard/Download".to_string(),
        "/sdcard/Notes".to_string(),
        "/storage/emulated/0/Documents".to_string(),
        "/storage/emulated/0/Download".to_string(),
        "/storage/emulated/0/Notes".to_string(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalDocMatch {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub size_bytes: u64,
    pub modified_epoch_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalDocContent {
    pub path: String,
    pub format: String,
    pub size_bytes: u64,
    pub total_chars: usize,
    pub truncated: bool,
    pub content: String,
    #[serde(default)]
    pub hint: Option<String>,
}

/// Fast lexical path sandbox check blocking traversal (`..`), system/app-private directories,
/// and sensitive credential/config filenames before any filesystem syscall.
pub fn is_forbidden_doc_path_syntax(raw_path: &str) -> Option<String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Some("empty path is forbidden".to_string());
    }
    if trimmed.chars().any(|c| c == '\0' || c.is_control()) {
        return Some("control or NUL characters are forbidden in path".to_string());
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized
        .split('/')
        .any(|seg| seg == "..")
        || Path::new(&normalized)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Some(format!("path traversal '..' is forbidden in '{}'", trimmed));
    }

    let low = normalized.to_ascii_lowercase();
    for blocked_prefix in [
        "/data/",
        "/proc/",
        "/sys/",
        "/dev/",
        "/etc/",
        "/system/",
        "/vendor/",
        "/apex/",
        "/root/",
    ] {
        let exact = blocked_prefix.trim_end_matches('/');
        if low == exact || low.starts_with(blocked_prefix) {
            return Some(format!(
                "system/private directory '{}' is forbidden by local_docs sandbox",
                exact
            ));
        }
    }

    let file_name = Path::new(&normalized)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        file_name.as_str(),
        ".env"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "minharness.toml"
            | "secrets.vault.enc"
            | ".auth_token"
            | "auth.json"
            | "cookies.sqlite"
            | "shadow"
    ) || file_name.starts_with(".env.")
    {
        return Some(format!(
            "sensitive credential/config file '{}' is forbidden",
            file_name
        ));
    }
    for ext in [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore"] {
        if file_name.ends_with(ext) {
            return Some(format!(
                "sensitive key/keystore extension '{}' is forbidden",
                ext
            ));
        }
    }
    None
}

/// Check lexical prefix match against allowlist (also usable when validating remote/ADB paths).
pub fn path_matches_allowlist_lexical(raw_path: &str, allowlist: &[String]) -> bool {
    let norm = raw_path.trim().replace('\\', "/");
    allowlist.iter().any(|root| {
        let r = root.trim().trim_end_matches('/').replace('\\', "/");
        !r.is_empty()
            && (norm == r || norm.starts_with(&format!("{}/", r)))
    })
}

/// Resolve and strictly verify that `raw_path` canonicalizes inside at least one existing
/// allowlisted directory (blocking symlink escapes and sensitive filenames).
pub fn validate_local_doc_path(raw_path: &str, allowlist: &[String]) -> Result<PathBuf> {
    if let Some(reason) = is_forbidden_doc_path_syntax(raw_path) {
        return Err(anyhow!(reason));
    }
    let canon = std::fs::canonicalize(raw_path.trim())
        .with_context(|| format!("document path not found: '{}'", raw_path.trim()))?;
    let canon_str = canon.to_string_lossy();
    if let Some(reason) = is_forbidden_doc_path_syntax(&canon_str) {
        return Err(anyhow!("symlink/resolved path blocked: {}", reason));
    }
    for root in allowlist {
        let r = root.trim();
        if r.is_empty() {
            continue;
        }
        if let Ok(canon_root) = std::fs::canonicalize(r) {
            if canon.starts_with(&canon_root) {
                return Ok(canon);
            }
        }
    }
    Err(anyhow!(
        "access denied: '{}' is outside configured local_docs_allowlist",
        raw_path.trim()
    ))
}

pub fn read_local_doc_sync(
    raw_path: &str,
    allowlist: &[String],
    max_chars: usize,
) -> Result<LocalDocContent> {
    let canon = validate_local_doc_path(raw_path, allowlist)?;
    let meta = std::fs::metadata(&canon)?;
    if !meta.is_file() {
        return Err(anyhow!("'{}' is not a regular file", canon.display()));
    }
    if meta.len() as usize > MAX_DOC_READ_BYTES {
        return Err(anyhow!(
            "file '{}' exceeds max allowed size ({} MiB)",
            canon.display(),
            MAX_DOC_READ_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(&canon)?;
    extract_doc_from_bytes(&canon.to_string_lossy(), &bytes, max_chars)
}

pub fn extract_doc_from_bytes(
    path_label: &str,
    bytes: &[u8],
    max_chars: usize,
) -> Result<LocalDocContent> {
    let ext = Path::new(path_label)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let cap = max_chars.clamp(500, 60_000);

    let (format_name, full_text, hint) = match ext.as_str() {
        "docx" => ("docx", extract_docx_text(bytes)?, None),
        "xlsx" => ("xlsx", extract_xlsx_text(bytes)?, None),
        "epub" => ("epub", extract_epub_text(bytes)?, None),
        "pdf" => {
            let txt = extract_pdf_basic_text(bytes);
            if txt.trim().is_empty() {
                (
                    "pdf",
                    String::new(),
                    Some(
                        "PDF contains compressed or scanned streams; re-call local_docs_read with page=0 (or specific 0-based page index) to render via native PdfRenderer."
                            .to_string(),
                    ),
                )
            } else {
                ("pdf_text", txt, None)
            }
        }
        _ => {
            // Check binary heuristic
            let probe_len = bytes.len().min(2048);
            if bytes[..probe_len].contains(&0) {
                return Err(anyhow!(
                    "binary format '.{}' is not readable as plain text",
                    ext
                ));
            }
            (
                if ext.is_empty() { "text" } else { ext.as_str() },
                String::from_utf8_lossy(bytes).into_owned(),
                None,
            )
        }
    };

    let total_chars = full_text.chars().count();
    let truncated = total_chars > cap;
    let content = if truncated {
        full_text.chars().take(cap).collect()
    } else {
        full_text
    };

    Ok(LocalDocContent {
        path: path_label.to_string(),
        format: format_name.to_string(),
        size_bytes: bytes.len() as u64,
        total_chars,
        truncated,
        content,
        hint,
    })
}

pub fn search_local_docs_sync(
    allowlist: &[String],
    query: Option<&str>,
    subdir: Option<&str>,
    limit: usize,
) -> Result<Vec<LocalDocMatch>> {
    let cap = limit.clamp(1, 30);
    let q_lower = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    let roots: Vec<PathBuf> = if let Some(sd) = subdir.map(str::trim).filter(|s| !s.is_empty()) {
        vec![validate_local_doc_path(sd, allowlist)?]
    } else {
        let mut out = Vec::new();
        for r in allowlist {
            if let Ok(canon) = std::fs::canonicalize(r.trim()) {
                if canon.is_dir() && !out.contains(&canon) {
                    out.push(canon);
                }
            }
        }
        out
    };

    let mut visited_files = 0usize;
    let mut matches: Vec<LocalDocMatch> = Vec::new();
    for root in roots {
        scan_dir_recursive(
            &root,
            &root,
            0,
            q_lower.as_deref(),
            &mut visited_files,
            &mut matches,
        );
        if visited_files >= MAX_SCAN_FILES {
            break;
        }
    }

    matches.sort_by(|a, b| b.modified_epoch_ms.cmp(&a.modified_epoch_ms));
    matches.truncate(cap);
    Ok(matches)
}

fn scan_dir_recursive(
    dir: &Path,
    allow_root: &Path,
    depth: usize,
    query_lower: Option<&str>,
    visited_files: &mut usize,
    out: &mut Vec<LocalDocMatch>,
) {
    if depth > MAX_SCAN_DEPTH || *visited_files >= MAX_SCAN_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *visited_files >= MAX_SCAN_FILES {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if is_forbidden_doc_path_syntax(&path.to_string_lossy()).is_some() {
            continue;
        }
        let Ok(canon) = std::fs::canonicalize(&path) else {
            continue;
        };
        if !canon.starts_with(allow_root) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&canon) else {
            continue;
        };
        if meta.is_dir() {
            scan_dir_recursive(&canon, allow_root, depth + 1, query_lower, visited_files, out);
        } else if meta.is_file() {
            *visited_files += 1;
            let ext = canon
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let modified_epoch_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);

            let mut snippet = None;
            let matched = if let Some(ql) = query_lower {
                if name.to_ascii_lowercase().contains(ql) {
                    true
                } else if meta.len() <= 512 * 1024
                    && matches!(
                        ext.as_str(),
                        "txt" | "md" | "markdown" | "json" | "log" | "csv" | "toml" | "yaml"
                            | "yml" | "docx"
                    )
                {
                    if let Ok(doc) = extract_doc_from_bytes(
                        &canon.to_string_lossy(),
                        &std::fs::read(&canon).unwrap_or_default(),
                        24_000,
                    ) {
                        let content_low = doc.content.to_ascii_lowercase();
                        if let Some(pos) = content_low.find(ql) {
                            snippet = Some(extract_snippet(&doc.content, pos, 140));
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                true
            };

            if matched {
                out.push(LocalDocMatch {
                    path: canon.to_string_lossy().into_owned(),
                    name,
                    ext,
                    size_bytes: meta.len(),
                    modified_epoch_ms,
                    snippet,
                });
            }
        }
    }
}

fn extract_snippet(text: &str, byte_pos: usize, max_chars: usize) -> String {
    let mut start = byte_pos.saturating_sub(40);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    text[start..]
        .chars()
        .take(max_chars)
        .collect::<String>()
        .replace('\n', " ")
}

/// Extract readable text from `.docx` (`word/document.xml`) using zero extra dependencies.
pub fn extract_docx_text(bytes: &[u8]) -> Result<String> {
    let xml = read_zip_entry_bytes(bytes, "word/document.xml")?
        .ok_or_else(|| anyhow!("missing word/document.xml inside .docx archive"))?;
    let mut reader = Reader::from_reader(xml.as_slice());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::with_capacity(2048);
    let mut out = String::new();
    let mut in_text = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = e.local_name();
                if name.as_ref() == b"t" {
                    in_text = true;
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = e.local_name();
                if name.as_ref() == b"tab" {
                    out.push('\t');
                } else if name.as_ref() == b"br" {
                    out.push('\n');
                }
            }
            Ok(Event::Text(ref e)) if in_text => {
                if let Ok(t) = e.unescape() {
                    out.push_str(&t);
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.local_name();
                if name.as_ref() == b"t" {
                    in_text = false;
                } else if name.as_ref() == b"p" && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(anyhow!("failed to parse DOCX XML: {}", err)),
            _ => {}
        }
        buf.clear();
    }
    Ok(out.trim().to_string())
}

/// Extract readable sheet tables from `.xlsx` (`xl/sharedStrings.xml` + `xl/worksheets/sheet*.xml`).
pub fn extract_xlsx_text(bytes: &[u8]) -> Result<String> {
    let shared_strings = if let Some(ss_xml) = read_zip_entry_bytes(bytes, "xl/sharedStrings.xml")? {
        parse_xlsx_shared_strings(&ss_xml)?
    } else {
        Vec::new()
    };

    let mut sheet_names: Vec<String> = list_zip_entry_names(bytes)?
        .into_iter()
        .filter(|n| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml"))
        .collect();
    sheet_names.sort();
    sheet_names.truncate(5);

    if sheet_names.is_empty() {
        return Err(anyhow!("no worksheets found inside .xlsx archive"));
    }

    let mut out = String::new();
    let mut total_rows = 0usize;
    for sheet in sheet_names {
        let Some(sheet_xml) = read_zip_entry_bytes(bytes, &sheet)? else {
            continue;
        };
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("=== {} ===\n", sheet));
        let rows = parse_xlsx_sheet(&sheet_xml, &shared_strings, 500usize.saturating_sub(total_rows))?;
        total_rows += rows.len();
        for row in rows {
            out.push_str(&row.join("\t"));
            out.push('\n');
        }
        if total_rows >= 500 {
            break;
        }
    }
    Ok(out.trim().to_string())
}

fn parse_xlsx_shared_strings(xml: &[u8]) -> Result<Vec<String>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::with_capacity(2048);
    let mut strings = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut cur = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"si" => {
                    in_si = true;
                    cur.clear();
                }
                b"t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_si && in_t => {
                if let Ok(t) = e.unescape() {
                    cur.push_str(&t);
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"si" => {
                    in_si = false;
                    strings.push(cur.clone());
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(anyhow!("failed to parse XLSX sharedStrings: {}", err)),
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

fn parse_xlsx_sheet(xml: &[u8], shared: &[String], max_rows: usize) -> Result<Vec<Vec<String>>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::with_capacity(2048);
    let mut rows = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_cell_type = String::new();
    let mut in_v_or_t = false;
    let mut cell_val = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"row" => {
                    cur_row.clear();
                }
                b"c" => {
                    cur_cell_type.clear();
                    cell_val.clear();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"t" {
                            if let Ok(v) = attr.unescape_value() {
                                cur_cell_type = v.into_owned();
                            }
                        }
                    }
                }
                b"v" | b"t" => {
                    in_v_or_t = true;
                    cell_val.clear();
                }
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_v_or_t => {
                if let Ok(t) = e.unescape() {
                    cell_val.push_str(&t);
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"v" | b"t" => in_v_or_t = false,
                b"c" => {
                    let resolved = if cur_cell_type == "s" {
                        cell_val
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|idx| shared.get(idx))
                            .cloned()
                            .unwrap_or_else(|| cell_val.clone())
                    } else {
                        cell_val.clone()
                    };
                    if !resolved.is_empty() {
                        cur_row.push(resolved);
                    }
                }
                b"row" => {
                    if !cur_row.is_empty() {
                        rows.push(cur_row.clone());
                        if rows.len() >= max_rows {
                            break;
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(anyhow!("failed to parse XLSX worksheet: {}", err)),
            _ => {}
        }
        buf.clear();
    }
    Ok(rows)
}

/// Extract readable text from `.epub` chapters (`*.xhtml` / `*.html`).
pub fn extract_epub_text(bytes: &[u8]) -> Result<String> {
    let mut chapters: Vec<String> = list_zip_entry_names(bytes)?
        .into_iter()
        .filter(|n| {
            let low = n.to_ascii_lowercase();
            (low.ends_with(".xhtml") || low.ends_with(".html"))
                && !low.contains("nav.")
                && !low.contains("toc.")
        })
        .collect();
    chapters.sort();
    chapters.truncate(20);
    if chapters.is_empty() {
        return Err(anyhow!("no HTML/XHTML chapters found inside .epub"));
    }
    let mut out = String::new();
    for ch in chapters {
        let Some(raw) = read_zip_entry_bytes(bytes, &ch)? else {
            continue;
        };
        let txt = strip_xml_text(&raw);
        if !txt.trim().is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(txt.trim());
        }
    }
    Ok(out)
}

fn strip_xml_text(xml: &[u8]) -> String {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::with_capacity(2048);
    let mut out = String::new();
    let mut ignore_depth = 0usize;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let low = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
                if matches!(low.as_str(), "script" | "style" | "head") {
                    ignore_depth += 1;
                }
            }
            Ok(Event::End(ref e)) => {
                let low = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
                if matches!(low.as_str(), "script" | "style" | "head") && ignore_depth > 0 {
                    ignore_depth -= 1;
                } else if matches!(
                    low.as_str(),
                    "p" | "div" | "h1" | "h2" | "h3" | "h4" | "li" | "br"
                ) && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
            Ok(Event::Text(ref e)) if ignore_depth == 0 => {
                if let Ok(t) = e.unescape() {
                    let s = t.trim();
                    if !s.is_empty() {
                        if !out.is_empty() && !out.ends_with(['\n', ' ']) {
                            out.push(' ');
                        }
                        out.push_str(s);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// Best-effort ASCII text extraction for uncompressed PDF `(...) Tj` text operators;
/// returns empty string on compressed/scanned PDFs so callers fall back to `PdfRenderer`.
pub fn extract_pdf_basic_text(bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut search = raw.as_ref();
    while let Some(bt_pos) = search.find("BT") {
        let rest = &search[bt_pos + 2..];
        let Some(et_pos) = rest.find("ET") else {
            break;
        };
        let block = &rest[..et_pos];
        let mut chars = block.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '(' {
                let mut lit = String::new();
                while let Some(inner) = chars.next() {
                    if inner == '\\' {
                        if let Some(esc) = chars.next() {
                            lit.push(esc);
                        }
                    } else if inner == ')' {
                        break;
                    } else if !inner.is_control() {
                        lit.push(inner);
                    }
                }
                if lit.trim().chars().any(|ch| ch.is_alphanumeric()) {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(lit.trim());
                }
            }
        }
        if !out.ends_with('\n') && !out.is_empty() {
            out.push('\n');
        }
        search = &rest[et_pos + 2..];
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn unique_tmp_dir(prefix: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), nanos))
    }

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let local_off = out.len() as u32;
            let name_b = name.as_bytes();
            let crc = crc32_simple(data);
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // store
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_b);
            out.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&local_off.to_le_bytes());
            central.extend_from_slice(name_b);
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&central);
        let cd_size = central.len() as u32;
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn crc32_simple(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
            }
        }
        !crc
    }

    #[test]
    fn m3_v06_sandbox_blocks_system_paths_symlinks_and_secret_files() {
        let base = unique_tmp_dir("mh_docs_sb");
        let docs_dir = base.join("Documents");
        let outside_dir = base.join("Private");
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let ok_file = docs_dir.join("notes.md");
        std::fs::write(&ok_file, "# Meeting Notes\nAction item: ship v0.6.0").unwrap();
        let secret_outside = outside_dir.join("secret.txt");
        std::fs::write(&secret_outside, "top secret").unwrap();
        let env_inside = docs_dir.join(".env.prod");
        std::fs::write(&env_inside, "API_KEY=123").unwrap();
        let toml_inside = docs_dir.join("minharness.toml");
        std::fs::write(&toml_inside, "api_key = 'sk-123'").unwrap();
        let ks_inside = docs_dir.join("release.keystore");
        std::fs::write(&ks_inside, "keystore").unwrap();

        #[cfg(unix)]
        {
            let link_path = docs_dir.join("escape_link.txt");
            std::os::unix::fs::symlink(&secret_outside, &link_path).unwrap();
            assert!(validate_local_doc_path(
                link_path.to_str().unwrap(),
                &[docs_dir.to_string_lossy().into_owned()]
            )
            .is_err());
        }

        let allow = vec![docs_dir.to_string_lossy().into_owned()];
        assert!(validate_local_doc_path(ok_file.to_str().unwrap(), &allow).is_ok());
        assert!(validate_local_doc_path(secret_outside.to_str().unwrap(), &allow).is_err());
        assert!(validate_local_doc_path(env_inside.to_str().unwrap(), &allow).is_err());
        assert!(validate_local_doc_path(toml_inside.to_str().unwrap(), &allow).is_err());
        assert!(validate_local_doc_path(ks_inside.to_str().unwrap(), &allow).is_err());
        assert!(is_forbidden_doc_path_syntax("/data/adb/minharness.toml").is_some());
        assert!(is_forbidden_doc_path_syntax("/proc/1/environ").is_some());
        assert!(is_forbidden_doc_path_syntax("/sdcard/Documents/../Download/a.txt").is_some());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m3_v06_extracts_docx_xlsx_epub_and_searches_allowlisted_docs() {
        let base = unique_tmp_dir("mh_docs_ext");
        let docs_dir = base.join("Documents");
        std::fs::create_dir_all(&docs_dir).unwrap();

        let docx_bytes = build_stored_zip(&[(
            "word/document.xml",
            br#"<w:document><w:body><w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>MinHarness</w:t></w:r></w:p><w:p><w:r><w:t>Second line &amp; items</w:t></w:r></w:p></w:body></w:document>"#,
        )]);
        let docx_path = docs_dir.join("report.docx");
        std::fs::write(&docx_path, &docx_bytes).unwrap();

        let xlsx_bytes = build_stored_zip(&[
            (
                "xl/sharedStrings.xml",
                br#"<sst><si><t>Task</t></si><si><t>Done</t></si></sst>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                br#"<worksheet><sheetData><row><c t="s"><v>0</v></c><c t="s"><v>1</v></c></row></sheetData></worksheet>"#,
            ),
        ]);
        let xlsx_path = docs_dir.join("sheet.xlsx");
        std::fs::write(&xlsx_path, &xlsx_bytes).unwrap();

        let epub_bytes = build_stored_zip(&[(
            "OEBPS/ch1.xhtml",
            br#"<html><head><title>Book</title></head><body><h1>Chapter One</h1><p>Local epub content.</p></body></html>"#,
        )]);
        let epub_path = docs_dir.join("book.epub");
        std::fs::write(&epub_path, &epub_bytes).unwrap();

        let mut md = std::fs::File::create(docs_dir.join("todo.md")).unwrap();
        writeln!(md, "# Personal Plan\nReview MinHarness v0.6.0 milestone").unwrap();

        let allow = vec![docs_dir.to_string_lossy().into_owned()];
        let d_res = read_local_doc_sync(docx_path.to_str().unwrap(), &allow, 4000).unwrap();
        assert_eq!(d_res.format, "docx");
        assert!(d_res.content.contains("Hello MinHarness"));
        assert!(d_res.content.contains("Second line & items"));

        let x_res = read_local_doc_sync(xlsx_path.to_str().unwrap(), &allow, 4000).unwrap();
        assert_eq!(x_res.format, "xlsx");
        assert!(x_res.content.contains("Task\tDone"));

        let e_res = read_local_doc_sync(epub_path.to_str().unwrap(), &allow, 4000).unwrap();
        assert_eq!(e_res.format, "epub");
        assert!(e_res.content.contains("Chapter One"));
        assert!(e_res.content.contains("Local epub content."));

        let hits = search_local_docs_sync(&allow, Some("MinHarness"), None, 10).unwrap();
        assert!(hits.iter().any(|h| h.name == "report.docx"));
        assert!(hits.iter().any(|h| h.name == "todo.md"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m3_v06_truncates_plain_text_and_extracts_basic_pdf_text() {
        let base = unique_tmp_dir("mh_docs_pdf_trunc");
        let docs_dir = base.join("Documents");
        std::fs::create_dir_all(&docs_dir).unwrap();

        let big_path = docs_dir.join("notes.json");
        let big_body = format!("{{\"msg\":\"{}\"}}", "x".repeat(3000));
        std::fs::write(&big_path, &big_body).unwrap();
        let allow = vec![docs_dir.to_string_lossy().into_owned()];
        let truncated = read_local_doc_sync(big_path.to_str().unwrap(), &allow, 500).unwrap();
        assert!(truncated.truncated);
        assert!(truncated.content.chars().count() <= 550);

        let pdf_path = docs_dir.join("invoice.pdf");
        std::fs::write(&pdf_path, b"%PDF-1.4\nBT /F1 12 Tf (Total Amount: $99.00) Tj ET\n")
            .unwrap();
        let pdf_res = read_local_doc_sync(pdf_path.to_str().unwrap(), &allow, 2000).unwrap();
        assert_eq!(pdf_res.format, "pdf_text");
        assert!(pdf_res.content.contains("Total Amount: $99.00"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m6_docx_extracts_table_cells_and_multiple_paragraphs() {
        let base = unique_tmp_dir("mh_docs_docx_tbl");
        let docs_dir = base.join("Documents");
        std::fs::create_dir_all(&docs_dir).unwrap();

        let docx_bytes = build_stored_zip(&[(
            "word/document.xml",
            br#"<w:document><w:body><w:p><w:r><w:t>Key</w:t><w:tab/><w:t>Value</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Status</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#,
        )]);
        let path = docs_dir.join("table.docx");
        std::fs::write(&path, &docx_bytes).unwrap();
        let res = read_local_doc_sync(
            path.to_str().unwrap(),
            &[docs_dir.to_string_lossy().into_owned()],
            4000,
        )
        .unwrap();
        assert!(res.content.contains("Key\tValue"));
        assert!(res.content.contains("Item"));
        assert!(res.content.contains("Status"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m6_xlsx_extracts_numeric_and_inline_string_cells_without_shared_strings() {
        let base = unique_tmp_dir("mh_docs_xlsx_inline");
        let docs_dir = base.join("Documents");
        std::fs::create_dir_all(&docs_dir).unwrap();

        let xlsx_bytes = build_stored_zip(&[(
            "xl/worksheets/sheet1.xml",
            br#"<worksheet><sheetData><row><c t="inlineStr"><is><t>Budget</t></is></c><c><v>2026</v></c></row></sheetData></worksheet>"#,
        )]);
        let path = docs_dir.join("numbers.xlsx");
        std::fs::write(&path, &xlsx_bytes).unwrap();
        let res = read_local_doc_sync(
            path.to_str().unwrap(),
            &[docs_dir.to_string_lossy().into_owned()],
            4000,
        )
        .unwrap();
        assert_eq!(res.format, "xlsx");
        assert!(res.content.contains("Budget\t2026"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m6_epub_skips_nav_toc_and_strips_script_style_head() {
        let base = unique_tmp_dir("mh_docs_epub_filter");
        let docs_dir = base.join("Documents");
        std::fs::create_dir_all(&docs_dir).unwrap();

        let epub_bytes = build_stored_zip(&[
            (
                "OEBPS/nav.xhtml",
                br#"<html><body><p>NAV_SHOULD_BE_SKIPPED</p></body></html>"#,
            ),
            (
                "OEBPS/toc.html",
                br#"<html><body><p>TOC_SHOULD_BE_SKIPPED</p></body></html>"#,
            ),
            (
                "OEBPS/chapter1.xhtml",
                br#"<html><head><style>body{color:red}</style><script>alert(1)</script></head><body><h2>Real Chapter</h2><p>Visible text.</p></body></html>"#,
            ),
        ]);
        let path = docs_dir.join("clean.epub");
        std::fs::write(&path, &epub_bytes).unwrap();
        let res = read_local_doc_sync(
            path.to_str().unwrap(),
            &[docs_dir.to_string_lossy().into_owned()],
            4000,
        )
        .unwrap();
        assert!(!res.content.contains("NAV_SHOULD_BE_SKIPPED"));
        assert!(!res.content.contains("TOC_SHOULD_BE_SKIPPED"));
        assert!(!res.content.contains("alert(1)"));
        assert!(!res.content.contains("color:red"));
        assert!(res.content.contains("Real Chapter"));
        assert!(res.content.contains("Visible text."));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m6_forbidden_doc_path_syntax_and_search_subdir_sandbox() {
        assert!(is_forbidden_doc_path_syntax("").is_some());
        assert!(is_forbidden_doc_path_syntax("/sdcard/Documents/a\0b.txt").is_some());
        assert!(is_forbidden_doc_path_syntax(r"\sdcard\Documents\..\id_rsa").is_some());
        for secret_name in [
            "/sdcard/Documents/id_rsa",
            "/sdcard/Documents/cert.p12",
            "/sdcard/Documents/app.jks",
            "/sdcard/Documents/secrets.vault.enc",
        ] {
            assert!(is_forbidden_doc_path_syntax(secret_name).is_some());
        }

        let base = unique_tmp_dir("mh_docs_subdir");
        let docs_dir = base.join("Documents");
        let outside_dir = base.join("Private");
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        let allow = vec![docs_dir.to_string_lossy().into_owned()];

        assert!(search_local_docs_sync(
            &allow,
            None,
            Some(outside_dir.to_str().unwrap()),
            10,
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
