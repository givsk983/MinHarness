# MinHarness

Lightweight Rust AI GUI & Root/KernelSU Automation Harness for Rooted Android (Android 11–16 / KernelSU), inspired by DeepSeek Harness (`dsh`).

- **GitHub**: [https://github.com/givsk983/MinHarness](https://github.com/givsk983/MinHarness)
- **Telegram 频道**: [https://t.me/mbazhuan](https://t.me/mbazhuan)

## Highlights

- **Built-in Native Android APK (`MinHarness.apk`)**: Single ~4.4MB APK bundling the stripped ARM64 Rust daemon (`libminharness.so`), conversational Chat UI (light/dark themes, Markdown rendering, multi-turn follow-ups, live streaming thinking), floating control capsule (with automatic touch-avoidance ghosting), and inline HITL approval cards.
- **Persistent DEX Bridge (Phase M2)**: Keeps `app_process` warm (`DeviceBridge`) for fast `UiAutomation` UI tree capture, compressed JPEG screenshots, `IClipboard` read/write (with automatic clipboard restore), and dynamic localized Chinese/English app label lookup — with automatic transparent fallback to parallel shell commands.
- **Prefix-Cache-Friendly Multi-Turn Agent Loop (`mh-core`)**: Append-only history with DeepSeek Prefix-Cache tracking, automatic historical screen-tree compaction, oscillation/cycle stuck detection, adaptive settle delays, optional on-demand multimodal vision fallback (`inspect_screen_visual`), and append-only JSONL trajectory logging + offline `eval` auditing.
- **Hardened Root Security (`mh-policy` + `mh-daemon`)**:
  - 256-bit Bearer Token authentication + Origin CSRF protection on local Root HTTP/WS/SSE API (`127.0.0.1:18080`).
  - Anti-bypass shell command sanitizer, static security/bootloop audit for generated KernelSU module scripts, sensitive `OpenUri` / payment / password guardrails, and Prompt Injection isolation (`<screen_observation>`).
  - Native Linux `evdev` hardware kill switch (**3x Volume Down within 1.5s**) using `EVIOCGBIT`-filtered non-blocking `AsyncFd`.
- **Root / KernelSU Power-User Toolkit**: Kernel fuel-gauge battery health probe, SoC/CPU/GPU/thermal probe, pure-Rust flashable Magisk/KernelSU module `.zip` generator, `ksud module` management, and streaming GitHub Release downloader (with mirror proxy & SHA-256 verification).

## Architecture

- **`crates/mh-android`**: Dual-transport Android backend (`adb` / `local`), persistent `DeviceBridge` RPC client, `quick-xml` landscape-aware UI tree pruner & switch-row annotator, dynamic app resolver, Root/KSU geek tools, and `AsyncFd` hardware kill switch.
- **`crates/mh-policy`**: 3-tier safety engine (`observe_only` / `safe_gui` / `full_auto`), anti-bypass shell/script auditing, sensitive URI/element/package interception, and HITL gating.
- **`crates/mh-model`**: Model-agnostic OpenAI/DeepSeek compatible provider (`rustls`, zero OpenSSL) with SSE streaming, multimodal `ImageUrl` support, provider dialects (`auto` / `deepseek` / `openai` / `generic`), exponential backoff retry, and pooled HTTP/2 clients.
- **`crates/mh-core`**: Multi-turn Agent Loop, context compaction, cycle/stuck escalation, `ApprovalBroker`, and atomic JSONL `TrajectoryStore` with retention pruning & `eval` metrics.
- **`crates/mh-daemon`**: Single-binary CLI + authenticated Axum HTTP/SSE/WebSocket daemon & embedded Web UI.
- **`android-app/`**: Pure Android SDK (zero Gradle/Maven bloat) native app + `DeviceBridge` + `RootClipboard` + `FloatingControlService`.
- **`ksu-module/`**: Optional KernelSU boot-service template (`service.sh` + `module.prop`) with `oom_score_adj = -900` and log rotation.

## Quick Start

### Option 1: Install Android APK Directly (Recommended for Rooted Android)

1. Download `MinHarness.apk` from [GitHub Releases](https://github.com/givsk983/MinHarness/releases).
2. Install on your rooted Android phone and grant Superuser (Root) permission in KernelSU / Magisk / APatch.
3. Open **Menu → 设置 → 模型与 API 配置**, enter your DeepSeek (or OpenAI-compatible) API Key, and start chatting.

### Option 2: Run from Mac / Linux via ADB

```bash
export DEEPSEEK_API_KEY="sk-your-deepseek-key"

# 1. Inspect device & pruned UI tree (0 API tokens spent)
cargo run -- observe

# 2. Run a single task in terminal (use --session <id> for multi-turn follow-up)
cargo run -- run "打开系统设置，查一下当前安卓版本和电池电量"

# 3. Start authenticated Web UI + live Trajectory stream (prints tokenized URL)
cargo run -- serve --bind 127.0.0.1:18080

# 4. Audit / prune recorded trajectories
cargo run -- eval <session_id>
cargo run -- sessions --prune 30
```

### Build Android ARM64 Binary & APK from Source

```bash
# Copy .cargo/config.example.toml -> .cargo/config.toml and set your NDK paths
./scripts/build-apk.sh --rebuild-rust
# Output: dist/MinHarness.apk
```

## Hardware Kill Switch

When running directly on rooted Android (`--transport local`), pressing **Volume Down 3 times within 1.5 seconds** immediately cancels the running agent loop.
