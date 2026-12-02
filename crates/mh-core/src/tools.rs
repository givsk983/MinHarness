use anyhow::{anyhow, Context, Result};
use mh_android::{AndroidKey, GuiAction};
use mh_model::{FunctionDefinition, ToolDefinition};
use serde_json::{json, Value};

fn tool(name: &str, description: &str, parameters: Value) -> ToolDefinition {
    ToolDefinition {
        kind: "function".to_string(),
        function: FunctionDefinition {
            name: name.to_string(),
            description: description.to_string(),
            parameters,
        },
    }
}

/// Convenience wrapper preserving original signature.
pub fn build_gui_tools(include_shell: bool) -> Vec<ToolDefinition> {
    build_gui_tools_with_caps(include_shell, false)
}

/// Build the orthogonal GUI & Root/System tool definitions passed to the LLM.
pub fn build_gui_tools_with_caps(include_shell: bool, enable_vision: bool) -> Vec<ToolDefinition> {
    build_gui_tools_full(include_shell, enable_vision, false)
}

/// Build the full tool definitions including optional Vision, Root/KernelSU, and Skill cultivation tools.
pub fn build_gui_tools_full(
    include_shell: bool,
    enable_vision: bool,
    enable_skills: bool,
) -> Vec<ToolDefinition> {
    build_gui_tools_with_dev(include_shell, enable_vision, enable_skills, false)
}

/// Build the full tool definitions including optional Vision, Root/KernelSU, Skill, and on-device Dev tools.
pub fn build_gui_tools_with_dev(
    include_shell: bool,
    enable_vision: bool,
    enable_skills: bool,
    enable_dev_tools: bool,
) -> Vec<ToolDefinition> {
    let mut tools = vec![
        tool(
            "launch_app",
            "Launch an installed Android app directly by Chinese/English app name or package name (e.g. '设置', '微信', '美团', 'com.android.settings'). Prefer this over returning home and hunting for icons.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "App name (Chinese or English) or exact package name." }
                },
                "required": ["query"]
            }),
        ),
        tool(
            "open_uri",
            "Open a URL or Android DeepLink URI via VIEW Intent (e.g. https://... or app-specific scheme).",
            json!({
                "type": "object",
                "properties": {
                    "uri": { "type": "string", "description": "Target URI or URL." }
                },
                "required": ["uri"]
            }),
        ),
        tool(
            "tap",
            "Tap a UI element by its [element_id] from the latest element list (preferred), OR by normalized (x, y) coordinates in 0..1000 when an element is missing from the tree.",
            json!({
                "type": "object",
                "properties": {
                    "element_id": { "type": "integer", "description": "Element number [id] from the current UI list." },
                    "x": { "type": "integer", "minimum": 0, "maximum": 1000, "description": "Optional fallback normalized X (0..1000)." },
                    "y": { "type": "integer", "minimum": 0, "maximum": 1000, "description": "Optional fallback normalized Y (0..1000)." }
                }
            }),
        ),
        tool(
            "double_tap",
            "Double tap a UI element by element_id or normalized (x, y) coordinates (e.g. like a video, zoom an image).",
            json!({
                "type": "object",
                "properties": {
                    "element_id": { "type": "integer" },
                    "x": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y": { "type": "integer", "minimum": 0, "maximum": 1000 }
                }
            }),
        ),
        tool(
            "long_press",
            "Long press a UI element by element_id or normalized (x, y) coordinates.",
            json!({
                "type": "object",
                "properties": {
                    "element_id": { "type": "integer" },
                    "x": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "duration_ms": { "type": "integer", "default": 700 }
                }
            }),
        ),
        tool(
            "scroll_element",
            "Scroll inside a specific scrollable container [element_id] (or the whole screen if omitted) in a semantic direction ('down' reveals content below, 'up' reveals content above, 'left'/'right' scrolls horizontal carousels).",
            json!({
                "type": "object",
                "properties": {
                    "element_id": { "type": "integer", "description": "Optional scrollable container [id]." },
                    "direction": { "type": "string", "enum": ["down", "up", "left", "right"] },
                    "amount": { "type": "number", "minimum": 0.2, "maximum": 0.85, "default": 0.6 }
                },
                "required": ["direction"]
            }),
        ),
        tool(
            "swipe",
            "Swipe on screen using normalized 0..1000 coordinates for custom gestures (prefer scroll_element for regular scrolling).",
            json!({
                "type": "object",
                "properties": {
                    "x1": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y1": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "x2": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y2": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "duration_ms": { "type": "integer", "default": 320 }
                },
                "required": ["x1", "y1", "x2", "y2"]
            }),
        ),
        tool(
            "type_text",
            "Type text into the currently focused input field. Always tap the EditText first to focus it if it is not already focused.",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Text to input." },
                    "clear_first": { "type": "boolean", "default": false, "description": "Clear existing text before typing." },
                    "press_enter": { "type": "boolean", "default": false, "description": "Press Enter/Search after typing." }
                },
                "required": ["text"]
            }),
        ),
        tool(
            "press_key",
            "Press an Android hardware/navigation key: BACK, HOME, ENTER, RECENTS, DELETE, TAB.",
            json!({
                "type": "object",
                "properties": {
                    "key": {
                        "type": "string",
                        "enum": ["BACK", "HOME", "ENTER", "RECENTS", "DELETE", "TAB"]
                    }
                },
                "required": ["key"]
            }),
        ),
        tool(
            "wake_screen",
            "Turn on / wake up the phone display when SCREEN_OFF is reported (if PIN/biometric locked, follow with ask_user).",
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        tool(
            "wait",
            "Wait for page loading, network requests, or animations before re-observing the screen.",
            json!({
                "type": "object",
                "properties": {
                    "seconds": { "type": "number", "minimum": 0.5, "maximum": 10.0, "default": 2.0 }
                },
                "required": ["seconds"]
            }),
        ),
        tool(
            "ask_user",
            "Pause and ask the human user to take over or clarify (REQUIRED for login, SMS OTP, CAPTCHA, payment confirmation, passwords, lock screen unlock, or ambiguous personal choices).",
            json!({
                "type": "object",
                "properties": {
                    "reason": { "type": "string", "description": "Clear explanation of what the user needs to do or confirm." }
                },
                "required": ["reason"]
            }),
        ),
        tool(
            "done",
            "Finish the task and report the final answer or result summary to the user.",
            json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "Concise final summary or extracted information." }
                },
                "required": ["summary"]
            }),
        ),
        tool(
            "fail",
            "Abort the task when it is genuinely impossible or blocked.",
            json!({
                "type": "object",
                "properties": {
                    "reason": { "type": "string", "description": "Why the task cannot be completed." }
                },
                "required": ["reason"]
            }),
        ),
        tool(
            "virtual_display",
            "Manage a headless background Android VirtualDisplay so GUI tasks (launch_app, tap, swipe, observe) run completely in the background without disturbing the user's physical main screen. Operations: 'create' (creates virtual display and routes subsequent GUI actions/observations to it), 'use_virtual' (ensures virtual display exists and routes to it), 'use_main' (switches routing back to physical display 0), 'destroy' (releases virtual display), 'status'.",
            json!({
                "type": "object",
                "properties": {
                    "operation": {
                        "type": "string",
                        "enum": ["status", "create", "destroy", "use_virtual", "use_main"]
                    },
                    "width": { "type": "integer", "minimum": 360, "maximum": 2160, "default": 1080 },
                    "height": { "type": "integer", "minimum": 640, "maximum": 3840, "default": 2400 },
                    "dpi": { "type": "integer", "minimum": 160, "maximum": 640, "default": 420 }
                },
                "required": ["operation"]
            }),
        ),
    ];

    if enable_vision {
        tools.push(tool(
            "inspect_screen_visual",
            "Attach a real visual screenshot of the current screen when UI elements are missing from the text tree (e.g. Mini-Programs, WebView, Flutter, games, unlabeled icon buttons, or image content).",
            json!({
                "type": "object",
                "properties": {
                    "reason": { "type": "string", "description": "What visual detail you need to inspect." }
                },
                "required": ["reason"]
            }),
        ));
    }

    if include_shell {
        tools.push(tool(
            "read_notifications",
            "Read active Android notification summaries (titles & texts) without switching apps. Requires human confirmation in safe_gui mode.",
            json!({
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30, "default": 10 }
                }
            }),
        ));
        tools.push(tool(
            "clipboard",
            "Read ('get') or write ('set') the Android system clipboard. Reading requires confirmation in safe_gui mode.",
            json!({
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["get", "set"] },
                    "text": { "type": "string", "description": "Text to copy (required when operation='set')." }
                },
                "required": ["operation"]
            }),
        ));
        tools.push(tool(
            "probe_system",
            "Read-only root kernel/hardware/KernelSU probe (auto-allowed, zero UI clicks). Use scope='battery' for true fuel-gauge battery health (charge_full, charge_full_design, cycle_count, qcom-battery soh/resistance), 'hardware' for SoC/CPU cluster freq tables/WALT/cpu_boost/GPU devfreq & KGSL power levels/IO scheduler/thermal policy/uclamp, 'ksu' for KernelSU version, installed modules, Zygisk/LSPosed and Download zips, or 'all'.",
            json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "enum": ["all", "battery", "hardware", "ksu"],
                        "default": "all"
                    }
                }
            }),
        ));
        tools.push(tool(
            "probe_forensics",
            "Read-only root forensics for battery wattage/drain, kernel wakeup sources & batterystats wakelocks, foreground/target app FPS & frame jank (gfxinfo), and thermal CPU frequency clamping. Always auto-allowed.",
            json!({
                "type": "object",
                "properties": {
                    "focus": {
                        "type": "string",
                        "enum": ["all", "power", "fps", "thermal", "wakelocks"],
                        "default": "all"
                    },
                    "package_name": { "type": "string", "description": "Optional target app package for gfxinfo FPS/jank sampling (auto-detects foreground app if omitted)." },
                    "sample_secs": { "type": "integer", "minimum": 1, "maximum": 8, "default": 3, "description": "Live power/frequency sampling duration in seconds (1..8)." }
                }
            }),
        ));
        tools.push(tool(
            "create_ksu_module",
            "Generate and package a standard flashable Magisk/KernelSU/APatch module .zip natively in Rust and save it to /sdcard/Download/MinHarness/<id>.zip. Always run probe_system(scope='hardware') first when creating performance/scheduler modules so CPU policies, frequencies, and GPU paths match this exact device. Scripts are statically audited; service.sh should wait for sys.boot_completed=1 and guard every sysfs write with [ -w ... ].",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Module ID (2..48 chars, a-zA-Z0-9_.-, e.g. 'mh_sched_sm8650')." },
                    "name": { "type": "string", "description": "Human-readable module title." },
                    "version": { "type": "string", "description": "Version string (e.g. 'v1.0.0')." },
                    "version_code": { "type": "integer", "description": "Optional integer versionCode (defaults to 1)." },
                    "author": { "type": "string", "description": "Optional author name (defaults to MinHarness)." },
                    "description": { "type": "string", "description": "Short summary of what this module tunes." },
                    "service_sh": { "type": "string", "description": "Optional late_start service.sh script body (boot-time tuning)." },
                    "post_fs_data_sh": { "type": "string", "description": "Optional early post-fs-data.sh script body (never block)." },
                    "action_sh": { "type": "string", "description": "Optional KernelSU manager Action button script (action.sh)." },
                    "sepolicy_rule": { "type": "string", "description": "Optional sepolicy.rule lines." },
                    "system_prop": { "type": "string", "description": "Optional resetprop system.prop lines." },
                    "output_path": { "type": "string", "description": "Optional destination .zip path under /sdcard/ (defaults to /sdcard/Download/MinHarness/<id>.zip)." }
                },
                "required": ["id", "name", "version", "description"]
            }),
        ));
        tools.push(tool(
            "ksu_module",
            "Manage KernelSU modules via `ksud module` (list, install, enable, disable, uninstall, undo-uninstall). 'list' is auto-allowed; 'install' ALWAYS pauses for explicit human confirmation before flashing a verified module .zip. Never auto-reboot; instruct the user to reboot after flashing.",
            json!({
                "type": "object",
                "properties": {
                    "operation": {
                        "type": "string",
                        "enum": ["list", "install", "enable", "disable", "uninstall", "undo-uninstall"]
                    },
                    "target": {
                        "type": "string",
                        "description": "Path to .zip file (for 'install') or module id (for enable/disable/uninstall/undo-uninstall)."
                    }
                },
                "required": ["operation"]
            }),
        ));
        tools.push(tool(
            "download_github_release",
            "Fetch the latest official GitHub release asset (e.g. Zygisk Next, LSPosed, PIF, Tricky Store) and save it to /sdcard/Download/MinHarness/ with SHA-256 verification. Requires approval in safe_gui mode.",
            json!({
                "type": "object",
                "properties": {
                    "repo": { "type": "string", "description": "GitHub repository in 'owner/repo' format (e.g. 'Dr-TSNG/ZygiskNext' or 'JingMatrix/LSPosed')." },
                    "asset_pattern": { "type": "string", "description": "Optional case-insensitive substring to select the right release zip (e.g. 'zygisk' or 'release')." },
                    "dest_dir": { "type": "string", "description": "Optional directory under /sdcard/ (defaults to /sdcard/Download/MinHarness)." }
                },
                "required": ["repo"]
            }),
        ));
        tools.push(tool(
            "shell",
            "Run a custom Android shell command when specialized tools above do not cover the query (root commands require human approval; destructive commands & bypasses are hard-blocked). ALWAYS provide a concise Chinese `purpose` explaining what this command reads or modifies so the user can review and approve it.",
            json!({
                "type": "object",
                "properties": {
                    "purpose": {
                        "type": "string",
                        "description": "Plain-language explanation (default Chinese) of WHY this command is needed and whether it only reads data or modifies settings (e.g. '只读查询 CPU WALT 调度与 GPU 功耗档位参数，不修改系统')."
                    },
                    "command": { "type": "string" },
                    "as_root": { "type": "boolean", "default": false }
                },
                "required": ["command", "purpose"]
            }),
        ));
        tools.push(tool(
            "kvm_status",
            "Probe L3 Physical AI KVM hardware capabilities (kernel CONFIG_USB_CONFIGFS_F_HID & F_MASS_STORAGE, /config/usb_gadget/g1, active /dev/hidg* devices, ISO directory, and Camera2 lenses). Always auto-allowed.",
            json!({
                "type": "object",
                "properties": {}
            }),
        ));
        tools.push(tool(
            "kvm_usb_gadget",
            "Configure this phone's USB-C port as a composite physical HID keyboard/mouse and/or USB Mass Storage CD-ROM/flash drive via Linux ConfigFS (/config/usb_gadget/g1) to control an external PC/BIOS/server. Profiles: 'hid', 'hid_storage', 'storage', 'restore'.",
            json!({
                "type": "object",
                "properties": {
                    "profile": { "type": "string", "enum": ["hid", "hid_storage", "storage", "restore"] },
                    "keep_adb": { "type": "boolean", "default": false, "description": "Optional: keep ffs.adb alongside HID/storage (default false for clean macOS/BIOS HID enumeration; restore always brings ADB back)." },
                    "mouse_mode": { "type": "string", "enum": ["rel", "abs"], "default": "rel" },
                    "iso_path": { "type": "string", "description": "Optional .iso or .img path under /sdcard/Download/MinHarness/isos/ to mount immediately." },
                    "cdrom": { "type": "boolean", "default": true },
                    "read_only": { "type": "boolean", "default": true }
                },
                "required": ["profile"]
            }),
        ));
        tools.push(tool(
            "kvm_iso",
            "Manage bootable ISO/IMG images under /sdcard/Download/MinHarness/isos/ and hot-mount/eject them on the USB Mass Storage LUN ('list', 'mount', 'eject', 'create_img').",
            json!({
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["list", "mount", "eject", "create_img"] },
                    "path": { "type": "string", "description": "Target .iso or .img path under /sdcard/ or /data/local/tmp/." },
                    "cdrom": { "type": "boolean", "default": true },
                    "read_only": { "type": "boolean", "default": true },
                    "size_mb": { "type": "integer", "minimum": 16, "maximum": 4096, "default": 256 }
                },
                "required": ["operation"]
            }),
        ));
        tools.push(tool(
            "kvm_capture_camera",
            "Capture a live upright JPEG frame from the phone's physical camera (back/front) to visually observe an external PC monitor, BIOS menu, boot menu, or terminal screen during L3 Physical AI KVM tasks.",
            json!({
                "type": "object",
                "properties": {
                    "lens": { "type": "string", "enum": ["back", "front"], "default": "back" },
                    "reason": { "type": "string", "description": "What you are checking on the external screen." },
                    "quality": { "type": "integer", "minimum": 50, "maximum": 95, "default": 82 }
                },
                "required": ["reason"]
            }),
        ));
        tools.push(tool(
            "kvm_hid_key",
            "Send physical USB HID keyboard key or shortcut chord (e.g. 'F12', 'DEL', 'ESC', 'ENTER', 'UP', 'DOWN', 'ALT+TAB', 'WIN+R', 'CMD+SPACE', 'CMD+TAB', 'CTRL+CMD+Q', 'CTRL+ALT+DEL') to the connected target host (macOS, Windows, Linux, or BIOS). Supports repeat bursts.",
            json!({
                "type": "object",
                "properties": {
                    "keys": { "type": "string", "description": "Single key or '+'-separated combo (supports CMD/COMMAND/OPT/CTRL/ALT/SHIFT/WIN)." },
                    "repeat": { "type": "integer", "minimum": 1, "maximum": 25, "default": 1 },
                    "interval_ms": { "type": "integer", "minimum": 25, "maximum": 1000, "default": 90 },
                    "hold_ms": { "type": "integer", "minimum": 15, "maximum": 1000, "default": 45 }
                },
                "required": ["keys"]
            }),
        ));
        tools.push(tool(
            "kvm_hid_type",
            "Type ASCII text (commands, scripts, URLs, English greetings, or ASCII art) over the physical USB HID keyboard to the connected target host. Note: raw USB HID scancodes support ASCII characters only; use char_delay_ms (e.g. 35-55ms) for natural typewriter pacing.",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "press_enter": { "type": "boolean", "default": false },
                    "char_delay_ms": { "type": "integer", "minimum": 2, "maximum": 120, "default": 10 }
                },
                "required": ["text"]
            }),
        ));
        tools.push(tool(
            "kvm_hid_mouse",
            "Control physical USB HID mouse on the connected target host: 'move' (relative dx,dy in -127..127), 'click'/'double_click' (left/right/middle), 'scroll' (wheel), 'jiggle' (tiny zero-net-drift keep-awake nudge with optional repeat & interval_ms), or 'abs_move'/'abs_click' (normalized 0..1000 x,y when mouse_mode='abs').",
            json!({
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["move", "click", "double_click", "scroll", "jiggle", "abs_move", "abs_click"] },
                    "dx": { "type": "integer", "minimum": -127, "maximum": 127 },
                    "dy": { "type": "integer", "minimum": -127, "maximum": 127 },
                    "x": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "wheel": { "type": "integer", "minimum": -127, "maximum": 127 },
                    "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" },
                    "repeat": { "type": "integer", "minimum": 1, "maximum": 30, "default": 3, "description": "Number of keep-awake jiggle pulses when operation='jiggle'." },
                    "interval_ms": { "type": "integer", "minimum": 250, "maximum": 5000, "default": 600, "description": "Delay between jiggle pulses in ms." }
                },
                "required": ["operation"]
            }),
        ));
        tools.push(tool(
            "pilot_status",
            "Probe Root/Zygisk/LSPosed activation status, MinHarness module activity, on-device DEX compiler SDK readiness, foreground package, and all apps with active LSPilot rules or dynamic .dex scripts.",
            json!({
                "type": "object",
                "properties": {}
            }),
        ));
        tools.push(tool(
            "pilot_analyze_apk",
            "Pure-Rust LSPilot static analyzer for any installed Android APK (reads AndroidManifest, classes*.dex, resources.arsc without external jadx). Modes: 'summary', 'search_classes', 'search_methods', 'search_strings' (finds const-string cross-references), 'inspect_class', 'disassemble_method' (Dalvik bytecode), 'resources'.",
            json!({
                "type": "object",
                "properties": {
                    "package_name": { "type": "string" },
                    "mode": { "type": "string", "enum": ["summary", "search_classes", "search_methods", "search_strings", "inspect_class", "disassemble_method", "resources"], "default": "summary" },
                    "query": { "type": "string" },
                    "class_name": { "type": "string" },
                    "method_name": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                },
                "required": ["package_name"]
            }),
        ));
        tools.push(tool(
            "pilot_rules",
            "Manage zero-recompile declarative LSPosed Hook rules for MinHarness's built-in LSPilot runtime (/data/data/<pkg>/cache/mh_pilot/rules.json). Operations: 'list', 'upsert' (pass rule_json with id/enabled/class_name/method_name/param_types/action[trace|replace_return|modify_args|nop]/value_type/value), 'toggle', 'delete', 'clear'.",
            json!({
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["list", "upsert", "toggle", "delete", "clear"] },
                    "package_name": { "type": "string" },
                    "rule_json": { "type": "string", "description": "JSON object matching PilotRule schema for 'upsert'." },
                    "rule_id": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "restart_target": { "type": "boolean", "default": false }
                },
                "required": ["operation", "package_name"]
            }),
        ));
        tools.push(tool(
            "pilot_scripts",
            "List, delete, or clear hot-deployed dynamic .dex scripts under /data/data/<pkg>/cache/mh_pilot/scripts/ and canonical storage.",
            json!({
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["list", "delete", "clear"] },
                    "package_name": { "type": "string" },
                    "script_id": { "type": "string", "description": "Required when operation='delete'." },
                    "restart_target": { "type": "boolean", "default": false }
                },
                "required": ["operation", "package_name"]
            }),
        ));
        tools.push(tool(
            "pilot_read_logs",
            "Read runtime hook trace output from /data/data/<pkg>/cache/mh_pilot/pilot.log and MinHarness LSPosed module logs.",
            json!({
                "type": "object",
                "properties": {
                    "package_name": { "type": "string" },
                    "lines": { "type": "integer", "minimum": 10, "maximum": 400, "default": 100 }
                },
                "required": ["package_name"]
            }),
        ));
    }

    if include_shell || enable_dev_tools {
        tools.push(tool(
            "pilot_deploy_script",
            "Compile a single Java hook class on-device via ecj+d8 directly to a standalone .dex (zero APK rebuild/reinstall) and deploy it to /data/data/<pkg>/cache/mh_pilot/scripts/ for InMemoryDexClassLoader execution. Class must have public void init(XC_LoadPackage.LoadPackageParam, java.util.function.Consumer<String>).",
            json!({
                "type": "object",
                "properties": {
                    "package_name": { "type": "string" },
                    "script_id": { "type": "string", "description": "Short ASCII slug (2..48 chars)." },
                    "class_name": { "type": "string", "default": "com.minharness.pilot.PilotScript" },
                    "java_source": { "type": "string" },
                    "restart_target": { "type": "boolean", "default": false }
                },
                "required": ["package_name", "script_id", "java_source"]
            }),
        ));
    }

    if enable_skills {
        tools.push(tool(
            "list_skills",
            "List or search user-cultivated Skills stored on this device (returns skill IDs, names, descriptions, triggers, and maturity levels).",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional keyword to filter skills." }
                }
            }),
        ));
        tools.push(tool(
            "load_skill",
            "Load the full SKILL.md instructions and field-tested lessons of a cultivated Skill before executing a matching workflow.",
            json!({
                "type": "object",
                "properties": {
                    "skill_id": { "type": "string", "description": "Skill ID from the skill catalog or list_skills." }
                },
                "required": ["skill_id"]
            }),
        ));
        tools.push(tool(
            "save_skill",
            "Create a new Skill or evolve/upgrade an existing Skill's SKILL.md procedure when the user asks you to learn, remember, or cultivate a repeatable workflow.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Kebab-case ASCII slug (e.g. 'wechat-daily-digest')." },
                    "name": { "type": "string", "description": "Human-readable skill title." },
                    "description": { "type": "string", "description": "Short summary of when to trigger this skill." },
                    "instructions": { "type": "string", "description": "Actionable Markdown SOP steps, UI hints, and safety rules." },
                    "triggers": { "type": "array", "items": { "type": "string" }, "description": "Keywords or package names that trigger this skill." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Category tags (e.g. gui, root, daily)." },
                    "change_note": { "type": "string", "description": "Short summary of what was created or improved." }
                },
                "required": ["id", "name", "description", "instructions"]
            }),
        ));
        tools.push(tool(
            "record_skill_lesson",
            "Append a concise field-tested tip or pitfall discovered during execution to an existing Skill so it gets smarter over time.",
            json!({
                "type": "object",
                "properties": {
                    "skill_id": { "type": "string", "description": "Existing Skill ID." },
                    "lesson": { "type": "string", "description": "Concrete tip or pitfall learned during this run." },
                    "kind": { "type": "string", "enum": ["tip", "pitfall", "user_feedback"], "default": "tip" }
                },
                "required": ["skill_id", "lesson"]
            }),
        ));
    }

    if enable_dev_tools {
        tools.push(tool(
            "dev_sdk_status",
            "Check whether the on-device Method A native Android build SDK (aapt2, ecj-art.jar, d8-art.jar, apksigner-art.jar, android.jar, debug.keystore, ART runtime) is installed and list existing projects.",
            json!({
                "type": "object",
                "properties": {}
            }),
        ));
        tools.push(tool(
            "dev_install_sdk",
            "Install or update the on-device Method A native Android SDK from a local archive path (under /sdcard/ or /data/local/tmp/) or a GitHub release repository ('owner/repo').",
            json!({
                "type": "object",
                "properties": {
                    "local_archive": { "type": "string", "description": "Optional path to .tar.gz/.zip SDK archive already on device (under /sdcard/ or /data/local/tmp/)." },
                    "repo": { "type": "string", "description": "Optional GitHub repository in 'owner/repo' format hosting the SDK release." },
                    "asset_pattern": { "type": "string", "description": "Optional case-insensitive asset filename substring (e.g. 'arm64')." }
                }
            }),
        ));
        tools.push(tool(
            "dev_init_project",
            "Initialize a new zero-Gradle pure-native Android Java project (standard 'app' or compileOnly Xposed API 82 'lsposed' module) under the dev workspace.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "Short ASCII project directory slug (2..48 chars, [a-zA-Z0-9_-], e.g. 'pomodoro_app')." },
                    "app_name": { "type": "string", "description": "Display name of the Android app or LSPosed module." },
                    "package_name": { "type": "string", "description": "Java/Android application package name (e.g. 'com.example.pomodoro')." },
                    "min_sdk": { "type": "integer", "description": "Optional minSdkVersion (default 29)." },
                    "target_sdk": { "type": "integer", "description": "Optional targetSdkVersion (default 35)." },
                    "template": { "type": "string", "enum": ["app", "lsposed"], "default": "app", "description": "Project template: 'app' (standard Android app) or 'lsposed' (LSPosed/Xposed module with assets/xposed_init & HookEntry)." },
                    "target_packages": { "type": "array", "items": { "type": "string" }, "description": "Optional list of target Android package names for xposedscope when template='lsposed'." },
                    "description": { "type": "string", "description": "Optional module/app description (shown in LSPosed Manager for template='lsposed')." }
                },
                "required": ["project_id", "app_name", "package_name"]
            }),
        ));
        tools.push(tool(
            "dev_list_files",
            "List all projects in the dev workspace (when project_id is omitted) or list files inside a project (excluding build/ by default).",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "Optional project ID; omit to list all projects." },
                    "include_build": { "type": "boolean", "default": false, "description": "Include build/ and dist/ artifacts when listing project files." }
                }
            }),
        ));
        tools.push(tool(
            "dev_read_file",
            "Read a UTF-8 file inside a dev project with 1-based line numbers.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "path": { "type": "string", "description": "Relative path inside project (e.g. 'src/com/example/MainActivity.java')." },
                    "start_line": { "type": "integer", "description": "Optional 1-based start line." },
                    "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line." }
                },
                "required": ["project_id", "path"]
            }),
        ));
        tools.push(tool(
            "dev_write_file",
            "Create or overwrite a UTF-8 file inside a dev project. Always prefer this over `shell` to avoid escaping errors.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "path": { "type": "string", "description": "Relative path inside project." },
                    "content": { "type": "string", "description": "Full UTF-8 file contents." }
                },
                "required": ["project_id", "path", "content"]
            }),
        ));
        tools.push(tool(
            "dev_edit_file",
            "Edit a file inside a dev project by replacing an exact matching text block `old_text` with `new_text`.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "path": { "type": "string", "description": "Relative path inside project." },
                    "old_text": { "type": "string", "description": "Exact existing snippet to replace (must match uniquely unless replace_all=true)." },
                    "new_text": { "type": "string", "description": "Replacement snippet." },
                    "replace_all": { "type": "boolean", "default": false }
                },
                "required": ["project_id", "path", "old_text", "new_text"]
            }),
        ));
        tools.push(tool(
            "dev_build_apk",
            "Build a signed native APK for a dev project on-device using aapt2 -> ecj on ART -> d8 on ART -> Rust zipalign -> apksigner v2 on ART, and optionally install via `pm install -r`.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "install": { "type": "boolean", "default": false, "description": "If true, also install the compiled APK on-device after signing." },
                    "clean": { "type": "boolean", "default": false, "description": "If true, ignore incremental resource cache and run a clean rebuild." }
                },
                "required": ["project_id"]
            }),
        ));
        tools.push(tool(
            "dev_read_logcat",
            "Read recent Android logcat lines filtered by package name, tag, or errors_only (*:E) to debug runtime crashes.",
            json!({
                "type": "object",
                "properties": {
                    "package_name": { "type": "string", "description": "Optional app package name to inspect PID / crash logs." },
                    "tag": { "type": "string", "description": "Optional logcat tag filter." },
                    "errors_only": { "type": "boolean", "default": false },
                    "lines": { "type": "integer", "default": 120, "description": "Number of tail lines (10..500)." }
                }
            }),
        ));
        tools.push(tool(
            "dev_inspect_app",
            "Read-only Root inspector for target app package metadata, top Activity/View hierarchy class names & resource IDs, and live LSPosed module logs (/data/adb/lspd/log/modules_*.log). Useful before writing an LSPosed UI/UX hook.",
            json!({
                "type": "object",
                "properties": {
                    "package_name": { "type": "string", "description": "Optional target package name (defaults to foreground app)." },
                    "mode": { "type": "string", "enum": ["all", "ui", "package", "lsposed"], "default": "all" }
                }
            }),
        ));
    }

    tools
}

pub fn parse_tool_call(name: &str, raw_args: &str) -> Result<GuiAction> {
    let v: Value = if raw_args.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(raw_args)
            .with_context(|| format!("invalid JSON arguments for tool '{}': {}", name, raw_args))?
    };

    let get_str = |k: &str| -> Result<String> {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| anyhow!("tool '{}' missing string field '{}'", name, k))
    };
    let get_u16 = |k: &str| -> Option<u16> {
        v.get(k)
            .and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f.round() as u64)))
            .map(|n| n.min(1000) as u16)
    };
    let get_u32 = |k: &str| -> Option<u32> {
        v.get(k)
            .and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f.round() as u64)))
            .map(|n| n as u32)
    };

    match name {
        "launch_app" => Ok(GuiAction::LaunchApp {
            query: get_str("query")?,
        }),
        "open_uri" => Ok(GuiAction::OpenUri {
            uri: get_str("uri")?,
        }),
        "tap" => {
            let element_id = get_u32("element_id");
            let x = get_u16("x");
            let y = get_u16("y");
            if element_id.is_none() && (x.is_none() || y.is_none()) {
                return Err(anyhow!("tap requires either element_id or both x and y"));
            }
            Ok(GuiAction::Tap { element_id, x, y })
        }
        "double_tap" => {
            let element_id = get_u32("element_id");
            let x = get_u16("x");
            let y = get_u16("y");
            if element_id.is_none() && (x.is_none() || y.is_none()) {
                return Err(anyhow!(
                    "double_tap requires either element_id or both x and y"
                ));
            }
            Ok(GuiAction::DoubleTap { element_id, x, y })
        }
        "long_press" => {
            let element_id = get_u32("element_id");
            let x = get_u16("x");
            let y = get_u16("y");
            if element_id.is_none() && (x.is_none() || y.is_none()) {
                return Err(anyhow!(
                    "long_press requires either element_id or both x and y"
                ));
            }
            let duration_ms = v.get("duration_ms").and_then(|x| x.as_u64());
            Ok(GuiAction::LongPress {
                element_id,
                x,
                y,
                duration_ms,
            })
        }
        "scroll_element" => Ok(GuiAction::ScrollElement {
            element_id: get_u32("element_id"),
            direction: get_str("direction")?,
            amount: v.get("amount").and_then(|x| x.as_f64()).map(|f| f as f32),
        }),
        "swipe" => Ok(GuiAction::Swipe {
            x1: get_u16("x1").ok_or_else(|| anyhow!("swipe missing x1"))?,
            y1: get_u16("y1").ok_or_else(|| anyhow!("swipe missing y1"))?,
            x2: get_u16("x2").ok_or_else(|| anyhow!("swipe missing x2"))?,
            y2: get_u16("y2").ok_or_else(|| anyhow!("swipe missing y2"))?,
            duration_ms: v.get("duration_ms").and_then(|x| x.as_u64()),
        }),
        "type_text" => Ok(GuiAction::TypeText {
            text: get_str("text")?,
            clear_first: v
                .get("clear_first")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            press_enter: v
                .get("press_enter")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        }),
        "press_key" => {
            let k = get_str("key")?.to_uppercase();
            let key = match k.as_str() {
                "BACK" => AndroidKey::Back,
                "HOME" => AndroidKey::Home,
                "ENTER" => AndroidKey::Enter,
                "RECENTS" => AndroidKey::Recents,
                "DELETE" | "DEL" => AndroidKey::Delete,
                "TAB" => AndroidKey::Tab,
                "POWER" => AndroidKey::Power,
                "VOLUME_UP" => AndroidKey::VolumeUp,
                "VOLUME_DOWN" => AndroidKey::VolumeDown,
                _ => return Err(anyhow!("unsupported key '{}'", k)),
            };
            Ok(GuiAction::PressKey { key })
        }
        "wake_screen" => Ok(GuiAction::WakeScreen),
        "inspect_screen_visual" => Ok(GuiAction::InspectVisual {
            reason: v
                .get("reason")
                .and_then(|x| x.as_str())
                .unwrap_or("visual check")
                .to_string(),
        }),
        "read_notifications" => Ok(GuiAction::ReadNotifications {
            limit: get_u32("limit"),
        }),
        "clipboard" => Ok(GuiAction::Clipboard {
            operation: get_str("operation")?,
            text: v
                .get("text")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        }),
        "wait" => Ok(GuiAction::Wait {
            seconds: v.get("seconds").and_then(|x| x.as_f64()).unwrap_or(2.0) as f32,
        }),
        "ask_user" => Ok(GuiAction::AskUser {
            reason: get_str("reason")?,
        }),
        "done" => Ok(GuiAction::Done {
            summary: get_str("summary")?,
        }),
        "fail" => Ok(GuiAction::Fail {
            reason: get_str("reason")?,
        }),
        "shell" => Ok(GuiAction::Shell {
            command: get_str("command")?,
            as_root: v.get("as_root").and_then(|x| x.as_bool()).unwrap_or(false),
            purpose: v
                .get("purpose")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        }),
        "probe_system" => Ok(GuiAction::ProbeSystem {
            scope: v
                .get("scope")
                .and_then(|x| x.as_str())
                .unwrap_or("all")
                .to_string(),
        }),
        "create_ksu_module" => Ok(GuiAction::CreateKsuModule {
            id: get_str("id")?,
            name: get_str("name")?,
            version: v
                .get("version")
                .and_then(|x| x.as_str())
                .unwrap_or("v1.0.0")
                .to_string(),
            version_code: get_u32("version_code"),
            author: v
                .get("author")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            description: get_str("description")?,
            service_sh: v
                .get("service_sh")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            post_fs_data_sh: v
                .get("post_fs_data_sh")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            action_sh: v
                .get("action_sh")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            sepolicy_rule: v
                .get("sepolicy_rule")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            system_prop: v
                .get("system_prop")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            output_path: v
                .get("output_path")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        }),
        "ksu_module" => Ok(GuiAction::KsuModule {
            operation: get_str("operation")?,
            target: v
                .get("target")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        }),
        "download_github_release" => Ok(GuiAction::DownloadGithubRelease {
            repo: get_str("repo")?,
            asset_pattern: v
                .get("asset_pattern")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            dest_dir: v
                .get("dest_dir")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        }),
        "list_skills" => Ok(GuiAction::ListSkills {
            query: v
                .get("query")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        }),
        "load_skill" => Ok(GuiAction::LoadSkill {
            skill_id: get_str("skill_id")?,
        }),
        "save_skill" => {
            let parse_str_arr = |key: &str| -> Vec<String> {
                v.get(key)
                    .and_then(|x| x.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| item.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            Ok(GuiAction::SaveSkill {
                id: get_str("id")?,
                name: get_str("name")?,
                description: get_str("description")?,
                instructions: get_str("instructions")?,
                triggers: parse_str_arr("triggers"),
                tags: parse_str_arr("tags"),
                change_note: v
                    .get("change_note")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
            })
        }
        "record_skill_lesson" => Ok(GuiAction::RecordSkillLesson {
            skill_id: get_str("skill_id")?,
            lesson: get_str("lesson")?,
            kind: v
                .get("kind")
                .and_then(|x| x.as_str())
                .unwrap_or("tip")
                .to_string(),
        }),
        "dev_sdk_status" => Ok(GuiAction::DevSdkStatus),
        "dev_install_sdk" => Ok(GuiAction::DevInstallSdk {
            repo: v.get("repo").and_then(|x| x.as_str()).map(String::from),
            asset_pattern: v
                .get("asset_pattern")
                .and_then(|x| x.as_str())
                .map(String::from),
            local_archive: v
                .get("local_archive")
                .and_then(|x| x.as_str())
                .map(String::from),
        }),
        "dev_init_project" => {
            let target_packages = v
                .get("target_packages")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            Ok(GuiAction::DevInitProject {
                project_id: get_str("project_id")?,
                app_name: get_str("app_name")?,
                package_name: get_str("package_name")?,
                min_sdk: get_u32("min_sdk"),
                target_sdk: get_u32("target_sdk"),
                template: v
                    .get("template")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                target_packages,
                description: v
                    .get("description")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
            })
        }
        "dev_list_files" => Ok(GuiAction::DevListFiles {
            project_id: v
                .get("project_id")
                .and_then(|x| x.as_str())
                .map(String::from),
            include_build: v
                .get("include_build")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        }),
        "dev_read_file" => Ok(GuiAction::DevReadFile {
            project_id: get_str("project_id")?,
            path: get_str("path")?,
            start_line: v
                .get("start_line")
                .and_then(|x| x.as_u64())
                .map(|n| n as usize),
            end_line: v
                .get("end_line")
                .and_then(|x| x.as_u64())
                .map(|n| n as usize),
        }),
        "dev_write_file" => Ok(GuiAction::DevWriteFile {
            project_id: get_str("project_id")?,
            path: get_str("path")?,
            content: get_str("content")?,
        }),
        "dev_edit_file" => Ok(GuiAction::DevEditFile {
            project_id: get_str("project_id")?,
            path: get_str("path")?,
            old_text: get_str("old_text")?,
            new_text: get_str("new_text")?,
            replace_all: v
                .get("replace_all")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        }),
        "dev_build_apk" => Ok(GuiAction::DevBuildApk {
            project_id: get_str("project_id")?,
            install: v.get("install").and_then(|x| x.as_bool()).unwrap_or(false),
            clean: v.get("clean").and_then(|x| x.as_bool()).unwrap_or(false),
        }),
        "dev_read_logcat" => Ok(GuiAction::DevReadLogcat {
            package_name: v
                .get("package_name")
                .and_then(|x| x.as_str())
                .map(String::from),
            tag: v.get("tag").and_then(|x| x.as_str()).map(String::from),
            errors_only: v
                .get("errors_only")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            lines: get_u32("lines"),
        }),
        "dev_inspect_app" => Ok(GuiAction::DevInspectApp {
            package_name: v
                .get("package_name")
                .and_then(|x| x.as_str())
                .map(String::from),
            mode: v.get("mode").and_then(|x| x.as_str()).map(String::from),
        }),
        "virtual_display" => Ok(GuiAction::VirtualDisplay {
            operation: get_str("operation")?,
            width: get_u32("width"),
            height: get_u32("height"),
            dpi: get_u32("dpi"),
        }),
        "probe_forensics" => Ok(GuiAction::ProbeForensics {
            focus: v
                .get("focus")
                .and_then(|x| x.as_str())
                .unwrap_or("all")
                .to_string(),
            package_name: v
                .get("package_name")
                .and_then(|x| x.as_str())
                .map(String::from),
            sample_secs: get_u32("sample_secs"),
        }),
        "kvm_status" => Ok(GuiAction::KvmStatus),
        "kvm_usb_gadget" => Ok(GuiAction::KvmUsbGadget {
            profile: get_str("profile")?,
            keep_adb: v.get("keep_adb").and_then(|x| x.as_bool()).unwrap_or(false),
            mouse_mode: v.get("mouse_mode").and_then(|x| x.as_str()).map(String::from),
            iso_path: v.get("iso_path").and_then(|x| x.as_str()).map(String::from),
            cdrom: v.get("cdrom").and_then(|x| x.as_bool()).unwrap_or(true),
            read_only: v.get("read_only").and_then(|x| x.as_bool()).unwrap_or(true),
        }),
        "kvm_iso" => Ok(GuiAction::KvmIso {
            operation: get_str("operation")?,
            path: v.get("path").and_then(|x| x.as_str()).map(String::from),
            cdrom: v.get("cdrom").and_then(|x| x.as_bool()).unwrap_or(true),
            read_only: v.get("read_only").and_then(|x| x.as_bool()).unwrap_or(true),
            size_mb: get_u32("size_mb"),
        }),
        "kvm_capture_camera" => Ok(GuiAction::KvmCaptureCamera {
            lens: v
                .get("lens")
                .and_then(|x| x.as_str())
                .unwrap_or("back")
                .to_string(),
            reason: v
                .get("reason")
                .and_then(|x| x.as_str())
                .unwrap_or("observe external screen")
                .to_string(),
            quality: v
                .get("quality")
                .and_then(|x| x.as_u64())
                .map(|n| n.clamp(50, 95) as u8),
        }),
        "kvm_hid_key" => Ok(GuiAction::KvmHidKey {
            keys: get_str("keys")?,
            repeat: get_u32("repeat"),
            interval_ms: v.get("interval_ms").and_then(|x| x.as_u64()),
            hold_ms: v.get("hold_ms").and_then(|x| x.as_u64()),
        }),
        "kvm_hid_type" => Ok(GuiAction::KvmHidType {
            text: get_str("text")?,
            press_enter: v
                .get("press_enter")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            char_delay_ms: v.get("char_delay_ms").and_then(|x| x.as_u64()),
        }),
        "kvm_hid_mouse" => Ok(GuiAction::KvmHidMouse {
            operation: get_str("operation")?,
            dx: v.get("dx").and_then(|x| x.as_i64()).map(|n| n.clamp(-127, 127) as i16),
            dy: v.get("dy").and_then(|x| x.as_i64()).map(|n| n.clamp(-127, 127) as i16),
            x: get_u16("x"),
            y: get_u16("y"),
            wheel: v.get("wheel").and_then(|x| x.as_i64()).map(|n| n.clamp(-127, 127) as i8),
            button: v.get("button").and_then(|x| x.as_str()).map(String::from),
            repeat: get_u32("repeat"),
            interval_ms: v.get("interval_ms").and_then(|x| x.as_u64()),
        }),
        "pilot_status" => Ok(GuiAction::PilotStatus),
        "pilot_analyze_apk" => Ok(GuiAction::PilotAnalyzeApk {
            package_name: get_str("package_name")?,
            mode: v
                .get("mode")
                .and_then(|x| x.as_str())
                .unwrap_or("summary")
                .to_string(),
            query: v.get("query").and_then(|x| x.as_str()).map(String::from),
            class_name: v.get("class_name").and_then(|x| x.as_str()).map(String::from),
            method_name: v.get("method_name").and_then(|x| x.as_str()).map(String::from),
            limit: v.get("limit").and_then(|x| x.as_u64()).map(|n| n as usize),
        }),
        "pilot_rules" => Ok(GuiAction::PilotRules {
            operation: get_str("operation")?,
            package_name: get_str("package_name")?,
            rule_json: v.get("rule_json").and_then(|x| x.as_str()).map(String::from),
            rule_id: v.get("rule_id").and_then(|x| x.as_str()).map(String::from),
            enabled: v.get("enabled").and_then(|x| x.as_bool()),
            restart_target: v
                .get("restart_target")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        }),
        "pilot_scripts" => Ok(GuiAction::PilotScripts {
            operation: get_str("operation")?,
            package_name: get_str("package_name")?,
            script_id: v.get("script_id").and_then(|x| x.as_str()).map(String::from),
            restart_target: v
                .get("restart_target")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        }),
        "pilot_deploy_script" => Ok(GuiAction::PilotDeployScript {
            package_name: get_str("package_name")?,
            script_id: get_str("script_id")?,
            class_name: v.get("class_name").and_then(|x| x.as_str()).map(String::from),
            java_source: get_str("java_source")?,
            restart_target: v
                .get("restart_target")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        }),
        "pilot_read_logs" => Ok(GuiAction::PilotReadLogs {
            package_name: get_str("package_name")?,
            lines: get_u32("lines"),
        }),
        other => Err(anyhow!("unknown tool '{}'", other)),
    }
}
