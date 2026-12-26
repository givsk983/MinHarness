use crate::profile::HarnessProfile;
use anyhow::{anyhow, Context, Result};
use mh_android::{ActionCard, AndroidKey, GuiAction, TodoItem};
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

/// Build the full tool definitions under `HarnessProfile::Full` (without new spill/memory toggles for backwards compatibility).
pub fn build_gui_tools_with_dev(
    include_shell: bool,
    enable_vision: bool,
    enable_skills: bool,
    enable_dev_tools: bool,
) -> Vec<ToolDefinition> {
    build_tools_for_profile(
        HarnessProfile::Full,
        include_shell,
        enable_vision,
        enable_skills,
        enable_dev_tools,
        false,
        false,
    )
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ToolBuildFlags {
    pub profile: HarnessProfile,
    pub include_shell: bool,
    pub enable_vision: bool,
    pub enable_skills: bool,
    pub enable_dev_tools: bool,
    pub enable_memory: bool,
    pub enable_spill: bool,
    pub enable_subagent: bool,
    pub enable_mcp_clients: bool,
    pub enable_ssh_hosts: bool,
}

/// Build the profile-scoped tool definitions passed to the LLM (`dsh-official-bundles` style).
pub fn build_tools_for_profile(
    profile: HarnessProfile,
    include_shell: bool,
    enable_vision: bool,
    enable_skills: bool,
    enable_dev_tools: bool,
    enable_memory: bool,
    enable_spill: bool,
) -> Vec<ToolDefinition> {
    build_tools_with_flags(ToolBuildFlags {
        profile,
        include_shell,
        enable_vision,
        enable_skills,
        enable_dev_tools,
        enable_memory,
        enable_spill,
        enable_subagent: false,
        enable_mcp_clients: false,
        enable_ssh_hosts: false,
    })
}

/// Full tool schema builder including background jobs, one-shot subagent delegation, and external MCP clients.
pub fn build_tools_with_flags(flags: ToolBuildFlags) -> Vec<ToolDefinition> {
    let profile = flags.profile;
    let include_shell = flags.include_shell;
    let enable_vision = flags.enable_vision;
    let enable_skills = flags.enable_skills;
    let enable_dev_tools = flags.enable_dev_tools;
    let enable_memory = flags.enable_memory;
    let enable_spill = flags.enable_spill;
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
            "observe_screen",
            "Capture a fresh Android screen UI tree snapshot on demand. Use this in lazy/assistant mode before tapping or interacting with the phone screen.",
            json!({
                "type": "object",
                "properties": {
                    "reason": { "type": "string", "description": "Optional brief reason for inspecting the screen." }
                }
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
            "Pause and ask the human user to take over or clarify (REQUIRED for login, SMS OTP, CAPTCHA, payment confirmation, passwords, lock screen unlock, or choices). Optionally pass 2-5 short clickable `options` for mobile tap buttons.",
            json!({
                "type": "object",
                "properties": {
                    "reason": { "type": "string", "description": "Clear explanation of what the user needs to do or confirm." },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional 2-5 short quick-reply button labels shown on mobile/Web UI."
                    }
                },
                "required": ["reason"]
            }),
        ),
        tool(
            "done",
            "Finish the task and report the final answer or result summary to the user. Optionally attach `action_cards` for 1-tap follow-up buttons.",
            json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "Concise final summary or extracted information." },
                    "action_cards": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": { "type": "string", "description": "Short button label (2-10 words)." },
                                "prompt": { "type": "string", "description": "Follow-up task prompt sent when clicked." },
                                "kind": { "type": "string", "enum": ["primary", "secondary", "warning"] }
                            },
                            "required": ["label", "prompt"]
                        },
                        "description": "Optional quick follow-up action buttons displayed below the final answer."
                    }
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
        tool(
            "update_todo",
            "Update the visible multi-step task checklist shown in Android 16+ Live Update capsule, floating overlay, and Web UI. Use for 3+ step tasks so the user sees exact progress.",
            json!({
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "title": { "type": "string", "description": "Short step label (2-12 words)." },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "done", "skipped", "failed"] }
                            },
                            "required": ["id", "title", "status"]
                        }
                    }
                },
                "required": ["items"]
            }),
        ),
    ];

    if enable_spill {
        tools.push(tool(
            "read_spilled_output",
            "Read a line slice or search by keyword inside an oversized tool output that was spilled to session storage (referenced by spill_id).",
            json!({
                "type": "object",
                "properties": {
                    "spill_id": { "type": "string", "description": "Spill handle ID (e.g. 'spill_s004_00')." },
                    "query": { "type": "string", "description": "Optional case-insensitive keyword to search within the spilled output." },
                    "start_line": { "type": "integer", "minimum": 1, "default": 1, "description": "1-based start line when browsing sequentially." },
                    "max_lines": { "type": "integer", "minimum": 1, "maximum": 400, "default": 120 }
                },
                "required": ["spill_id"]
            }),
        ));
    }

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

    if profile.include_notifications(include_shell) {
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
    }

    if profile.include_clipboard(include_shell) {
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
    }

    if profile.include_root_shell(include_shell) {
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
    }

    if profile.include_ksu(include_shell) {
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
    }

    if profile.include_root_shell(include_shell) {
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
    }

    if profile.include_kvm(include_shell) {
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
    }

    if profile.include_lspilot(include_shell) {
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

    if profile.include_pilot_deploy(include_shell, enable_dev_tools) {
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

    if enable_memory {
        tools.push(tool(
            "memory_save",
            "Save or update a persistent fact in the device notebook ('手机小本本'): SoC/Root/LSPosed environment ('device'), reverse-engineered class/method names for an app ('app'), user preference ('preference'), or general note ('note').",
            json!({
                "type": "object",
                "properties": {
                    "category": { "type": "string", "enum": ["device", "app", "preference", "note"], "default": "note" },
                    "key": { "type": "string", "description": "Short unique label or package name (e.g. 'soc_hardware' or 'com.example.shop')." },
                    "content": { "type": "string", "description": "Concise factual details worth remembering across sessions." },
                    "tags": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["key", "content"]
            }),
        ));
        tools.push(tool(
            "memory_search",
            "Search or list saved device/app memories in the persistent notebook.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "category": { "type": "string", "enum": ["device", "app", "preference", "note"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                }
            }),
        ));
        tools.push(tool(
            "memory_delete",
            "Delete an obsolete or inaccurate memory entry by id or exact key.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" }
                },
                "required": ["id"]
            }),
        ));
        tools.push(tool(
            "memory_consolidate",
            "Run maintenance and memory consolidation on the persistent SQLite/FTS5 second-brain store: 'local' deduplicates colliding keys, archives stale 0-hit unpinned Notes (>60 days), and optimizes FTS5; 'llm' also distills up to 40 active non-Device memories into clean merged summaries while archiving superseded ones (all outputs strictly safety-audited).",
            json!({
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["local", "llm"], "default": "local" },
                    "dry_run": { "type": "boolean", "default": false }
                }
            }),
        ));
    }

    if profile.include_dev_studio(enable_dev_tools) {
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
            "Initialize a new zero-Gradle pure-native Android Java project ('app', compileOnly Xposed API 82 'lsposed' module, home-screen 'widget', or card-based 'micro_tool') under the dev workspace.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "Short ASCII project directory slug (2..48 chars, [a-zA-Z0-9_-], e.g. 'pomodoro_app')." },
                    "app_name": { "type": "string", "description": "Display name of the Android app, widget, micro-tool, or LSPosed module." },
                    "package_name": { "type": "string", "description": "Java/Android application package name (e.g. 'com.example.pomodoro')." },
                    "min_sdk": { "type": "integer", "description": "Optional minSdkVersion (default 29)." },
                    "target_sdk": { "type": "integer", "description": "Optional targetSdkVersion (default 35, max 37)." },
                    "template": { "type": "string", "enum": ["app", "lsposed", "widget", "micro_tool"], "default": "app", "description": "Project template: 'app' (standard Android app), 'lsposed' (LSPosed/Xposed module with assets/xposed_init & HookEntry), 'widget' (AppWidgetProvider home-screen widget with RemoteViews, click refresh & config Activity), or 'micro_tool' (card-based HTTP GET probe & local device status micro-app)." },
                    "target_packages": { "type": "array", "items": { "type": "string" }, "description": "Optional list of target Android package names for xposedscope when template='lsposed'." },
                    "description": { "type": "string", "description": "Optional description (shown in LSPosed Manager for 'lsposed', default widget subtitle for 'widget', or app subtitle for 'micro_tool')." }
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
    }

    if profile.include_dev_inspect_and_logcat(include_shell, enable_dev_tools) {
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

    if profile.include_root_shell(include_shell) || profile.include_dev_studio(enable_dev_tools) {
        tools.push(tool(
            "job_start",
            "Start a long-running system operation asynchronously in the background (shell, dev_build_apk, forensics, or logcat) without blocking the conversation loop. Returns job_id.",
            json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["shell", "dev_build_apk", "forensics", "logcat"] },
                    "label": { "type": "string", "description": "Short human-readable job label." },
                    "command": { "type": "string", "description": "Required when kind='shell'." },
                    "as_root": { "type": "boolean", "default": false },
                    "purpose": { "type": "string", "description": "Chinese/plain explanation when kind='shell'." },
                    "project_id": { "type": "string", "description": "Required when kind='dev_build_apk'." },
                    "install": { "type": "boolean", "default": false },
                    "clean": { "type": "boolean", "default": false },
                    "focus": { "type": "string", "enum": ["all", "power", "fps", "thermal", "wakelocks"] },
                    "package_name": { "type": "string" },
                    "sample_secs": { "type": "integer", "minimum": 1, "maximum": 8 },
                    "lines": { "type": "integer", "minimum": 10, "maximum": 500 }
                },
                "required": ["kind"]
            }),
        ));
        tools.push(tool(
            "job_status",
            "Check background job status and retrieve output (optionally wait up to 30s for a specific job_id to finish).",
            json!({
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "Optional job_id; omit to list all jobs." },
                    "wait_secs": { "type": "integer", "minimum": 0, "maximum": 30, "default": 0 }
                }
            }),
        ));
        tools.push(tool(
            "job_cancel",
            "Cancel a running background job by job_id.",
            json!({
                "type": "object",
                "properties": {
                    "job_id": { "type": "string" }
                },
                "required": ["job_id"]
            }),
        ));
    }

    if flags.enable_subagent {
        tools.push(tool(
            "delegate_subagent",
            "Delegate a focused, self-contained child task to a one-shot subagent (optionally running in a background VirtualDisplay or on a faster child model/profile) and return its summary.",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string", "description": "Clear, self-contained objective for the subagent." },
                    "profile": { "type": "string", "enum": ["full", "assistant", "gui_minimal", "lspilot", "kvm", "dev"] },
                    "model": { "type": "string", "description": "Optional child model ID override (defaults to configured subagent_model or parent model)." },
                    "virtual_display": { "type": "boolean", "default": false, "description": "Run the subagent inside a headless VirtualDisplay." },
                    "max_steps": { "type": "integer", "minimum": 1, "maximum": 25, "default": 12 }
                },
                "required": ["goal"]
            }),
        ));
    }

    if flags.enable_mcp_clients {
        tools.push(tool(
            "mcp_list_tools",
            "Discover tools exposed by external MCP servers registered in MinHarness (e.g. Desktop, NAS, Server tools, remote OCR). Supports filtering by server_id, group, or tag, and uses a short TTL cache unless refresh=true.",
            json!({
                "type": "object",
                "properties": {
                    "server_id": { "type": "string", "description": "Optional server_id filter." },
                    "group": { "type": "string", "description": "Optional host group filter (e.g. desktop, nas, server)." },
                    "tag": { "type": "string", "description": "Optional tag filter." },
                    "refresh": { "type": "boolean", "default": false, "description": "Set true to bypass cache and probe live servers." }
                }
            }),
        ));
        tools.push(tool(
            "mcp_call_tool",
            "Invoke a tool on a registered external MCP server (subject to tool_allowlist and safety policy approval in safe_gui mode).",
            json!({
                "type": "object",
                "properties": {
                    "server_id": { "type": "string" },
                    "tool_name": { "type": "string" },
                    "arguments_json": { "type": "string", "default": "{}", "description": "JSON object string of arguments for the remote MCP tool." }
                },
                "required": ["server_id", "tool_name"]
            }),
        ));
    }

    if flags.enable_ssh_hosts {
        tools.push(tool(
            "ssh_list_hosts",
            "List pre-registered remote Desktop/NAS/Server SSH hosts configured for key-only BatchMode access (never exposes secrets).",
            json!({
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "Optional group filter (desktop, nas, server)." },
                    "tag": { "type": "string", "description": "Optional tag filter." }
                }
            }),
        ));
        tools.push(tool(
            "ssh_exec",
            "Execute a shell command on a pre-registered SSH host using public-key BatchMode=yes (audited by shell_audit; read-only diagnostics allow session approval, writes/sudo require per-call confirmation, destructive commands are blocked). Provide a clear Chinese `purpose`.",
            json!({
                "type": "object",
                "properties": {
                    "host_id": { "type": "string", "description": "Target SSH host ID from ssh_list_hosts." },
                    "command": { "type": "string", "description": "Shell command to run on the remote host." },
                    "timeout_secs": { "type": "integer", "minimum": 3, "maximum": 300, "description": "Optional timeout override in seconds (3..300)." },
                    "purpose": { "type": "string", "description": "Plain-language explanation (default Chinese) of what this command checks or changes." }
                },
                "required": ["host_id", "command"]
            }),
        ));
    }

    if profile.include_web_tools() {
        tools.push(tool(
            "web_search",
            "Search the web natively (returns titles, URLs, and snippets without opening a browser). Use this or web_fetch for factual/live web lookups.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query string." },
                    "count": { "type": "integer", "minimum": 1, "maximum": 10, "default": 5 }
                },
                "required": ["query"]
            }),
        ));
        tools.push(tool(
            "web_fetch",
            "Fetch an external HTTP/HTTPS webpage directly and extract clean readable text (HTML stripped; SSRF-protected against private/local IPs; long pages auto-spilled to SpillStore).",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Public http:// or https:// URL to fetch." },
                    "max_chars": { "type": "integer", "minimum": 500, "maximum": 100000, "default": 12000 }
                },
                "required": ["url"]
            }),
        ));
    }

    if profile.include_personal_data() {
        tools.push(tool(
            "calendar_list_events",
            "List device calendar events (read-only via CalendarContract.Instances, expanding recurring events). Defaults to [now-1d, now+14d] if start/end omitted.",
            json!({
                "type": "object",
                "properties": {
                    "start": { "type": "string", "description": "Optional start date/time (RFC3339, YYYY-MM-DD HH:MM:SS, YYYY-MM-DD, or epoch ms)." },
                    "end": { "type": "string", "description": "Optional end date/time (RFC3339, YYYY-MM-DD HH:MM:SS, YYYY-MM-DD, or epoch ms)." },
                    "query": { "type": "string", "description": "Optional case-insensitive title/location/description filter." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30, "default": 20 }
                }
            }),
        ));
        tools.push(tool(
            "contacts_search",
            "Search device contacts by keyword (read-only; empty query forbidden to prevent bulk export; returns minimal name/phone/email fields).",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Required non-empty name/phone/email search keyword." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 10, "default": 5 }
                },
                "required": ["query"]
            }),
        ));
        tools.push(tool(
            "local_docs_search",
            "Search allowlisted local document directories (e.g. /sdcard/Documents, /sdcard/Download, /sdcard/Notes) for readable files matching an optional keyword.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional filename or content keyword." },
                    "subdir": { "type": "string", "description": "Optional subdirectory strictly within configured local_docs_allowlist." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30, "default": 15 }
                }
            }),
        ));
        tools.push(tool(
            "local_docs_read",
            "Read text from an allowlisted local document (.txt, .md, .json, .csv, .log, .docx, .xlsx, .epub, .pdf), or pass 0-based `page` on a .pdf to visually render that page via Android PdfRenderer.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path inside configured local_docs_allowlist." },
                    "page": { "type": "integer", "minimum": 0, "description": "Optional 0-based PDF page index to render visually as JPEG when text extraction is insufficient." },
                    "max_chars": { "type": "integer", "minimum": 500, "maximum": 100000, "default": 24000 }
                },
                "required": ["path"]
            }),
        ));
        tools.push(tool(
            "scheduler_list",
            "List configured proactive scheduled Cron jobs and zero-token local Sentinel triggers (notification, battery, USB, Wi-Fi).",
            json!({
                "type": "object",
                "properties": {}
            }),
        ));
        tools.push(tool(
            "scheduler_upsert",
            "Create or update a persistent Cron routine or zero-token local Sentinel trigger (executes autonomously in background VirtualDisplay or headless Assistant mode with cooldown/quiet-hours/daily-cap/token-budget guardrails).",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Optional existing job ID to update; omit to create new." },
                    "name": { "type": "string", "description": "Short human-readable job title." },
                    "trigger_type": { "type": "string", "enum": ["cron", "notification", "battery", "usb", "wifi"] },
                    "cron_expr": { "type": "string", "description": "5-field cron expression (required when trigger_type='cron', e.g. '0 8 * * *')." },
                    "missed_policy": { "type": "string", "enum": ["skip", "catch_up_once"], "default": "skip" },
                    "event_rule_json": { "type": "string", "description": "JSON rule string for notification/battery/usb/wifi sentinels (e.g. {\"packages\":[\"com.sankuai.meituan\"],\"keywords\":[\"取件码\"]})." },
                    "prompt": { "type": "string", "description": "Autonomous task prompt executed when triggered (strictly audited against secrets/destructive commands)." },
                    "profile": { "type": "string", "enum": ["assistant", "full", "gui_minimal"], "default": "assistant" },
                    "display_target": { "type": "string", "enum": ["virtual", "none", "main"], "default": "virtual" },
                    "policy_mode": { "type": "string", "enum": ["observe_only", "safe_gui", "full_auto"], "default": "safe_gui" },
                    "cooldown_secs": { "type": "integer", "minimum": 10, "default": 300 },
                    "quiet_hours": { "type": "string", "description": "Optional 'HH:MM-HH:MM' quiet window (e.g. '23:00-07:30')." },
                    "max_runs_per_day": { "type": "integer", "minimum": 1, "maximum": 200, "default": 10 },
                    "max_prompt_tokens": { "type": "integer", "minimum": 1000, "default": 40000 },
                    "approval_timeout_secs": { "type": "integer", "minimum": 15, "maximum": 600, "default": 90 },
                    "enabled": { "type": "boolean", "default": true }
                },
                "required": ["name", "trigger_type", "prompt"]
            }),
        ));
        tools.push(tool(
            "scheduler_delete",
            "Delete a persisted scheduled Cron or Sentinel job by id.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" }
                },
                "required": ["id"]
            }),
        ));
        tools.push(tool(
            "scheduler_toggle",
            "Enable or disable a persisted scheduled Cron or Sentinel job by id.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "enabled": { "type": "boolean" }
                },
                "required": ["id", "enabled"]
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
    let get_element_id = || -> Option<u32> {
        get_u32("element_id")
            .or_else(|| get_u32("mark_id"))
            .or_else(|| get_u32("id"))
    };

    match name {
        "launch_app" => Ok(GuiAction::LaunchApp {
            query: get_str("query")?,
        }),
        "open_uri" => Ok(GuiAction::OpenUri {
            uri: get_str("uri")?,
        }),
        "tap" | "tap_element" => {
            let element_id = get_element_id();
            let x = get_u16("x");
            let y = get_u16("y");
            if element_id.is_none() && (x.is_none() || y.is_none()) {
                return Err(anyhow!("tap requires either element_id or both x and y"));
            }
            Ok(GuiAction::Tap { element_id, x, y })
        }
        "double_tap" => {
            let element_id = get_element_id();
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
            let element_id = get_element_id();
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
        "observe_screen" => Ok(GuiAction::ObserveScreen {
            reason: v
                .get("reason")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        }),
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
        "ask_user" => {
            let options = v
                .get("options")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .take(5)
                        .collect()
                })
                .unwrap_or_default();
            Ok(GuiAction::AskUser {
                reason: get_str("reason")?,
                options,
            })
        }
        "done" => {
            let action_cards = v
                .get("action_cards")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let label = item.get("label")?.as_str()?.trim().to_string();
                            let prompt = item.get("prompt")?.as_str()?.trim().to_string();
                            if label.is_empty() || prompt.is_empty() {
                                return None;
                            }
                            let kind = item
                                .get("kind")
                                .and_then(|k| k.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            Some(ActionCard {
                                label,
                                prompt,
                                kind,
                            })
                        })
                        .take(4)
                        .collect()
                })
                .unwrap_or_default();
            Ok(GuiAction::Done {
                summary: get_str("summary")?,
                action_cards,
            })
        }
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
        "read_spilled_output" => Ok(GuiAction::ReadSpilledOutput {
            spill_id: get_str("spill_id")?,
            query: v.get("query").and_then(|x| x.as_str()).map(String::from),
            start_line: v
                .get("start_line")
                .and_then(|x| x.as_u64())
                .map(|n| n as usize),
            max_lines: v
                .get("max_lines")
                .and_then(|x| x.as_u64())
                .map(|n| n as usize),
        }),
        "memory_save" => {
            let tags = v
                .get("tags")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Ok(GuiAction::MemorySave {
                category: v
                    .get("category")
                    .and_then(|x| x.as_str())
                    .unwrap_or("note")
                    .to_string(),
                key: get_str("key")?,
                content: get_str("content")?,
                tags,
            })
        }
        "memory_search" => Ok(GuiAction::MemorySearch {
            query: v.get("query").and_then(|x| x.as_str()).map(String::from),
            category: v.get("category").and_then(|x| x.as_str()).map(String::from),
            limit: v.get("limit").and_then(|x| x.as_u64()).map(|n| n as usize),
        }),
        "memory_delete" => Ok(GuiAction::MemoryDelete {
            id: get_str("id")?,
        }),
        "memory_consolidate" => Ok(GuiAction::MemoryConsolidate {
            mode: v.get("mode").and_then(|x| x.as_str()).map(String::from),
            dry_run: v.get("dry_run").and_then(|x| x.as_bool()).unwrap_or(false),
        }),
        "update_todo" => {
            let arr = v
                .get("items")
                .and_then(|x| x.as_array())
                .ok_or_else(|| anyhow!("update_todo missing 'items' array"))?;
            let items = arr
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.trim().to_string();
                    let title = item.get("title")?.as_str()?.trim().to_string();
                    let status = item
                        .get("status")
                        .and_then(|s| s.as_str())
                        .unwrap_or("pending")
                        .trim()
                        .to_string();
                    if id.is_empty() || title.is_empty() {
                        None
                    } else {
                        Some(TodoItem { id, title, status })
                    }
                })
                .take(16)
                .collect();
            Ok(GuiAction::UpdateTodo { items })
        }
        "job_start" => Ok(GuiAction::JobStart {
            kind: get_str("kind")?,
            label: v.get("label").and_then(|x| x.as_str()).map(String::from),
            command: v.get("command").and_then(|x| x.as_str()).map(String::from),
            as_root: v.get("as_root").and_then(|x| x.as_bool()).unwrap_or(false),
            purpose: v
                .get("purpose")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            project_id: v
                .get("project_id")
                .and_then(|x| x.as_str())
                .map(String::from),
            install: v.get("install").and_then(|x| x.as_bool()).unwrap_or(false),
            clean: v.get("clean").and_then(|x| x.as_bool()).unwrap_or(false),
            focus: v.get("focus").and_then(|x| x.as_str()).map(String::from),
            package_name: v
                .get("package_name")
                .and_then(|x| x.as_str())
                .map(String::from),
            sample_secs: get_u32("sample_secs"),
            lines: get_u32("lines"),
        }),
        "job_status" => Ok(GuiAction::JobStatus {
            job_id: v.get("job_id").and_then(|x| x.as_str()).map(String::from),
            wait_secs: v.get("wait_secs").and_then(|x| x.as_u64()),
        }),
        "job_cancel" => Ok(GuiAction::JobCancel {
            job_id: get_str("job_id")?,
        }),
        "delegate_subagent" => Ok(GuiAction::DelegateSubagent {
            goal: get_str("goal")?,
            profile: v.get("profile").and_then(|x| x.as_str()).map(String::from),
            model: v.get("model").and_then(|x| x.as_str()).map(String::from),
            virtual_display: v
                .get("virtual_display")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            max_steps: get_u32("max_steps"),
        }),
        "mcp_list_tools" => Ok(GuiAction::McpListTools {
            server_id: v
                .get("server_id")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            group: v
                .get("group")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            tag: v
                .get("tag")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            refresh: v.get("refresh").and_then(|x| x.as_bool()).unwrap_or(false),
        }),
        "mcp_call_tool" => {
            let arguments_json = match v.get("arguments_json") {
                Some(Value::String(s)) => s.clone(),
                Some(other) if !other.is_null() => other.to_string(),
                _ => match v.get("arguments") {
                    Some(Value::String(s)) => s.clone(),
                    Some(obj) if !obj.is_null() => obj.to_string(),
                    _ => "{}".to_string(),
                },
            };
            Ok(GuiAction::McpCallTool {
                server_id: get_str("server_id")?,
                tool_name: get_str("tool_name")?,
                arguments_json,
            })
        }
        "ssh_list_hosts" => Ok(GuiAction::SshListHosts {
            group: v
                .get("group")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            tag: v
                .get("tag")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        }),
        "ssh_exec" => {
            let host_id = get_str("host_id")?.trim().to_string();
            let command = get_str("command")?.trim().to_string();
            if host_id.is_empty() || command.is_empty() {
                return Err(anyhow!("ssh_exec requires non-empty 'host_id' and 'command'"));
            }
            Ok(GuiAction::SshExec {
                host_id,
                command,
                timeout_secs: v.get("timeout_secs").and_then(|x| x.as_u64()),
                purpose: v
                    .get("purpose")
                    .and_then(|x| x.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            })
        }
        "web_fetch" => Ok(GuiAction::WebFetch {
            url: get_str("url")?,
            max_chars: v.get("max_chars").and_then(|x| x.as_u64()).map(|n| n as usize),
        }),
        "web_search" => Ok(GuiAction::WebSearch {
            query: get_str("query")?,
            count: get_u32("count"),
        }),
        "calendar_list_events" => Ok(GuiAction::CalendarListEvents {
            start: v.get("start").and_then(|x| x.as_str()).map(String::from),
            end: v.get("end").and_then(|x| x.as_str()).map(String::from),
            query: v.get("query").and_then(|x| x.as_str()).map(String::from),
            limit: v.get("limit").and_then(|x| x.as_u64()).map(|n| n as usize),
        }),
        "contacts_search" => Ok(GuiAction::ContactsSearch {
            query: get_str("query")?,
            limit: v.get("limit").and_then(|x| x.as_u64()).map(|n| n as usize),
        }),
        "local_docs_search" => Ok(GuiAction::LocalDocsSearch {
            query: v.get("query").and_then(|x| x.as_str()).map(String::from),
            subdir: v.get("subdir").and_then(|x| x.as_str()).map(String::from),
            limit: v.get("limit").and_then(|x| x.as_u64()).map(|n| n as usize),
        }),
        "local_docs_read" => Ok(GuiAction::LocalDocsRead {
            path: get_str("path")?,
            page: get_u32("page"),
            max_chars: v.get("max_chars").and_then(|x| x.as_u64()).map(|n| n as usize),
        }),
        "scheduler_list" => Ok(GuiAction::SchedulerList),
        "scheduler_upsert" => {
            let event_rule_json = match v.get("event_rule_json") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(other) if !other.is_null() => Some(other.to_string()),
                _ => v.get("event_rule").and_then(|x| if x.is_null() { None } else { Some(x.to_string()) }),
            };
            Ok(GuiAction::SchedulerUpsert {
                id: v.get("id").and_then(|x| x.as_str()).map(String::from),
                name: get_str("name")?,
                trigger_type: get_str("trigger_type")?,
                cron_expr: v.get("cron_expr").and_then(|x| x.as_str()).map(String::from),
                missed_policy: v.get("missed_policy").and_then(|x| x.as_str()).map(String::from),
                event_rule_json,
                prompt: get_str("prompt")?,
                profile: v.get("profile").and_then(|x| x.as_str()).map(String::from),
                display_target: v.get("display_target").and_then(|x| x.as_str()).map(String::from),
                policy_mode: v.get("policy_mode").and_then(|x| x.as_str()).map(String::from),
                cooldown_secs: v.get("cooldown_secs").and_then(|x| x.as_u64()),
                quiet_hours: v.get("quiet_hours").and_then(|x| x.as_str()).map(String::from),
                max_runs_per_day: get_u32("max_runs_per_day"),
                max_prompt_tokens: v.get("max_prompt_tokens").and_then(|x| x.as_u64()),
                approval_timeout_secs: v.get("approval_timeout_secs").and_then(|x| x.as_u64()),
                enabled: v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true),
            })
        }
        "scheduler_delete" => Ok(GuiAction::SchedulerDelete {
            id: get_str("id")?,
        }),
        "scheduler_toggle" => Ok(GuiAction::SchedulerToggle {
            id: get_str("id")?,
            enabled: v
                .get("enabled")
                .and_then(|x| x.as_bool())
                .ok_or_else(|| anyhow!("scheduler_toggle missing bool field 'enabled'"))?,
        }),
        other => Err(anyhow!("unknown tool '{}'", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_tool_filtering_reduces_schema_surface_dramatically() {
        let full = build_tools_for_profile(HarnessProfile::Full, true, true, true, true, true, true);
        let gui = build_tools_for_profile(
            HarnessProfile::GuiMinimal,
            true,
            false,
            true,
            true,
            true,
            true,
        );
        let pilot = build_tools_for_profile(
            HarnessProfile::Lspilot,
            true,
            false,
            false,
            true,
            true,
            true,
        );
        let kvm = build_tools_for_profile(HarnessProfile::Kvm, true, false, false, true, true, true);

        assert!(full.len() > gui.len() + 20);
        assert!(!gui.iter().any(|t| t.function.name.starts_with("kvm_")));
        assert!(!gui.iter().any(|t| t.function.name.starts_with("pilot_")));
        assert!(!gui.iter().any(|t| t.function.name.starts_with("dev_")));
        assert!(gui.iter().any(|t| t.function.name == "read_spilled_output"));
        assert!(gui.iter().any(|t| t.function.name == "memory_save"));

        assert!(pilot.iter().any(|t| t.function.name == "pilot_analyze_apk"));
        assert!(pilot.iter().any(|t| t.function.name == "pilot_deploy_script"));
        assert!(pilot.iter().any(|t| t.function.name == "dev_inspect_app"));
        assert!(!pilot.iter().any(|t| t.function.name == "dev_build_apk"));

        assert!(kvm.iter().any(|t| t.function.name == "kvm_capture_camera"));
        assert!(kvm.iter().any(|t| t.function.name == "clipboard"));
        assert!(!kvm.iter().any(|t| t.function.name == "pilot_status"));
    }

    #[test]
    fn parses_spill_and_memory_tool_calls() {
        let spill = parse_tool_call(
            "read_spilled_output",
            r#"{"spill_id":"spill_s002_00","query":"Token","max_lines":50}"#,
        )
        .unwrap();
        assert!(matches!(
            spill,
            GuiAction::ReadSpilledOutput {
                max_lines: Some(50),
                ..
            }
        ));

        let mem = parse_tool_call(
            "memory_save",
            r#"{"category":"device","key":"SoC","content":"SM8650","tags":["hw"]}"#,
        )
        .unwrap();
        assert!(matches!(mem, GuiAction::MemorySave { .. }));

        let ask = parse_tool_call(
            "ask_user",
            r#"{"reason":"选择方案","options":["方案A","方案B"]}"#,
        )
        .unwrap();
        assert!(matches!(ask, GuiAction::AskUser { options, .. } if options.len() == 2));

        let done = parse_tool_call(
            "done",
            r#"{"summary":"完成","action_cards":[{"label":"恢复USB","prompt":"恢复默认USB","kind":"primary"}]}"#,
        )
        .unwrap();
        assert!(matches!(done, GuiAction::Done { action_cards, .. } if action_cards.len() == 1));

        let todo = parse_tool_call(
            "update_todo",
            r#"{"items":[{"id":"1","title":"检查环境","status":"done"}]}"#,
        )
        .unwrap();
        assert!(matches!(todo, GuiAction::UpdateTodo { items } if items.len() == 1));

        let mcp = parse_tool_call(
            "mcp_call_tool",
            r#"{"server_id":"ocr","tool_name":"extract","arguments":{"lang":"zh"}}"#,
        )
        .unwrap();
        assert!(matches!(mcp, GuiAction::McpCallTool { .. }));

        let child_tools = build_tools_with_flags(ToolBuildFlags {
            enable_subagent: false,
            enable_mcp_clients: true,
            ..Default::default()
        });
        assert!(!child_tools.iter().any(|t| t.function.name == "delegate_subagent"));
        assert!(child_tools.iter().any(|t| t.function.name == "update_todo"));
        assert!(child_tools.iter().any(|t| t.function.name == "mcp_list_tools"));
    }

    #[test]
    fn m3_v06_personal_data_tools_respect_profile_and_parse_args() {
        let full = build_tools_for_profile(HarnessProfile::Full, true, true, true, true, true, true);
        let asst = build_tools_for_profile(
            HarnessProfile::Assistant,
            false,
            false,
            true,
            true,
            true,
            true,
        );
        let gui = build_tools_for_profile(
            HarnessProfile::GuiMinimal,
            true,
            false,
            true,
            true,
            true,
            true,
        );

        for name in [
            "calendar_list_events",
            "contacts_search",
            "local_docs_search",
            "local_docs_read",
            "scheduler_list",
            "scheduler_upsert",
            "scheduler_delete",
            "scheduler_toggle",
        ] {
            assert!(full.iter().any(|t| t.function.name == name), "full missing {}", name);
            assert!(asst.iter().any(|t| t.function.name == name), "asst missing {}", name);
            assert!(!gui.iter().any(|t| t.function.name == name), "gui should omit {}", name);
        }

        assert!(matches!(
            parse_tool_call(
                "calendar_list_events",
                r#"{"start":"2026-12-01","end":"2026-12-15","query":"standup","limit":10}"#,
            )
            .unwrap(),
            GuiAction::CalendarListEvents { limit: Some(10), .. }
        ));
        assert!(matches!(
            parse_tool_call("contacts_search", r#"{"query":"Alice","limit":5}"#).unwrap(),
            GuiAction::ContactsSearch { limit: Some(5), .. }
        ));
        assert!(matches!(
            parse_tool_call(
                "local_docs_search",
                r#"{"query":"budget","subdir":"/sdcard/Documents"}"#,
            )
            .unwrap(),
            GuiAction::LocalDocsSearch { .. }
        ));
        assert!(matches!(
            parse_tool_call(
                "local_docs_read",
                r#"{"path":"/sdcard/Documents/report.pdf","page":2,"max_chars":4000}"#,
            )
            .unwrap(),
            GuiAction::LocalDocsRead {
                page: Some(2),
                max_chars: Some(4000),
                ..
            }
        ));
        assert!(matches!(
            parse_tool_call("scheduler_list", "{}").unwrap(),
            GuiAction::SchedulerList
        ));
        assert!(matches!(
            parse_tool_call(
                "scheduler_upsert",
                r#"{"name":"Pickup","trigger_type":"notification","event_rule":{"keywords":["取件码"]},"prompt":"Check pickup","cooldown_secs":120}"#,
            )
            .unwrap(),
            GuiAction::SchedulerUpsert {
                cooldown_secs: Some(120),
                ..
            }
        ));
        assert!(matches!(
            parse_tool_call("scheduler_toggle", r#"{"id":"j1","enabled":false}"#).unwrap(),
            GuiAction::SchedulerToggle { enabled: false, .. }
        ));
        assert!(matches!(
            parse_tool_call("scheduler_delete", r#"{"id":"j1"}"#).unwrap(),
            GuiAction::SchedulerDelete { .. }
        ));
    }

    #[test]
    fn m6_personal_data_and_scheduler_tool_validation_errors() {
        assert!(parse_tool_call("contacts_search", "{}").is_err());
        assert!(parse_tool_call("local_docs_read", "{}").is_err());
        assert!(parse_tool_call("scheduler_toggle", r#"{"id":"j1"}"#).is_err());
        assert!(parse_tool_call("scheduler_delete", "{}").is_err());
        assert!(parse_tool_call(
            "scheduler_upsert",
            r#"{"name":"Job","trigger_type":"cron"}"#,
        )
        .is_err());
        assert!(parse_tool_call("nonexistent_tool", "{}").is_err());
    }

    #[test]
    fn m6_scheduler_upsert_accepts_string_and_object_event_rule_json() {
        let with_str = parse_tool_call(
            "scheduler_upsert",
            r#"{"name":"USB Watch","trigger_type":"usb","event_rule_json":"{\"usb_action\":\"add\"}","prompt":"Inspect USB"}"#,
        )
        .unwrap();
        assert!(matches!(
            with_str,
            GuiAction::SchedulerUpsert {
                event_rule_json: Some(ref s),
                enabled: true,
                ..
            } if s.contains("usb_action")
        ));

        let with_obj = parse_tool_call(
            "scheduler_upsert",
            r#"{"name":"Bat Watch","trigger_type":"battery","event_rule":{"battery_below":15},"prompt":"Enable saver","enabled":false}"#,
        )
        .unwrap();
        assert!(matches!(
            with_obj,
            GuiAction::SchedulerUpsert {
                event_rule_json: Some(ref s),
                enabled: false,
                ..
            } if s.contains("battery_below")
        ));

        let mem_cons = parse_tool_call(
            "memory_consolidate",
            r#"{"mode":"maintain","dry_run":true}"#,
        )
        .unwrap();
        assert!(matches!(
            mem_cons,
            GuiAction::MemoryConsolidate {
                dry_run: true,
                ..
            }
        ));
    }

    #[test]
    fn m1_tap_element_and_mark_id_alias_parse() {
        let a1 = parse_tool_call("tap_element", r#"{"mark_id":7}"#).unwrap();
        assert!(matches!(
            a1,
            GuiAction::Tap {
                element_id: Some(7),
                x: None,
                y: None
            }
        ));
        let a2 = parse_tool_call("tap", r#"{"id":12}"#).unwrap();
        assert!(matches!(
            a2,
            GuiAction::Tap {
                element_id: Some(12),
                x: None,
                y: None
            }
        ));
        let a3 = parse_tool_call("double_tap", r#"{"mark_id":3}"#).unwrap();
        assert!(matches!(
            a3,
            GuiAction::DoubleTap {
                element_id: Some(3),
                ..
            }
        ));
    }

    #[test]
    fn m2_mcp_list_and_ssh_tools_parse_and_schema_flags() {
        let with_ssh = build_tools_with_flags(ToolBuildFlags {
            enable_mcp_clients: true,
            enable_ssh_hosts: true,
            ..Default::default()
        });
        assert!(with_ssh.iter().any(|t| t.function.name == "ssh_list_hosts"));
        assert!(with_ssh.iter().any(|t| t.function.name == "ssh_exec"));

        let without_ssh = build_tools_with_flags(ToolBuildFlags {
            enable_mcp_clients: true,
            enable_ssh_hosts: false,
            ..Default::default()
        });
        assert!(!without_ssh.iter().any(|t| t.function.name == "ssh_list_hosts"));
        assert!(!without_ssh.iter().any(|t| t.function.name == "ssh_exec"));

        let mcp_filtered = parse_tool_call(
            "mcp_list_tools",
            r#"{"group":"nas","tag":"storage","refresh":true}"#,
        )
        .unwrap();
        assert!(matches!(
            mcp_filtered,
            GuiAction::McpListTools {
                server_id: None,
                group: Some(ref g),
                tag: Some(ref t),
                refresh: true,
            } if g == "nas" && t == "storage"
        ));

        let ssh_list = parse_tool_call("ssh_list_hosts", r#"{"group":"desktop"}"#).unwrap();
        assert!(matches!(
            ssh_list,
            GuiAction::SshListHosts {
                group: Some(ref g),
                tag: None
            } if g == "desktop"
        ));

        let ssh_exec = parse_tool_call(
            "ssh_exec",
            r#"{"host_id":"nas_main","command":"df -h","timeout_secs":15,"purpose":"检查磁盘占用"}"#,
        )
        .unwrap();
        assert!(matches!(
            ssh_exec,
            GuiAction::SshExec {
                ref host_id,
                ref command,
                timeout_secs: Some(15),
                purpose: Some(ref p),
            } if host_id == "nas_main" && command == "df -h" && p == "检查磁盘占用"
        ));

        assert!(parse_tool_call("ssh_exec", r#"{"host_id":" ","command":"df"}"#).is_err());
        assert!(parse_tool_call("ssh_exec", r#"{"host_id":"nas","command":"  "}"#).is_err());
    }

    #[test]
    fn m4_dev_init_project_schema_and_parser_support_widget_and_micro_tool() {
        let tools = build_tools_for_profile(HarnessProfile::Full, true, true, true, true, true, true);
        let init_tool = tools
            .iter()
            .find(|t| t.function.name == "dev_init_project")
            .expect("dev_init_project tool schema");
        let enum_vals: Vec<&str> = init_tool.function.parameters["properties"]["template"]["enum"]
            .as_array()
            .expect("template enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(enum_vals, vec!["app", "lsposed", "widget", "micro_tool"]);

        let widget_act = parse_tool_call(
            "dev_init_project",
            r#"{"project_id":"bat_widget","app_name":"电量看板","package_name":"com.demo.widget","template":"widget","description":"电量监控"}"#,
        )
        .unwrap();
        assert!(matches!(
            widget_act,
            GuiAction::DevInitProject {
                ref project_id,
                template: Some(ref tpl),
                description: Some(ref desc),
                ..
            } if project_id == "bat_widget" && tpl == "widget" && desc == "电量监控"
        ));

        let micro_act = parse_tool_call(
            "dev_init_project",
            r#"{"project_id":"net_probe","app_name":"接口探针","package_name":"com.demo.probe","template":"micro_tool"}"#,
        )
        .unwrap();
        assert!(matches!(
            micro_act,
            GuiAction::DevInitProject {
                ref project_id,
                template: Some(ref tpl),
                ..
            } if project_id == "net_probe" && tpl == "micro_tool"
        ));

        let default_act = parse_tool_call(
            "dev_init_project",
            r#"{"project_id":"basic_app","app_name":"基础工具","package_name":"com.demo.basic"}"#,
        )
        .unwrap();
        assert!(matches!(
            default_act,
            GuiAction::DevInitProject {
                ref project_id,
                template: None,
                ..
            } if project_id == "basic_app"
        ));
    }
}
