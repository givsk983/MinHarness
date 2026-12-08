use super::shell::{clip_utf8_output, resolve_target_point, shell_single_quote};
use super::{DeviceBackend, ShellDeviceBackend};
use crate::apps::resolve_package_with_labels;
use crate::dex_analyzer::ApkAnalyzeRequest;
use crate::geek::{build_ksu_module_command, build_ksu_module_zip_from_spec, build_probe_script, fetch_github_release_asset, sanitize_dest_dir, sanitize_output_zip_path, validate_module_id, KsuModuleSpec};
use crate::types::{DisplayTarget, GuiAction, UiSnapshot};
use anyhow::{anyhow, Result};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::time::sleep;

impl ShellDeviceBackend {
    pub(super) async fn execute_action_impl(&self, action: &GuiAction, snap: &UiSnapshot) -> Result<String> {
        let target = DisplayTarget::from_display_id(self.active_display_id.load(Ordering::Relaxed));
        self.execute_action_on_impl(target, action, snap).await
    }

    pub(super) async fn execute_action_on_impl(
        &self,
        target: DisplayTarget,
        action: &GuiAction,
        snap: &UiSnapshot,
    ) -> Result<String> {
        let disp_id = target.display_id();
        let inp = Self::input_prefix_for(disp_id);
        match action {
            GuiAction::LaunchApp { query } => {
                let (installed, labeled) = self.get_cached_apps(false).await?;
                let resolved = resolve_package_with_labels(query, &labeled, &installed);
                let (pkg, act) = match resolved {
                    Some(pair) => pair,
                    None => {
                        // Cache miss: refresh installed packages once (handles newly installed apps)
                        let (fresh_pkgs, fresh_labeled) = self.get_cached_apps(true).await?;
                        resolve_package_with_labels(query, &fresh_labeled, &fresh_pkgs)
                            .ok_or_else(|| {
                                anyhow!("could not find installed app matching '{}'", query)
                            })?
                    }
                };
                if disp_id > 0 {
                    let main_fg = self
                        .foreground_package_on_impl(DisplayTarget::Main)
                        .await
                        .ok()
                        .flatten();
                    check_vdisplay_foreground_collision(disp_id, &pkg, main_fg.as_deref())?;
                }
                self.launch_package(disp_id, &pkg, act.as_deref()).await?;
                Ok(format!(
                    "launched app {} (query: '{}', display={})",
                    pkg,
                    query,
                    if disp_id > 0 {
                        format!(" #{}", disp_id)
                    } else {
                        " main".to_string()
                    }
                ))
            }
            GuiAction::OpenUri { uri } => {
                let disp_flag = if disp_id > 0 {
                    format!("--display {} ", disp_id)
                } else {
                    String::new()
                };
                let cmd = format!(
                    "am start {}-a android.intent.action.VIEW -d {}",
                    disp_flag,
                    shell_single_quote(uri)
                );
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("opened URI {}", uri))
            }
            GuiAction::Tap { element_id, x, y } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let cmd = format!("{} tap {} {}", inp, px, py);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("tapped ({}, {}) {}", px, py, desc))
            }
            GuiAction::DoubleTap { element_id, x, y } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let cmd = format!(
                    "{inp} tap {x} {y} && sleep 0.08 && {inp} tap {x} {y}",
                    inp = inp,
                    x = px,
                    y = py
                );
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("double-tapped ({}, {}) {}", px, py, desc))
            }
            GuiAction::LongPress {
                element_id,
                x,
                y,
                duration_ms,
            } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let dur = duration_ms.unwrap_or(700).clamp(300, 3000);
                let cmd = format!("{} swipe {} {} {} {} {}", inp, px, py, px, py, dur);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("long-pressed ({}, {}) for {}ms {}", px, py, dur, desc))
            }
            GuiAction::Swipe {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                let (px1, py1) = snap.norm_to_pixel(*x1, *y1);
                let (px2, py2) = snap.norm_to_pixel(*x2, *y2);
                let dur = duration_ms.unwrap_or(320).clamp(80, 2500);
                let cmd = format!("{} swipe {} {} {} {} {}", inp, px1, py1, px2, py2, dur);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!(
                    "swiped ({},{}) -> ({},{}) in {}ms",
                    px1, py1, px2, py2, dur
                ))
            }
            GuiAction::ScrollElement {
                element_id,
                direction,
                amount,
            } => {
                let (l, t, r, b) = if let Some(id) = element_id {
                    let node = snap.find_node(*id).ok_or_else(|| {
                        anyhow!("scroll element_id [{}] not found in current UI snapshot", id)
                    })?;
                    (node.bounds.left, node.bounds.top, node.bounds.right, node.bounds.bottom)
                } else {
                    (0, 0, snap.screen.width as i32, snap.screen.height as i32)
                };
                let w = (r - l).max(100);
                let h = (b - t).max(100);
                let cx = l + w / 2;
                let cy = t + h / 2;
                let frac = amount.unwrap_or(0.6).clamp(0.2, 0.85) as f64;
                let dx = ((w as f64) * frac / 2.0) as i32;
                let dy = ((h as f64) * frac / 2.0) as i32;
                let dir = direction.trim().to_ascii_lowercase();
                let (x1, y1, x2, y2) = match dir.as_str() {
                    "down" => (cx, cy + dy, cx, cy - dy), // reveal content below
                    "up" => (cx, cy - dy, cx, cy + dy),   // reveal content above
                    "right" => (cx + dx, cy, cx - dx, cy), // reveal content to right
                    "left" => (cx - dx, cy, cx + dx, cy),  // reveal content to left
                    other => return Err(anyhow!("invalid scroll direction '{}'", other)),
                };
                let cmd = format!("{} swipe {} {} {} {} 320", inp, x1, y1, x2, y2);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!(
                    "scrolled {} ({},{}) -> ({},{})",
                    dir, x1, y1, x2, y2
                ))
            }
            GuiAction::TypeText {
                text,
                clear_first,
                press_enter,
            } => self.type_text_impl(disp_id, text, *clear_first, *press_enter).await,
            GuiAction::PressKey { key } => {
                let cmd = format!("{} keyevent {}", inp, key.keycode());
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("pressed {:?}", key))
            }
            GuiAction::WakeScreen => {
                self.exec_text("input keyevent KEYCODE_WAKEUP", false).await?;
                sleep(Duration::from_millis(250)).await;
                Ok("sent KEYCODE_WAKEUP to wake display".to_string())
            }
            GuiAction::InspectVisual { reason } => Ok(format!(
                "visual inspection requested ({}); attaching current screenshot",
                reason
            )),
            GuiAction::ReadNotifications { limit } => {
                let lim = limit.unwrap_or(10).clamp(1, 30);
                let script = format!(
                    r#"dumpsys notification --noredact 2>/dev/null | grep -E "NotificationRecord\(|android\.title=|android\.text=|android\.subText=" | head -n {}"#,
                    lim * 4
                );
                let out = self.run_shell(&script, true).await?;
                if out.trim().is_empty() {
                    Ok("No active notifications found.".to_string())
                } else {
                    Ok(clip_utf8_output(&out, 4500))
                }
            }
            GuiAction::Clipboard { operation, text } => {
                let _clip_guard = self.clipboard_lock.lock().await;
                match operation.trim().to_ascii_lowercase().as_str() {
                    "get" => {
                        let content = self.read_clipboard_impl().await?;
                        Ok(if content.is_empty() {
                            "(clipboard is empty)".to_string()
                        } else {
                            clip_utf8_output(&content, 2000)
                        })
                    }
                    "set" => {
                        let t = text
                            .as_deref()
                            .ok_or_else(|| anyhow!("clipboard set requires 'text'"))?;
                        self.write_clipboard_impl(t).await?;
                        Ok(format!("wrote {} chars to clipboard", t.chars().count()))
                    }
                    other => Err(anyhow!(
                        "unsupported clipboard operation '{}' (expected 'get' or 'set')",
                        other
                    )),
                }
            }
            GuiAction::Wait { seconds } => {
                let clamped = seconds.clamp(0.2, 15.0);
                sleep(Duration::from_secs_f32(clamped)).await;
                Ok(format!("waited {:.1}s", clamped))
            }
            GuiAction::Shell {
                command,
                as_root,
                ..
            } => {
                let out = self.exec_text_timeout(command, *as_root, 60).await?;
                Ok(clip_utf8_output(&out, 6000))
            }
            GuiAction::ProbeSystem { scope } => {
                let script = build_probe_script(scope);
                let out = self.exec_text_timeout(&script, true, 30).await?;
                Ok(clip_utf8_output(&out, 9500))
            }
            GuiAction::CreateKsuModule {
                id,
                name,
                version,
                version_code,
                author,
                description,
                service_sh,
                post_fs_data_sh,
                action_sh,
                sepolicy_rule,
                system_prop,
                output_path,
            } => {
                let clean_id = validate_module_id(id)?;
                let dest = sanitize_output_zip_path(output_path.as_deref(), &clean_id)?;
                let zip_bytes = build_ksu_module_zip_from_spec(&KsuModuleSpec {
                    id: &clean_id,
                    name,
                    version,
                    version_code: version_code.unwrap_or(1),
                    author: author.as_deref().unwrap_or("MinHarness"),
                    description,
                    service_sh: service_sh.as_deref(),
                    post_fs_data_sh: post_fs_data_sh.as_deref(),
                    action_sh: action_sh.as_deref(),
                    sepolicy_rule: sepolicy_rule.as_deref(),
                    system_prop: system_prop.as_deref(),
                })?;
                let sha = self.write_device_file(&dest, &zip_bytes).await?;
                Ok(format!(
                    "Created flashable KernelSU/Magisk module ZIP:\n- id: {}\n- name: {} ({})\n- path: {}\n- size: {} bytes\n- sha256: {}\nYou can ask the user to inspect it or call ksu_module(operation=\"install\", target=\"{}\") for human-approved flashing.",
                    clean_id,
                    name,
                    version,
                    dest,
                    zip_bytes.len(),
                    if sha.is_empty() { "(unavailable)" } else { &sha },
                    dest
                ))
            }
            GuiAction::KsuModule { operation, target } => {
                let cmd = build_ksu_module_command(operation, target.as_deref())?;
                let out = self.exec_text_timeout(&cmd, true, 60).await?;
                Ok(if out.trim().is_empty() {
                    format!("ksud module {} completed successfully.", operation)
                } else {
                    out
                })
            }
            GuiAction::DownloadGithubRelease {
                repo,
                asset_pattern,
                dest_dir,
            } => {
                let dir = sanitize_dest_dir(dest_dir.as_deref())?;
                let proxy = self.github_proxy.read().await.clone();
                let dl =
                    fetch_github_release_asset(repo, asset_pattern.as_deref(), proxy.as_deref())
                        .await?;
                let safe_name = dl
                    .asset_name
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>();
                let dest_path = format!("{}/{}", dir, safe_name);
                let sha = self.write_device_file(&dest_path, &dl.bytes).await?;

                let verify_note = match (&dl.expected_sha256, sha.is_empty()) {
                    (Some(expected), false) if expected == &sha => "VERIFIED against GitHub digest",
                    (Some(expected), false) => {
                        let _ = self
                            .exec_text(&format!("rm -f {}", shell_single_quote(&dest_path)), true)
                            .await;
                        return Err(anyhow!(
                            "SHA-256 mismatch for {}: expected {}, got {} (deleted corrupted file)",
                            dl.asset_name,
                            expected,
                            sha
                        ));
                    }
                    _ => "computed locally (no upstream GitHub digest provided)",
                };

                Ok(format!(
                    "Downloaded GitHub release asset:\n- repo: {} ({})\n- asset: {}\n- url: {}\n- saved_path: {}\n- size: {} bytes\n- sha256: {} ({})",
                    dl.repo,
                    dl.tag,
                    dl.asset_name,
                    dl.download_url,
                    dest_path,
                    dl.bytes.len(),
                    if sha.is_empty() { "(unavailable)" } else { &sha },
                    verify_note
                ))
            }
            GuiAction::ListSkills { .. }
            | GuiAction::LoadSkill { .. }
            | GuiAction::SaveSkill { .. }
            | GuiAction::RecordSkillLesson { .. }
            | GuiAction::ReadSpilledOutput { .. }
            | GuiAction::MemorySave { .. }
            | GuiAction::MemorySearch { .. }
            | GuiAction::MemoryDelete { .. }
            | GuiAction::MemoryConsolidate { .. }
            | GuiAction::UpdateTodo { .. }
            | GuiAction::JobStart { .. }
            | GuiAction::JobStatus { .. }
            | GuiAction::JobCancel { .. }
            | GuiAction::DelegateSubagent { .. }
            | GuiAction::McpListTools { .. }
            | GuiAction::McpCallTool { .. }
            | GuiAction::SshListHosts { .. }
            | GuiAction::SshExec { .. } => {
                Ok("core harness actions are handled by mh-core AgentRunner".to_string())
            }
            GuiAction::DevSdkStatus => {
                let st = self.probe_dev_sdk_status().await?;
                let comps: Vec<String> = st
                    .components
                    .iter()
                    .map(|c| {
                        format!(
                            "  - {}: {} ({} bytes)",
                            c.name,
                            if c.present { "OK" } else { "MISSING" },
                            c.size_bytes
                        )
                    })
                    .collect();
                Ok(format!(
                    "Dev SDK Status:\n- sdk_dir: {}\n- projects_dir: {}\n- ready: {}\n- xposed_ready: {}\n- art_runtime: {}\n- components:\n{}\n- missing: {}\n- projects: {}",
                    st.sdk_dir,
                    st.projects_dir,
                    st.ready,
                    st.xposed_ready,
                    st.art_runtime.as_deref().unwrap_or("none"),
                    comps.join("\n"),
                    if st.missing.is_empty() {
                        "none".to_string()
                    } else {
                        st.missing.join(", ")
                    },
                    if st.projects.is_empty() {
                        "(none)".to_string()
                    } else {
                        st.projects.join(", ")
                    }
                ))
            }
            GuiAction::DevInstallSdk {
                repo,
                asset_pattern,
                local_archive,
            } => {
                self.dev_install_sdk(
                    repo.as_deref(),
                    asset_pattern.as_deref(),
                    local_archive.as_deref(),
                )
                .await
            }
            GuiAction::DevInitProject {
                project_id,
                app_name,
                package_name,
                min_sdk,
                target_sdk,
                template,
                target_packages,
                description,
            } => {
                self.dev_init_project(
                    project_id,
                    app_name,
                    package_name,
                    *min_sdk,
                    *target_sdk,
                    template.as_deref(),
                    target_packages,
                    description.as_deref(),
                )
                .await
            }
            GuiAction::DevListFiles {
                project_id,
                include_build,
            } => self.dev_list_files(project_id.as_deref(), *include_build).await,
            GuiAction::DevReadFile {
                project_id,
                path,
                start_line,
                end_line,
            } => {
                self.dev_read_file(project_id, path, *start_line, *end_line)
                    .await
            }
            GuiAction::DevWriteFile {
                project_id,
                path,
                content,
            } => self.dev_write_file(project_id, path, content).await,
            GuiAction::DevEditFile {
                project_id,
                path,
                old_text,
                new_text,
                replace_all,
            } => {
                self.dev_edit_file(project_id, path, old_text, new_text, *replace_all)
                    .await
            }
            GuiAction::DevBuildApk {
                project_id,
                install,
                clean,
            } => self.dev_build_apk(project_id, *install, *clean).await,
            GuiAction::DevReadLogcat {
                package_name,
                tag,
                errors_only,
                lines,
            } => {
                self.dev_read_logcat(
                    package_name.as_deref(),
                    tag.as_deref(),
                    *errors_only,
                    *lines,
                )
                .await
            }
            GuiAction::DevInspectApp { package_name, mode } => {
                self.dev_inspect_app(package_name.as_deref(), mode.as_deref())
                    .await
            }
            GuiAction::VirtualDisplay {
                operation,
                width,
                height,
                dpi,
            } => {
                let v = self
                    .virtual_display_control_impl(operation, *width, *height, *dpi)
                    .await?;
                Ok(serde_json::to_string_pretty(&v)?)
            }
            GuiAction::ProbeForensics {
                focus,
                package_name,
                sample_secs,
            } => {
                self.run_forensics_impl(focus, package_name.as_deref(), sample_secs.unwrap_or(3))
                    .await
            }
            GuiAction::KvmStatus => {
                let st = self.kvm_status().await?;
                Ok(serde_json::to_string_pretty(&st)?)
            }
            GuiAction::KvmUsbGadget {
                profile,
                keep_adb,
                mouse_mode,
                iso_path,
                cdrom,
                read_only,
            } => {
                self.kvm_control_gadget(
                    profile,
                    *keep_adb,
                    mouse_mode.as_deref(),
                    iso_path.as_deref(),
                    *cdrom,
                    *read_only,
                )
                .await
            }
            GuiAction::KvmIso {
                operation,
                path,
                cdrom,
                read_only,
                size_mb,
            } => {
                self.kvm_control_iso(operation, path.as_deref(), *cdrom, *read_only, *size_mb)
                    .await
            }
            GuiAction::KvmCaptureCamera { lens, quality, .. } => {
                let (bytes, mime, w, h) = self
                    .capture_camera_frame(lens, quality.unwrap_or(82))
                    .await?;
                Ok(format!(
                    "captured camera frame ({}x{}, {} bytes, {})",
                    w,
                    h,
                    bytes.len(),
                    mime
                ))
            }
            GuiAction::KvmHidKey { .. }
            | GuiAction::KvmHidType { .. }
            | GuiAction::KvmHidMouse { .. } => self.kvm_send_hid(action).await,
            GuiAction::PilotStatus => {
                let st = self.pilot_status().await?;
                Ok(serde_json::to_string_pretty(&st)?)
            }
            GuiAction::PilotAnalyzeApk {
                package_name,
                mode,
                query,
                class_name,
                method_name,
                limit,
            } => {
                self.pilot_analyze_apk(
                    package_name,
                    &ApkAnalyzeRequest {
                        mode: mode.clone(),
                        query: query.clone(),
                        class_name: class_name.clone(),
                        method_name: method_name.clone(),
                        limit: limit.unwrap_or(30),
                    },
                )
                .await
            }
            GuiAction::PilotRules {
                operation,
                package_name,
                rule_json,
                rule_id,
                enabled,
                restart_target,
            } => {
                let res = self
                    .pilot_rules_manage(
                        operation,
                        package_name,
                        rule_json.as_deref(),
                        rule_id.as_deref(),
                        *enabled,
                        *restart_target,
                    )
                    .await?;
                Ok(serde_json::to_string_pretty(&res)?)
            }
            GuiAction::PilotScripts {
                operation,
                package_name,
                script_id,
                restart_target,
            } => {
                let res = self
                    .pilot_scripts_manage(
                        operation,
                        package_name,
                        script_id.as_deref(),
                        *restart_target,
                    )
                    .await?;
                Ok(serde_json::to_string_pretty(&res)?)
            }
            GuiAction::PilotDeployScript {
                package_name,
                script_id,
                class_name,
                java_source,
                restart_target,
            } => {
                self.pilot_deploy_script(
                    package_name,
                    script_id,
                    class_name.as_deref(),
                    java_source,
                    *restart_target,
                )
                .await
            }
            GuiAction::PilotReadLogs {
                package_name,
                lines,
            } => {
                self.pilot_read_logs(package_name, lines.unwrap_or(100))
                    .await
            }
            GuiAction::ObserveScreen { .. } => Ok("screen observed".into()),
            GuiAction::WebFetch { .. }
            | GuiAction::WebSearch { .. }
            | GuiAction::CalendarListEvents { .. }
            | GuiAction::ContactsSearch { .. }
            | GuiAction::LocalDocsSearch { .. }
            | GuiAction::LocalDocsRead { .. }
            | GuiAction::SchedulerList
            | GuiAction::SchedulerUpsert { .. }
            | GuiAction::SchedulerDelete { .. }
            | GuiAction::SchedulerToggle { .. } => {
                anyhow::bail!("web, personal data, and scheduler tools are executed inside mh-core")
            }
            GuiAction::AskUser { reason, .. } => Ok(format!("asked user: {}", reason)),
            GuiAction::Done { summary, .. } => Ok(format!("done: {}", summary)),
            GuiAction::Fail { reason } => Ok(format!("failed: {}", reason)),
        }
    }
}

pub(super) fn check_vdisplay_foreground_collision(
    disp_id: u32,
    pkg: &str,
    main_fg: Option<&str>,
) -> Result<()> {
    if disp_id > 0 {
        if let Some(fg) = main_fg {
            if fg.eq_ignore_ascii_case(pkg) {
                return Err(anyhow!(
                    "foreground collision: package '{}' is currently active on Main Display (display 0); refusing to hijack it into VirtualDisplay #{} (wait until user leaves '{}' or run on Main Display)",
                    pkg,
                    disp_id,
                    pkg
                ));
            }
        }
    }
    Ok(())
}
