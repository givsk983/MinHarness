<div align="center">

# MinHarness

轻量级 Rust Android Root AI GUI 与 KernelSU 自动化引擎（支持 Android 11–16 / KernelSU），灵感源自 DeepSeek Harness（`dsh`）。

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--16%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

[English](README.md) &nbsp;·&nbsp; **简体中文** &nbsp;·&nbsp; [한국어](README.ko.md) &nbsp;·&nbsp; [日本語](README.ja.md)

</div>

## 核心特性

- **多 AI 协议接入与一键切换模型（`mh-model`）**：
  - **OpenAI Codex（Responses API `/v1/responses`）**：原生支持 `gpt-5.3-codex`、`gpt-5.2-codex`、`gpt-5.1-codex`、`codex-mini-latest` 与 `gpt-5`，支持 SSE 流式输出与推理摘要。
  - **Codex CLI / ChatGPT OAuth（`codex_oauth`）**：直接复用 `~/.codex/auth.json`（Mac/Linux/Termux 自动识别，或在 Web UI / Android App 中粘贴导入）请求 `chatgpt.com/backend-api/codex/responses`，自动解析 JWT `chatgpt_account_id` 并支持 OAuth `refresh_token` 自动续期。
  - **Anthropic Claude（`/v1/messages`）**：原生工具调用、Extended Thinking 思考预算、Base64 视觉识图与 Prompt Cache 命中统计。
  - **Google Gemini 原生协议（`generateContent` / `streamGenerateContent?alt=sse`）**：原生 `functionDeclarations` 与 Schema 清洗、思考预算控制及内联视觉截图。
  - **DeepSeek / OpenAI Chat / OpenRouter / Ollama 及自定义中转**：完整兼容 OpenAI 协议，支持本地免 Key 的 Ollama / LM Studio，并支持在线拉取模型列表（`/api/providers/:id/models`）。
  - 随时在 CLI、Web UI 或 Android App 内无缝切换供应商与模型（支持多轮对话中途切换）。
- **可自培养 Skill 技能系统（`mh-core` Skill 工坊）**：
  - 采用标准 `SKILL.md`（YAML Frontmatter + Markdown SOP）+ `meta.json` + 不可变版本历史（`history/vN.md`，支持一键回滚）。
  - **4 种培养方式**：
    1. **做一遍就学会（轨迹提炼）**：将任意一次已执行的手机操作轨迹一键提炼为可复用 Skill，或把新踩到的坑沉淀到已有 Skill 中。
    2. **一句话孵蛋（AI 自动生成）**：用一句话描述流程，让当前 AI 自动生成结构化 v1 `SKILL.md`。
    3. **边练边进化（练习与反馈迭代）**：以练习模式运行 Skill，自动记录避坑经验（`record_skill_lesson`），结合人工指导反馈从 `v1 -> v2 -> v3` 持续进化。
    4. **手动编写与标准导入/导出**：支持完整编辑与标准 `SKILL.md` 迁移分享。
  - **经验值与熟练度体系**：自动统计运行次数、成功率与经验值（`萌芽 Lv.1` → `成长 Lv.2` → `熟练 Lv.3` → `精通 Lv.4`），采用 Prefix-Cache 友好的渐进式展开，并通过 `mh-policy` 进行防 Prompt Injection 静态安全审计。
- **清晰可读的 Shell 审批提醒与只读静态分析（`mh-policy` + 客户端 UI）**：
  - `shell` 工具调用附带中文用途说明（`purpose`）；内置引号感知的静态分析器自动区分**纯只读探测（`低危 · 只读`）**、**可能写入/修改（`高危`）**与 **Root 权限操作（`高危` / `极高危`）**。
  - Android 主界面、悬浮窗与 Web UI 均展示分色风险徽章、中文操作意图说明与折叠式命令预览框（点击可弹窗查看完整命令），杜绝超长命令撑爆界面或遮挡“批准并继续 / 取消”按钮。
- **一体化原生 Android 客户端（`MinHarness.apk`）**：
  - 单 APK 内置裁剪后的 ARM64 Rust 守护引擎（`libminharness.so`），覆盖安装升级后自动检测并无缝重启新版引擎。
  - 对话式界面（浅色/深色主题、Markdown 渲染、多轮续聊、实时流式思考预览）、顶部多供应商模型切换器、底部 Skill 快捷选择器、自动穿透防误触的悬浮控制胶囊，以及内联人工确认（HITL）卡片。
- **常驻 DEX 高速桥接（`DeviceBridge`）与增强版 Root / KernelSU 极客工具链**：
  - 常驻 `UiAutomation`、压缩 JPEG 截屏与 `IClipboard`（自动恢复原剪贴板），在任意 ROM 受限时自动透明回退到 Shell 通道。
  - 免批只读 `probe_system` 直读内核电量计真实寿命、CPU 频表、WALT 调度参数、`cpu_boost`、`msm_performance`、Adreno KGSL 功耗档位、I/O 调度器、温控策略与 KernelSU 环境；支持纯 Rust 打包标准 Magisk/KSU 模块 ZIP 以及带 SHA-256 校验的 GitHub Release 下载。

## 项目架构

- **`crates/mh-android`**：双通道 Android 后端（`adb` / `local`）、常驻 `DeviceBridge` RPC 客户端、`quick-xml` 横竖屏感知 UI 树裁剪器、动态中文应用名解析、Root/KSU 极客工具及 `AsyncFd` 物理急停监听。
- **`crates/mh-policy`**：三级安全模式（`observe_only` / `safe_gui` / `full_auto`）、四级风险评估（`low` / `medium` / `high` / `critical`）、引号感知只读 Shell 分析器、反绕过 Shell/脚本与 Skill 内容审计、敏感 URI/控件/包名拦截与人工审批门控。
- **`crates/mh-model`**：多协议 AI 引擎（纯 `rustls`，零 OpenSSL 依赖），支持 `openai_chat`、`openai_responses`、`codex_oauth`、`anthropic` 与 `gemini`，内置 SSE 流式、视觉识图、指数退避重试、Codex OAuth 自动刷新与远程模型列表发现。
- **`crates/mh-core`**：多轮 Agent Loop、`SkillStore` 与 `SkillCultivator`、上下文压缩、防震荡卡死升级、`ApprovalBroker` 以及原子化 JSONL `TrajectoryStore`。
- **`crates/mh-daemon`**：单二进制 CLI + 带 Bearer Token 鉴权的 Axum HTTP/SSE/WebSocket 守护服务与内置 Web UI（含 AI 接入管理与 Skill 工坊）。
- **`android-app/`**：纯 Android SDK 原生编译（零 Gradle/Maven 膨胀）客户端 + `FeatureSheets`（多 AI 接入与 Skill 工坊）+ `DeviceBridge` + `FloatingControlService`。

## 快速开始

### 方式一：直接安装 Android APK（Root 手机推荐）

1. 在 [Releases](https://github.com/givsk983/MinHarness/releases) 下载 `MinHarness.apk` 安装到已 Root 的 Android 手机，并在 KernelSU / Magisk / APatch 中授予超级用户（Root）权限。
2. 点击顶部模型胶囊或 **左侧菜单 → 设置 → AI 接入管理**，配置 DeepSeek / OpenAI Codex / Codex OAuth（`auth.json`）/ Claude / Gemini / Ollama，一键切换模型。
3. 在侧边栏或输入栏打开 **🌱 Skill 工坊** 培养专属技能，或在任意任务完成后点击 **🌱 提炼为可复用 Skill**。

### 方式二：在 Mac / Linux 通过 ADB 运行

```bash
# 通过环境变量（或 minharness.toml）配置任意 AI 供应商
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. 管理 AI 供应商并切换模型
cargo run -- providers list
cargo run -- providers import-codex              # 自动导入 ~/.codex/auth.json
cargo run -- providers use codex --model gpt-5.3-codex
cargo run -- --provider anthropic --model claude-sonnet-4-5 run "检查电池真实寿命"

# 2. 管理与培养 Skill
cargo run -- skills list
cargo run -- skills cultivate --goal "每天帮我打开微信检查未读消息并整理待办"
cargo run -- skills cultivate --from-session <session_id> --feedback "遇到开屏广告先点跳过"
cargo run -- run "整理微信未读消息" --skill wechat-unread-digest

# 3. 启动带鉴权的 Web 控制台（内置 AI 接入管理与 Skill 工坊）
cargo run -- serve --bind 127.0.0.1:18080
```

### 从源码构建 Android ARM64 二进制与 APK

```bash
./scripts/build-apk.sh --rebuild-rust
# 输出路径: dist/MinHarness.apk
```

## 物理硬件急停

在 Root 手机本地运行（`--transport local`）时，**1.5 秒内连续按 3 次音量下键**即可立即强行中止当前运行中的 Agent 任务。
