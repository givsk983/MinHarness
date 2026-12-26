mod apk_zip;
mod release_sdk;
mod templates_app;
mod templates_widget;
#[cfg(test)]
mod tests;

pub use apk_zip::merge_apk_with_dex_and_align;
pub use release_sdk::{stream_download_github_release_to_file, StreamedReleaseAsset};
pub use templates_app::{render_lsposed_starter_project, render_starter_project};
pub use templates_widget::{render_micro_tool_starter_project, render_widget_starter_project};

use crate::backend::shell_single_quote;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

pub const DEFAULT_DEV_SDK_DIR: &str = "/data/local/tmp/mh-sdk";
pub const DEFAULT_DEV_PROJECTS_DIR: &str = "/data/local/tmp/mh-projects";
pub const DEFAULT_DEV_BUILD_TIMEOUT_SECS: u64 = 180;
pub const MAX_SDK_ARCHIVE_BYTES: usize = 250 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DevConfig {
    pub sdk_dir: String,
    pub projects_dir: String,
    pub build_timeout_secs: u64,
    pub sdk_github_repo: String,
}

impl Default for DevConfig {
    fn default() -> Self {
        Self {
            sdk_dir: DEFAULT_DEV_SDK_DIR.to_string(),
            projects_dir: DEFAULT_DEV_PROJECTS_DIR.to_string(),
            build_timeout_secs: DEFAULT_DEV_BUILD_TIMEOUT_SECS,
            sdk_github_repo: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkComponentCheck {
    pub name: String,
    pub rel_path: String,
    pub present: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkStatusReport {
    pub sdk_dir: String,
    pub projects_dir: String,
    pub ready: bool,
    #[serde(default)]
    pub xposed_ready: bool,
    pub art_runtime: Option<String>,
    pub components: Vec<SdkComponentCheck>,
    pub missing: Vec<String>,
    pub projects: Vec<String>,
}

/// Validate a project directory slug (`[a-zA-Z0-9_-]`, 2..48 chars, not starting with `-`).
pub fn validate_project_id(id: &str) -> Result<String> {
    let trimmed = id.trim();
    if trimmed.len() < 2 || trimmed.len() > 48 {
        return Err(anyhow!("project_id must be 2..48 chars, got '{}'", trimmed));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('.') || trimmed.contains("..") {
        return Err(anyhow!(
            "project_id '{}' cannot start with '-' or '.' or contain '..'",
            trimmed
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err(anyhow!(
            "project_id '{}' contains invalid chars (allowed: a-zA-Z0-9_-)",
            trimmed
        ));
    }
    Ok(trimmed.to_string())
}

/// Validate a Java / Android application package name (at least 2 dot-separated segments).
pub fn validate_package_name(pkg: &str) -> Result<String> {
    let trimmed = pkg.trim();
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() < 2 {
        return Err(anyhow!(
            "package_name '{}' must have at least 2 dot-separated segments (e.g. com.example.app)",
            trimmed
        ));
    }
    for seg in &parts {
        let mut chars = seg.chars();
        let Some(first) = chars.next() else {
            return Err(anyhow!("package_name '{}' contains empty segment", trimmed));
        };
        if !first.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(anyhow!(
                "package_name '{}' has invalid Java identifier segment '{}'",
                trimmed,
                seg
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// Normalize and jail a relative file path inside a project directory.
pub fn sanitize_rel_path(rel: &str) -> Result<String> {
    let replaced = rel.trim().replace('\\', "/");
    if replaced.is_empty() {
        return Err(anyhow!("file path cannot be empty"));
    }
    if replaced.starts_with('/') {
        return Err(anyhow!(
            "file path '{}' must be relative to the project root",
            replaced
        ));
    }
    if replaced.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(anyhow!("file path contains invalid control characters"));
    }
    let mut clean_parts = Vec::new();
    for seg in replaced.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(anyhow!("file path '{}' cannot contain '..'", replaced));
        }
        clean_parts.push(seg);
    }
    if clean_parts.is_empty() {
        return Err(anyhow!("file path '{}' resolved to empty path", replaced));
    }
    Ok(clean_parts.join("/"))
}

/// Validate an archive path provided by the user for local SDK installation.
pub fn validate_local_archive_path(path: &str) -> Result<String> {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c == '\0' || c.is_control())
    {
        return Err(anyhow!("invalid local archive path '{}'", path));
    }
    let allowed = trimmed.starts_with("/sdcard/")
        || trimmed.starts_with("/storage/emulated/0/")
        || trimmed.starts_with("/data/local/tmp/");
    if !allowed {
        return Err(anyhow!(
            "local_archive must reside under /sdcard/, /storage/emulated/0/, or /data/local/tmp/, got '{}'",
            trimmed
        ));
    }
    Ok(trimmed.to_string())
}

/// Preserve both the leading context and trailing error/stacktrace lines safely on UTF-8 boundaries.
pub fn clip_utf8_head_tail(out: &str, head_bytes: usize, tail_bytes: usize) -> String {
    if out.len() <= head_bytes.saturating_add(tail_bytes).saturating_add(64) {
        return out.to_string();
    }
    let mut head_end = head_bytes.min(out.len());
    while head_end > 0 && !out.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = out.len().saturating_sub(tail_bytes);
    while tail_start < out.len() && !out.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if tail_start <= head_end {
        return out.to_string();
    }
    let omitted = tail_start - head_end;
    format!(
        "{}\n... [truncated {} middle bytes] ...\n{}",
        &out[..head_end],
        omitted,
        &out[tail_start..]
    )
}

/// Build an on-device shell command that executes a pre-dexed compiler/signer JAR on Android's built-in ART.
/// Uses an isolated ANDROID_DATA cache inside `sdk_dir` so UID 2000 (shell) never hits `/data/dalvik-cache` EACCES.
pub fn build_art_java_cmd(sdk_dir: &str, dex_jar: &str, main_class: &str, args: &str) -> String {
    let cache_dir = format!("{}/.art-cache", sdk_dir.trim_end_matches('/'));
    let cache_q = shell_single_quote(&cache_dir);
    let jar_q = shell_single_quote(dex_jar);
    let cls_q = shell_single_quote(main_class);
    format!(
        "export ANDROID_DATA={cache_q}; \
         mkdir -p \"$ANDROID_DATA/dalvik-cache\" >/dev/null 2>&1 || true; \
         if [ -x /apex/com.android.art/bin/dalvikvm64 ]; then \
           /apex/com.android.art/bin/dalvikvm64 -Xmx512m -cp {jar_q} {cls_q} {args}; \
         elif [ -x /apex/com.android.art/bin/dalvikvm ]; then \
           /apex/com.android.art/bin/dalvikvm -Xmx512m -cp {jar_q} {cls_q} {args}; \
         elif [ -x /system/bin/dalvikvm64 ]; then \
           /system/bin/dalvikvm64 -Xmx512m -cp {jar_q} {cls_q} {args}; \
         elif [ -x /system/bin/dalvikvm ]; then \
           /system/bin/dalvikvm -Xmx512m -cp {jar_q} {cls_q} {args}; \
         elif [ -x /system/bin/app_process64 ]; then \
           CLASSPATH={jar_q} /system/bin/app_process64 /system/bin {cls_q} {args}; \
         else \
           CLASSPATH={jar_q} /system/bin/app_process /system/bin {cls_q} {args}; \
         fi"
    )
}

pub(super) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(super) fn java_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "")
}

/// Dispatch starter project generation across all supported templates (`app`, `lsposed`, `widget`, `micro_tool`).
pub fn render_project_for_template(
    template: &str,
    app_name: &str,
    package_name: &str,
    description: Option<&str>,
    target_packages: &[String],
    min_sdk: u32,
    target_sdk: u32,
) -> Result<Vec<(String, String)>> {
    let tpl = template.trim().to_ascii_lowercase();
    match tpl.as_str() {
        "" | "app" | "standard" => Ok(render_starter_project(
            app_name,
            package_name,
            min_sdk,
            target_sdk,
        )),
        "lsposed" | "xposed" => {
            let mut clean_targets = Vec::with_capacity(target_packages.len());
            for p in target_packages {
                let trimmed = p.trim();
                if !trimmed.is_empty() {
                    clean_targets.push(validate_package_name(trimmed)?);
                }
            }
            Ok(render_lsposed_starter_project(
                app_name,
                package_name,
                description,
                &clean_targets,
                min_sdk,
                target_sdk,
            ))
        }
        "widget" | "appwidget" => Ok(render_widget_starter_project(
            app_name,
            package_name,
            description,
            min_sdk,
            target_sdk,
        )),
        "micro_tool" | "micro-tool" | "microtool" => Ok(render_micro_tool_starter_project(
            app_name,
            package_name,
            description,
            min_sdk,
            target_sdk,
        )),
        other => Err(anyhow!(
            "unsupported project template '{}' (allowed: app, lsposed, widget, micro_tool)",
            other
        )),
    }
}

/// Extract `package="..."` and optional `android:minSdkVersion="..."` from an AndroidManifest.xml.
pub fn parse_manifest_meta(xml: &str) -> (Option<String>, Option<u32>) {
    let extract_attr = |attr: &str| -> Option<String> {
        let needle = format!("{}=\"", attr);
        let start = xml.find(&needle)? + needle.len();
        let end = xml[start..].find('"')?;
        Some(xml[start..start + end].trim().to_string())
    };
    let pkg = extract_attr("package").filter(|s| !s.is_empty());
    let min_sdk = extract_attr("android:minSdkVersion").and_then(|s| s.parse::<u32>().ok());
    (pkg, min_sdk)
}
