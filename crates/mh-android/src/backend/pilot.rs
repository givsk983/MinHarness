use super::shell::{clip_utf8_output, shell_single_quote};
use super::ShellDeviceBackend;
use crate::apps::AppEntry;
use crate::dev_builder::validate_package_name;
use crate::dex_analyzer::{analyze_apk_bytes, ApkAnalyzeRequest};
use crate::pilot::{
    build_cleanup_package_script, build_deploy_script_cmd, build_manage_scripts_script,
    build_pilot_status_script, build_read_pilot_logs_script, build_sync_rules_script,
    normalize_pilot_rule, validate_pilot_id, PilotPackageRules, PilotRule, PILOT_ROOT_DIR,
};
use anyhow::{anyhow, Context, Result};
use std::time::Duration;
use tokio::time::timeout;

impl ShellDeviceBackend {
    pub(super) async fn pilot_status_impl(&self) -> Result<serde_json::Value> {
        let script = build_pilot_status_script(self.dev_sdk_dir());
        let raw = self.exec_text_timeout(&script, true, 12).await?;

        let mut root_uid = String::new();
        let mut root_manager = "none".to_string();
        let mut zygisk_detected = false;
        let mut lsposed_installed = false;
        let mut lsposed_active = false;
        let mut minharness_module_seen = false;
        let mut sdk_ready = false;
        let mut sdk_dir = self.dev_sdk_dir().to_string();
        let mut foreground_package = String::new();

        #[derive(Default)]
        struct PkgHookSummary {
            rules_total: u32,
            rules_enabled: u32,
            scripts: Vec<serde_json::Value>,
        }
        let mut pkg_map: std::collections::BTreeMap<String, PkgHookSummary> =
            std::collections::BTreeMap::new();

        for line in raw.lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("root_uid=") {
                root_uid = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("root_manager=") {
                root_manager = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("zygisk_detected=") {
                zygisk_detected = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("lsposed_installed=") {
                lsposed_installed = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("lsposed_active=") {
                lsposed_active = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("minharness_module_seen=") {
                minharness_module_seen = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("sdk_ready=") {
                sdk_ready = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("sdk_dir=") {
                if !v.trim().is_empty() {
                    sdk_dir = v.trim().to_string();
                }
            } else if let Some(v) = t.strip_prefix("foreground_package=") {
                foreground_package = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("rule_pkg=") {
                let parts: Vec<&str> = v.splitn(3, '|').collect();
                if parts.len() == 3 {
                    let pkg = parts[0].trim().to_string();
                    let total = parts[1].trim().parse::<u32>().unwrap_or(0);
                    let enabled = parts[2].trim().parse::<u32>().unwrap_or(0);
                    if !pkg.is_empty() {
                        let entry = pkg_map.entry(pkg).or_default();
                        entry.rules_total = total;
                        entry.rules_enabled = enabled;
                    }
                }
            } else if let Some(v) = t.strip_prefix("script_entry=") {
                let parts: Vec<&str> = v.splitn(3, '|').collect();
                if parts.len() == 3 {
                    let pkg = parts[0].trim().to_string();
                    let sid = parts[1].trim().to_string();
                    let cls = parts[2].trim().to_string();
                    if !pkg.is_empty() && !sid.is_empty() {
                        let entry = pkg_map.entry(pkg).or_default();
                        entry.scripts.push(serde_json::json!({
                            "script_id": sid,
                            "class_name": cls,
                        }));
                    }
                }
            }
        }

        let configured_packages: Vec<serde_json::Value> = pkg_map
            .into_iter()
            .filter(|(_, info)| info.rules_total > 0 || !info.scripts.is_empty())
            .map(|(pkg, info)| {
                serde_json::json!({
                    "package_name": pkg,
                    "rules_total": info.rules_total,
                    "rules_enabled": info.rules_enabled,
                    "scripts": info.scripts,
                })
            })
            .collect();

        let installed_apps: Vec<serde_json::Value> =
            match timeout(Duration::from_secs(3), self.get_cached_apps(false)).await {
                Ok(Ok((pkgs, labeled))) => {
                    if !labeled.is_empty() {
                        let mut sorted: Vec<AppEntry> = labeled
                            .into_iter()
                            .filter(|a| a.package != "com.minharness.app")
                            .collect();
                        sorted.sort_by(|a, b| {
                            a.label
                                .to_lowercase()
                                .cmp(&b.label.to_lowercase())
                                .then_with(|| a.package.cmp(&b.package))
                        });
                        sorted.dedup_by(|a, b| a.package == b.package);
                        sorted
                            .into_iter()
                            .take(150)
                            .map(|a| {
                                serde_json::json!({
                                    "package": a.package,
                                    "label": a.label,
                                })
                            })
                            .collect()
                    } else {
                        let mut sorted: Vec<String> = pkgs
                            .into_iter()
                            .filter(|p| p != "com.minharness.app")
                            .collect();
                        sorted.sort();
                        sorted.dedup();
                        sorted
                            .into_iter()
                            .take(150)
                            .map(|p| {
                                serde_json::json!({
                                    "package": p,
                                    "label": p,
                                })
                            })
                            .collect()
                    }
                }
                _ => Vec::new(),
            };

        let root_ready = root_uid == "0";
        Ok(serde_json::json!({
            "ok": true,
            "root_ready": root_ready,
            "root_manager": root_manager,
            "zygisk_detected": zygisk_detected,
            "lsposed_installed": lsposed_installed,
            "lsposed_active": lsposed_active,
            "minharness_module_seen": minharness_module_seen,
            "sdk_ready": sdk_ready,
            "sdk_dir": sdk_dir,
            "foreground_package": foreground_package,
            "configured_packages": configured_packages,
            "installed_apps": installed_apps,
            "raw_report": clip_utf8_output(&raw, 4000),
        }))
    }

    pub(super) async fn pilot_analyze_apk_impl(&self, package_name: &str, req: &ApkAnalyzeRequest) -> Result<String> {
        let pkg = validate_package_name(package_name)?;
        let pm_out = self
            .exec_text_timeout(
                &format!("pm path {} 2>/dev/null | head -n 1 | cut -d: -f2", shell_single_quote(&pkg)),
                false,
                10,
            )
            .await?;
        let apk_path = pm_out.trim().to_string();
        if apk_path.is_empty() {
            return Err(anyhow!("package '{}' not found or has no APK path", pkg));
        }
        let apk_bytes = self.read_device_file(&apk_path).await?;
        let req_clone = req.clone();
        let report = tokio::task::spawn_blocking(move || analyze_apk_bytes(&apk_bytes, &req_clone))
            .await
            .map_err(|e| anyhow!("APK analyzer task failed: {}", e))??;
        Ok(clip_utf8_output(&report, 11000))
    }

    pub(super) async fn pilot_rules_manage_impl(
        &self,
        operation: &str,
        package_name: &str,
        rule_json: Option<&str>,
        rule_id: Option<&str>,
        enabled: Option<bool>,
        restart_target: bool,
    ) -> Result<serde_json::Value> {
        let pkg = validate_package_name(package_name)?;
        let op = operation.trim().to_ascii_lowercase();
        let canonical = format!("{}/rules/{}.json", PILOT_ROOT_DIR, pkg);
        let existing_raw = self
            .exec_text_timeout(
                &format!("cat {} 2>/dev/null || true", shell_single_quote(&canonical)),
                true,
                8,
            )
            .await
            .unwrap_or_default();

        let mut pkg_rules: PilotPackageRules = if existing_raw.trim().is_empty() {
            PilotPackageRules {
                package_name: pkg.clone(),
                rules: Vec::new(),
            }
        } else {
            serde_json::from_str(&existing_raw).unwrap_or_else(|_| PilotPackageRules {
                package_name: pkg.clone(),
                rules: Vec::new(),
            })
        };
        pkg_rules.package_name = pkg.clone();

        let mut sync_out = String::new();
        match op.as_str() {
            "list" => {}
            "upsert" => {
                let raw_rule = rule_json
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow!("pilot_rules(operation='upsert') requires 'rule_json'"))?;
                let parsed: PilotRule = serde_json::from_str(raw_rule)
                    .with_context(|| "invalid PilotRule JSON")?;
                let norm = normalize_pilot_rule(parsed)?;
                if let Some(pos) = pkg_rules.rules.iter().position(|r| r.id == norm.id) {
                    pkg_rules.rules[pos] = norm;
                } else {
                    pkg_rules.rules.push(norm);
                }
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            "toggle" => {
                let rid = validate_pilot_id(
                    rule_id.ok_or_else(|| anyhow!("toggle requires rule_id"))?,
                    "rule_id",
                )?;
                let target = pkg_rules
                    .rules
                    .iter_mut()
                    .find(|r| r.id == rid)
                    .ok_or_else(|| anyhow!("rule '{}' not found for {}", rid, pkg))?;
                target.enabled = enabled.unwrap_or(!target.enabled);
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            "delete" => {
                let rid = validate_pilot_id(
                    rule_id.ok_or_else(|| anyhow!("delete requires rule_id"))?,
                    "rule_id",
                )?;
                let before = pkg_rules.rules.len();
                pkg_rules.rules.retain(|r| r.id != rid);
                if pkg_rules.rules.len() == before {
                    return Err(anyhow!("rule '{}' not found for {}", rid, pkg));
                }
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            "clear" => {
                pkg_rules.rules.clear();
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            other => {
                return Err(anyhow!(
                    "unsupported pilot_rules operation '{}' (expected list, upsert, toggle, delete, or clear)",
                    other
                ));
            }
        }

        if restart_target && op != "list" {
            let pkg_q = shell_single_quote(&pkg);
            let _ = self
                .exec_text_timeout(
                    &format!(
                        "am force-stop {p} >/dev/null 2>&1 || true; sleep 0.3; monkey -p {p} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1 || true",
                        p = pkg_q
                    ),
                    true,
                    12,
                )
                .await;
        }

        Ok(serde_json::json!({
            "ok": true,
            "package_name": pkg,
            "operation": op,
            "rules": pkg_rules.rules,
            "sync_output": sync_out.trim(),
            "restarted": restart_target && op != "list"
        }))
    }

    pub(super) async fn pilot_deploy_script_impl(
        &self,
        package_name: &str,
        script_id: &str,
        class_name: Option<&str>,
        java_source: &str,
        restart_target: bool,
    ) -> Result<String> {
        let cls = class_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("com.minharness.pilot.PilotScript");
        let cmd = build_deploy_script_cmd(
            self.dev_sdk_dir(),
            package_name,
            script_id,
            cls,
            java_source,
        )?;
        let out = self
            .exec_text_timeout(&cmd, true, self.dev_build_timeout_secs())
            .await?;
        if restart_target {
            let pkg = validate_package_name(package_name)?;
            let pkg_q = shell_single_quote(&pkg);
            let _ = self
                .exec_text_timeout(
                    &format!(
                        "am force-stop {p} >/dev/null 2>&1 || true; sleep 0.3; monkey -p {p} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1 || true",
                        p = pkg_q
                    ),
                    true,
                    12,
                )
                .await;
        }
        Ok(clip_utf8_output(&out, 6000))
    }

    pub(super) async fn pilot_read_logs_impl(&self, package_name: &str, lines: u32) -> Result<String> {
        let script = build_read_pilot_logs_script(package_name, lines)?;
        let out = self.exec_text_timeout(&script, true, 12).await?;
        Ok(clip_utf8_output(&out, 8500))
    }

    pub(super) async fn pilot_scripts_manage_impl(
        &self,
        operation: &str,
        package_name: &str,
        script_id: Option<&str>,
        restart_target: bool,
    ) -> Result<serde_json::Value> {
        let pkg = validate_package_name(package_name)?;
        let op = operation.trim().to_ascii_lowercase();
        let script = build_manage_scripts_script(&op, &pkg, script_id)?;
        let out = self.exec_text_timeout(&script, true, 15).await?;

        let mut scripts = Vec::new();
        if op == "list" {
            for line in out.lines() {
                let t = line.trim();
                if let Some(v) = t.strip_prefix("script=") {
                    let parts: Vec<&str> = v.splitn(3, '|').collect();
                    if parts.len() == 3 {
                        scripts.push(serde_json::json!({
                            "script_id": parts[0].trim(),
                            "class_name": parts[1].trim(),
                            "synced": parts[2].trim() == "1",
                        }));
                    }
                }
            }
        }

        if restart_target && op != "list" {
            let pkg_q = shell_single_quote(&pkg);
            let _ = self
                .exec_text_timeout(
                    &format!(
                        "am force-stop {p} >/dev/null 2>&1 || true; sleep 0.3; monkey -p {p} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1 || true",
                        p = pkg_q
                    ),
                    true,
                    12,
                )
                .await;
        }

        Ok(serde_json::json!({
            "ok": true,
            "package_name": pkg,
            "operation": op,
            "scripts": scripts,
            "output": out.trim(),
            "restarted": restart_target && op != "list"
        }))
    }

    pub(super) async fn pilot_cleanup_package_impl(
        &self,
        package_name: &str,
        force_stop: bool,
    ) -> Result<serde_json::Value> {
        let pkg = validate_package_name(package_name)?;
        let script = build_cleanup_package_script(&pkg, force_stop)?;
        let out = self.exec_text_timeout(&script, true, 15).await?;
        Ok(serde_json::json!({
            "ok": true,
            "package_name": pkg,
            "force_stopped": force_stop,
            "output": out.trim(),
        }))
    }
}
