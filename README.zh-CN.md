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

- **后台 `VirtualDisplay` 无感执行（`DeviceBridge` + Agent）**：
  - 通过隔离的后台 `VirtualDisplay`（`DisplayManager` + `ImageReader` RGBA 帧捕获 + 多屏 `UiAutomation` + `input -d <id>` + `am start --display <id>`）静默运行 GUI 自动化任务，完全不亮屏、不打扰物理主屏（`display 0`）正常使用。
  - 支持 CLI（`--virtual-display`）、Web UI（「后台虚拟屏执行」开关）、Android 客户端设置中心（带实时虚拟屏截图预览）与 MCP 工具按需开启，任务结束后自动销毁并切回主屏 `0`。
- **端上原生 Android App 与 `LSPosed` 模块工厂（零 Gradle）**：
  - 直接在手机端 Android ART 上完成 `aapt2` + `ecj` + `d8` + `apksigner` 全链路编译、打包、Zipalign 与 v3 签名安装，配套预打包端上工具链 `minharness-dev-sdk-arm64.tar.gz`。
  - 内置自包含仅编译期（`compileOnly`）`lib/xposed-api-82.jar`，提供 `template="lsposed"` 一键脚手架（自动生成 `assets/xposed_init`、`HookEntry.java`、`res/values/arrays.xml` `xposedscope` 与 Manifest 元数据），并配有只读 `dev_inspect_app` 采集目标 App 元数据、Top Activity 视图层级及 Zygisk LSPosed 模块日志。
- **标准 MCP Server（`POST /mcp` & `stdio`）与 Root 功耗/温控/帧率取证**：
  - 提供符合 JSON-RPC 2.0 规范的 MCP 服务端（`protocolVersion: "2024-11-05"`），同时支持 Bearer 鉴权 HTTP Streamable（`POST /mcp`）与 `minharness mcp`（`stdio`）通道，开放 10 个受 `mh-policy` 策略审计保护的设备控制工具与 4 个只读资源，方便外部 AI 客户端直接接入真机。
  - 只读 `forensics`（`minharness forensics`）实时采样电池电压/电流/瓦数、CPU/GPU 频点、内核 `/sys/class/wakeup/*` 与 `batterystats` 唤醒源/闹钟、`gfxinfo`/刷新率档位以及 `thermalservice` CPU Policy 温控降频状态。
- **多 AI 协议接入与一键模型切换（`mh-model`）**：
  - 原生支持 **OpenAI Codex**（`/v1/responses` 与 Codex CLI / ChatGPT OAuth `~/.codex/auth.json` 自动续期）、**Anthropic Claude**（`/v1/messages`、Extended Thinking 与 Prompt Cache）、**Google Gemini**（`generateContent` / SSE 思考深度与视觉）、以及 **DeepSeek / OpenAI Chat / OpenRouter / 本地 Ollama 及自定义中转**，支持在线拉取模型列表及对话中途无缝切模型。
- **可自培养 Skill 技能系统（`mh-core` Skill 工坊）与智能 HITL 审批（`mh-policy`）**：
  - 标准 `SKILL.md` + `meta.json` + 不可变版本历史（支持回滚），支持从真实执行轨迹提炼、AI 一句话生成、练习模式迭代进化及手动导入导出，内置 `Lv.1`–`Lv.4` 熟练度成长与防 Prompt Injection 审计。
  - 引号感知只读 Shell 静态分析器精确区分「低危 · 只读」与「高危 / 极高危」变更命令，Android 主界面、悬浮窗与 Web UI 统一提供分色风险徽章及折叠命令预览。
- **一体化原生 Android 客户端（`MinHarness.apk`）与 Android 16 实况胶囊**：
  - 单 APK 内置裁剪 ARM64 Rust 守护引擎（`libminharness.so`），升级覆盖安装自动无缝重启；支持浅色/深色对话界面、Android 16（API 36）通知栏实况进度胶囊（`LiveUpdateNotifier`）、可穿透悬浮球以及完整 Web 控制台。

## 项目架构

- **`crates/mh-android`**：双通道 Android 后端（`adb` / `local`）、常驻 `DeviceBridge` RPC 客户端（含 VirtualDisplay 与多屏 UiAutomation）、`quick-xml` UI 树裁剪器、端上无 Gradle 编译器（`dev_builder.rs`）、Root/KSU 与功耗取证探针及 `AsyncFd` 物理急停。
- **`crates/mh-policy`**：三级安全模式（`observe_only` / `safe_gui` / `full_auto`）、四级风险评估（`low` / `medium` / `high` / `critical`）、引号感知只读 Shell 分析器、反绕过与 Skill 内容审计、敏感界面拦截与人工审批门控。
- **`crates/mh-model`**：多协议 AI 引擎（纯 `rustls`，零 OpenSSL 依赖），支持 `openai_chat`、`openai_responses`、`codex_oauth`、`anthropic` 与 `gemini`，内置 SSE 流式、视觉识图、指数退避重试与远程模型发现。
- **`crates/mh-core`**：多轮 Agent Loop（支持自动路由并回收 VirtualDisplay）、`SkillStore` 与 `SkillCultivator`、上下文压缩、防卡死升级、`ApprovalBroker` 与原子 JSONL `TrajectoryStore`。
- **`crates/mh-daemon`**：单二进制 CLI + 带 Bearer 鉴权的 Axum HTTP/SSE/WebSocket 守护服务、标准 JSON-RPC 2.0 MCP Server（HTTP `/mcp` 与 `stdio`）及内置 Web UI。
- **`android-app/`**：纯 Android SDK 原生编译（零 Gradle/Maven 膨胀）客户端 + `DeviceBridge` + `FeatureSheets` + `FloatingControlService` + Android 16 `LiveUpdateNotifier`。

## 快速开始

### 方式一：直接安装 Android APK（Root 手机推荐）

1. 在 [Releases](https://github.com/givsk983/MinHarness/releases) 下载 `MinHarness.apk` 安装到已 Root 的 Android 手机，并在 KernelSU / Magisk / APatch 中授予超级用户（Root）权限。
2. （可选，用于手机端编译 APK 与 LSPosed 模块）下载 [Releases](https://github.com/givsk983/MinHarness/releases) 中的 `minharness-dev-sdk-arm64.tar.gz`，解压到 `/data/local/tmp/mh-sdk/` 或通过 **设置 → MCP 与 LSPosed SDK** 导入。
3. 在 **菜单 → 设置 → AI 接入管理** 配置模型后即可发起对话，也可随时在设置中心开启 **后台虚拟屏** 或查看 **功耗/帧率取证**。

### 方式二：在 Mac / Linux 通过 ADB 运行

```bash
# 通过环境变量（或 minharness.toml）配置任意 AI 供应商
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. 在不打扰主屏的后台 VirtualDisplay 中静默运行 GUI 任务
cargo run -- --transport adb run --virtual-display "打开设置并检查存储空间占用"

# 2. 实时采集手机功耗瓦数、内核唤醒锁、帧率与温控降频分析
cargo run -- --transport adb forensics --focus all --sample-secs 3

# 3. 将真机暴露为标准 MCP Server（支持 stdio 或带鉴权 HTTP POST /mcp）
cargo run -- --transport adb mcp
cargo run -- --transport adb serve --bind 127.0.0.1:18080

# 4. 管理 AI 供应商并培养 Skill
cargo run -- providers list
cargo run -- skills cultivate --goal "每天检查未读消息并整理待办事项"
```

### 从源码构建 Android APK 与端上编译 SDK

```bash
./scripts/build-apk.sh --rebuild-rust
# 输出路径: dist/MinHarness.apk

./scripts/build-dev-sdk.sh
# 输出路径: dist/minharness-dev-sdk-arm64.tar.gz（内置 lib/xposed-api-82.jar）
```

## 物理硬件急停

在 Root 手机本地运行（`--transport local`）时，**1.5 秒内连续按 3 次音量下键**即可立即强行中止当前运行中的 Agent 任务。
