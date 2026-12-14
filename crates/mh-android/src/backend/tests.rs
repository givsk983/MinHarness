use super::shell::{parse_foreground, parse_wm_size};
use super::*;
use crate::dev_builder::build_art_java_cmd;
use crate::types::ScreenSize;
use std::time::Duration;
use tokio::time::sleep;


    #[test]
    fn parses_wm_size_override_over_physical() {
        let out = "Physical size: 1440x3200\nOverride size: 1080x2400\n";
        let sz = parse_wm_size(out).unwrap();
        assert_eq!(sz, ScreenSize { width: 1080, height: 2400 });
    }

    #[test]
    fn parses_android_16_foreground_activity() {
        let out = "  topResumedActivity=ActivityRecord{a1b2c3 u0 com.android.settings/.homepage.SettingsHomepageActivity t42}";
        let (pkg, act) = parse_foreground(out, "");
        assert_eq!(pkg, "com.android.settings");
        assert_eq!(act, ".homepage.SettingsHomepageActivity");
    }

    #[test]
    fn quotes_shell_strings_safely() {
        assert_eq!(shell_single_quote("it's ok"), "'it'\\''s ok'");
    }

    #[test]
    fn m1_v06_display_target_helpers_and_collision_guard_work() {
        assert_eq!(DisplayTarget::Main.display_id(), 0);
        assert!(!DisplayTarget::Main.is_virtual());
        assert_eq!(DisplayTarget::from_display_id(0), DisplayTarget::Main);
        assert_eq!(DisplayTarget::from_display_id(3), DisplayTarget::Virtual(3));
        assert!(DisplayTarget::Virtual(3).is_virtual());
        assert_eq!(ShellDeviceBackend::input_prefix_for(0), "input");
        assert_eq!(ShellDeviceBackend::input_prefix_for(3), "input -d 3");

        super::actions::check_vdisplay_foreground_collision(
            0,
            "com.tencent.mm",
            Some("com.tencent.mm"),
        )
        .expect("Main display launch should never trigger collision");
        super::actions::check_vdisplay_foreground_collision(
            2,
            "com.android.settings",
            Some("com.tencent.mm"),
        )
        .expect("Different foreground package should pass");
        let err = super::actions::check_vdisplay_foreground_collision(
            2,
            "com.tencent.mm",
            Some("com.tencent.mm"),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("foreground collision"));
    }

    #[tokio::test]
    #[ignore = "requires physical ADB device with /data/local/tmp/mh-sdk installed"]
    async fn adb_live_dev_smoke_test() {
        let serial = std::env::var("MH_ADB_SMOKE_SERIAL").ok();
        let adb_path = std::env::var("ADB_PATH")
            .unwrap_or_else(|_| "/Users/yunhe/Library/Android/sdk/platform-tools/adb".to_string());
        let cfg = DeviceConfig {
            transport: TransportMode::Adb,
            serial,
            adb_path,
            use_root: true,
            ..Default::default()
        };
        let backend = ShellDeviceBackend::new(cfg);
        let empty_snap = UiSnapshot::empty_unavailable("smoke");

        // Pre-clean
        let _ = backend
            .exec_text("pm uninstall com.minharness.smoke >/dev/null 2>&1 || true; rm -rf /data/local/tmp/mh-projects/mh_smoke", false)
            .await;

        let st = backend.dev_sdk_status().await.expect("dev_sdk_status");
        println!("SDK Status: {}", serde_json::to_string_pretty(&st).unwrap());
        assert_eq!(st["ready"], true, "SDK not ready: {}", st);

        let init_out = backend
            .execute_action(
                &GuiAction::DevInitProject {
                    project_id: "mh_smoke".into(),
                    app_name: "MH Smoke".into(),
                    package_name: "com.minharness.smoke".into(),
                    min_sdk: Some(29),
                    target_sdk: Some(35),
                    template: None,
                    target_packages: vec![],
                    description: None,
                },
                &empty_snap,
            )
            .await
            .expect("DevInitProject");
        println!("{}", init_out);

        let build_out = backend
            .execute_action(
                &GuiAction::DevBuildApk {
                    project_id: "mh_smoke".into(),
                    install: true,
                    clean: true,
                },
                &empty_snap,
            )
            .await
            .expect("DevBuildApk");
        println!("{}", build_out);
        assert!(build_out.contains("installed (Success)"), "unexpected install output: {}", build_out);

        // Verify APK signature directly on Android 16 ART
        let verify_cmd = build_art_java_cmd(
            "/data/local/tmp/mh-sdk",
            "/data/local/tmp/mh-sdk/dex/apksigner-art.jar",
            "com.android.apksigner.ApkSignerTool",
            "verify --verbose /data/local/tmp/mh-projects/mh_smoke/dist/mh_smoke.apk",
        );
        let verify_out = backend.exec_text_timeout(&verify_cmd, false, 30).await.expect("apksigner verify on device");
        println!("On-device apksigner verify:\n{}", verify_out);
        assert!(verify_out.contains("Verifies"));

        let launch_out = backend
            .execute_action(
                &GuiAction::LaunchApp {
                    query: "com.minharness.smoke".into(),
                },
                &empty_snap,
            )
            .await
            .expect("LaunchApp");
        println!("{}", launch_out);
        sleep(Duration::from_millis(1200)).await;

        let logcat_out = backend
            .execute_action(
                &GuiAction::DevReadLogcat {
                    package_name: Some("com.minharness.smoke".into()),
                    tag: None,
                    errors_only: true,
                    lines: Some(60),
                },
                &empty_snap,
            )
            .await
            .expect("DevReadLogcat");
        println!("Logcat errors check:\n{}", logcat_out);
        assert!(!logcat_out.contains("FATAL EXCEPTION"));

        // Cleanup temporary smoke app & project
        let _ = backend
            .exec_text("am force-stop com.minharness.smoke >/dev/null 2>&1 || true; pm uninstall com.minharness.smoke >/dev/null 2>&1 || true; rm -rf /data/local/tmp/mh-projects/mh_smoke", false)
            .await;
    }

    #[tokio::test]
    #[ignore = "requires physical ADB device with MinHarness APK + root"]
    async fn adb_live_vdisplay_smoke_test() {
        let serial = std::env::var("MH_ADB_SMOKE_SERIAL").ok();
        let adb_path = std::env::var("ADB_PATH")
            .unwrap_or_else(|_| "/Users/yunhe/Library/Android/sdk/platform-tools/adb".to_string());
        let cfg = DeviceConfig {
            transport: TransportMode::Adb,
            serial,
            adb_path,
            use_root: true,
            ..Default::default()
        };
        let backend = ShellDeviceBackend::new(cfg);

        let created = backend
            .virtual_display_control("create", Some(1080), Some(2400), Some(420))
            .await
            .expect("vdisplay create");
        println!("vdisplay created: {}", serde_json::to_string_pretty(&created).unwrap());
        let disp_id = created["display_id"].as_u64().unwrap_or(0) as u32;
        assert!(disp_id > 0, "expected display_id > 0, got {}", created);
        assert_eq!(created["active"], true);

        let empty_snap = UiSnapshot::empty_unavailable("vdisplay");
        let launch_out = backend
            .execute_action(
                &GuiAction::LaunchApp {
                    query: "com.android.settings".into(),
                },
                &empty_snap,
            )
            .await
            .expect("launch settings on virtual display");
        println!("launch_out: {}", launch_out);
        sleep(Duration::from_millis(1600)).await;

        let snap = backend.observe(true).await.expect("observe virtual display");
        println!(
            "vdisplay snap: display_id={} pkg={} nodes={} ss_bytes={}",
            snap.display_id,
            snap.foreground_package,
            snap.nodes.len(),
            snap.screenshot_png.as_ref().map(|b| b.len()).unwrap_or(0)
        );
        assert_eq!(snap.display_id, disp_id);
        assert!(!snap.nodes.is_empty(), "expected UI nodes on virtual display");
        let ss = snap
            .screenshot_png
            .as_ref()
            .expect("expected virtual display screenshot");
        assert!(ss.len() > 2 && ss[0] == 0xFF && ss[1] == 0xD8, "expected JPEG screenshot");

        let scroll_out = backend
            .execute_action(
                &GuiAction::ScrollElement {
                    element_id: None,
                    direction: "down".into(),
                    amount: Some(0.5),
                },
                &snap,
            )
            .await
            .expect("scroll on virtual display");
        println!("vdisplay scroll_out: {}", scroll_out);

        let destroyed = backend
            .virtual_display_control("destroy", None, None, None)
            .await
            .expect("vdisplay destroy");
        assert_eq!(destroyed["active"], false);
        assert_eq!(backend.active_display_id().await, 0);
    }

    #[tokio::test]
    #[ignore = "requires physical ADB device with /data/local/tmp/mh-sdk (xposed-api-82.jar)"]
    async fn adb_live_lsposed_smoke_test() {
        let serial = std::env::var("MH_ADB_SMOKE_SERIAL").ok();
        let adb_path = std::env::var("ADB_PATH")
            .unwrap_or_else(|_| "/Users/yunhe/Library/Android/sdk/platform-tools/adb".to_string());
        let cfg = DeviceConfig {
            transport: TransportMode::Adb,
            serial,
            adb_path,
            use_root: true,
            ..Default::default()
        };
        let backend = ShellDeviceBackend::new(cfg);
        let empty_snap = UiSnapshot::empty_unavailable("lsposed");

        let _ = backend
            .exec_text("rm -rf /data/local/tmp/mh-projects/mh_lsp_smoke", false)
            .await;

        let st = backend.dev_sdk_status().await.expect("dev_sdk_status");
        assert_eq!(st["ready"], true, "SDK not ready: {}", st);
        assert_eq!(st["xposed_ready"], true, "xposed-api-82.jar missing: {}", st);

        let init_out = backend
            .execute_action(
                &GuiAction::DevInitProject {
                    project_id: "mh_lsp_smoke".into(),
                    app_name: "MH LSP Smoke".into(),
                    package_name: "com.minharness.lsp.smoke".into(),
                    min_sdk: Some(29),
                    target_sdk: Some(35),
                    template: Some("lsposed".into()),
                    target_packages: vec!["com.android.settings".into()],
                    description: Some("Smoke test LSPosed module".into()),
                },
                &empty_snap,
            )
            .await
            .expect("DevInitProject lsposed");
        println!("{}", init_out);

        let build_out = backend
            .execute_action(
                &GuiAction::DevBuildApk {
                    project_id: "mh_lsp_smoke".into(),
                    install: false,
                    clean: true,
                },
                &empty_snap,
            )
            .await
            .expect("DevBuildApk lsposed");
        println!("{}", build_out);
        assert!(build_out.contains("lsposed_module: true"));

        let zip_list = backend
            .exec_text("unzip -l /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk", false)
            .await
            .expect("unzip -l");
        assert!(zip_list.contains("assets/xposed_init"), "missing assets/xposed_init:\n{}", zip_list);

        let verify_cmd = build_art_java_cmd(
            "/data/local/tmp/mh-sdk",
            "/data/local/tmp/mh-sdk/dex/apksigner-art.jar",
            "com.android.apksigner.ApkSignerTool",
            "verify --verbose /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk",
        );
        let verify_out = backend.exec_text_timeout(&verify_cmd, false, 30).await.expect("apksigner verify");
        assert!(verify_out.contains("Verifies"), "verify failed: {}", verify_out);

        // Confirm HookEntry.java was compiled and Xposed API stubs were compileOnly (not bundled into classes.dex)
        let hook_grep = backend
            .exec_text("unzip -p /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk classes.dex | strings | grep -c 'HookEntry\\.java' || true", false)
            .await
            .expect("check HookEntry compiled into classes.dex");
        assert!(
            hook_grep.trim().parse::<u32>().unwrap_or(0) >= 1,
            "HookEntry.java should be present in classes.dex, got '{}'",
            hook_grep.trim()
        );
        let dex_grep = backend
            .exec_text("unzip -p /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk classes.dex | strings | grep -cE 'XposedHelpers\\.java|XposedBridge\\.java' || true", false)
            .await
            .expect("check compileOnly");
        assert_eq!(dex_grep.trim(), "0", "Xposed API stubs should not be bundled in classes.dex");

        let inspect_out = backend
            .execute_action(
                &GuiAction::DevInspectApp {
                    package_name: Some("com.android.settings".into()),
                    mode: Some("all".into()),
                },
                &empty_snap,
            )
            .await
            .expect("DevInspectApp");
        println!("DevInspectApp:\n{}", inspect_out);
        assert!(inspect_out.contains("com.android.settings"));

        let _ = backend
            .exec_text("rm -rf /data/local/tmp/mh-projects/mh_lsp_smoke", false)
            .await;
    }

    #[test]
    fn m6_collision_guard_case_insensitive_and_empty_foreground_handling() {
        super::actions::check_vdisplay_foreground_collision(
            2,
            "COM.Tencent.MM",
            Some("com.tencent.mm"),
        )
        .unwrap_err();

        // Unknown/empty foreground package does not false-positive block VirtualDisplay launch
        super::actions::check_vdisplay_foreground_collision(2, "com.tencent.mm", None).unwrap();
        super::actions::check_vdisplay_foreground_collision(2, "com.tencent.mm", Some("   "))
            .unwrap();
    }

    #[test]
    fn m6_display_target_serialization_and_input_prefixes() {
        let main_json = serde_json::to_string(&DisplayTarget::Main).unwrap();
        let vd_json = serde_json::to_string(&DisplayTarget::Virtual(7)).unwrap();
        let decoded_main: DisplayTarget = serde_json::from_str(&main_json).unwrap();
        let decoded_vd: DisplayTarget = serde_json::from_str(&vd_json).unwrap();
        assert_eq!(decoded_main, DisplayTarget::Main);
        assert_eq!(decoded_vd, DisplayTarget::Virtual(7));
        assert_eq!(ShellDeviceBackend::input_prefix_for(0), "input");
        assert_eq!(ShellDeviceBackend::input_prefix_for(7), "input -d 7");
    }

    #[test]
    fn m7_secondary_launcher_does_not_mask_main_foreground() {
        let dump = "Display #4 (activities from top to bottom):\n  topResumedActivity=ActivityRecord{a u0 com.vendor.launcher/.Secondary t2}\nDisplay #0 (activities from top to bottom):\n  topResumedActivity=ActivityRecord{b u0 com.example.main/.Activity t1}\n  ResumedActivity: ActivityRecord{a u0 com.vendor.launcher/.Secondary t2}";
        let (pkg, _) = parse_foreground(dump, "");
        assert_eq!(pkg, "com.example.main");
        assert!(super::actions::check_vdisplay_foreground_collision(
            4,
            &pkg,
            Some("com.example.main")
        )
        .is_err());
    }

    #[test]
    fn m7_foreground_respects_exact_display_and_missing_sections() {
        let activities = "Display #40:\n topResumedActivity= a.b/.X\nDisplay #4:\n topResumedActivity= c.d/.Y\nDisplay #0:\n ResumedActivity: a.b/.X";
        let windows = "Display: mDisplayId=4\n mFocusedApp= e.f/.Y\nDisplay: mDisplayId=0\n mFocusedApp= g.h/.Z";
        assert_eq!(super::shell::foreground_on(4, activities, windows).0, "c.d");
        assert_eq!(
            super::shell::foreground_on(3, activities, windows).0,
            "unknown"
        );
        assert_eq!(parse_foreground(activities, windows).0, "g.h");
        assert_eq!(
            super::shell::foreground_on(4, "topResumedActivity= a.b/.X", "").0,
            "unknown"
        );
    }
