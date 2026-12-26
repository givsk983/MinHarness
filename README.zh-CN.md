<div align="center">

# MinHarness

[源码版本 v0.5.4 · Android versionCode 9](docs/v0.5.4.md)

轻量级 Rust Android Root AI GUI 与 KernelSU 自动化引擎（支持 Android 11–17 / KernelSU），灵感源自 DeepSeek Harness（`dsh`）。

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--17%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

[English](README.md) &nbsp;·&nbsp; **简体中文** &nbsp;·&nbsp; [한국어](README.ko.md) &nbsp;·&nbsp; [日本語](README.ja.md)

</div>

## 核心特性

- **个人成本、Token 与效率仪表盘（`AnalyticsSheet` / Web / CLI）**：
  - 汇总按日趋势、缓存省钱、P95 耗时、动作成功率、快慢路由分工、月预算、`USD`/`CNY` 切换与自定义模型单价（`minharness analytics`），`local_fallback` 本地兜底强制计 `0` 成本。
- **Lv.3/Lv.4 Skill 确定性步骤宏与 LLM 无缝回退**：
  - 零 Token 将历史轨迹编译为受安全审计的白名单 GUI 步骤宏（`skill_macro.rs`、`macro_exec.rs`、`SkillMacroSheet`）；纯 GUI 宏支持 `0` LLM 调用直出完成，控件缺失/策略阻断/运行中插话时无缝交回 LLM。
- **跨网安全配对、纯原生零依赖二维码与端侧离线小模型兜底**：
  - 可选 `tokio-rustls` HTTPS/WSS（离线 P-256 自签名/自定义 PEM、严格回环 SHA-256 指纹固定）、LAN/Tailscale/WireGuard CIDR Origin 白名单、一次性 `#pair=` 配对码与 `HttpOnly; SameSite=Strict; Secure` Cookie、主令牌/配对会话权限隔离、吊销即时断开 SSE/WS，以及纯 Java/JS 零依赖二维码渲染（`QrCodeRenderer.java` + `qr-render.js`）。
  - `local_fallback` 支持毫秒级本地探针缓存、云端连续故障自动降级与 `offline_only`/`privacy_force_local` fail-closed 硬阻断（`offline_only` 同步拦截 `web_fetch`/`web_search`）；零 APK 膨胀管理外置 `llama-server`/`.gguf`（`local_llm.rs`、`minharness local-llm`、`LocalLlmSheet.java` 与 Web `local-llm.js`）。
- **端上桌面小组件与个人微应用模板工厂（`dev_builder/`）**：
  - `dev_init_project` 新增 `widget`（`AppWidgetProvider` + `RemoteViews` + 一键添加桌面）与 `micro_tool` 零 Gradle 模板，并完成 Android、Rust 与内置 Web UI 全面拆模。

- **异构快慢模型路由（`planner_model` / `executor_model` / `vision_model`）与 Set-of-Mark（SoM）视觉标注**：
  - 轻量路由状态机（`agent/router.rs`）按首轮拆解/复杂纠偏走 `planner_model`、常规 GUI 推进走低延迟 `executor_model`、带图与视觉回退走 `vision_model` 自动分工，严格保持 `messages[0]` 系统提示词不可变以保护 KV Prefix Cache，并支持零配置无感退化为单主模型（`ModelRoutingSheet`）。
  - `DeviceBridge.screenshot_som`（`som.rs`）在原生截图上绘制高对比度 `[1] [2] ...` 编号框用于 `inspect_visual` 与卡死/稀疏节点自动视觉回退，结合 `tap_element` 精准点击无文本图标并严格遵守 `privacy_blocked_packages` 黑名单阻断。
- **手机双向协同桌面 / NAS（MCP Fleet + 受控公钥 SSH + 加强版入向 `/mcp`）**：
  - 外部 MCP Fleet（`mcp_client.rs`）支持 `desktop` / `nas` / `server` 分组、标签、通配 `tool_allowlist` 过滤、120s TTL 工具清单缓存与并发 `probe_fleet`。
  - 受控公钥 SSH（`ssh_hosts.rs` + `RemoteHostsSheet`）提供 `ssh_list_hosts` / `ssh_exec`（强制 `BatchMode=yes`、拒绝明文密码与结果溢写 `SpillStore`），经 `mh-policy` `shell_audit` 与 HITL 审批门控保护（`SafeGui` 会话级只读放行、写操作审批、危险命令硬拦截）。
  - 入向 MCP 服务端（`/mcp` & `stdio`）扩展至 `14` 个受保护工具（新增 `android_install_apk`、`android_logcat`，及 `android_observe(som)` / `android_action(display_id)`）与 `5` 个只读资源（新增 `minharness://remote/hosts`）。
- **远程消息通道（`Telegram` / `飞书` / `Matrix` / `Webhook`）**：
  - 零公网 IP 网关（`channels/` + `ChannelsSheet`）支持 **Telegram Bot**（`getUpdates` + `InlineKeyboard`）、**飞书 / Lark**（官方 `tokio-tungstenite` WS `pbbp2` 长连接 + 互动卡片）、**Matrix**（`/sync` 长轮询）与 **Webhook**（Bearer + HMAC-SHA256 防重放验签与 SSRF 校验回调）。
  - 默认拒绝未在 `allowed_chat_ids` / `allowed_user_ids` 白名单内的消息，支持 `/new` / `/stop` / `/status` / `/approve` / `/reject`、运行中自动 `steer` 插话、截图/审批/摘要回推及定时/前哨主动汇报。

- **免抓屏 `assistant` 档位、运行中插话与主屏/虚拟屏真并发**：
  - 提供 6 个场景档位（`full`、`assistant`、`gui_minimal`、`lspilot`、`kvm`、`dev`）与 `observe_mode`（`auto | always | lazy`）及按需 `observe_screen` 工具：纯问答、联网、记忆与个人数据查询跳过开局抓屏实现秒回与 Token 骤降，需操作手机时再按需抓屏。
  - 支持运行中实时插话纠偏（`POST /api/tasks/:session_id/steer`、`HarnessEvent::UserSteered`），可在主对话栏、悬浮窗与 Web UI 随时介入而无需硬停重来。
  - 基于参数化 `DisplayTarget::{Main, Virtual(u32)}` 与四路细粒度锁（`main_display_lock`、`virtual_display_lock`、`clipboard_lock`、`kvm_lock`），解锁 **主屏 GUI + 后台虚拟屏 GUI + 多路对话/联网/记忆/MCP** 并发执行，并内置同包跨屏防抢占检测。
- **SQLite + FTS5 第二大脑记忆库（`MemoryStore`）与前缀缓存安全压缩**：
  - 升级 WAL 模式 `memory.db`（自动原子迁移旧 `memories.json`），支持中英混合 FTS5 全文检索（`unicode61` + 中文 2/3-gram）、访问频次（`hit_count`）与指数时间衰减排序、本地 `maintain` 归档清理及 LLM 辅助蒸馏 `memory_consolidate`，全程保持 `messages[0]` 不可变并受 `mh_policy::audit_persisted_text` 审计保护。
  - 超长系统、取证与逆向分析输出自动溢写至会话磁盘（`spills/spill_*.txt`），支持通过 `read_spilled_output` 按行切片或关键词检索；每步增量记录 `checkpoints.jsonl`，支持 `sessions fork` 历史分叉与不破坏 KV Prefix Cache 的 `/compact` 检查点压缩（LLM 总结或确定性降级）。
- **原生联网检索、隐私护栏与沙箱化个人数据只读工具**：
  - 内置 `web_fetch`（HTML 剥离转净文本并自动接入 `SpillStore`）与 `web_search`（支持 Tavily / Brave / 自建 SearXNG 及 DuckDuckGo 免 Key 兜底），在 `mh-policy` 层强制拦截回环、私网 IP、DNS 解析及 HTTP 重定向 SSRF。
  - 支持 `privacy_blocked_packages` 隐私应用黑名单（预置密码管理器、2FA 与主流银行，自动阻断 UI 树/截屏上云及通知前哨转发）与可选 `redact_pii_before_llm`（脱敏 API Key、Bearer Token、短信验证码、银行卡/身份证号）。
  - 结构化只读个人数据工具：`calendar_list_events`（展开重复日程）、仅关键词查询的 `contacts_search` 与 `local_docs_search` / `local_docs_read`（纯 Rust 解析 `.docx`/`.xlsx`/`.epub`、原生 `PdfRenderer` 渲染 PDF 页及硬路径白名单沙箱）。
- **持久化调度器与零 Token 本地前哨（`mh-scheduler`）**：
  - 基于 SQLite 持久化 5 字段 Cron 调度（Linux `timerfd` `CLOCK_BOOTTIME_ALARM` 穿透 Deep Doze + Android `AlarmManager` 兜底）与四类零 Token 本地前哨（**通知**含防自我死循环与隐私过滤、**电量/温控**、**USB uevent**、**Wi-Fi SSID**），默认落入后台 `VirtualDisplay` 自治执行并受冷却时间、夜间静默、每日次数与 Token 预算保护（`scheduler_*` 工具 + `SchedulerSheet`）。
- **多模态附件、系统级零摩擦入口与悬浮语音/识屏**：
  - 输入区精简为 `+`（弹窗直选 **拍照 / 图片 / 文件**）、安全模式与思考程度；图片直走多模态输入并在主模型不支持视觉时自动回退 `vision_model`，超大文本自动落盘 `SpillStore`。
  - 系统级入口：`ACTION_SEND` / `ACTION_SEND_MULTIPLE` 与 `ACTION_PROCESS_TEXT` 划词直达（`ShareIntentRouter`）、下拉快捷磁贴 `QuickAskTileService`，以及升级版悬浮胶囊 / 灵动岛（长按 `SpeechRecognizer` 语音输入 + 一键避让「问当前屏」）。
  - 支持实时 `update_todo` 待办清单（Android 客户端卡片与 Android 16+ 实况胶囊进度同步）、`ask_user(options)` 快捷选项胶囊、会话级同类免确认（`allow_session_scope` /「本轮同类免确认」）与 `done(action_cards)` 后续动作建议卡片。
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
  - 提供符合 JSON-RPC 2.0 规范的 MCP 服务端（`protocolVersion: "2024-11-05"`），同时支持 Bearer 鉴权 HTTP Streamable（`POST /mcp`）与 `minharness mcp`（`stdio`）通道，开放 14 个受 `mh-policy` 策略审计保护的设备控制工具（含 `android_install_apk`、`android_logcat`、`android_kvm`、`android_pilot`）与 5 个只读资源，方便外部 AI 客户端直接接入真机。
  - 只读 `forensics`（`minharness forensics`）实时采样电池电压/电流/瓦数、CPU/GPU 频点、内核 `/sys/class/wakeup/*` 与 `batterystats` 唤醒源/闹钟、`gfxinfo`/刷新率档位以及 `thermalservice` CPU Policy 温控降频状态。
- **多 AI 协议接入、自定义监听端口与调用链鲁棒性（`mh-model`）**：
  - 原生支持 **OpenAI Codex**（`/v1/responses` 与 Codex CLI / ChatGPT OAuth `~/.codex/auth.json` 自动续期）、**Anthropic Claude**（`/v1/messages`、Extended Thinking 与 Prompt Cache）、**Google Gemini**（`generateContent` / SSE 思考深度与视觉）、以及 **DeepSeek / OpenAI Chat / OpenRouter / 本地 Ollama 及自定义中转**，内置 `sanitize_tool_call_history` 与同批次 `tool_result` 原子补全，多轮中断也能无缝续跑。
  - 支持在 CLI（`--port`）、环境变量（`MH_BIND`/`MH_PORT`）、Android 客户端与 `ksu-module/service.sh` 中自由配置守护进程监听 IP 与端口（`1024–65535`）。
- **可自培养 Skill 技能系统（`mh-core` Skill 工坊）与智能 HITL 审批（`mh-policy`）**：
  - 标准 `SKILL.md` + `meta.json` + 不可变版本历史（支持回滚），支持从真实执行轨迹提炼、AI 一句话生成、练习模式迭代进化及手动导入导出，内置 `Lv.1`–`Lv.4` 熟练度成长与防 Prompt Injection 审计。
  - 引号感知只读 Shell 静态分析器精确区分「低危 · 只读」与「高危 / 极高危」变更命令，Android 主界面、悬浮窗与 Web UI 统一提供分色风险徽章及折叠命令预览。
- **一体化原生 Android 客户端（`MinHarness.apk`）与 Android 16+ 实况胶囊**：
  - 单 APK 内置 16 KB 页大小对齐的裁剪 ARM64 Rust 守护引擎（`libminharness.so`），适配 Android 17（`API 37`），自动探测 KernelSU 全局挂载命名空间（`su -M`）完整访问 `/data/data`，升级覆盖安装自动无缝重启；支持浅色/深色对话界面、Android 16+（API 36–37）通知栏实况进度胶囊（`LiveUpdateNotifier`）、可穿透悬浮球、AI 优先 LSPilot/KVM 面板及 Web 控制台。

## 项目架构

- **`crates/mh-android`**：双通道 Android 后端（`adb` / `local`，支持参数化 `DisplayTarget`）、常驻 `DeviceBridge` RPC 客户端（含 VirtualDisplay、多屏 UiAutomation、Set-of-Mark `som.rs` 与日历/联系人/PDF 桥接）、`quick-xml` UI 树裁剪器、纯 Rust DEX/ARSC 与沙箱化 `local_docs` 解析器、`LSPilot`（`pilot`）、`L3 Physical AI KVM`（`kvm`）、端上无 Gradle 编译器（`dev`）、Root/KSU 与功耗取证探针及 `AsyncFd` 物理急停。
- **`crates/mh-policy`**：三级安全模式（`observe_only` / `safe_gui` / `full_auto`）、四级风险评估（`low` / `medium` / `high` / `critical`）、引号感知只读 Shell 与受控 SSH 分析器、SSRF 网络防线、隐私包名拦截与 PII 脱敏、反绕过与 Skill/记忆/定时任务持久化内容审计、个人数据源及敏感界面拦截与人工审批门控。
- **`crates/mh-model`**：多协议 AI 引擎（纯 `rustls`，零 OpenSSL 依赖），支持 `openai_chat`、`openai_responses`、`codex_oauth`、`anthropic` 与 `gemini`，内置 SSE 流式、视觉识图、`sanitize_tool_call_history` 历史修复、指数退避重试与远程模型发现。
- **`crates/mh-core`**：多轮 Agent Loop（集成 `agent/dispatch/` 拆模、`agent/router.rs` 快慢路由、`HarnessProfile` 工具裁剪、`ObserveMode` 按需抓屏、运行中插话、`DeviceResourceLocks` 细粒度并发锁、`SpillStore`、前缀缓存安全压缩 `compaction.rs`、SQLite + FTS5 `MemoryStore`、`web_tools`、`JobManager`、受限深度 `delegate_subagent`、分组 `McpClientStore`、公钥 `SshHostStore`、VirtualDisplay 自动路由与个人数据/定时任务工具）、`SkillStore` 与 `SkillCultivator`、`ApprovalBroker`（支持会话级放行）与原子 JSONL `TrajectoryStore`（含 `checkpoints.jsonl` 与 `fork_session`）。
- **`crates/mh-scheduler`**：基于 SQLite 的持久化 5 字段 Cron 调度内核（`cron.rs`）、四类零 Token 本地前哨评估器（`sentinel.rs`）及 Linux `timerfd` / `NETLINK_KOBJECT_UEVENT` 硬件唤醒监视器（`wakeup.rs`）。
- **`crates/mh-daemon`**：单二进制 CLI + 带 Bearer 鉴权与 `validate_server_bind` 的 Axum HTTP/SSE/WebSocket 守护服务、标准 JSON-RPC 2.0 MCP Server（14 工具 / 5 资源，支持 HTTP `/mcp` 与 `stdio`）、远程消息通道网关（`channels/` 支持 Telegram / 飞书 / Matrix / Webhook）、并发任务/插话/调度/前哨/记忆/后台任务/分叉压缩/远程主机与通道 REST API、后台 `scheduler_runner` 与内置 Web UI。
- **`android-app/`**：纯 Android SDK 原生编译（零 Gradle/Maven 膨胀）客户端 + `DeviceBridge` + `PersonalDataBridge` + `ShareIntentRouter` + `QuickAskTileService` + `MinHarnessNotificationListener` + `SentinelMonitor` + `SchedulerTickReceiver` + `SchedulerSheet` + `ModelRoutingSheet` + `RemoteHostsSheet` + `ChannelsSheet` + `ComposerController` + `AttachmentHelper` + `AssistantTurnView` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService`（Todo 进度、快捷选项、本轮同类免确认与动作卡片）+ Android 16+ `LiveUpdateNotifier`。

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

# 4. 管理 AI 供应商、Skill、小本本记忆、外部 MCP 客户端、SSH 主机及历史分叉/压缩
cargo run -- providers list
cargo run -- skills cultivate --goal "每天检查未读消息并整理待办事项"
cargo run -- memory list
cargo run -- mcp-clients list
cargo run -- ssh-hosts list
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
