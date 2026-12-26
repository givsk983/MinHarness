use super::apk_zip::{read_u16_le, read_u32_le};
use super::*;
use crate::geek::build_stored_zip;
use crate::geek::crc32_ieee;
use std::path::Path;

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
fn renders_valid_widget_project() {
    let files = render_widget_starter_project(
        "Focus & Status",
        "com.demo.widget",
        Some("Check <battery> & notes"),
        29,
        37,
    );
    assert_eq!(files.len(), 10);
    let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    for expected in [
        "AndroidManifest.xml",
        "res/values/strings.xml",
        "res/values/styles.xml",
        "res/drawable/ic_launcher.xml",
        "res/drawable/widget_bg.xml",
        "res/drawable/widget_btn_bg.xml",
        "res/layout/widget_layout.xml",
        "res/xml/widget_info.xml",
        "src/com/demo/widget/StatusWidgetProvider.java",
        "src/com/demo/widget/MainActivity.java",
    ] {
        assert!(paths.contains(&expected), "missing {}", expected);
    }

    let get_file = |name: &str| {
        files
            .iter()
            .find(|(p, _)| p == name)
            .map(|(_, c)| c.as_str())
            .unwrap()
    };

    let manifest = get_file("AndroidManifest.xml");
    assert!(manifest.contains("package=\"com.demo.widget\""));
    assert!(manifest.contains("android:minSdkVersion=\"29\""));
    assert!(manifest.contains("android:targetSdkVersion=\"37\""));
    assert!(manifest.contains("android:name=\".StatusWidgetProvider\""));
    assert!(manifest.contains("android:exported=\"true\""));
    assert!(manifest.contains("android.appwidget.action.APPWIDGET_UPDATE"));
    assert!(manifest.contains("android:resource=\"@xml/widget_info\""));

    let strings = get_file("res/values/strings.xml");
    assert!(strings.contains("Focus &amp; Status"));
    assert!(strings.contains("Check &lt;battery&gt; &amp; notes"));

    let widget_info = get_file("res/xml/widget_info.xml");
    assert!(widget_info.contains("android:updatePeriodMillis="));
    assert!(widget_info.contains("android:initialLayout=\"@layout/widget_layout\""));

    let layout = get_file("res/layout/widget_layout.xml");
    for id in [
        "widget_root",
        "widget_title",
        "widget_subtitle",
        "widget_status",
        "widget_updated_at",
        "widget_refresh_btn",
    ] {
        assert!(layout.contains(id), "widget_layout missing {}", id);
    }

    let provider = get_file("src/com/demo/widget/StatusWidgetProvider.java");
    assert!(provider.contains("extends AppWidgetProvider"));
    assert!(provider.contains("super.onReceive(context, intent);"));
    assert!(provider.contains("PendingIntent.FLAG_IMMUTABLE"));
    assert!(provider.contains("new RemoteViews("));
    assert!(provider.contains("PendingIntent.getBroadcast("));
    assert!(provider.contains("PendingIntent.getActivity("));

    let activity = get_file("src/com/demo/widget/MainActivity.java");
    assert!(activity.contains("StatusWidgetProvider.updateAllWidgets(this);"));
    assert!(activity.contains("requestPinAppWidget"));
}

#[test]
fn renders_valid_micro_tool_project() {
    let files = render_micro_tool_starter_project(
        "Net & Status",
        "com.demo.microtool",
        Some("Probe <LAN> & device"),
        29,
        37,
    );
    assert_eq!(files.len(), 6);
    let get_file = |name: &str| {
        files
            .iter()
            .find(|(p, _)| p == name)
            .map(|(_, c)| c.as_str())
            .unwrap()
    };

    let manifest = get_file("AndroidManifest.xml");
    assert!(manifest.contains("android.permission.INTERNET"));
    assert!(manifest.contains("android.permission.ACCESS_NETWORK_STATE"));
    assert!(manifest.contains("android:usesCleartextTraffic=\"true\""));
    assert!(manifest.contains("android:exported=\"true\""));

    let strings = get_file("res/values/strings.xml");
    assert!(strings.contains("Net &amp; Status"));

    let runner = get_file("src/com/demo/microtool/QuickToolRunner.java");
    assert!(runner.contains("HttpURLConnection"));
    assert!(runner.contains("ACTION_BATTERY_CHANGED"));
    assert!(runner.contains("http://"));
    assert!(runner.contains("https://"));

    let activity = get_file("src/com/demo/microtool/MainActivity.java");
    assert!(activity.contains("ExecutorService"));
    assert!(activity.contains("SharedPreferences"));
    assert!(activity.contains("ClipboardManager"));
    assert!(activity.contains("executor.shutdownNow();"));
    assert!(activity.contains("Probe <LAN> & device"));
}

#[test]
fn dispatches_all_project_templates_and_rejects_unknown() {
    let targets = vec!["com.android.settings".to_string()];
    for (tpl, expected_marker) in [
        ("", "src/com/demo/app/MainActivity.java"),
        ("app", "src/com/demo/app/MainActivity.java"),
        ("standard", "src/com/demo/app/MainActivity.java"),
        ("lsposed", "assets/xposed_init"),
        ("xposed", "assets/xposed_init"),
        ("widget", "src/com/demo/app/StatusWidgetProvider.java"),
        ("appwidget", "res/xml/widget_info.xml"),
        ("micro_tool", "src/com/demo/app/QuickToolRunner.java"),
        ("micro-tool", "src/com/demo/app/QuickToolRunner.java"),
    ] {
        let files = render_project_for_template(
            tpl,
            "Demo",
            "com.demo.app",
            Some("desc"),
            &targets,
            29,
            35,
        )
        .unwrap_or_else(|e| panic!("template '{}' failed: {}", tpl, e));
        assert!(
            files.iter().any(|(p, _)| p == expected_marker),
            "template '{}' missing {}",
            tpl,
            expected_marker
        );
    }

    let err = render_project_for_template("compose", "Demo", "com.demo.app", None, &[], 29, 35)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("app, lsposed, widget, micro_tool"),
        "got: {}",
        err
    );
}

#[test]
fn compiles_widget_and_micro_tool_templates_with_host_sdk_when_present() {
    let sdk_root = std::env::var("ANDROID_SDK_ROOT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| std::path::PathBuf::from(h).join("Library/Android/sdk"))
        });
    let Some(sdk_root) = sdk_root.filter(|p| p.is_dir()) else {
        eprintln!("SKIP: host Android SDK not found");
        return;
    };

    let mut bt_dirs: Vec<std::path::PathBuf> = std::fs::read_dir(sdk_root.join("build-tools"))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("36.") || n.starts_with("37."))
                .unwrap_or(false)
                && p.join("aapt2").is_file()
                && p.join("d8").is_file()
        })
        .collect();
    bt_dirs.sort();
    let Some(build_tools) = bt_dirs.pop() else {
        eprintln!("SKIP: Android build-tools 36/37 not found");
        return;
    };

    let platform_jar = [37, 36]
        .iter()
        .map(|api| sdk_root.join(format!("platforms/android-{}/android.jar", api)))
        .find(|p| p.is_file());
    let Some(platform_jar) = platform_jar else {
        eprintln!("SKIP: android-36/37 android.jar not found");
        return;
    };

    let javac = std::env::var("JAVA_HOME")
        .ok()
        .map(|jh| std::path::PathBuf::from(jh).join("bin/javac"))
        .filter(|p| p.is_file())
        .or_else(|| {
            let bundled = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.tools/jdk17/Contents/Home/bin/javac");
            bundled.is_file().then_some(bundled)
        })
        .unwrap_or_else(|| std::path::PathBuf::from("javac"));
    if !std::process::Command::new(&javac)
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        eprintln!("SKIP: javac not available");
        return;
    }

    let tmp_root = std::env::temp_dir().join(format!(
        "mh-dev-tpl-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let run_checked = |cmd: &mut std::process::Command, stage: &str| {
        let out = cmd
            .output()
            .unwrap_or_else(|e| panic!("failed to spawn {}: {}", stage, e));
        assert!(
            out.status.success(),
            "{} failed:\nstdout: {}\nstderr: {}",
            stage,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let cases = [
        ("widget", "com.demo.testwidget", "Test Widget"),
        ("micro_tool", "com.demo.testmicro", "Test Micro"),
    ];
    for (tpl, pkg, app_name) in cases {
        let proj = tmp_root.join(tpl);
        let files = render_project_for_template(
            tpl,
            app_name,
            pkg,
            Some("Host SDK compile test"),
            &[],
            29,
            35,
        )
        .unwrap();
        for (rel, body) in &files {
            let full = proj.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&full, body).unwrap();
        }

        let build = proj.join("build");
        let gen_dir = build.join("gen");
        let classes_dir = build.join("classes");
        let dex_dir = build.join("dex");
        std::fs::create_dir_all(&gen_dir).unwrap();
        std::fs::create_dir_all(&classes_dir).unwrap();
        std::fs::create_dir_all(&dex_dir).unwrap();

        let res_flat = build.join("res_flat.zip");
        let base_apk = build.join("base.apk");
        run_checked(
            std::process::Command::new(build_tools.join("aapt2"))
                .arg("compile")
                .arg("--dir")
                .arg(proj.join("res"))
                .arg("-o")
                .arg(&res_flat),
            &format!("{}:aapt2-compile", tpl),
        );
        run_checked(
            std::process::Command::new(build_tools.join("aapt2"))
                .arg("link")
                .arg("-I")
                .arg(&platform_jar)
                .arg("--manifest")
                .arg(proj.join("AndroidManifest.xml"))
                .arg("--java")
                .arg(&gen_dir)
                .arg("-o")
                .arg(&base_apk)
                .arg(&res_flat),
            &format!("{}:aapt2-link", tpl),
        );

        let mut java_files = Vec::new();
        fn collect_by_ext(dir: &Path, ext: &str, out: &mut Vec<std::path::PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        collect_by_ext(&p, ext, out);
                    } else if p.extension().and_then(|e| e.to_str()) == Some(ext) {
                        out.push(p);
                    }
                }
            }
        }
        collect_by_ext(&proj.join("src"), "java", &mut java_files);
        collect_by_ext(&gen_dir, "java", &mut java_files);
        assert!(!java_files.is_empty(), "{}: no java sources", tpl);

        run_checked(
            std::process::Command::new(&javac)
                .args(["--release", "8", "-encoding", "UTF-8", "-cp"])
                .arg(&platform_jar)
                .arg("-d")
                .arg(&classes_dir)
                .args(&java_files),
            &format!("{}:javac-8", tpl),
        );

        let mut class_files = Vec::new();
        collect_by_ext(&classes_dir, "class", &mut class_files);
        assert!(!class_files.is_empty(), "{}: no class files", tpl);

        let mut d8_cmd = std::process::Command::new(build_tools.join("d8"));
        if let Some(java_bin) = javac.parent().and_then(|p| p.parent()) {
            d8_cmd.env("JAVA_HOME", java_bin);
        }
        run_checked(
            d8_cmd
                .args(["--min-api", "29", "--lib"])
                .arg(&platform_jar)
                .arg("--output")
                .arg(&dex_dir)
                .args(&class_files),
            &format!("{}:d8", tpl),
        );

        let base_bytes = std::fs::read(&base_apk).unwrap();
        let dex_bytes = std::fs::read(dex_dir.join("classes.dex")).unwrap();
        let merged =
            merge_apk_with_dex_and_align(&base_bytes, &[("classes.dex".to_string(), dex_bytes)])
                .unwrap();
        assert!(!merged.is_empty(), "{}: merged apk empty", tpl);

        // Parse merged ZIP central directory to confirm expected entries
        let eocd_off = merged.len() - 22;
        let count = read_u16_le(&merged, eocd_off + 10).unwrap();
        let mut c = read_u32_le(&merged, eocd_off + 16).unwrap() as usize;
        let mut names = Vec::new();
        for _ in 0..count {
            let nl = read_u16_le(&merged, c + 28).unwrap() as usize;
            let el = read_u16_le(&merged, c + 30).unwrap() as usize;
            let cl = read_u16_le(&merged, c + 32).unwrap() as usize;
            let name = std::str::from_utf8(&merged[c + 46..c + 46 + nl])
                .unwrap()
                .to_string();
            c += 46 + nl + el + cl;
            names.push(name);
        }
        assert!(names.contains(&"classes.dex".to_string()));
        assert!(names.contains(&"AndroidManifest.xml".to_string()));
        assert!(names.contains(&"resources.arsc".to_string()));
        if tpl == "widget" {
            assert!(names.contains(&"res/xml/widget_info.xml".to_string()));
            assert!(names.contains(&"res/layout/widget_layout.xml".to_string()));
        }
        eprintln!(
            "VERIFIED host SDK compile+merge for template '{}' ({} bytes)",
            tpl,
            merged.len()
        );
    }

    let _ = std::fs::remove_dir_all(&tmp_root);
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
    push_raw(
        "AndroidManifest.xml",
        8,
        0x0808,
        &manifest_fake_deflate,
        true,
    );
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
    let merged =
        merge_apk_with_dex_and_align(&custom, &[("classes.dex".to_string(), new_dex.clone())])
            .unwrap();

    // Sanity: also verify `base` parses cleanly
    let merged_base =
        merge_apk_with_dex_and_align(&base, &[("classes.dex".to_string(), new_dex.clone())])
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
        let name = std::str::from_utf8(&merged[c + 46..c + 46 + nl])
            .unwrap()
            .to_string();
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
    let dex_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../android-app/build/dex/classes.dex");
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
