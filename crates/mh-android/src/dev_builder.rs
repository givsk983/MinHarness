use crate::backend::shell_single_quote;
use crate::geek::{crc32_ieee, shared_github_client, validate_github_repo};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio::io::AsyncWriteExt;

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
        return Err(anyhow!(
            "project_id must be 2..48 chars, got '{}'",
            trimmed
        ));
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
        if !first.is_ascii_alphabetic()
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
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
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.chars().any(|c| c == '\0' || c.is_control()) {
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

#[derive(Debug, Clone)]
struct ParsedZipEntry<'a> {
    name: String,
    version_made_by: u16,
    version_needed: u16,
    flags: u16,
    method: u16,
    mod_time: u16,
    mod_date: u16,
    crc32: u32,
    comp_size: u32,
    uncomp_size: u32,
    ext_attr: u32,
    payload: &'a [u8],
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16> {
    let slice = buf
        .get(off..off + 2)
        .ok_or_else(|| anyhow!("unexpected EOF reading u16 at offset {}", off))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| anyhow!("unexpected EOF reading u32 at offset {}", off))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn is_classes_dex_name(name: &str) -> bool {
    if name == "classes.dex" {
        return true;
    }
    if let Some(rest) = name.strip_prefix("classes").and_then(|s| s.strip_suffix(".dex")) {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// Pure-Rust APK ZIP merger + zipalign (4-byte alignment for stored entries, 16384-byte page alignment for `.so`).
/// Copies compressed payloads verbatim from `base_apk` (including Data-Descriptor bit-3 entries), strips any stale
/// `classes*.dex`, appends all provided `dex_entries` uncompressed & 4-byte aligned, and writes a clean EOCD.
pub fn merge_apk_with_dex_and_align(
    base_apk: &[u8],
    dex_entries: &[(String, Vec<u8>)],
) -> Result<Vec<u8>> {
    if base_apk.len() < 22 {
        return Err(anyhow!("base APK is too small ({} bytes)", base_apk.len()));
    }

    // Locate EOCD scanning backwards (max 65535 comment + 22 EOCD)
    let min_pos = base_apk.len().saturating_sub(22 + 65_535);
    let mut eocd_pos = None;
    let mut pos = base_apk.len() - 22;
    loop {
        if base_apk.get(pos..pos + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            let comment_len = read_u16_le(base_apk, pos + 20)? as usize;
            if pos + 22 + comment_len == base_apk.len() {
                eocd_pos = Some(pos);
                break;
            }
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    let eocd_pos = eocd_pos.ok_or_else(|| anyhow!("invalid base APK: EOCD signature not found"))?;
    let cd_count = read_u16_le(base_apk, eocd_pos + 10)? as usize;
    let cd_size = read_u32_le(base_apk, eocd_pos + 12)? as usize;
    let cd_offset = read_u32_le(base_apk, eocd_pos + 16)? as usize;

    if cd_offset.saturating_add(cd_size) > eocd_pos {
        return Err(anyhow!("invalid base APK: central directory exceeds EOCD"));
    }

    let mut kept_entries: Vec<ParsedZipEntry<'_>> = Vec::with_capacity(cd_count);
    let mut cursor = cd_offset;
    for _ in 0..cd_count {
        if base_apk.get(cursor..cursor + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return Err(anyhow!(
                "invalid base APK: bad central directory header at {}",
                cursor
            ));
        }
        let version_made_by = read_u16_le(base_apk, cursor + 4)?;
        let version_needed = read_u16_le(base_apk, cursor + 6)?;
        let flags = read_u16_le(base_apk, cursor + 8)?;
        let method = read_u16_le(base_apk, cursor + 10)?;
        let mod_time = read_u16_le(base_apk, cursor + 12)?;
        let mod_date = read_u16_le(base_apk, cursor + 14)?;
        let crc32 = read_u32_le(base_apk, cursor + 16)?;
        let comp_size = read_u32_le(base_apk, cursor + 20)?;
        let uncomp_size = read_u32_le(base_apk, cursor + 24)?;
        let name_len = read_u16_le(base_apk, cursor + 28)? as usize;
        let extra_len = read_u16_le(base_apk, cursor + 30)? as usize;
        let comment_len = read_u16_le(base_apk, cursor + 32)? as usize;
        let ext_attr = read_u32_le(base_apk, cursor + 38)?;
        let local_offset = read_u32_le(base_apk, cursor + 42)? as usize;

        let name_end = cursor + 46 + name_len;
        let name_bytes = base_apk
            .get(cursor + 46..name_end)
            .ok_or_else(|| anyhow!("central directory entry name out of bounds"))?;
        let name = String::from_utf8(name_bytes.to_vec())
            .context("base APK contains non-UTF-8 entry name")?;
        cursor = name_end + extra_len + comment_len;

        if is_classes_dex_name(&name) {
            continue;
        }

        if base_apk.get(local_offset..local_offset + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
            return Err(anyhow!(
                "invalid base APK: missing LFH at {} for '{}'",
                local_offset,
                name
            ));
        }
        let lfh_name_len = read_u16_le(base_apk, local_offset + 26)? as usize;
        let lfh_extra_len = read_u16_le(base_apk, local_offset + 28)? as usize;
        let data_start = local_offset + 30 + lfh_name_len + lfh_extra_len;
        let data_end = data_start
            .checked_add(comp_size as usize)
            .ok_or_else(|| anyhow!("entry payload size overflow for '{}'", name))?;
        if data_end > cd_offset {
            return Err(anyhow!(
                "entry '{}' payload ({}..{}) overlaps central directory ({})",
                name,
                data_start,
                data_end,
                cd_offset
            ));
        }

        kept_entries.push(ParsedZipEntry {
            name,
            version_made_by,
            version_needed,
            // Clear bit 3 (Data Descriptor) because we write true crc32/sizes into LFH directly.
            flags: flags & !0x0008,
            method,
            mod_time,
            mod_date,
            crc32,
            comp_size,
            uncomp_size,
            ext_attr,
            payload: &base_apk[data_start..data_end],
        });
    }

    let extra_bytes_est: usize = dex_entries.iter().map(|(_, b)| b.len() + 128).sum();
    let mut out = Vec::with_capacity(base_apk.len() + extra_bytes_est);
    let mut central = Vec::with_capacity((kept_entries.len() + dex_entries.len()) * 96);
    let mut total_count: u16 = 0;

    let write_entry = |out: &mut Vec<u8>,
                       central: &mut Vec<u8>,
                       total_count: &mut u16,
                       name: &str,
                       version_made_by: u16,
                       version_needed: u16,
                       flags: u16,
                       method: u16,
                       mod_time: u16,
                       mod_date: u16,
                       crc32: u32,
                       comp_size: u32,
                       uncomp_size: u32,
                       ext_attr: u32,
                       payload: &[u8]|
     -> Result<()> {
        let name_bytes = name.as_bytes();
        let name_len_u16 = u16::try_from(name_bytes.len())
            .map_err(|_| anyhow!("zip entry name too long: {}", name))?;
        let local_offset = u32::try_from(out.len())
            .map_err(|_| anyhow!("APK exceeds 4GB ZIP32 limit"))?;

        // Zipalign padding for uncompressed STORED entries (16384 for .so native libs, 4 otherwise).
        let pad: usize = if method == 0 && !payload.is_empty() {
            let align = if name.ends_with(".so") { 16384 } else { 4 };
            let data_pos = out.len() + 30 + name_bytes.len();
            (align - (data_pos % align)) % align
        } else {
            0
        };
        let pad_u16 = pad as u16;

        // Local File Header (30 + name_len + pad)
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&version_needed.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&mod_time.to_le_bytes());
        out.extend_from_slice(&mod_date.to_le_bytes());
        out.extend_from_slice(&crc32.to_le_bytes());
        out.extend_from_slice(&comp_size.to_le_bytes());
        out.extend_from_slice(&uncomp_size.to_le_bytes());
        out.extend_from_slice(&name_len_u16.to_le_bytes());
        out.extend_from_slice(&pad_u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        if pad > 0 {
            out.resize(out.len() + pad, 0u8);
        }
        out.extend_from_slice(payload);

        // Central Directory File Header (46 + name_len)
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&version_made_by.to_le_bytes());
        central.extend_from_slice(&version_needed.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&mod_time.to_le_bytes());
        central.extend_from_slice(&mod_date.to_le_bytes());
        central.extend_from_slice(&crc32.to_le_bytes());
        central.extend_from_slice(&comp_size.to_le_bytes());
        central.extend_from_slice(&uncomp_size.to_le_bytes());
        central.extend_from_slice(&name_len_u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&ext_attr.to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        *total_count = total_count
            .checked_add(1)
            .ok_or_else(|| anyhow!("APK exceeds 65535 ZIP entries"))?;
        Ok(())
    };

    for entry in kept_entries {
        write_entry(
            &mut out,
            &mut central,
            &mut total_count,
            &entry.name,
            entry.version_made_by,
            entry.version_needed,
            entry.flags,
            entry.method,
            entry.mod_time,
            entry.mod_date,
            entry.crc32,
            entry.comp_size,
            entry.uncomp_size,
            entry.ext_attr,
            entry.payload,
        )?;
    }

    for (dex_name, dex_bytes) in dex_entries {
        let size = u32::try_from(dex_bytes.len())
            .map_err(|_| anyhow!("DEX file '{}' exceeds 4GB", dex_name))?;
        let crc = crc32_ieee(dex_bytes);
        write_entry(
            &mut out,
            &mut central,
            &mut total_count,
            dex_name,
            0x0314,
            20,
            0x0800,
            0, // STORED (uncompressed, 4-byte aligned)
            0,
            0x597A,
            crc,
            size,
            size,
            0o100644 << 16,
            dex_bytes,
        )?;
    }

    let cd_off = u32::try_from(out.len()).map_err(|_| anyhow!("APK exceeds 4GB ZIP32 limit"))?;
    let cd_sz = u32::try_from(central.len()).map_err(|_| anyhow!("CD exceeds 4GB limit"))?;
    out.extend_from_slice(&central);

    // End of Central Directory Record (22 bytes)
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&total_count.to_le_bytes());
    out.extend_from_slice(&total_count.to_le_bytes());
    out.extend_from_slice(&cd_sz.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    Ok(out)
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

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn java_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "")
}

/// Generate a minimal, zero-dependency, pure-Android Java 8 starter project ready for `aapt2` + `ecj` + `d8`.
pub fn render_starter_project(
    app_name: &str,
    package_name: &str,
    min_sdk: u32,
    target_sdk: u32,
) -> Vec<(String, String)> {
    let pkg_path = package_name.replace('.', "/");
    let min_sdk = min_sdk.clamp(21, 37);
    let target_sdk = target_sdk.max(min_sdk).clamp(29, 37);
    let app_name_xml = xml_escape(app_name);
    let app_name_java = java_escape(app_name);

    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="1"
    android:versionName="1.0">

    <uses-sdk
        android:minSdkVersion="{min_sdk}"
        android:targetSdkVersion="{target_sdk}" />

    <application
        android:allowBackup="true"
        android:icon="@drawable/ic_launcher"
        android:label="@string/app_name"
        android:theme="@style/AppTheme">
        <activity
            android:name=".MainActivity"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#,
        pkg = package_name,
        min_sdk = min_sdk,
        target_sdk = target_sdk
    );

    let strings_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <string name="app_name">{}</string>
</resources>
"#,
        app_name_xml
    );

    let styles_xml = r##"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="AppTheme" parent="android:Theme.Material.Light.NoActionBar">
        <item name="android:statusBarColor">#F5F7FB</item>
        <item name="android:windowLightStatusBar">true</item>
    </style>
</resources>
"##
    .to_string();

    let ic_launcher = r##"<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <path
        android:fillColor="#1A73E8"
        android:pathData="M0,0h108v108h-108z" />
    <path
        android:fillColor="#FFFFFF"
        android:pathData="M54,26 L78,76 L66,76 L54,50 L42,76 L30,76 Z" />
</vector>
"##
    .to_string();

    let main_activity = format!(
        r##"package {pkg};

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.util.TypedValue;
import android.view.Gravity;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

public class MainActivity extends Activity {{
    private int clickCount = 0;

    private int dp(int v) {{
        return (int) TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }}

    private GradientDrawable roundedBox(int fillColor, int radiusDp) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(radiusDp));
        return d;
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(Color.parseColor("#F5F7FB"));
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(20), dp(40), dp(20), dp(24));
        scroll.addView(root);

        TextView title = new TextView(this);
        title.setText("{app_name}");
        title.setTextSize(26);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextColor(Color.parseColor("#111827"));
        root.addView(title);

        TextView subtitle = new TextView(this);
        subtitle.setText("Built natively on Android via MinHarness");
        subtitle.setTextSize(14);
        subtitle.setTextColor(Color.parseColor("#6B7280"));
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(6);
        subLp.bottomMargin = dp(20);
        root.addView(subtitle, subLp);

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundedBox(Color.WHITE, 16));
        card.setPadding(dp(20), dp(20), dp(20), dp(20));
        root.addView(card);

        TextView status = new TextView(this);
        status.setText("Tap count: 0");
        status.setTextSize(18);
        status.setTypeface(Typeface.DEFAULT_BOLD);
        status.setTextColor(Color.parseColor("#1F2937"));
        card.addView(status);

        Button btn = new Button(this);
        btn.setText("Tap Me");
        btn.setTextColor(Color.WHITE);
        btn.setAllCaps(false);
        btn.setGravity(Gravity.CENTER);
        btn.setBackground(roundedBox(Color.parseColor("#1A73E8"), 12));
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(48));
        btnLp.topMargin = dp(16);
        card.addView(btn, btnLp);

        btn.setOnClickListener(v -> {{
            clickCount++;
            status.setText("Tap count: " + clickCount);
        }});

        setContentView(scroll);
    }}
}}
"##,
        pkg = package_name,
        app_name = app_name_java
    );

    vec![
        ("AndroidManifest.xml".to_string(), manifest),
        ("res/values/strings.xml".to_string(), strings_xml),
        ("res/values/styles.xml".to_string(), styles_xml),
        ("res/drawable/ic_launcher.xml".to_string(), ic_launcher),
        (format!("src/{}/MainActivity.java", pkg_path), main_activity),
    ]
}

/// Generate a zero-Gradle LSPosed / Xposed module project ready for on-device `aapt2` + `ecj` + `d8`.
/// Uses `xposed-api-82.jar` as a `compileOnly` bootclasspath/d8 lib so Xposed classes are never bundled into classes.dex.
pub fn render_lsposed_starter_project(
    app_name: &str,
    package_name: &str,
    description: Option<&str>,
    target_packages: &[String],
    min_sdk: u32,
    target_sdk: u32,
) -> Vec<(String, String)> {
    let pkg_path = package_name.replace('.', "/");
    let min_sdk = min_sdk.clamp(21, 37);
    let target_sdk = target_sdk.max(min_sdk).clamp(29, 37);
    let app_name_xml = xml_escape(app_name);
    let app_name_java = java_escape(app_name);
    let desc_raw = description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Built natively on-device by MinHarness LSPosed Factory");
    let desc_xml = xml_escape(desc_raw);
    let desc_java = java_escape(desc_raw);

    let scope_meta = if target_packages.is_empty() {
        String::new()
    } else {
        "\n        <meta-data\n            android:name=\"xposedscope\"\n            android:resource=\"@array/xposed_scope\" />".to_string()
    };

    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="1"
    android:versionName="1.0">

    <uses-sdk
        android:minSdkVersion="{min_sdk}"
        android:targetSdkVersion="{target_sdk}" />

    <application
        android:allowBackup="true"
        android:icon="@drawable/ic_launcher"
        android:label="@string/app_name"
        android:theme="@style/AppTheme">
        <meta-data
            android:name="xposedmodule"
            android:value="true" />
        <meta-data
            android:name="xposeddescription"
            android:value="{desc_xml}" />
        <meta-data
            android:name="xposedminversion"
            android:value="82" />{scope_meta}
        <activity
            android:name=".MainActivity"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#,
        pkg = package_name,
        min_sdk = min_sdk,
        target_sdk = target_sdk,
        desc_xml = desc_xml,
        scope_meta = scope_meta
    );

    let strings_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <string name="app_name">{}</string>
</resources>
"#,
        app_name_xml
    );

    let styles_xml = r##"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="AppTheme" parent="android:Theme.Material.Light.NoActionBar">
        <item name="android:statusBarColor">#F5F7FB</item>
        <item name="android:windowLightStatusBar">true</item>
    </style>
</resources>
"##
    .to_string();

    let scope_items: String = target_packages
        .iter()
        .map(|p| format!("        <item>{}</item>", xml_escape(p.trim())))
        .collect::<Vec<_>>()
        .join("\n");
    let arrays_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <string-array name="xposed_scope">
{}
    </string-array>
</resources>
"#,
        scope_items
    );

    let ic_launcher = r##"<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <path
        android:fillColor="#6D28D9"
        android:pathData="M0,0h108v108h-108z" />
    <path
        android:fillColor="#FFFFFF"
        android:pathData="M34,30 L74,78 L62,78 L22,30 Z M62,30 L74,30 L34,78 L22,78 Z" />
</vector>
"##
    .to_string();

    let xposed_init = format!("{}.HookEntry\n", package_name);

    let primary_target = target_packages
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("com.android.settings");
    let scope_check = if target_packages.is_empty() {
        "if (lpparam == null || lpparam.packageName == null) return;".to_string()
    } else {
        let cond = target_packages
            .iter()
            .map(|p| format!("\"{}\".equals(lpparam.packageName)", java_escape(p.trim())))
            .collect::<Vec<_>>()
            .join(" || ");
        format!("if (lpparam == null || !({})) return;", cond)
    };
    let scope_display_str = if target_packages.is_empty() {
        "(any scoped app)".to_string()
    } else {
        target_packages.join(", ")
    };
    let scope_display_java = java_escape(&scope_display_str);

    let hook_entry = format!(
        r#"package {pkg};

import android.app.Activity;
import android.os.Bundle;
import de.robv.android.xposed.IXposedHookLoadPackage;
import de.robv.android.xposed.XC_MethodHook;
import de.robv.android.xposed.XposedBridge;
import de.robv.android.xposed.XposedHelpers;
import de.robv.android.xposed.callbacks.XC_LoadPackage;

public class HookEntry implements IXposedHookLoadPackage {{
    private static final String TAG = "[{app_name}] ";

    @Override
    public void handleLoadPackage(XC_LoadPackage.LoadPackageParam lpparam) throws Throwable {{
        {scope_check}
        XposedBridge.log(TAG + "Loaded into package: " + lpparam.packageName + " (process=" + lpparam.processName + ")");

        try {{
            XposedHelpers.findAndHookMethod(
                Activity.class,
                "onCreate",
                Bundle.class,
                new XC_MethodHook() {{
                    @Override
                    protected void afterHookedMethod(MethodHookParam param) {{
                        Activity act = (Activity) param.thisObject;
                        if (act != null) {{
                            XposedBridge.log(TAG + "Activity.onCreate -> " + act.getClass().getName());
                        }}
                    }}
                }}
            );
        }} catch (Throwable t) {{
            XposedBridge.log(TAG + "Hook error: " + t);
        }}
    }}
}}
"#,
        pkg = package_name,
        app_name = app_name_java,
        scope_check = scope_check
    );

    let main_activity = format!(
        r##"package {pkg};

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.util.TypedValue;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

public class MainActivity extends Activity {{
    private int dp(int v) {{
        return (int) TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }}

    private GradientDrawable cardBg(int fillColor, int radiusDp) {{
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(radiusDp));
        return d;
    }}

    @Override
    protected void onCreate(Bundle savedInstanceState) {{
        super.onCreate(savedInstanceState);

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(Color.parseColor("#0B0F17"));
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(20), dp(42), dp(20), dp(24));
        scroll.addView(root);

        TextView title = new TextView(this);
        title.setText("{app_name}");
        title.setTextSize(24);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextColor(Color.parseColor("#F8FAFC"));
        root.addView(title);

        TextView sub = new TextView(this);
        sub.setText("LSPosed Module · Built on-device by MinHarness");
        sub.setTextSize(13);
        sub.setTextColor(Color.parseColor("#A78BFA"));
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(6);
        subLp.bottomMargin = dp(18);
        root.addView(sub, subLp);

        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(cardBg(Color.parseColor("#141B2D"), 16));
        card.setPadding(dp(18), dp(18), dp(18), dp(18));
        root.addView(card);

        TextView info = new TextView(this);
        info.setText(
            "Description: {desc}\n\n" +
            "Package: {pkg}\n" +
            "Entry: {pkg}.HookEntry\n" +
            "Target Scope: {scope}\n" +
            "Primary Target: {primary}\n\n" +
            "How to activate:\n" +
            "1. Open LSPosed Manager -> Modules.\n" +
            "2. Enable this module and tick target app(s) in Scope.\n" +
            "3. Force-stop the target app and re-open it."
        );
        info.setTextSize(13.5f);
        info.setLineSpacing(0f, 1.35f);
        info.setTextColor(Color.parseColor("#E2E8F0"));
        card.addView(info);

        setContentView(scroll);
    }}
}}
"##,
        pkg = package_name,
        app_name = app_name_java,
        desc = desc_java,
        scope = scope_display_java,
        primary = java_escape(primary_target)
    );

    let mut files = vec![
        ("AndroidManifest.xml".to_string(), manifest),
        ("assets/xposed_init".to_string(), xposed_init),
        ("res/values/strings.xml".to_string(), strings_xml),
        ("res/values/styles.xml".to_string(), styles_xml),
        ("res/drawable/ic_launcher.xml".to_string(), ic_launcher),
        (format!("src/{}/HookEntry.java", pkg_path), hook_entry),
        (format!("src/{}/MainActivity.java", pkg_path), main_activity),
    ];
    if !target_packages.is_empty() {
        files.push(("res/values/arrays.xml".to_string(), arrays_xml));
    }
    files
}

pub struct StreamedReleaseAsset {
    pub repo: String,
    pub tag: String,
    pub asset_name: String,
    pub download_url: String,
    pub expected_sha256: Option<String>,
    pub bytes_written: usize,
}

#[derive(Deserialize)]
struct GhReleaseMeta {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GhReleaseAsset>,
}

#[derive(Deserialize)]
struct GhReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// Stream a GitHub release asset directly to `dest_file` on disk (up to `MAX_SDK_ARCHIVE_BYTES`)
/// without holding the full archive in memory.
pub async fn stream_download_github_release_to_file(
    repo: &str,
    asset_pattern: Option<&str>,
    github_proxy: Option<&str>,
    dest_file: &Path,
) -> Result<StreamedReleaseAsset> {
    let (owner, name) = validate_github_repo(repo)?;
    let slug = format!("{}/{}", owner, name);
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", slug);
    let http = shared_github_client()?;

    let mut api_req = http
        .get(&api_url)
        .header("Accept", "application/vnd.github+json");
    if let Ok(tok) = std::env::var("GITHUB_TOKEN") {
        if !tok.trim().is_empty() {
            api_req = api_req.bearer_auth(tok.trim());
        }
    }

    let resp = api_req
        .send()
        .await
        .with_context(|| format!("failed to query GitHub releases for {}", slug))?;
    if !resp.status().is_success() {
        return Err(anyhow!(
            "GitHub API returned HTTP {} for {}",
            resp.status().as_u16(),
            slug
        ));
    }

    let release: GhReleaseMeta = resp
        .json()
        .await
        .context("failed to decode GitHub release JSON")?;
    if release.assets.is_empty() {
        return Err(anyhow!(
            "release {} ({}) has no downloadable assets",
            slug,
            release.tag_name
        ));
    }

    let pat_lower = asset_pattern
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let chosen = if let Some(ref pat) = pat_lower {
        release
            .assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().contains(pat))
    } else {
        release
            .assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                (n.ends_with(".tar.gz") || n.ends_with(".tgz") || n.ends_with(".zip"))
                    && !n.contains("debug")
                    && !n.contains("source")
            })
            .or_else(|| release.assets.first())
    };

    let Some(asset) = chosen else {
        let avail: Vec<&str> = release.assets.iter().map(|a| a.name.as_str()).collect();
        return Err(anyhow!(
            "no asset matching {:?} in {} {}. Available: {}",
            asset_pattern,
            slug,
            release.tag_name,
            avail.join(", ")
        ));
    };

    if asset.size as usize > MAX_SDK_ARCHIVE_BYTES {
        return Err(anyhow!(
            "asset '{}' is {} bytes (>250MB safety cap)",
            asset.name,
            asset.size
        ));
    }

    let proxy_prefix = github_proxy
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            std::env::var("MH_GITHUB_PROXY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

    let effective_url = if let Some(prefix) = proxy_prefix {
        format!(
            "{}/{}",
            prefix.trim_end_matches('/'),
            asset.browser_download_url
        )
    } else {
        asset.browser_download_url.clone()
    };

    let mut dl = http
        .get(&effective_url)
        .send()
        .await
        .with_context(|| format!("failed to download {}", effective_url))?;
    if !dl.status().is_success() {
        return Err(anyhow!(
            "asset download failed with HTTP {} for {}",
            dl.status().as_u16(),
            asset.name
        ));
    }

    if let Some(parent) = dest_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::File::create(dest_file)
        .await
        .with_context(|| format!("failed to create {}", dest_file.display()))?;

    let mut bytes_written: usize = 0;
    while let Some(chunk) = dl
        .chunk()
        .await
        .context("failed while streaming SDK archive")?
    {
        bytes_written = bytes_written.saturating_add(chunk.len());
        if bytes_written > MAX_SDK_ARCHIVE_BYTES {
            drop(file);
            let _ = tokio::fs::remove_file(dest_file).await;
            return Err(anyhow!(
                "download exceeded 250MB safety cap for '{}'",
                asset.name
            ));
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;

    let expected_sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64);

    Ok(StreamedReleaseAsset {
        repo: slug,
        tag: release.tag_name,
        asset_name: asset.name.clone(),
        download_url: effective_url,
        expected_sha256,
        bytes_written,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geek::build_stored_zip;

    #[test]
    fn validates_project_ids_packages_and_paths() {
        assert_eq!(validate_project_id("pomodoro_v1").unwrap(), "pomodoro_v1");
        assert!(validate_project_id("-bad").is_err());
        assert!(validate_project_id("a").is_err());
        assert!(validate_project_id("../escape").is_err());
        assert!(validate_project_id("bad/name").is_err());

        assert_eq!(
            validate_package_name("com.example.pomodoro").unwrap(),
            "com.example.pomodoro"
        );
        assert!(validate_package_name("single").is_err());
        assert!(validate_package_name("com.1bad.app").is_err());
        assert!(validate_package_name("com..app").is_err());

        assert_eq!(
            sanitize_rel_path("./src/com/example/MainActivity.java").unwrap(),
            "src/com/example/MainActivity.java"
        );
        assert!(sanitize_rel_path("/etc/passwd").is_err());
        assert!(sanitize_rel_path("../../secret").is_err());
        assert!(sanitize_rel_path("").is_err());
    }

    #[test]
    fn clips_utf8_head_and_tail_safely() {
        let mut s = "编译开始：\n".to_string();
        for i in 0..200 {
            s.push_str(&format!("line {} 中文内容测试\n", i));
        }
        s.push_str("FATAL EXCEPTION: main\nNullPointerException at MainActivity.java:42");
        let clipped = clip_utf8_head_tail(&s, 60, 120);
        assert!(clipped.contains("编译开始"));
        assert!(clipped.contains("NullPointerException at MainActivity.java:42"));
        assert!(clipped.contains("truncated"));
    }

    #[test]
    fn renders_valid_starter_android_project() {
        let files = render_starter_project("My & Tool", "com.demo.tool", 29, 37);
        assert_eq!(files.len(), 5);
        let manifest = &files[0].1;
        assert!(manifest.contains("package=\"com.demo.tool\""));
        assert!(manifest.contains("android:minSdkVersion=\"29\""));
        assert!(manifest.contains("android:targetSdkVersion=\"37\""));
        let strings = &files[1].1;
        assert!(strings.contains("My &amp; Tool"));
        let activity = &files[4];
        assert_eq!(activity.0, "src/com/demo/tool/MainActivity.java");
        assert!(activity.1.contains("package com.demo.tool;"));
    }

    #[test]
    fn renders_valid_lsposed_module_project() {
        let files = render_lsposed_starter_project(
            "Clean Settings",
            "com.demo.lsp.settings",
            Some("Simplify UI"),
            &["com.android.settings".to_string()],
            29,
            37,
        );
        let manifest = files
            .iter()
            .find(|(p, _)| p == "AndroidManifest.xml")
            .map(|(_, c)| c.as_str())
            .unwrap();
        assert!(manifest.contains("android:targetSdkVersion=\"37\""));
        assert!(manifest.contains("xposedmodule"));
        assert!(manifest.contains("xposedminversion"));
        assert!(manifest.contains("xposedscope"));

        let xposed_init = files
            .iter()
            .find(|(p, _)| p == "assets/xposed_init")
            .map(|(_, c)| c.as_str())
            .unwrap();
        assert_eq!(xposed_init.trim(), "com.demo.lsp.settings.HookEntry");

        let hook_entry = files
            .iter()
            .find(|(p, _)| p == "src/com/demo/lsp/settings/HookEntry.java")
            .map(|(_, c)| c.as_str())
            .unwrap();
        assert!(hook_entry.contains("IXposedHookLoadPackage"));
        assert!(hook_entry.contains("com.android.settings"));

        let arrays = files
            .iter()
            .find(|(p, _)| p == "res/values/arrays.xml")
            .map(|(_, c)| c.as_str())
            .unwrap();
        assert!(arrays.contains("<item>com.android.settings</item>"));
    }

    #[test]
    fn merges_apk_zip_preserves_deflate_handles_data_descriptor_and_aligns_4b_16kb() {
        // Construct a synthetic base APK with:
        // 1) resources.arsc (STORED, method=0)
        // 2) AndroidManifest.xml (DEFLATE payload bytes, bit 3 Data Descriptor flag set)
        // 3) lib/arm64-v8a/libnative.so (STORED, method=0 -> must align 16384)
        // 4) stale classes.dex (must be replaced)
        let arsc_data = b"ARSC_PAYLOAD_12345".to_vec();
        let manifest_fake_deflate = vec![0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01];
        let so_data = vec![0x7f, b'E', b'L', b'F', 1, 2, 3, 4];
        let stale_dex = b"STALE_DEX".to_vec();

        let base = build_stored_zip(&[
            ("resources.arsc".to_string(), arsc_data.clone()),
            ("lib/arm64-v8a/libnative.so".to_string(), so_data.clone()),
            ("classes.dex".to_string(), stale_dex),
        ]);

        // Also build a zip with a Data-Descriptor entry (bit 3 = 0x0008, method = 8) from scratch
        // to test bit-3 handling and LFH/CD parsing thoroughly.
        let mut custom = Vec::new();
        let mut cd = Vec::new();
        let mut count: u16 = 0;

        let mut push_raw = |name: &str, method: u16, flags: u16, payload: &[u8], dd: bool| {
            let off = custom.len() as u32;
            let nb = name.as_bytes();
            let crc = crc32_ieee(payload);
            let sz = payload.len() as u32;
            custom.extend_from_slice(&0x04034b50u32.to_le_bytes());
            custom.extend_from_slice(&20u16.to_le_bytes());
            custom.extend_from_slice(&flags.to_le_bytes());
            custom.extend_from_slice(&method.to_le_bytes());
            custom.extend_from_slice(&0u16.to_le_bytes());
            custom.extend_from_slice(&0x597Au16.to_le_bytes());
            // When dd=true, LFH carries 0s while CD carries true crc/sizes
            custom.extend_from_slice(&(if dd { 0 } else { crc }).to_le_bytes());
            custom.extend_from_slice(&(if dd { 0 } else { sz }).to_le_bytes());
            custom.extend_from_slice(&(if dd { 0 } else { sz }).to_le_bytes());
            custom.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            custom.extend_from_slice(&0u16.to_le_bytes());
            custom.extend_from_slice(nb);
            custom.extend_from_slice(payload);
            if dd {
                custom.extend_from_slice(&0x08074b50u32.to_le_bytes());
                custom.extend_from_slice(&crc.to_le_bytes());
                custom.extend_from_slice(&sz.to_le_bytes());
                custom.extend_from_slice(&sz.to_le_bytes());
            }

            cd.extend_from_slice(&0x02014b50u32.to_le_bytes());
            cd.extend_from_slice(&0x0314u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&flags.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0x597Au16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&sz.to_le_bytes());
            cd.extend_from_slice(&sz.to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
            cd.extend_from_slice(&off.to_le_bytes());
            cd.extend_from_slice(nb);
            count += 1;
        };

        push_raw("resources.arsc", 0, 0x0800, &arsc_data, false);
        push_raw("AndroidManifest.xml", 8, 0x0808, &manifest_fake_deflate, true);
        push_raw("lib/arm64-v8a/libnative.so", 0, 0x0800, &so_data, false);
        push_raw("classes.dex", 0, 0x0800, b"OLD_DEX", false);
        push_raw("classes2.dex", 0, 0x0800, b"OLD_DEX2", false);

        let cd_off = custom.len() as u32;
        let cd_sz = cd.len() as u32;
        custom.extend_from_slice(&cd);
        custom.extend_from_slice(&0x06054b50u32.to_le_bytes());
        custom.extend_from_slice(&0u16.to_le_bytes());
        custom.extend_from_slice(&0u16.to_le_bytes());
        custom.extend_from_slice(&count.to_le_bytes());
        custom.extend_from_slice(&count.to_le_bytes());
        custom.extend_from_slice(&cd_sz.to_le_bytes());
        custom.extend_from_slice(&cd_off.to_le_bytes());
        custom.extend_from_slice(&0u16.to_le_bytes());

        let new_dex = b"dex\n039\0FRESH_DEX_BYTES".to_vec();
        let merged = merge_apk_with_dex_and_align(
            &custom,
            &[("classes.dex".to_string(), new_dex.clone())],
        )
        .unwrap();

        // Sanity: also verify `base` parses cleanly
        let merged_base = merge_apk_with_dex_and_align(
            &base,
            &[("classes.dex".to_string(), new_dex.clone())],
        )
        .unwrap();
        assert!(!merged_base.is_empty());
        let _ = base.len();

        // Inspect merged EOCD and verify alignment of every STORED entry
        let eocd_off = merged.len() - 22;
        assert_eq!(&merged[eocd_off..eocd_off + 4], &[0x50, 0x4b, 0x05, 0x06]);
        let out_count = read_u16_le(&merged, eocd_off + 10).unwrap();
        assert_eq!(out_count, 4); // resources.arsc, AndroidManifest.xml, libnative.so, classes.dex

        let mut c = read_u32_le(&merged, eocd_off + 16).unwrap() as usize;
        let mut seen = Vec::new();
        for _ in 0..out_count {
            assert_eq!(&merged[c..c + 4], &[0x50, 0x4b, 0x01, 0x02]);
            let flags = read_u16_le(&merged, c + 8).unwrap();
            let method = read_u16_le(&merged, c + 10).unwrap();
            let comp_sz = read_u32_le(&merged, c + 20).unwrap() as usize;
            let nl = read_u16_le(&merged, c + 28).unwrap() as usize;
            let el = read_u16_le(&merged, c + 30).unwrap() as usize;
            let cl = read_u16_le(&merged, c + 32).unwrap() as usize;
            let lfh_off = read_u32_le(&merged, c + 42).unwrap() as usize;
            let name = std::str::from_utf8(&merged[c + 46..c + 46 + nl]).unwrap().to_string();
            c += 46 + nl + el + cl;

            assert_eq!(flags & 0x0008, 0, "bit 3 should be cleared for {}", name);
            let lfh_nl = read_u16_le(&merged, lfh_off + 26).unwrap() as usize;
            let lfh_el = read_u16_le(&merged, lfh_off + 28).unwrap() as usize;
            let data_off = lfh_off + 30 + lfh_nl + lfh_el;
            let payload = &merged[data_off..data_off + comp_sz];

            if method == 0 {
                let align = if name.ends_with(".so") { 16384 } else { 4 };
                assert_eq!(data_off % align, 0, "{} not aligned to {}", name, align);
            }
            if name == "classes.dex" {
                assert_eq!(payload, new_dex.as_slice());
            } else if name == "AndroidManifest.xml" {
                assert_eq!(payload, manifest_fake_deflate.as_slice());
            } else if name == "resources.arsc" {
                assert_eq!(payload, arsc_data.as_slice());
            } else if name == "lib/arm64-v8a/libnative.so" {
                assert_eq!(payload, so_data.as_slice());
            }
            seen.push(name);
        }
        assert_eq!(
            seen,
            vec![
                "resources.arsc",
                "AndroidManifest.xml",
                "lib/arm64-v8a/libnative.so",
                "classes.dex"
            ]
        );
    }

    #[test]
    fn merges_real_aapt2_base_apk_when_present() {
        let base_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../android-app/build/base.apk");
        let dex_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../android-app/build/dex/classes.dex");
        if !base_path.exists() || !dex_path.exists() {
            return;
        }
        let base = std::fs::read(&base_path).unwrap();
        let dex = std::fs::read(&dex_path).unwrap();
        let merged = merge_apk_with_dex_and_align(&base, &[("classes.dex".to_string(), dex)]).unwrap();
        assert!(merged.len() > base.len());
        if let Ok(out_path) = std::env::var("MH_REAL_APK_OUT") {
            std::fs::write(out_path, &merged).unwrap();
        }
    }
}
