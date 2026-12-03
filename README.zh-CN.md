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

- **场景档位裁剪、磁盘溢写与前缀缓存安全压缩**：
  - 提供 5 个场景档位（`full`、`gui_minimal`、`lspilot`、`kvm`、`dev`）按需裁剪工具 Schema 与系统提示词（`gui_minimal` 实测首步可节省约 58% Prompt Token）。
  - 超长系统、取证与逆向分析输出自动溢写至会话磁盘（`spills/spill_*.txt`），支持通过 `read_spilled_output` 按行切片或关键词检索；每步增量记录 `checkpoints.jsonl`，支持 `sessions fork` 历史分叉与不破坏 KV Prefix Cache 的 `/compact` 检查点压缩（LLM 总结或确定性降级）。
- **「手机小本本」持久记忆与原生交互体验**：
  - 原子持久化 `MemoryStore`（`memory_save` / `memory_search` / `memory_delete`、CLI `memory`、`/api/memories`），自动将匹配的设备/应用笔记注入每轮对话前置提示，保持 `messages[0]` 不可变，并由 `mh_policy::audit_persisted_text` 拦截高危/投毒内容。
  - 支持实时 `update_todo` 待办清单（Android 客户端卡片与 Android 16 实况胶囊进度同步）、`ask_user(options)` 快捷选项胶囊、会话级同类免确认（`allow_session_scope` /「本轮同类免确认」）与 `done(action_cards)` 后续动作建议卡片。
- **后台异步长任务、子 Agent 委派与外部 MCP 集群**：
  - 内置异步 `JobManager`（`job_start` / `job_status` / `job_cancel`、`/api/jobs`）、受限深度 `delegate_subagent`（支持指定 `profile`、`subagent_model` 与后台 `virtual_display`），以及外部 HTTP/SSE JSON-RPC 2.0 `McpClientStore`（`mcp_list_tools` / `mcp_call_tool`、CLI `mcp-clients`、`/api/mcp/clients`）。
- **LSPilot · Root AI 逆向分析与动态 Hook 副驾驶**：
  - 内置纯 Rust 离线 APK/DEX/ARSC 静态分析器（`dex_analyzer.rs`，支持 Manifest 解析、Multi-DEX 类/方法检索、`const-string` 交叉引用、Dalvik 字节码反汇编与 ARSC 资源读取），配合 AI Co-Pilot 实现 `pilot_status` 全环境体检、作用域引导与人话日志诊断。
  - 支持零重编声明式 JSON Hook 规则（`trace`、`replace_return`、`modify_args`、`nop`，热加载与按规则独立日志配额）以及端上单 DEX `InMemoryDexClassLoader` Java 脚本实时部署（`ecj` + `d8` 直接编译，`PilotBridge` + `PilotShimDex` 兼容混淆版 LSPosed），全流程受 `mh-policy` 敏感应用策略护栏保护。
- **L3 物理 AI KVM（`视觉识屏 · USB-C HID 键鼠 · ISO 虚拟光驱`）**：
  - 基于 USB ConfigFS（`usb_kvm.rs`）与 `CameraCaptureHelper` 让 Root 手机化身带外物理 AI KVM：通过前后置摄像头识别外部主机/BIOS/服务器屏幕，注入物理 USB HID 键鼠操作（相对/绝对坐标、自动打字、防休眠微动），并可通过 `f_mass_storage` 挂载可引导 ISO/IMG 虚拟光驱，支持 UDC 安全校验与一键还原。
- **后台 `VirtualDisplay` 无感执行（`DeviceBridge` + Agent）**：
  - 通过隔离的后台 `VirtualDisplay`（`DisplayManager` + `ImageReader` RGBA 帧捕获 + 多屏 `UiAutomation` + `input -d <id>` + `am start --display <id>`）静默运行 GUI 自动化任务，完全不亮屏、不打扰物理主屏（`display 0`）正常使用。
  - 支持 CLI（`--virtual-display`）、Web UI（「后台虚拟屏执行」开关）、Android 客户端设置中心（带实时虚拟屏截图预览）与 MCP 工具按需开启，任务结束后自动销毁并切回主屏 `0`。
- **端上原生 Android App 与 `LSPosed` 模块工厂（零 Gradle）**：
  - 直接在手机端 Android ART 上完成 `aapt2` + `ecj` + `d8` + `apksigner` 全链路编译、打包、Zipalign 与 v3 签名安装，配套预打包端上工具链 `minharness-dev-sdk-arm64.tar.gz`。
  - 内置自包含仅编译期（`compileOnly`）`lib/xposed-api-82.jar`，提供 `template="lsposed"` 一键脚手架（自动生成 `assets/xposed_init`、`HookEntry.java`、`res/values/arrays.xml` `xposedscope` 与 Manifest 元数据），并配有只读 `dev_inspect_app` 采集目标 App 元数据、Top Activity 视图层级及 Zygisk LSPosed 模块日志。
- **标准 MCP Server（`POST /mcp` & `stdio`）与 Root 功耗/温控/帧率取证**：
  - 提供符合 JSON-RPC 2.0 规范的 MCP 服务端（`protocolVersion: "2024-11-05"`），同时支持 Bearer 鉴权 HTTP Streamable（`POST /mcp`）与 `minharness mcp`（`stdio`）通道，开放 12 个受 `mh-policy` 策略审计保护的设备控制工具（新增 `android_kvm`、`android_pilot`）与 4 个只读资源，方便外部 AI 客户端直接接入真机。
  - 只读 `forensics`（`minharness forensics`）实时采样电池电压/电流/瓦数、CPU/GPU 频点、内核 `/sys/class/wakeup/*` 与 `batterystats` 唤醒源/闹钟、`gfxinfo`/刷新率档位以及 `thermalservice` CPU Policy 温控降频状态。
- **多 AI 协议接入、自定义监听端口与调用链鲁棒性（`mh-model`）**：
  - 原生支持 **OpenAI Codex**（`/v1/responses` 与 Codex CLI / ChatGPT OAuth `~/.codex/auth.json` 自动续期）、**Anthropic Claude**（`/v1/messages`、Extended Thinking 与 Prompt Cache）、**Google Gemini**（`generateContent` / SSE 思考深度与视觉）、以及 **DeepSeek / OpenAI Chat / OpenRouter / 本地 Ollama 及自定义中转**，内置 `sanitize_tool_call_history` 与同批次 `tool_result` 原子补全，多轮中断也能无缝续跑。
  - 支持在 CLI（`--port`）、环境变量（`MH_BIND`/`MH_PORT`）、Android 客户端与 `ksu-module/service.sh` 中自由配置守护进程监听 IP 与端口（`1024–65535`）。
- **可自培养 Skill 技能系统（`mh-core` Skill 工坊）与智能 HITL 审批（`mh-policy`）**：
  - 标准 `SKILL.md` + `meta.json` + 不可变版本历史（支持回滚），支持从真实执行轨迹提炼、AI 一句话生成、练习模式迭代进化及手动导入导出，内置 `Lv.1`–`Lv.4` 熟练度成长与防 Prompt Injection 审计。
  - 引号感知只读 Shell 静态分析器精确区分「低危 · 只读」与「高危 / 极高危」变更命令，Android 主界面、悬浮窗与 Web UI 统一提供分色风险徽章及折叠命令预览。
- **一体化原生 Android 客户端（`MinHarness.apk`）与 Android 16 实况胶囊**：
  - 单 APK 内置裁剪 ARM64 Rust 守护引擎（`libminharness.so`），自动探测 KernelSU 全局挂载命名空间（`su -M`）完整访问 `/data/data`，升级覆盖安装自动无缝重启；支持浅色/深色对话界面、Android 16（API 36）通知栏实况进度胶囊（`LiveUpdateNotifier`）、可穿透悬浮球、AI 优先 LSPilot/KVM 面板及 Web 控制台。

## 项目架构

- **`crates/mh-android`**：双通道 Android 后端（`adb` / `local`）、常驻 `DeviceBridge` RPC 客户端（含 VirtualDisplay 与多屏 UiAutomation）、`quick-xml` UI 树裁剪器、纯 Rust DEX/ARSC 分析器（`dex_analyzer.rs`）、`LSPilot`（`pilot.rs`）、`L3 Physical AI KVM`（`usb_kvm.rs`）、端上无 Gradle 编译器（`dev_builder.rs`）、Root/KSU 与功耗取证探针及 `AsyncFd` 物理急停。
- **`crates/mh-policy`**：三级安全模式（`observe_only` / `safe_gui` / `full_auto`）、四级风险评估（`low` / `medium` / `high` / `critical`）、引号感知只读 Shell 分析器、反绕过与 Skill/记忆持久化内容审计、敏感界面/包名（含 LSPilot、KVM 与外部 MCP）拦截与人工审批门控。
- **`crates/mh-model`**：多协议 AI 引擎（纯 `rustls`，零 OpenSSL 依赖），支持 `openai_chat`、`openai_responses`、`codex_oauth`、`anthropic` 与 `gemini`，内置 SSE 流式、视觉识图、`sanitize_tool_call_history` 历史修复、指数退避重试与远程模型发现。
- **`crates/mh-core`**：多轮 Agent Loop（集成 `HarnessProfile` 工具裁剪、`SpillStore` 超长溢写、前缀缓存安全压缩 `compaction.rs`、`MemoryStore`、`JobManager`、`delegate_subagent`、`McpClientStore`、VirtualDisplay 自动路由、LSPilot/KVM 工具与 `tool_result` 原子恢复）、`SkillStore` 与 `SkillCultivator`、防卡死升级、`ApprovalBroker`（支持会话级放行）与原子 JSONL `TrajectoryStore`（含 `checkpoints.jsonl` 与 `fork_session`）。
- **`crates/mh-daemon`**：单二进制 CLI + 带 Bearer 鉴权与 `validate_server_bind` 的 Axum HTTP/SSE/WebSocket 守护服务、标准 JSON-RPC 2.0 MCP Server（12 工具，支持 HTTP `/mcp` 与 `stdio`）、记忆/后台任务/分叉压缩/外部 MCP 客户端 REST API 及内置 Web UI（含 LSPilot、KVM、小本本与 MCP 客户端面板）。
- **`android-app/`**：纯 Android SDK 原生编译（零 Gradle/Maven 膨胀）客户端 + `DeviceBridge` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService`（Todo 进度、快捷选项、本轮同类免确认与动作卡片）+ Android 16 `LiveUpdateNotifier`。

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

# 1. 在不打扰主屏的后台 VirtualDisplay 中静默运行 GUI 任务（也可通过 --profile gui_minimal 精简工具集省 Token）
cargo run -- --transport adb run --virtual-display --profile gui_minimal "打开设置并检查存储空间占用"

# 2. 实时采集手机功耗瓦数、内核唤醒锁、帧率与温控降频分析
cargo run -- --transport adb forensics --focus all --sample-secs 3

# 3. 将真机暴露为标准 MCP Server（支持 stdio 或带鉴权 HTTP POST /mcp）
cargo run -- --transport adb mcp
cargo run -- --transport adb serve --bind 127.0.0.1:18080 --port 18080

# 4. 管理 AI 供应商、Skill、小本本记忆、外部 MCP 客户端及历史分叉/压缩
cargo run -- providers list
cargo run -- skills cultivate --goal "每天检查未读消息并整理待办事项"
cargo run -- memory list
cargo run -- mcp-clients list
cargo run -- sessions fork <session_id> --step 2
cargo run -- sessions compact <session_id>
```

### 从源码构建 Android APK 与端上编译 SDK

```bash
./scripts/build-apk.sh --rebuild-rust
# 输出路径: dist/MinHarness.apk

./scripts/build-dev-sdk.sh
# 输出路径: dist/minharness-dev-sdk-arm64.tar.gz（内置 lib/xposed-api-82.jar）
```

## 物理硬件急停

在 Root 手机本地运行（`--transport local`）时，**1.5 秒内连续按 3 次音量下键**即可立即强行中止当前运行中的 Agent 任务，并自动释放所有已按下的 USB HID KVM 按键。
