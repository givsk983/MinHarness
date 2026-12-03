<div align="center">

# MinHarness

Lightweight Rust AI GUI & Root/KernelSU Automation Harness for Rooted Android (Android 11–16 / KernelSU), inspired by DeepSeek Harness (`dsh`).

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--16%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

**English** &nbsp;·&nbsp; [简体中文](README.zh-CN.md) &nbsp;·&nbsp; [한국어](README.ko.md) &nbsp;·&nbsp; [日本語](README.ja.md)

</div>

## Highlights

- **Scenario Profiles, Spill Storage & Prefix-Cache-Safe Checkpoint Compaction**:
  - 5 scenario profiles (`full`, `gui_minimal`, `lspilot`, `kvm`, `dev`) dynamically prune exposed tool schemas and system prompt sections (`gui_minimal` saves ~58% step-1 prompt tokens in on-device benchmarks).
  - Oversized system, forensics, and reverse-engineering outputs automatically spill to session disk (`spills/spill_*.txt`) with `read_spilled_output` slice/keyword retrieval; per-step `checkpoints.jsonl` powers `sessions fork` branching and `/compact` (`llm_checkpoint` with deterministic fallback) without invalidating KV prefix cache.
- **Persistent Device & App Memory ("手机小本本") + Interactive Task UX**:
  - Atomic `MemoryStore` (`memory_save` / `memory_search` / `memory_delete`, CLI `memory`, `/api/memories`) injects task-matched hardware/app notes into the turn preamble while keeping `messages[0]` immutable, guarded against poisoning by `mh_policy::audit_persisted_text`.
  - Live `update_todo` checklist (rendered inline in Android App & Web UI and synced to Android 16 Live Updates progress), `ask_user(options)` quick-reply chips, session-scoped approval (`allow_session_scope` / one-turn same-scope allow), and `done(action_cards)` follow-up pills.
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
  - Exposes a compliant JSON-RPC 2.0 MCP Server (`protocolVersion: "2024-11-05"`) over authenticated HTTP Streamable (`POST /mcp`) and `minharness mcp` (`stdio`), offering 12 guarded tools (`android_device_info`, `android_observe`, `android_action`, `android_virtual_display`, `android_probe_system`, `android_forensics`, `android_shell`, `android_dev_project`, `android_list_apps`, `android_run_task`, `android_kvm`, `android_pilot`) and 4 read-only resources enforced by `mh-policy`.
  - Read-only `forensics` (`minharness forensics`) samples live battery voltage/current/wattage, CPU/GPU frequencies, `/sys/class/wakeup/*` & `batterystats` wakelocks/alarms, `gfxinfo` / display refresh rates, and `thermalservice` CPU policy throttling.
- **Multi-AI Access, Custom Daemon Port & Tool-Call Reliability (`mh-model`)**:
  - Supports **OpenAI Codex** (`/v1/responses` & ChatGPT OAuth `codex_oauth` via `~/.codex/auth.json` with auto-refresh), **Anthropic Claude** (`/v1/messages` with Extended Thinking & prompt caching), **Google Gemini** (`generateContent` / SSE with thinking depth & vision), and **DeepSeek / OpenAI Chat / OpenRouter / Ollama & Custom Relays**, with live model discovery, mid-session switching, and `sanitize_tool_call_history` + atomic sibling `tool_result` recovery.
  - Supports customizable daemon listen IP & port (`1024–65535`) across CLI (`--port`), `MH_BIND`/`MH_PORT`, Android App, and `ksu-module/service.sh`.
- **Self-Cultivating Skill System (`mh-core` Skill Workshop) & Smart HITL Safety (`mh-policy`)**:
  - Standard `SKILL.md` + `meta.json` + immutable version history (`history/vN.md`), cultivating skills from real trajectories, one-sentence AI bootstrap, practice mode + coaching critiques, or manual authoring, with XP progression (`Lv.1`–`Lv.4`) and prompt-injection auditing.
  - Quote-aware static Shell analyzer (`Low` read-only vs `High`/`Critical` mutating/Root) with collapsible command previews across Android App, Web UI, and touch-passthrough Floating Overlay.
- **All-in-One Native Android APK (`MinHarness.apk`) + Android 16 Live Updates**:
  - Bundles the stripped ARM64 Rust daemon (`libminharness.so`), auto-detects KernelSU global mount namespace (`su -M`) for full `/data/data` visibility, seamlessly restarts on upgrade, and ships dark/light Chat UI, Android 16 (`API 36`) `LiveUpdateNotifier`, Floating Overlay, AI-First LSPilot/KVM sheets, and Web Console.

## Architecture

- **`crates/mh-android`**: Dual-transport Android backend (`adb` / `local`), persistent `DeviceBridge` RPC client (including VirtualDisplay & multi-display UiAutomation), `quick-xml` UI tree pruner, pure-Rust DEX/ARSC analyzer (`dex_analyzer.rs`), `LSPilot` (`pilot.rs`), `L3 Physical AI KVM` (`usb_kvm.rs`), on-device Method A builder (`dev_builder.rs`), Root/KSU & forensics probes, and `AsyncFd` hardware kill switch.
- **`crates/mh-policy`**: 3-tier safety engine (`observe_only` / `safe_gui` / `full_auto`), 4-tier risk classification (`low` / `medium` / `high` / `critical`), quote-aware read-only shell analyzer, anti-bypass & Skill/Memory persistence auditing, sensitive URI/element/package interception (including LSPilot, KVM & external MCP gating), and HITL gating.
- **`crates/mh-model`**: Multi-protocol AI engine (`rustls`, zero OpenSSL) supporting `openai_chat`, `openai_responses`, `codex_oauth`, `anthropic`, and `gemini`, with SSE streaming, vision, `sanitize_tool_call_history`, exponential backoff retry, OAuth renewal, and remote model discovery.
- **`crates/mh-core`**: Multi-turn Agent Loop (with `HarnessProfile` pruning, `SpillStore` disk spilling, prefix-cache-safe `compaction.rs`, `MemoryStore`, `JobManager`, bounded `delegate_subagent`, `McpClientStore`, automatic VirtualDisplay routing, LSPilot/KVM tools, and atomic sibling `tool_result` recovery), `SkillStore` & `SkillCultivator`, cycle/stuck escalation, `ApprovalBroker` (with session-scope grants), and atomic JSONL `TrajectoryStore` (with `checkpoints.jsonl` & `fork_session`).
- **`crates/mh-daemon`**: Single-binary CLI + authenticated Axum HTTP/SSE/WebSocket daemon with `validate_server_bind`, standard JSON-RPC 2.0 MCP Server (`12` tools over HTTP `/mcp` & `stdio`), Memory / Jobs / Fork / Compact / MCP Client REST endpoints, and embedded Web UI (including LSPilot, KVM, Memory & MCP Client modals).
- **`android-app/`**: Pure Android SDK (zero Gradle/Maven bloat) native app + `DeviceBridge` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService` (Todo progress, `options` chips, session-scope approval & `action_cards`) + Android 16 `LiveUpdateNotifier`.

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

# 4. Manage AI providers, Skills, persistent Memory, external MCP clients & session checkpoints
cargo run -- providers list
cargo run -- skills cultivate --goal "Check unread messages and summarize daily tasks"
cargo run -- memory list
cargo run -- mcp-clients list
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
