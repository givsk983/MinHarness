<div align="center">

# MinHarness

[Source build v0.5.4 · Android versionCode 9](docs/v0.5.4.md)

Lightweight Rust AI GUI & Root/KernelSU Automation Harness for Rooted Android (Android 11–17 / KernelSU), inspired by DeepSeek Harness (`dsh`).

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--17%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

**English** &nbsp;·&nbsp; [简体中文](README.zh-CN.md) &nbsp;·&nbsp; [한국어](README.ko.md) &nbsp;·&nbsp; [日本語](README.ja.md)

</div>

## Highlights

- **Personal Cost, Token & Efficiency Dashboard (`AnalyticsSheet` / Web / CLI)**:
  - Tracks daily cost/token trends, cache savings, P95 latency, action success rates, fast/slow role breakdowns, monthly budgets, `USD`/`CNY` conversion, and custom per-model pricing (`minharness analytics`), billing `local_fallback` calls at `$0.00`.
- **Lv.3/Lv.4 Skill Deterministic Step-Macros & Seamless LLM Fallback**:
  - Compiles trajectory logs into audited, allowlisted GUI step macros with zero tokens (`skill_macro.rs`, `macro_exec.rs`, `SkillMacroSheet`). Pure GUI `auto_complete` macros run with `0` LLM calls and seamlessly fall back to the LLM when a selector is missing, policy denies an action, or mid-run `steer` arrives.
- **Encrypted Cross-Network Pairing, Pure-Native QR Codes & Offline Local LLM Fallback**:
  - Optional `tokio-rustls` HTTPS/WSS listener with offline P-256 self-signed or custom PEM certificates, strict loopback SHA-256 pinning, LAN/Tailscale/WireGuard CIDR Origin allowlists, one-time `#pair=` codes exchanged for `HttpOnly; SameSite=Strict; Secure` cookies, privilege separation (`Master` vs `PairedSession`), immediate SSE/WS revocation, and pure-native zero-dependency QR rendering (`QrCodeRenderer.java` + `qr-render.js`).
  - `local_fallback` routing adds cached loopback health probing, automatic cloud-outage fallback, and fail-closed `offline_only` / `privacy_force_local` blocking (`offline_only` also blocks `web_fetch`/`web_search`). Zero-bloat external `llama-server` / `.gguf` lifecycle management ships via `local_llm.rs`, `minharness local-llm`, modular Web UI, and `LocalLlmSheet.java`.
- **On-Device Home-Screen Widgets & Micro-Tool Templates (`dev_builder/`)**:
  - Extends zero-Gradle `dev_init_project` with `widget` (`AppWidgetProvider` + `RemoteViews` + `requestPinAppWidget`) and `micro_tool` templates alongside modularized Android, Rust, and Web codebases.

- **Heterogeneous Fast/Slow Model Routing (`planner_model` / `executor_model` / `vision_model`) & Set-of-Mark (SoM)**:
  - Lightweight routing state machine (`agent/router.rs`) splits initial planning/recovery (`planner_model`), routine GUI execution (`executor_model`), and visual steps (`vision_model`), while preserving byte-immutable `messages[0]` KV Prefix Cache, cross-role `reasoning_content` cleanup, and zero-config single-model fallback (`ModelRoutingSheet`).
  - Native `DeviceBridge.screenshot_som` (`som.rs`) renders crisp numbered bounding boxes (`[1] [2] ...`) directly onto screenshots for `inspect_visual` and automatic stuck/sparse-UI fallback, enabling accurate unlabeled icon tapping via `tap_element` while strictly respecting `privacy_blocked_packages`.
- **Bidirectional Phone ↔ Desktop/NAS Cooperation (MCP Fleet + Key-Only Controlled SSH + Enhanced `/mcp`)**:
  - External MCP Fleet (`mcp_client.rs`) adds `desktop` / `nas` / `server` grouping, tags, wildcard `tool_allowlist` filtering, 120s TTL tool-list caching, and concurrent `probe_fleet`.
  - Key-only controlled SSH (`ssh_hosts.rs` + `RemoteHostsSheet`) provides `ssh_list_hosts` / `ssh_exec` (`BatchMode=yes`, `SpillStore` overflow, `PasswordAuthentication=no`), guarded in `mh-policy` `shell_audit` (`SafeGui` session-scoped read-only vs HITL approval for writes and hard blocks on destructive commands).
  - Inbound MCP Server (`/mcp` & `stdio`) expands to `14` guarded tools (adding `android_install_apk`, `android_logcat`, plus `android_observe(som)` and `android_action(display_id)`) and `5` read-only resources (adding `minharness://remote/hosts`).
- **Remote Messaging Channels (`Telegram` / `Feishu` / `Matrix` / `Webhook`)**:
  - Zero-public-IP gateway (`channels/` + `ChannelsSheet`) connects **Telegram Bot** (`getUpdates` + InlineKeyboard), **Feishu / Lark** (official `tokio-tungstenite` WS `pbbp2` + interactive cards), **Matrix** (`/sync` long polling), and **Webhook** (Bearer + HMAC-SHA256 anti-replay verification & SSRF-hardened callbacks).
  - Enforces default-deny `allowed_chat_ids` / `allowed_user_ids` allowlists, `/new` / `/stop` / `/status` / `/approve` / `/reject`, automatic mid-run `steer` injection, screenshot/approval/summary pushback, and proactive Cron/sentinel reporting.

- **Lazy-Observe `assistant` Profile, Mid-Run Steering & True Dual-Display Concurrency**:
  - 6 scenario profiles (`full`, `assistant`, `gui_minimal`, `lspilot`, `kvm`, `dev`) plus `observe_mode` (`auto | always | lazy`) and on-demand `observe_screen`: pure Q&A, web, memory, and personal-data turns skip initial screen capture for instant low-token responses while keeping full Root/GUI tools reachable on demand.
  - Real-time mid-run steering (`POST /api/tasks/:session_id/steer`, `HarnessEvent::UserSteered`) lets you inject corrections from the chat box, Floating Overlay, or Web UI without aborting the running task.
  - Parameterized `DisplayTarget::{Main, Virtual(u32)}` and 4-lane hardware locks (`main_display_lock`, `virtual_display_lock`, `clipboard_lock`, `kvm_lock`) unlock simultaneous **Main Display GUI + Background VirtualDisplay GUI + N Chat/Web/Memory/MCP sessions**, complete with foreground same-package collision protection.
- **SQLite + FTS5 Second-Brain Memory (`MemoryStore`) & Prefix-Cache-Safe Compaction**:
  - Upgraded to WAL-mode `memory.db` with automatic atomic migration from legacy `memories.json`, bilingual English/Chinese FTS5 search (`unicode61` + CJK n-grams), frequency (`hit_count`) and exponential time-decay ranking, local `maintain` cleanup, and LLM-assisted `memory_consolidate` — keeping `messages[0]` immutable and guarded by `mh_policy::audit_persisted_text`.
  - Oversized system, forensics, and reverse-engineering outputs spill to session disk (`spills/spill_*.txt`) with `read_spilled_output` slice/keyword retrieval; per-step `checkpoints.jsonl` powers `sessions fork` branching and `/compact` (`llm_checkpoint` with deterministic fallback).
- **Native Web Search/Fetch, Privacy Guardrails & Sandboxed Personal Data Tools**:
  - Built-in `web_fetch` (HTML-to-text with `SpillStore` overflow) and `web_search` (Tavily / Brave / SearXNG / keyless DuckDuckGo fallback), strictly hardened in `mh-policy` against SSRF across loopback, private IPv4/IPv6 ranges, DNS resolutions, and HTTP redirects.
  - Privacy guardrails block UI-tree/screenshot uploads (and notification sentinel forwarding) on `privacy_blocked_packages` (password managers, 2FA authenticators, banking apps) and support optional `redact_pii_before_llm` redaction for API keys, Bearer tokens, SMS OTP codes, card numbers, and ID numbers.
  - Read-only structured personal data tools: `calendar_list_events` (recurring `CalendarContract.Instances` expansion), keyword-only `contacts_search`, and `local_docs_search` / `local_docs_read` (pure-Rust `.docx`/`.xlsx`/`.epub` extraction, native `PdfRenderer` PDF page rendering, and canonicalized allowlist sandboxing).
- **Persistent Scheduler & Zero-Token Local Sentinels (`mh-scheduler`)**:
  - SQLite-backed 5-field Cron scheduler (`scheduler.db`, Linux `timerfd` `CLOCK_BOOTTIME_ALARM` Deep Doze wakeup + Android `AlarmManager` fallback) and 4 zero-token local sentinels (**Notification** with anti-self-loop & privacy blacklist filtering, **Battery/Thermal**, **USB uevent**, and **Wi-Fi SSID**), executing autonomously inside a background `VirtualDisplay` under cooldown, quiet-hours, daily run-cap, and token-budget guardrails (`scheduler_*` tools + `SchedulerSheet`).
- **Multimodal Attachments, System-Level Android Entries & Floating Voice/Screen Overlay**:
  - Streamlined `+` composer menu (`Camera` / `Photo` / `File`) attaches images (`MessageContent::Parts`) and text/code/logs (`SpillStore`) with automatic `vision_model` fallback when the primary model lacks vision.
  - System-wide zero-friction entry points: Android `ACTION_SEND` / `ACTION_SEND_MULTIPLE` & `ACTION_PROCESS_TEXT` (`ShareIntentRouter`), Quick Settings `QuickAskTileService`, and an upgraded Floating Capsule / Dynamic Island featuring hold-to-speak (`SpeechRecognizer`) and one-tap **Ask Current Screen** with automatic overlay hiding.
  - Live `update_todo` checklist (synced to Android 16+ Live Updates chips), `ask_user(options)` quick-reply chips, session-scoped approval (`allow_session_scope`), and `done(action_cards)` follow-up pills.
- **Background Jobs, Subagent Delegation & External MCP Client Fleet**:
  - Async `JobManager` (`job_start` / `job_status` / `job_cancel`, `/api/jobs`), bounded `delegate_subagent` (supporting `profile`, `subagent_model`, and `virtual_display`), and external HTTP/SSE JSON-RPC 2.0 `McpClientStore` (`mcp_list_tools` / `mcp_call_tool`, CLI `mcp-clients`, `/api/mcp/clients`).
- **LSPilot · Root AI Reverse Analysis & Dynamic Hook Co-Pilot**:
  - Built-in pure-Rust offline APK/DEX/ARSC analyzer (`dex_analyzer.rs`: Manifest, multi-DEX `classes*.dex`, `const-string` xrefs, class/method inspection, Dalvik disassembly, ARSC resources) paired with an AI Co-Pilot (`pilot_status` preflight, guided setup, explainable log triage).
  - Supports zero-recompile declarative JSON Hook rules (`trace`, `replace_return`, `modify_args`, `nop` with hot-reload & per-rule log quotas) and on-device single-DEX `InMemoryDexClassLoader` Java scripts (`ecj` + `d8` on ART with `PilotBridge` & `PilotShimDex` supporting obfuscated LSPosed builds), guarded by `mh-policy` sensitive-package rules.
- **L3 Physical AI KVM (`Camera Vision · USB-C HID · ISO Virtual Drive`)**:
  - Uses USB ConfigFS (`usb_kvm.rs`) + `CameraCaptureHelper` to turn a rooted phone into an out-of-band AI KVM: captures external PC/BIOS/server displays via back/front camera, injects physical HID keyboard/mouse (`rel`/`abs`/typing/jiggle), and mounts bootable ISO/IMG drives via `f_mass_storage` with safe UDC restore verification.
- **Headless Background VirtualDisplay Execution (`DeviceBridge` + Agent)**:
  - Runs GUI automation invisibly on an isolated background `VirtualDisplay` (`DisplayManager` + `ImageReader` RGBA frame capture + multi-display `UiAutomation` + `input -d <id>` + `am start --display <id>`) without waking or disturbing the user's physical display (`display 0`).
  - Toggleable per task via CLI (`--virtual-display`), Web UI (`后台虚拟屏执行`), Android App Settings Hub (with live screenshot preview), or MCP (`android_virtual_display` / `android_run_task`), automatically tearing down and restoring display `0` on completion.
- **On-Device Native Android App & LSPosed Module Factory (Zero-Gradle)**:
  - Compiles, DEXes, zipaligns, v3-signs, and installs standalone Android APKs and **LSPosed / Xposed modules** directly on-device on Android ART (`aapt2` + `ecj` + `d8` + `apksigner`), bundled in `minharness-dev-sdk-arm64.tar.gz`.
  - Ships a self-contained `compileOnly` `lib/xposed-api-82.jar` stub, `template="lsposed"` starter scaffolding (`assets/xposed_init`, `HookEntry.java`, `res/values/arrays.xml` `xposedscope`, LSPosed manifest metadata), and read-only `dev_inspect_app` (package metadata, Top Activity view hierarchy, and Zygisk LSPosed module logs).
- **Standard MCP Server (`POST /mcp` & `stdio`) + Root Power/Thermal/FPS Forensics**:
  - Exposes a compliant JSON-RPC 2.0 MCP Server (`protocolVersion: "2024-11-05"`) over authenticated HTTP Streamable (`POST /mcp`) and `minharness mcp` (`stdio`), offering 14 guarded tools (`android_device_info`, `android_observe`, `android_action`, `android_virtual_display`, `android_probe_system`, `android_forensics`, `android_shell`, `android_dev_project`, `android_list_apps`, `android_install_apk`, `android_logcat`, `android_run_task`, `android_kvm`, `android_pilot`) and 5 read-only resources enforced by `mh-policy`.
  - Read-only `forensics` (`minharness forensics`) samples live battery voltage/current/wattage, CPU/GPU frequencies, `/sys/class/wakeup/*` & `batterystats` wakelocks/alarms, `gfxinfo` / display refresh rates, and `thermalservice` CPU policy throttling.
- **Multi-AI Access, Custom Daemon Port & Tool-Call Reliability (`mh-model`)**:
  - Supports **OpenAI Codex** (`/v1/responses` & ChatGPT OAuth `codex_oauth` via `~/.codex/auth.json` with auto-refresh), **Anthropic Claude** (`/v1/messages` with Extended Thinking & prompt caching), **Google Gemini** (`generateContent` / SSE with thinking depth & vision), and **DeepSeek / OpenAI Chat / OpenRouter / Ollama & Custom Relays**, with live model discovery, mid-session switching, and `sanitize_tool_call_history` + atomic sibling `tool_result` recovery.
  - Supports customizable daemon listen IP & port (`1024–65535`) across CLI (`--port`), `MH_BIND`/`MH_PORT`, Android App, and `ksu-module/service.sh`.
- **Self-Cultivating Skill System (`mh-core` Skill Workshop) & Smart HITL Safety (`mh-policy`)**:
  - Standard `SKILL.md` + `meta.json` + immutable version history (`history/vN.md`), cultivating skills from real trajectories, one-sentence AI bootstrap, practice mode + coaching critiques, or manual authoring, with XP progression (`Lv.1`–`Lv.4`) and prompt-injection auditing.
  - Quote-aware static Shell analyzer (`Low` read-only vs `High`/`Critical` mutating/Root) with collapsible command previews across Android App, Web UI, and touch-passthrough Floating Overlay.
- **All-in-One Native Android APK (`MinHarness.apk`) + Android 16+ Live Updates**:
  - Bundles the 16 KB page-aligned stripped ARM64 Rust daemon (`libminharness.so`), targets Android 17 (`API 37`), auto-detects KernelSU global mount namespace (`su -M`) for full `/data/data` visibility, seamlessly restarts on upgrade, and ships dark/light Chat UI, Android 16+ (`API 36–37`) `LiveUpdateNotifier`, Floating Overlay, AI-First LSPilot/KVM sheets, and Web Console.

## Architecture

- **`crates/mh-android`**: Dual-transport Android backend (`adb` / `local`, parameterized `DisplayTarget`), persistent `DeviceBridge` RPC client (including VirtualDisplay, multi-display UiAutomation, Set-of-Mark `som.rs`, and calendar/contacts/PDF `PersonalDataBridge`), `quick-xml` UI tree pruner, pure-Rust DEX/ARSC & sandboxed `local_docs` analyzer, `LSPilot` (`pilot`), `L3 Physical AI KVM` (`kvm`), on-device Method A builder (`dev`), Root/KSU & forensics probes, and `AsyncFd` hardware kill switch.
- **`crates/mh-policy`**: 3-tier safety engine (`observe_only` / `safe_gui` / `full_auto`), 4-tier risk classification (`low` / `medium` / `high` / `critical`), quote-aware read-only shell & controlled SSH analyzer, SSRF validator, privacy package guard & PII redactor, anti-bypass & Skill/Memory/Scheduler persistence auditing, personal-data & sensitive UI interception, and HITL gating.
- **`crates/mh-model`**: Multi-protocol AI engine (`rustls`, zero OpenSSL) supporting `openai_chat`, `openai_responses`, `codex_oauth`, `anthropic`, and `gemini`, with SSE streaming, vision, `sanitize_tool_call_history`, exponential backoff retry, OAuth renewal, and remote model discovery.
- **`crates/mh-core`**: Multi-turn Agent Loop (with `agent/dispatch/` split, `agent/router.rs` fast/slow routing, `HarnessProfile` pruning, `ObserveMode`, mid-run steering, `DeviceResourceLocks`, `SpillStore`, prefix-cache-safe `compaction.rs`, SQLite + FTS5 `MemoryStore`, `web_tools`, `JobManager`, bounded `delegate_subagent`, grouped `McpClientStore`, key-only `SshHostStore`, automatic VirtualDisplay routing, LSPilot/KVM/personal-data/scheduler tools, and atomic sibling `tool_result` recovery), `SkillStore` & `SkillCultivator`, `ApprovalBroker` (with session-scope grants), and atomic JSONL `TrajectoryStore` (`checkpoints.jsonl` & `fork_session`).
- **`crates/mh-scheduler`**: SQLite-backed persistent 5-field Cron scheduler (`cron.rs`), zero-token local sentinel evaluator (`sentinel.rs`: Notification, Battery/Thermal, USB uevent, Wi-Fi), and Linux `timerfd` / `NETLINK_KOBJECT_UEVENT` wakeup monitors (`wakeup.rs`) with cooldown, quiet-hours, and budget guardrails.
- **`crates/mh-daemon`**: Single-binary CLI + authenticated Axum HTTP/SSE/WebSocket daemon with `validate_server_bind`, standard JSON-RPC 2.0 MCP Server (`14` tools / `5` resources over HTTP `/mcp` & `stdio`), remote messaging gateway (`channels/` for Telegram / Feishu / Matrix / Webhook), concurrent task/steering/scheduler/sentinel/memory/jobs/fork/compact/remote-host/channel REST endpoints, background `scheduler_runner`, and embedded Web UI.
- **`android-app/`**: Pure Android SDK (zero Gradle/Maven bloat) native app + `DeviceBridge` + `PersonalDataBridge` + `ShareIntentRouter` + `QuickAskTileService` + `MinHarnessNotificationListener` + `SentinelMonitor` + `SchedulerTickReceiver` + `SchedulerSheet` + `ModelRoutingSheet` + `RemoteHostsSheet` + `ChannelsSheet` + `ComposerController` + `AttachmentHelper` + `AssistantTurnView` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService` + Android 16+ `LiveUpdateNotifier`.

## Quick Start

### Option 1: Install Android APK Directly (Recommended for Rooted Android)

1. Download and install `MinHarness.apk` from [Releases](https://github.com/givsk983/MinHarness/releases) on your rooted Android phone, and grant Superuser (Root) permission in KernelSU / Magisk / APatch.
2. (Optional, for on-device APK & LSPosed building) Download `minharness-dev-sdk-arm64.tar.gz` from [Releases](https://github.com/givsk983/MinHarness/releases) and extract it to `/data/local/tmp/mh-sdk/`, or import via **Settings → MCP & LSPosed SDK**.
3. Configure DeepSeek / OpenAI Codex / Codex OAuth / Claude / Gemini / Ollama in **Menu → Settings → AI Providers**, toggle **VirtualDisplay** or **Forensics** anytime, and run tasks hands-free.

### Option 2: Run from Mac / Linux via ADB

```bash
# Configure any provider via env var (or minharness.toml)
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. Run GUI automation invisibly inside a background VirtualDisplay (or trim schema with --profile gui_minimal)
cargo run -- --transport adb run --virtual-display --profile gui_minimal "Open Settings and check storage usage"

# 2. Sample real-time power, kernel wakeup sources, FPS & thermal clamping
cargo run -- --transport adb forensics --focus all --sample-secs 3

# 3. Expose your rooted phone as a standard MCP Server (stdio or HTTP POST /mcp)
cargo run -- --transport adb mcp
cargo run -- --transport adb serve --bind 127.0.0.1:18080 --port 18080

# 4. Manage AI providers, Skills, persistent Memory, external MCP clients, SSH hosts & session checkpoints
cargo run -- providers list
cargo run -- skills cultivate --goal "Check unread messages and summarize daily tasks"
cargo run -- memory list
cargo run -- mcp-clients list
cargo run -- ssh-hosts list
cargo run -- sessions fork <session_id> --step 2
cargo run -- sessions compact <session_id>
```

### Build Android ARM64 Binary, APK & On-Device SDK from Source

```bash
./scripts/build-apk.sh --rebuild-rust
# Output: dist/MinHarness.apk

./scripts/build-dev-sdk.sh
# Output: dist/minharness-dev-sdk-arm64.tar.gz (includes lib/xposed-api-82.jar)
```

## Hardware Kill Switch

When running directly on rooted Android (`--transport local`), pressing **Volume Down 3 times within 1.5 seconds** immediately cancels the running agent loop and emergency-releases any held USB HID KVM keys.
