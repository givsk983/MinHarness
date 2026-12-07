use super::{shell_single_quote, ShellDeviceBackend, TransportMode};
use crate::dev_builder::{
    build_art_java_cmd, clip_utf8_head_tail, merge_apk_with_dex_and_align, parse_manifest_meta,
    render_lsposed_starter_project, render_starter_project, sanitize_rel_path,
    stream_download_github_release_to_file, validate_local_archive_path, validate_package_name,
    validate_project_id, SdkComponentCheck, SdkStatusReport,
};
use crate::geek::build_forensics_script;
use anyhow::{anyhow, Context, Result};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::time::timeout;

impl ShellDeviceBackend {
    pub(super) fn dev_sdk_dir(&self) -> &str {
        let s = self.cfg.dev.sdk_dir.trim().trim_end_matches('/');
        if s.is_empty() {
            crate::dev_builder::DEFAULT_DEV_SDK_DIR
        } else {
            s
        }
    }

    pub(super) fn dev_projects_dir(&self) -> &str {
        let s = self.cfg.dev.projects_dir.trim().trim_end_matches('/');
        if s.is_empty() {
            crate::dev_builder::DEFAULT_DEV_PROJECTS_DIR
        } else {
            s
        }
    }

    pub(super) fn dev_build_timeout_secs(&self) -> u64 {
        self.cfg.dev.build_timeout_secs.clamp(30, 600)
    }

    pub(super) async fn probe_dev_sdk_status(&self) -> Result<SdkStatusReport> {
        let sdk_dir = self.dev_sdk_dir().to_string();
        let projects_dir = self.dev_projects_dir().to_string();
        let sdk_q = shell_single_quote(&sdk_dir);
        let proj_q = shell_single_quote(&projects_dir);

        let items = [
            ("aapt2", "bin/aapt2", true),
            ("ecj-art", "dex/ecj-art.jar", false),
            ("d8-art", "dex/d8-art.jar", false),
            ("apksigner-art", "dex/apksigner-art.jar", false),
            ("android.jar", "lib/android.jar", false),
            ("core-lambda-stubs", "lib/core-lambda-stubs.jar", false),
            ("debug.keystore", "keys/debug.keystore", false),
            ("xposed-api-82", "lib/xposed-api-82.jar", false),
        ];

        let mut checks_cmd = String::from("SDK=");
        checks_cmd.push_str(&sdk_q);
        checks_cmd.push_str("; PROJ=");
        checks_cmd.push_str(&proj_q);
        checks_cmd.push_str(
            "; ART=''; for r in /apex/com.android.art/bin/dalvikvm64 /apex/com.android.art/bin/dalvikvm /system/bin/dalvikvm64 /system/bin/dalvikvm /system/bin/app_process64 /system/bin/app_process; do [ -x \"$r\" ] && ART=\"$r\" && break; done; echo \"ART:$ART\"; ",
        );
        for (name, rel, need_exec) in items {
            let cond = if need_exec {
                "[ -x \"$p\" ]"
            } else {
                "[ -s \"$p\" ]"
            };
            checks_cmd.push_str(&format!(
                "p=\"$SDK/{rel}\"; if {cond}; then sz=$(wc -c < \"$p\" 2>/dev/null | tr -d ' '); echo \"ITEM:{name}|{rel}|1|${{sz:-0}}\"; else echo \"ITEM:{name}|{rel}|0|0\"; fi; ",
                rel = rel,
                cond = cond,
                name = name
            ));
        }
        checks_cmd.push_str(
            "if [ -d \"$PROJ\" ]; then for d in \"$PROJ\"/*; do [ -d \"$d\" ] && echo \"PROJ:$(basename \"$d\")\"; done; fi; true",
        );

        let out = self.exec_text_timeout(&checks_cmd, false, 15).await?;
        let mut art_runtime = None;
        let mut components = Vec::new();
        let mut missing = Vec::new();
        let mut projects = Vec::new();
        let mut xposed_ready = false;

        for line in out.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("ART:") {
                if !rest.trim().is_empty() {
                    art_runtime = Some(rest.trim().to_string());
                }
            } else if let Some(rest) = line.strip_prefix("ITEM:") {
                let parts: Vec<&str> = rest.splitn(4, '|').collect();
                if parts.len() == 4 {
                    let present = parts[2] == "1";
                    let size_bytes = parts[3].parse::<u64>().unwrap_or(0);
                    if parts[0] == "xposed-api-82" {
                        xposed_ready = present;
                    } else if !present {
                        missing.push(format!("{} ({})", parts[0], parts[1]));
                    }
                    components.push(SdkComponentCheck {
                        name: parts[0].to_string(),
                        rel_path: parts[1].to_string(),
                        present,
                        size_bytes,
                    });
                }
            } else if let Some(p) = line.strip_prefix("PROJ:") {
                let p = p.trim();
                if !p.is_empty() {
                    projects.push(p.to_string());
                }
            }
        }
        if art_runtime.is_none() {
            missing.push("Android ART runtime (dalvikvm/app_process)".to_string());
        }
        let ready = missing.is_empty() && components.len() >= 7;

        Ok(SdkStatusReport {
            sdk_dir,
            projects_dir,
            ready,
            xposed_ready,
            art_runtime,
            components,
            missing,
            projects,
        })
    }

    pub(super) async fn dev_install_sdk(
        &self,
        repo: Option<&str>,
        asset_pattern: Option<&str>,
        local_archive: Option<&str>,
    ) -> Result<String> {
        let sdk_dir = self.dev_sdk_dir().to_string();
        let sdk_q = shell_single_quote(&sdk_dir);
        let source_note;

        let (archive_on_device, remove_after) = if let Some(local) =
            local_archive.map(str::trim).filter(|s| !s.is_empty())
        {
            let clean = validate_local_archive_path(local)?;
            source_note = format!("local archive: {}", clean);
            (clean, false)
        } else {
            let repo_slug = repo
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let cfg_repo = self.cfg.dev.sdk_github_repo.trim();
                    if cfg_repo.is_empty() {
                        None
                    } else {
                        Some(cfg_repo)
                    }
                })
                .ok_or_else(|| {
                    anyhow!(
                        "dev_install_sdk requires either `local_archive` (e.g. /sdcard/Download/minharness-dev-sdk-arm64.tar.gz) or `repo` (owner/repo)"
                    )
                })?;

            let proxy = self.github_proxy.read().await.clone();
            let tmp_local = std::env::temp_dir().join(format!(
                "mh_sdk_dl_{}.archive",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let dl_target = if self.cfg.transport == TransportMode::Local {
                std::path::PathBuf::from(format!("{}.downloading", sdk_dir))
            } else {
                tmp_local.clone()
            };

            let streamed = stream_download_github_release_to_file(
                repo_slug,
                asset_pattern,
                proxy.as_deref(),
                &dl_target,
            )
            .await?;

            let ext = if streamed.asset_name.to_ascii_lowercase().ends_with(".zip") {
                "zip"
            } else {
                "tar.gz"
            };
            let device_archive = format!("/data/local/tmp/_mh_sdk_install.{}", ext);

            if self.cfg.transport == TransportMode::Local {
                tokio::fs::rename(&dl_target, &device_archive)
                    .await
                    .context("failed staging downloaded SDK archive")?;
            } else {
                let mut c = Command::new(&self.cfg.adb_path);
                if let Some(serial) = self.cfg.serial.as_deref().filter(|s| !s.is_empty()) {
                    c.args(["-s", serial]);
                }
                c.args(["push", dl_target.to_string_lossy().as_ref(), &device_archive]);
                c.kill_on_drop(true);
                let out = timeout(Duration::from_secs(180), c.output()).await??;
                let _ = tokio::fs::remove_file(&dl_target).await;
                if !out.status.success() {
                    return Err(anyhow!(
                        "adb push SDK archive failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
            }

            if let Some(expected) = streamed.expected_sha256 {
                let got = self
                    .exec_text(
                        &format!(
                            "sha256sum {} 2>/dev/null | cut -d' ' -f1",
                            shell_single_quote(&device_archive)
                        ),
                        false,
                    )
                    .await
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                if !got.is_empty() && got != expected {
                    let _ = self
                        .exec_text(
                            &format!("rm -f {}", shell_single_quote(&device_archive)),
                            false,
                        )
                        .await;
                    return Err(anyhow!(
                        "SDK archive SHA-256 mismatch: expected {}, got {}",
                        expected,
                        got
                    ));
                }
            }

            source_note = format!(
                "GitHub {} ({}) - {} ({} bytes)",
                streamed.repo, streamed.tag, streamed.asset_name, streamed.bytes_written
            );
            (device_archive, true)
        };

        let arch_q = shell_single_quote(&archive_on_device);
        let lower = archive_on_device.to_ascii_lowercase();
        let extract_step = if lower.ends_with(".zip") {
            format!("unzip -oq {arch_q} -d {sdk_q}")
        } else {
            format!("tar -xzf {arch_q} -C {sdk_q}")
        };

        let install_cmd = format!(
            "mkdir -p {sdk_q} && [ -f {arch_q} ] || {{ echo 'archive not found: {archive_on_device}'; exit 2; }}; \
             {extract_step} && \
             if [ ! -f {sdk_q}/bin/aapt2 ] && [ -d {sdk_q}/mh-sdk ]; then cp -rf {sdk_q}/mh-sdk/* {sdk_q}/ && rm -rf {sdk_q}/mh-sdk; fi && \
             chmod -R a+rX {sdk_q} && \
             chmod 0755 {sdk_q}/bin/* 2>/dev/null || true && \
             chmod 0444 {sdk_q}/dex/*.jar 2>/dev/null || true && \
             mkdir -p {sdk_q}/.art-cache/dalvik-cache && \
             chmod 0777 {sdk_q}/.art-cache {sdk_q}/.art-cache/dalvik-cache",
            sdk_q = sdk_q,
            arch_q = arch_q,
            archive_on_device = archive_on_device,
            extract_step = extract_step
        );

        let res = self.exec_text_timeout(&install_cmd, false, 180).await;
        if remove_after {
            let _ = self
                .exec_text(&format!("rm -f {}", arch_q), false)
                .await;
        }
        res?;

        let status = self.probe_dev_sdk_status().await?;
        Ok(format!(
            "SDK installation finished ({}).\nsdk_dir: {}\nready: {}\nmissing: {}",
            source_note,
            status.sdk_dir,
            status.ready,
            if status.missing.is_empty() {
                "none".to_string()
            } else {
                status.missing.join(", ")
            }
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn dev_init_project(
        &self,
        project_id: &str,
        app_name: &str,
        package_name: &str,
        min_sdk: Option<u32>,
        target_sdk: Option<u32>,
        template: Option<&str>,
        target_packages: &[String],
        description: Option<&str>,
    ) -> Result<String> {
        let clean_id = validate_project_id(project_id)?;
        let clean_pkg = validate_package_name(package_name)?;
        let clean_name = app_name.trim();
        if clean_name.is_empty() {
            return Err(anyhow!("app_name cannot be empty"));
        }
        let tpl = template
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "app".to_string());
        let proj_root = self.dev_projects_dir().to_string();
        let proj_dir = format!("{}/{}", proj_root, clean_id);
        let manifest_path = format!("{}/AndroidManifest.xml", proj_dir);
        let check = self
            .exec_text(
                &format!(
                    "if [ -e {} ]; then echo EXISTS; fi",
                    shell_single_quote(&manifest_path)
                ),
                false,
            )
            .await?;
        if check.contains("EXISTS") {
            return Err(anyhow!(
                "project '{}' already exists at {} (use dev_read_file/dev_write_file/dev_edit_file)",
                clean_id,
                proj_dir
            ));
        }

        let files = match tpl.as_str() {
            "app" | "standard" => render_starter_project(
                clean_name,
                &clean_pkg,
                min_sdk.unwrap_or(29),
                target_sdk.unwrap_or(35),
            ),
            "lsposed" | "xposed" => {
                let mut clean_targets = Vec::with_capacity(target_packages.len());
                for p in target_packages {
                    let trimmed = p.trim();
                    if !trimmed.is_empty() {
                        clean_targets.push(validate_package_name(trimmed)?);
                    }
                }
                render_lsposed_starter_project(
                    clean_name,
                    &clean_pkg,
                    description,
                    &clean_targets,
                    min_sdk.unwrap_or(29),
                    target_sdk.unwrap_or(35),
                )
            }
            other => {
                return Err(anyhow!(
                    "unsupported project template '{}' (allowed: app, lsposed)",
                    other
                ))
            }
        };
        let mut created = Vec::with_capacity(files.len());
        for (rel, body) in &files {
            let full = format!("{}/{}", proj_dir, rel);
            let _ = self.write_device_file(&full, body.as_bytes()).await?;
            created.push(rel.clone());
        }

        let prep_cmd = format!(
            "mkdir -p {root} {dir}/libs {dir}/build {dir}/dist && chmod 0777 {root} && chmod -R a+rwX {dir}",
            root = shell_single_quote(&proj_root),
            dir = shell_single_quote(&proj_dir)
        );
        let _ = self
            .exec_text(&prep_cmd, self.cfg.transport == TransportMode::Local && self.cfg.use_root)
            .await;

        Ok(format!(
            "Initialized native Android project '{}' ({}, template={}):\n- path: {}\n- package: {}\n- files:\n  - {}",
            clean_id,
            clean_name,
            tpl,
            proj_dir,
            clean_pkg,
            created.join("\n  - ")
        ))
    }

    pub(super) async fn dev_list_files(&self, project_id: Option<&str>, include_build: bool) -> Result<String> {
        let proj_root = self.dev_projects_dir().to_string();
        match project_id.map(str::trim).filter(|s| !s.is_empty()) {
            None => {
                let cmd = format!(
                    "if [ -d {root} ]; then find {root} -mindepth 1 -maxdepth 1 -type d | sort; else echo '(no projects directory yet)'; fi",
                    root = shell_single_quote(&proj_root)
                );
                let out = self.exec_text(&cmd, false).await?;
                Ok(out.trim().to_string())
            }
            Some(pid) => {
                let clean_id = validate_project_id(pid)?;
                let proj_dir = format!("{}/{}", proj_root, clean_id);
                let prune = if include_build {
                    ""
                } else {
                    "-path './build' -prune -o "
                };
                let cmd = format!(
                    "cd {dir} 2>/dev/null || {{ echo 'project not found: {clean_id}'; exit 2; }}; \
                     find . {prune}-type f -print | sed 's|^\\./||' | sort | head -n 300",
                    dir = shell_single_quote(&proj_dir),
                    clean_id = clean_id,
                    prune = prune
                );
                let out = self.exec_text(&cmd, false).await?;
                Ok(if out.trim().is_empty() {
                    "(empty project)".to_string()
                } else {
                    out.trim().to_string()
                })
            }
        }
    }

    pub(super) async fn dev_read_file(
        &self,
        project_id: &str,
        rel_path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
    ) -> Result<String> {
        let clean_id = validate_project_id(project_id)?;
        let clean_rel = sanitize_rel_path(rel_path)?;
        let full = format!("{}/{}/{}", self.dev_projects_dir(), clean_id, clean_rel);
        let bytes = self.read_device_file(&full).await?;
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        if total == 0 {
            return Ok(format!("{} (empty file)", clean_rel));
        }
        let s = start_line.unwrap_or(1).max(1).min(total);
        let e = end_line
            .unwrap_or_else(|| (s + 399).min(total))
            .max(s)
            .min(total);
        let mut out = format!("{} (lines {}-{} of {}):\n", clean_rel, s, e, total);
        for idx in s..=e {
            out.push_str(&format!("{:>4}: {}\n", idx, lines[idx - 1]));
        }
        Ok(clip_utf8_head_tail(&out, 12_000, 4_000))
    }

    pub(super) async fn dev_write_file(&self, project_id: &str, rel_path: &str, content: &str) -> Result<String> {
        let clean_id = validate_project_id(project_id)?;
        let clean_rel = sanitize_rel_path(rel_path)?;
        let proj_dir = format!("{}/{}", self.dev_projects_dir(), clean_id);
        let full = format!("{}/{}", proj_dir, clean_rel);
        let _ = self.write_device_file(&full, content.as_bytes()).await?;
        let perm_cmd = format!(
            "chmod -R a+rwX {} 2>/dev/null || true",
            shell_single_quote(&proj_dir)
        );
        let _ = self
            .exec_text(&perm_cmd, self.cfg.transport == TransportMode::Local && self.cfg.use_root)
            .await;
        Ok(format!(
            "Wrote {} ({} bytes, {} lines) in project '{}'.",
            clean_rel,
            content.len(),
            content.lines().count(),
            clean_id
        ))
    }

    pub(super) async fn dev_edit_file(
        &self,
        project_id: &str,
        rel_path: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<String> {
        if old_text.is_empty() {
            return Err(anyhow!(
                "old_text cannot be empty; use dev_write_file to create or overwrite a file"
            ));
        }
        let clean_id = validate_project_id(project_id)?;
        let clean_rel = sanitize_rel_path(rel_path)?;
        let proj_dir = format!("{}/{}", self.dev_projects_dir(), clean_id);
        let full = format!("{}/{}", proj_dir, clean_rel);
        let bytes = self.read_device_file(&full).await?;
        let text = String::from_utf8(bytes)
            .map_err(|_| anyhow!("cannot edit non-UTF-8 file '{}'", clean_rel))?;

        let count = text.matches(old_text).count();
        if count == 0 {
            return Err(anyhow!(
                "old_text not found in '{}' (read the file first to match exact text/whitespace)",
                clean_rel
            ));
        }
        if count > 1 && !replace_all {
            return Err(anyhow!(
                "old_text matched {} times in '{}'; include more surrounding lines or pass replace_all=true",
                count,
                clean_rel
            ));
        }
        let updated = if replace_all {
            text.replace(old_text, new_text)
        } else {
            text.replacen(old_text, new_text, 1)
        };
        let _ = self.write_device_file(&full, updated.as_bytes()).await?;
        let perm_cmd = format!(
            "chmod -R a+rwX {} 2>/dev/null || true",
            shell_single_quote(&proj_dir)
        );
        let _ = self
            .exec_text(&perm_cmd, self.cfg.transport == TransportMode::Local && self.cfg.use_root)
            .await;
        Ok(format!(
            "Edited '{}' in project '{}' ({} replacement{}).",
            clean_rel,
            clean_id,
            if replace_all { count } else { 1 },
            if replace_all && count > 1 { "s" } else { "" }
        ))
    }

    pub(super) async fn dev_build_apk(&self, project_id: &str, install: bool, clean: bool) -> Result<String> {
        let t_total = Instant::now();
        let clean_id = validate_project_id(project_id)?;
        let sdk_dir = self.dev_sdk_dir().to_string();
        let proj_dir = format!("{}/{}", self.dev_projects_dir(), clean_id);
        let timeout_secs = self.dev_build_timeout_secs();

        let status = self.probe_dev_sdk_status().await?;
        if !status.ready {
            return Err(anyhow!(
                "Dev SDK is not ready at '{}'. Missing: {}. Run dev_install_sdk first.",
                sdk_dir,
                status.missing.join(", ")
            ));
        }

        let manifest_path = format!("{}/AndroidManifest.xml", proj_dir);
        let manifest_bytes = self
            .read_device_file(&manifest_path)
            .await
            .with_context(|| format!("missing AndroidManifest.xml in project '{}'", clean_id))?;
        let manifest_str = String::from_utf8_lossy(&manifest_bytes);
        let (pkg_opt, min_sdk_opt) = parse_manifest_meta(&manifest_str);
        let package_name = pkg_opt.unwrap_or_else(|| "unknown.package".to_string());
        let min_sdk = min_sdk_opt.unwrap_or(29).clamp(21, 37);

        let proj_q = shell_single_quote(&proj_dir);
        let sdk_q = shell_single_quote(&sdk_dir);

        // Ensure project permissions allow UID 2000 compiler processes to write build outputs
        let _ = self
            .exec_text(
                &format!("mkdir -p {p}/build {p}/dist && chmod -R a+rwX {p}", p = proj_q),
                self.cfg.transport == TransportMode::Local && self.cfg.use_root,
            )
            .await;

        // Stage 1: aapt2 compile & link (incremental via resource + assets stamp)
        let t1 = Instant::now();
        let clean_flag = if clean { "1" } else { "0" };
        let stage1_cmd = format!(
            "cd {p} && \
             STAMP=$(find AndroidManifest.xml res assets -type f 2>/dev/null | sort | while read -r f; do st=$(stat -c '%s:%Y' \"$f\" 2>/dev/null || ls -ln \"$f\"); echo \"$f:$st\"; done); \
             PREV=$(cat build/.res_stamp 2>/dev/null || true); \
             if [ {clean} = 1 ] || [ ! -s build/base.apk ] || [ ! -d build/gen ] || [ \"$STAMP\" != \"$PREV\" ]; then \
               rm -rf build/res_flat.zip build/gen build/base.apk && \
               mkdir -p build/gen build/classes build/dex dist && \
               {sdk}/bin/aapt2 compile --dir res -o build/res_flat.zip && \
               ASSETS_FLAG=''; [ -d assets ] && ASSETS_FLAG='-A assets'; \
               {sdk}/bin/aapt2 link -I {sdk}/lib/android.jar $ASSETS_FLAG --manifest AndroidManifest.xml --java build/gen -o build/base.apk build/res_flat.zip && \
               printf '%s' \"$STAMP\" > build/.res_stamp && \
               echo 'AAPT2:RAN'; \
             else \
               echo 'AAPT2:CACHED'; \
             fi",
            p = proj_q,
            sdk = sdk_q,
            clean = clean_flag
        );
        let aapt_out = self
            .exec_text_timeout(&stage1_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [aapt2]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let aapt_cached = aapt_out.contains("AAPT2:CACHED");
        let aapt_ms = t1.elapsed().as_millis();

        // Stage 2: ECJ compilation on Android ART (includes compileOnly xposed-api-82.jar if installed)
        let t2 = Instant::now();
        let ecj_jar = format!("{}/dex/ecj-art.jar", sdk_dir);
        let ecj_inner = build_art_java_cmd(
            &sdk_dir,
            &ecj_jar,
            "org.eclipse.jdt.internal.compiler.batch.Main",
            "-source 1.8 -target 1.8 -encoding UTF-8 -proc:none -nowarn -bootclasspath \"$BCP\" $CP_FLAG -d build/classes @build/sources.txt",
        );
        let stage2_cmd = format!(
            "cd {p} && \
             rm -rf build/classes && mkdir -p build/classes && \
             find src build/gen -name '*.java' 2>/dev/null | sort > build/sources.txt && \
             [ -s build/sources.txt ] || {{ echo 'No .java source files found under src/ or build/gen/'; exit 2; }}; \
             BCP=\"{sdk}/lib/android.jar:{sdk}/lib/core-lambda-stubs.jar\"; \
             [ -f \"{sdk}/lib/xposed-api-82.jar\" ] && BCP=\"$BCP:{sdk}/lib/xposed-api-82.jar\"; \
             LIBS=''; for j in libs/*.jar; do [ -f \"$j\" ] && LIBS=\"${{LIBS:+$LIBS:}}$j\"; done; \
             CP_FLAG=''; [ -n \"$LIBS\" ] && CP_FLAG=\"-classpath $LIBS\"; \
             {ecj_inner}",
            p = proj_q,
            sdk = sdk_dir,
            ecj_inner = ecj_inner
        );
        self.exec_text_timeout(&stage2_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [ecj]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let ecj_ms = t2.elapsed().as_millis();

        // Stage 3: D8 dexing on Android ART (+ optional cached libs/*.jar dexing + compileOnly xposed lib)
        let t3 = Instant::now();
        let d8_jar = format!("{}/dex/d8-art.jar", sdk_dir);
        let xposed_d8_arg = if status.xposed_ready {
            format!(
                " --lib {}",
                shell_single_quote(&format!("{}/lib/xposed-api-82.jar", sdk_dir))
            )
        } else {
            String::new()
        };
        let d8_app_inner = build_art_java_cmd(
            &sdk_dir,
            &d8_jar,
            "com.android.tools.r8.D8",
            &format!(
                "--min-api {} --thread-count 2 --lib {}/lib/android.jar{} --output build/dex @build/classes.txt",
                min_sdk,
                shell_single_quote(&sdk_dir),
                xposed_d8_arg
            ),
        );
        let d8_deps_inner = build_art_java_cmd(
            &sdk_dir,
            &d8_jar,
            "com.android.tools.r8.D8",
            &format!(
                "--min-api {} --thread-count 2 --lib {}/lib/android.jar{} --output build/deps_dex libs/*.jar",
                min_sdk,
                shell_single_quote(&sdk_dir),
                xposed_d8_arg
            ),
        );
        let stage3_cmd = format!(
            "cd {p} && \
             rm -rf build/dex && mkdir -p build/dex && \
             find build/classes -name '*.class' | sort > build/classes.txt && \
             [ -s build/classes.txt ] || {{ echo 'ecj produced no .class files'; exit 2; }}; \
             {d8_app_inner} && \
             if ls libs/*.jar >/dev/null 2>&1; then \
               DSTAMP=$(ls -l libs/*.jar 2>/dev/null); \
               DPREV=$(cat build/deps_dex/.stamp 2>/dev/null || true); \
               if [ {clean} = 1 ] || [ ! -s build/deps_dex/classes.dex ] || [ \"$DSTAMP\" != \"$DPREV\" ]; then \
                 rm -rf build/deps_dex && mkdir -p build/deps_dex && \
                 {d8_deps_inner} && \
                 printf '%s' \"$DSTAMP\" > build/deps_dex/.stamp; \
               fi; \
             else \
               rm -rf build/deps_dex; \
             fi && \
             (ls build/dex/classes*.dex build/deps_dex/classes*.dex 2>/dev/null | sort || true)",
            p = proj_q,
            clean = clean_flag,
            d8_app_inner = d8_app_inner,
            d8_deps_inner = d8_deps_inner
        );
        let dex_list_out = self
            .exec_text_timeout(&stage3_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [d8]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let d8_ms = t3.elapsed().as_millis();

        // Stage 4: Pure-Rust ZIP merge + 4B/16KB zipalign
        let t4 = Instant::now();
        let base_apk_path = format!("{}/build/base.apk", proj_dir);
        let base_bytes = self
            .read_device_file(&base_apk_path)
            .await
            .context("failed to read build/base.apk")?;

        let mut dex_entries: Vec<(String, Vec<u8>)> = Vec::new();
        let mut dex_idx = 1usize;
        for line in dex_list_out.lines() {
            let rel = line.trim();
            if rel.ends_with(".dex") {
                let full_dex = format!("{}/{}", proj_dir, rel);
                let dex_bytes = self
                    .read_device_file(&full_dex)
                    .await
                    .with_context(|| format!("failed to read {}", full_dex))?;
                let zip_dex_name = if dex_idx == 1 {
                    "classes.dex".to_string()
                } else {
                    format!("classes{}.dex", dex_idx)
                };
                dex_entries.push((zip_dex_name, dex_bytes));
                dex_idx += 1;
            }
        }
        if dex_entries.is_empty() {
            return Err(anyhow!("Build failed at stage [zip]: d8 produced no .dex files"));
        }

        let aligned_bytes = merge_apk_with_dex_and_align(&base_bytes, &dex_entries)
            .context("Build failed at stage [rust-zipalign]")?;
        let aligned_path = format!("{}/build/aligned.apk", proj_dir);
        let _ = self.write_device_file(&aligned_path, &aligned_bytes).await?;
        let _ = self
            .exec_text(
                &format!(
                    "chmod 0666 {} && chmod 0777 {}/dist",
                    shell_single_quote(&aligned_path),
                    proj_q
                ),
                self.cfg.transport == TransportMode::Local && self.cfg.use_root,
            )
            .await;
        let merge_ms = t4.elapsed().as_millis();

        // Stage 5: APK v2 signing on Android ART
        let t5 = Instant::now();
        let signer_jar = format!("{}/dex/apksigner-art.jar", sdk_dir);
        let out_apk = format!("{}/dist/{}.apk", proj_dir, clean_id);
        let sign_inner = build_art_java_cmd(
            &sdk_dir,
            &signer_jar,
            "com.android.apksigner.ApkSignerTool",
            &format!(
                "sign --ks {sdk}/keys/debug.keystore --ks-type PKCS12 --ks-pass pass:android --key-pass pass:android --v1-signing-enabled true --v2-signing-enabled true --out dist/{id}.apk build/aligned.apk",
                sdk = shell_single_quote(&sdk_dir),
                id = clean_id
            ),
        );
        let stage5_cmd = format!(
            "cd {p} && {sign_inner} && chmod 0644 dist/{id}.apk && wc -c < dist/{id}.apk",
            p = proj_q,
            sign_inner = sign_inner,
            id = clean_id
        );
        let apk_sz_out = self
            .exec_text_timeout(&stage5_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [apksigner]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let apk_bytes = apk_sz_out.trim().lines().last().unwrap_or("0").trim();
        let sign_ms = t5.elapsed().as_millis();

        // Stage 6: Optional installation
        let mut install_note = "not requested".to_string();
        if install {
            let install_cmd = format!("pm install -r {}", shell_single_quote(&out_apk));
            let res = match self.exec_text_timeout(&install_cmd, false, 60).await {
                Ok(out) => Ok(out),
                Err(_) if self.cfg.use_root => {
                    self.exec_text_timeout(&install_cmd, true, 60).await
                }
                Err(e) => Err(e),
            };
            match res {
                Ok(out) => {
                    *self.packages_cache.write().await = None;
                    install_note = format!("installed ({})", out.trim());
                }
                Err(e) => {
                    return Err(anyhow!(
                        "APK built at {} ({} bytes), but `pm install -r` failed:\n{}",
                        out_apk,
                        apk_bytes,
                        e
                    ));
                }
            }
        }

        let xposed_note = match self
            .read_device_file(&format!("{}/assets/xposed_init", proj_dir))
            .await
        {
            Ok(bytes) => {
                let entry = String::from_utf8_lossy(&bytes).trim().to_string();
                if entry.is_empty() {
                    String::new()
                } else {
                    format!(
                        "\n- lsposed_module: true (entry: {})\n- activation: Open LSPosed Manager -> Modules -> enable & tick target scope -> force-stop target app",
                        entry
                    )
                }
            }
            Err(_) => String::new(),
        };

        Ok(format!(
            "APK build succeeded for '{}' ({}):\n\
             - apk: {} ({} bytes)\n\
             - stages: aapt2={}ms ({}), ecj={}ms, d8={}ms ({} dex), zip+align={}ms, sign={}ms\n\
             - total: {}ms\n\
             - install: {}{}",
            clean_id,
            package_name,
            out_apk,
            apk_bytes,
            aapt_ms,
            if aapt_cached { "cached" } else { "compiled" },
            ecj_ms,
            d8_ms,
            dex_entries.len(),
            merge_ms,
            sign_ms,
            t_total.elapsed().as_millis(),
            install_note,
            xposed_note
        ))
    }

    pub(super) async fn dev_inspect_app(
        &self,
        package_name: Option<&str>,
        mode: Option<&str>,
    ) -> Result<String> {
        let m = mode
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "all".to_string());
        let want_all = m == "all";
        let want_pkg = want_all || m == "package";
        let want_ui = want_all || m == "ui";
        let want_lsp = want_all || m == "lsposed";
        if !want_pkg && !want_ui && !want_lsp {
            return Err(anyhow!(
                "unsupported dev_inspect_app mode '{}' (allowed: all, ui, package, lsposed)",
                m
            ));
        }

        let clean_pkg = package_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(validate_package_name)
            .transpose()?;

        let mut script = String::new();
        if let Some(ref pkg) = clean_pkg {
            script.push_str(&format!("TARGET_PKG={}\n", shell_single_quote(pkg)));
        } else {
            script.push_str(
                r#"TARGET_PKG=$(dumpsys activity activities 2>/dev/null | grep -m 1 -E "topResumedActivity|mResumedActivity" | sed -n 's/.* \([a-zA-Z0-9_.]*\)\/.*/\1/p')
"#,
            );
        }

        if want_pkg {
            script.push_str(
                r#"echo "=== [PACKAGE METADATA] ==="
echo "target_pkg=${TARGET_PKG:-none}"
if [ -n "$TARGET_PKG" ]; then
  dumpsys package "$TARGET_PKG" 2>/dev/null | grep -E "versionName=|versionCode=|codePath=|Activity:" | head -n 30
fi
"#,
            );
        }
        if want_ui {
            script.push_str(
                r#"echo "=== [TOP ACTIVITY & VIEW HIERARCHY] ==="
dumpsys activity top 2>/dev/null | grep -E "ACTIVITY |View Hierarchy:|android\.widget\.|androidx\.|com\.|id/" | head -n 60
"#,
            );
        }
        if want_lsp {
            script.push_str(
                r#"echo "=== [LSPOSED ENVIRONMENT & RECENT MODULE LOGS] ==="
for p in /data/adb/modules/zygisk_lsposed/module.prop /data/adb/modules/riru_lsposed/module.prop; do
  [ -r "$p" ] && echo "--- $p ---" && cat "$p"
done
LATEST_LOG=$(ls -t /data/adb/lspd/log/modules_*.log 2>/dev/null | head -n 1)
if [ -n "$LATEST_LOG" ]; then
  echo "--- tail $LATEST_LOG ---"
  tail -n 35 "$LATEST_LOG" 2>/dev/null
else
  echo "(no modules_*.log found under /data/adb/lspd/log)"
fi
"#,
            );
        }

        let out = self.exec_text_timeout(&script, true, 20).await?;
        Ok(clip_utf8_head_tail(out.trim(), 1200, 7500))
    }

    pub(super) async fn run_forensics_impl(
        &self,
        focus: &str,
        package_name: Option<&str>,
        sample_secs: u32,
    ) -> Result<String> {
        let secs = sample_secs.clamp(1, 8);
        let script = build_forensics_script(focus, package_name, secs)?;
        let out = self
            .exec_text_timeout(&script, true, secs as u64 + 25)
            .await?;
        Ok(clip_utf8_head_tail(out.trim(), 2000, 9000))
    }

    pub(super) async fn dev_read_logcat(
        &self,
        package_name: Option<&str>,
        tag: Option<&str>,
        errors_only: bool,
        lines: Option<u32>,
    ) -> Result<String> {
        let count = lines.unwrap_or(120).clamp(10, 500);
        let cmd = if let Some(pkg) = package_name.map(str::trim).filter(|s| !s.is_empty()) {
            let clean_pkg = validate_package_name(pkg)?;
            let pkg_q = shell_single_quote(&clean_pkg);
            if errors_only {
                format!(
                    "PID=$(pidof -s {p} 2>/dev/null || true); \
                     if [ -n \"$PID\" ]; then logcat -d --pid=\"$PID\" -t {n} *:E; \
                     else logcat -d -t {n} *:E; fi",
                    p = pkg_q,
                    n = count
                )
            } else {
                format!(
                    "PID=$(pidof -s {p} 2>/dev/null || true); \
                     if [ -n \"$PID\" ]; then logcat -d --pid=\"$PID\" -t {n}; \
                     else logcat -d -t {n} AndroidRuntime:E System.err:W *:S; fi",
                    p = pkg_q,
                    n = count
                )
            }
        } else if let Some(t) = tag.map(str::trim).filter(|s| !s.is_empty()) {
            if !t
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                return Err(anyhow!("invalid logcat tag '{}'", t));
            }
            let level = if errors_only { "E" } else { "V" };
            format!(
                "logcat -d -t {n} -s {tag}:{lvl}",
                n = count,
                tag = shell_single_quote(t),
                lvl = level
            )
        } else if errors_only {
            format!("logcat -d -t {n} *:E", n = count)
        } else {
            format!("logcat -d -t {n}", n = count)
        };

        let out = self.exec_text_timeout(&cmd, false, 15).await?;
        let trimmed = out.trim();
        if trimmed.is_empty() {
            Ok("(logcat buffer empty for filter)".to_string())
        } else {
            Ok(clip_utf8_head_tail(trimmed, 500, 6500))
        }
    }
}
