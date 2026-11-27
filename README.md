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

- **Multi-AI Access & Instant Model Switching (`mh-model`)**:
  - **OpenAI Codex (Responses API `/v1/responses`)**: Native support for `gpt-5.3-codex`, `gpt-5.2-codex`, `gpt-5.1-codex`, `codex-mini-latest`, and `gpt-5` with SSE streaming & reasoning summaries.
  - **Codex CLI / ChatGPT OAuth (`codex_oauth`)**: Directly uses `~/.codex/auth.json` (auto-detected on Mac/Linux/Termux or pasted in Web UI / Android App) against `chatgpt.com/backend-api/codex/responses`, with automatic JWT `chatgpt_account_id` extraction and OAuth `refresh_token` renewal.
  - **Anthropic Claude (`/v1/messages`)**: Native tool-use, Extended Thinking budgets, base64 vision, and prompt-cache tracking.
  - **Google Gemini Native (`generateContent` / `streamGenerateContent?alt=sse`)**: Native `functionDeclarations` + schema sanitization, thinking budgets, and inline visual screenshots.
  - **DeepSeek / OpenAI Chat / OpenRouter / Ollama & Custom Relays**: Full OpenAI-compatible protocol with optional zero-key local Ollama/LM Studio support and online model list discovery (`/api/providers/:id/models`).
  - Switch provider & model seamlessly anytime from CLI, Web UI, or Android App (even mid-conversation).
- **Self-Cultivating Skill System (`mh-core` Skill Workshop)**:
  - Standard `SKILL.md` (YAML frontmatter + Markdown SOP) + `meta.json` + immutable version history (`history/vN.md` with rollback).
  - **4 Ways to Cultivate Skills**:
    1. **Distill from Real Trajectories**: One-click convert any executed phone trajectory into a generalized, reusable Skill (or reinforce an existing Skill with newly discovered pitfalls).
    2. **One-Sentence AI Bootstrap**: Describe a desired workflow and let the active AI model author a structured v1 `SKILL.md`.
    3. **Practice & Feedback Evolution**: Run a Skill in Practice Mode, accumulate field lessons (`record_skill_lesson`), feed coaching critiques, and evolve `v1 -> v2 -> v3`.
    4. **Manual Authoring & `SKILL.md` Import/Export**: Full editing and standard `SKILL.md` portability.
  - **XP & Maturity Progression**: Skills automatically track runs, success rates, and XP (`Lv.1` → `Lv.2` → `Lv.3` → `Lv.4`), with prefix-cache-friendly progressive disclosure and prompt-injection static auditing in `mh-policy`.
- **Smart HITL Shell Approval & Static Read-Only Analysis (`mh-policy` + UI)**:
  - `shell` tool calls carry a plain-language `purpose` summary; a quote-aware static analyzer distinguishes strictly read-only inspection (`Low` risk) from potentially mutating (`High`) and Root (`High` / `Critical`) commands.
  - Approval cards across Android App, Floating Overlay, and Web UI show color-coded risk badges, human-readable intent, and a compact collapsible command preview (tap to inspect full command) so Approve/Cancel buttons always stay in view.
- **Built-in Native Android APK (`MinHarness.apk`)**:
  - Single APK bundling the stripped ARM64 Rust daemon (`libminharness.so`) with seamless auto-restart on APK upgrades.
  - Conversational Chat UI (light/dark themes, Markdown rendering, multi-turn follow-ups, live streaming thinking), top multi-provider model switcher, bottom Skill quick-picker, touch-passthrough floating control capsule, and inline HITL approval cards.
- **Persistent DEX Bridge (`DeviceBridge`) & Expanded Root/KernelSU Power-User Toolkit**:
  - Fast `UiAutomation` + compressed JPEG capture + `IClipboard` bridge with transparent shell fallback.
  - Zero-approval read-only `probe_system` covering true fuel-gauge battery health, CPU frequency tables, WALT scheduler, `cpu_boost`, `msm_performance`, Adreno KGSL power levels, block I/O scheduler, thermal policies, and KernelSU environment, plus pure-Rust KSU module ZIP packaging and verified GitHub release downloads.

## Architecture

- **`crates/mh-android`**: Dual-transport Android backend (`adb` / `local`), persistent `DeviceBridge` RPC client, `quick-xml` landscape-aware UI tree pruner, dynamic app resolver, Root/KSU geek tools, and `AsyncFd` hardware kill switch.
- **`crates/mh-policy`**: 3-tier safety engine (`observe_only` / `safe_gui` / `full_auto`), 4-tier risk classification (`low` / `medium` / `high` / `critical`), quote-aware read-only shell analyzer, anti-bypass shell/script & Skill content auditing, sensitive URI/element/package interception, and HITL gating.
- **`crates/mh-model`**: Multi-protocol AI engine (`rustls`, zero OpenSSL) supporting `openai_chat`, `openai_responses`, `codex_oauth`, `anthropic`, and `gemini`, with SSE streaming, vision, exponential backoff retry, Codex OAuth refresh, and remote model discovery.
- **`crates/mh-core`**: Multi-turn Agent Loop, `SkillStore` & `SkillCultivator`, context compaction, cycle/stuck escalation, `ApprovalBroker`, and atomic JSONL `TrajectoryStore`.
- **`crates/mh-daemon`**: Single-binary CLI + authenticated Axum HTTP/SSE/WebSocket daemon & embedded Web UI (with AI Provider Manager & Skill Workshop).
- **`android-app/`**: Pure Android SDK (zero Gradle/Maven bloat) native app + `FeatureSheets` (Multi-AI & Skill Workshop) + `DeviceBridge` + `FloatingControlService`.

## Quick Start

### Option 1: Install Android APK Directly (Recommended for Rooted Android)

1. Download and install `MinHarness.apk` from [Releases](https://github.com/givsk983/MinHarness/releases) on your rooted Android phone, and grant Superuser (Root) permission in KernelSU / Magisk / APatch.
2. Tap the top model pill or **Menu → Settings → AI Providers**, configure DeepSeek / OpenAI Codex / Codex OAuth (`auth.json`) / Claude / Gemini / Ollama, and switch models with one tap.
3. Open **Skill Workshop** from the drawer or composer bar to cultivate skills, or tap **Distill into Skill** after any completed task.

### Option 2: Run from Mac / Linux via ADB

```bash
# Configure any provider via env var (or minharness.toml)
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. Manage AI providers & switch models
cargo run -- providers list
cargo run -- providers import-codex              # auto-import ~/.codex/auth.json
cargo run -- providers use codex --model gpt-5.3-codex
cargo run -- --provider anthropic --model claude-sonnet-4-5 run "Check real battery health"

# 2. Manage & cultivate Skills
cargo run -- skills list
cargo run -- skills cultivate --goal "Check unread messages and summarize daily tasks"
cargo run -- skills cultivate --from-session <session_id> --feedback "Skip splash ads first"
cargo run -- run "Summarize unread messages" --skill wechat-unread-digest

# 3. Start authenticated Web UI (with AI Provider Manager & Skill Workshop)
cargo run -- serve --bind 127.0.0.1:18080
```

### Build Android ARM64 Binary & APK from Source

```bash
./scripts/build-apk.sh --rebuild-rust
# Output: dist/MinHarness.apk
```

## Hardware Kill Switch

When running directly on rooted Android (`--transport local`), pressing **Volume Down 3 times within 1.5 seconds** immediately cancels the running agent loop.
