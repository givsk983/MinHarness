use super::{ShellDeviceBackend, TransportMode};
use crate::local_docs::{
    extract_doc_from_bytes, is_forbidden_doc_path_syntax, path_matches_allowlist_lexical,
    read_local_doc_sync, search_local_docs_sync, validate_local_doc_path,
};
use anyhow::{anyhow, Result};

impl ShellDeviceBackend {
    pub(super) async fn calendar_list_events_impl(
        &self,
        start_ms: i64,
        end_ms: i64,
        query: Option<&str>,
        limit: usize,
    ) -> Result<serde_json::Value> {
        if self.cfg.use_root {
            let _ = self
                .exec_text_timeout(
                    "pm grant com.minharness.app android.permission.READ_CALENDAR >/dev/null 2>&1 || true",
                    true,
                    5,
                )
                .await;
        }
        self.bridge
            .calendar_list_events(start_ms, end_ms, query, limit)
            .await
    }

    pub(super) async fn contacts_search_impl(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<serde_json::Value> {
        if self.cfg.use_root {
            let _ = self
                .exec_text_timeout(
                    "pm grant com.minharness.app android.permission.READ_CONTACTS >/dev/null 2>&1 || true",
                    true,
                    5,
                )
                .await;
        }
        self.bridge.contacts_search(query, limit).await
    }

    pub(super) async fn local_docs_search_impl(
        &self,
        allowlist: &[String],
        query: Option<&str>,
        subdir: Option<&str>,
        limit: usize,
    ) -> Result<serde_json::Value> {
        let allow_owned = allowlist.to_vec();
        let query_owned = query.map(String::from);
        let subdir_owned = subdir.map(String::from);
        match self.cfg.transport {
            TransportMode::Local => {
                let matches = tokio::task::spawn_blocking(move || {
                    search_local_docs_sync(
                        &allow_owned,
                        query_owned.as_deref(),
                        subdir_owned.as_deref(),
                        limit,
                    )
                })
                .await
                .map_err(|e| anyhow!("local_docs_search worker failed: {}", e))??;
                Ok(serde_json::json!({
                    "ok": true,
                    "count": matches.len(),
                    "matches": matches
                }))
            }
            TransportMode::Adb => {
                if let Some(ref sd) = subdir_owned {
                    if let Some(msg) = is_forbidden_doc_path_syntax(sd) {
                        return Err(anyhow!(msg));
                    }
                    if !path_matches_allowlist_lexical(sd, &allow_owned) {
                        return Err(anyhow!(
                            "access denied: '{}' is outside configured local_docs_allowlist",
                            sd
                        ));
                    }
                }
                let roots: Vec<String> = if let Some(sd) = subdir_owned {
                    vec![sd]
                } else {
                    allow_owned
                };
                let mut cmd = String::from("for d in");
                for r in &roots {
                    cmd.push(' ');
                    cmd.push_str(&super::shell_single_quote(r));
                }
                cmd.push_str("; do [ -d \"$d\" ] && find \"$d\" -maxdepth 4 -type f 2>/dev/null; done | head -n 400");
                let out = self.exec_text_timeout(&cmd, false, 15).await?;
                let q_low = query_owned
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_ascii_lowercase());
                let mut items = Vec::new();
                for line in out.lines().map(str::trim).filter(|s| !s.is_empty()) {
                    if is_forbidden_doc_path_syntax(line).is_some() {
                        continue;
                    }
                    if let Some(ref ql) = q_low {
                        if !line.to_ascii_lowercase().contains(ql) {
                            continue;
                        }
                    }
                    items.push(serde_json::json!({ "path": line }));
                    if items.len() >= limit.clamp(1, 30) {
                        break;
                    }
                }
                Ok(serde_json::json!({
                    "ok": true,
                    "count": items.len(),
                    "matches": items
                }))
            }
        }
    }

    pub(super) async fn local_docs_read_impl(
        &self,
        allowlist: &[String],
        path: &str,
        max_chars: usize,
    ) -> Result<serde_json::Value> {
        let allow_owned = allowlist.to_vec();
        let path_owned = path.to_string();
        match self.cfg.transport {
            TransportMode::Local => {
                let doc = tokio::task::spawn_blocking(move || {
                    read_local_doc_sync(&path_owned, &allow_owned, max_chars)
                })
                .await
                .map_err(|e| anyhow!("local_docs_read worker failed: {}", e))??;
                Ok(serde_json::to_value(doc)?)
            }
            TransportMode::Adb => {
                if let Some(msg) = is_forbidden_doc_path_syntax(&path_owned) {
                    return Err(anyhow!(msg));
                }
                if !path_matches_allowlist_lexical(&path_owned, &allow_owned) {
                    return Err(anyhow!(
                        "access denied: '{}' is outside configured local_docs_allowlist",
                        path_owned
                    ));
                }
                let bytes = self.read_device_file(&path_owned).await?;
                let doc = extract_doc_from_bytes(&path_owned, &bytes, max_chars)?;
                Ok(serde_json::to_value(doc)?)
            }
        }
    }

    pub(super) async fn pdf_render_page_impl(
        &self,
        allowlist: &[String],
        path: &str,
        page_index: u32,
    ) -> Result<(Vec<u8>, String, u32, u32)> {
        if let Some(msg) = is_forbidden_doc_path_syntax(path) {
            return Err(anyhow!(msg));
        }
        let target_path = match self.cfg.transport {
            TransportMode::Local => validate_local_doc_path(path, allowlist)?
                .to_string_lossy()
                .into_owned(),
            TransportMode::Adb => {
                if !path_matches_allowlist_lexical(path, allowlist) {
                    return Err(anyhow!(
                        "access denied: '{}' is outside configured local_docs_allowlist",
                        path
                    ));
                }
                path.trim().to_string()
            }
        };
        self.bridge
            .pdf_render_page(&target_path, page_index, 1200, 82)
            .await
    }
}
