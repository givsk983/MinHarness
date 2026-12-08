# AGENTS.md — MinHarness 工程约束与协作规范

> MinHarness（当前 `v0.5.2` / Android `versionCode=7`）正在从 Root/KernelSU Rust Android GUI 自动化引擎演进为日常主力可用的 **个人智能终端（Personal Intelligent Terminal）**。

## 1. 仓库结构与 Crate 地图

- `crates/mh-android`：ADB / Local 双通道设备后端（`backend/` 模块，含 `DisplayTarget` 参数化与日历/联系人/PDF 个人数据桥接）、常驻 `DeviceBridge` 客户端、UI 树裁剪（`ui_tree.rs`）、Set-of-Mark（`som.rs`）、纯 Rust APK/DEX/ARSC 解析（`dex_analyzer.rs`）、沙箱化本机文档提取（`local_docs.rs`）、LSPilot（`pilot.rs`）、USB ConfigFS KVM（`usb_kvm.rs`）、端上无 Gradle 编译（`dev_builder.rs`）、功耗/帧率取证（`geek.rs`）与物理音量急停（`killswitch.rs`）。
- `crates/mh-policy`：三档安全模式（`observe_only` / `safe_gui` / `full_auto`）、Shell/GUI/LSPilot/KVM 与受控 SSH 远程命令策略评估/审计（`evaluate.rs` / `shell_audit.rs`）、SSRF 防护（`network.rs`）、隐私黑名单与 PII 脱敏（`privacy.rs`）及记忆/Skill/定时任务持久化静态审计。
- `crates/mh-model`：纯 `rustls` 多协议 AI 引擎（DeepSeek / OpenAI Chat & Responses / Codex OAuth / Anthropic / Gemini / Ollama）、视觉消息与 `sanitize_tool_call_history` 历史修复。
- `crates/mh-core`：Agent Loop（`agent/` 模块，含懒观察、运行中插话、四路细粒度锁、`agent/dispatch/` 拆模与 `agent/router.rs` 异构快慢路由）、工具定义（`tools.rs`）、场景档位（`profile.rs`）、联网工具（`web_tools.rs`）、磁盘溢写（`spill.rs`）、前缀缓存安全压缩（`compaction.rs`）、SQLite + FTS5 持久记忆（`memory.rs`）、Skill 工坊（`skills.rs`）、后台任务（`jobs.rs`）、子 Agent（`subagent.rs`）、外部 MCP Client Fleet（`mcp_client.rs`）与受控公钥 SSH 注册表（`ssh_hosts.rs`）。
- `crates/mh-scheduler`：SQLite 持久化 5 字段 Cron 调度内核（`cron.rs` / `store.rs`）、零 Token 本地前哨评估（`sentinel.rs`）与 Linux `timerfd` / `NETLINK_KOBJECT_UEVENT` 硬件唤醒（`wakeup.rs`）。
- `crates/mh-daemon`：CLI 入口（`main.rs`）、Axum HTTP/SSE/WS 守护进程（`web/` 模块，含 `routes_remote.rs` `/api/ssh/hosts` 与 `routes_channels.rs` `/api/channels/*`，默认 `127.0.0.1:18080`）、远程消息通道网关（`channels/` — Telegram / 飞书 / Matrix / Webhook）、后台调度运行器（`scheduler_runner.rs`）、14 工具 / 5 资源标准 MCP Server（`mcp.rs`）及内置 Web UI（`web/index.html`）。
- `android-app/`：纯 Android SDK 原生客户端（`MainActivity.java`、`FloatingControlService.java`、`DeviceBridge.java`、`PersonalDataBridge.java`、`ShareIntentRouter.java`、`QuickAskTileService.java`、`MinHarnessNotificationListener.java`、`SentinelMonitor.java`、`SchedulerSheet.java`、`ModelRoutingSheet.java`、`RemoteHostsSheet.java`、`ChannelsSheet.java`、`ComposerController.java`、`AttachmentHelper.java`、`AssistantTurnView.java`、`DaemonManager.java`、`HarnessEventHub.java`、`LiveUpdateNotifier.java` 等）。
- `ksu-module/` & `scripts/`：KernelSU 模块启动脚本与端到端构建脚本（`build-apk.sh`、`build-dev-sdk.sh`、`build-android.sh`）。

## 2. 构建与验证硬约束（不可违背）

1. **零 Gradle / 零 Maven / 零第三方 Android JAR**：
   - `scripts/build-apk.sh` 自动递归收集 `android-app/src/**/*.java`，使用 `javac --release 11` 仅针对 `android-36`/`android-37` `android.jar`（加 compileOnly `.tools/xposed-api-82.jar`）编译，经 `d8` 转 DEX。
   - **禁止**引入 Gradle、AndroidX、Compose 或外部 AAR/JAR 依赖。
2. **Rust 离线精简构建与 16 KB 页对齐**：
   - 端侧二进制通过 `cargo build --offline --release --target aarch64-linux-android` 构建（`opt-level = "z"` + LTO + strip）。
   - `libminharness.so` 在 APK 内以未压缩存储并执行 `zipalign -P 16 4`。
   - **依赖纪律**：优先复用现有 `reqwest`/`tokio`/`rusqlite` 与原生 `android.jar` API，不引入重型 C/NDK 依赖；`dist/MinHarness.apk` 体积控制在 `7.5 MiB` 以内（含静态裁剪 SQLite + FTS5）。
3. **验证命令**：
   - Rust 变更必跑：`cargo test --workspace`（当前源码含 `188 passed; 0 failed; 3 ignored` 单元测试，非真机项必须全绿）。
   - 全栈 / Android 端变更必跑：`./scripts/build-apk.sh --rebuild-rust`。

## 3. 核心架构与安全避坑红线

1. **跨屏并发与临界区规则**：
   - 已通过 `DisplayTarget::{Main, Virtual(u32)}` 解锁主屏与单个 `VirtualDisplay` 并发，分别由 `main_display_lock` 与 `virtual_display_lock` 保护；`clipboard_lock` 仅覆盖剪贴板写入+粘贴临界区；跨屏后台 `launch_app` 仍严禁劫持主屏前台同包应用。
2. **联网工具 SSRF 防线**：
   - 任何出站抓包/联网工具（如 `web_fetch`）必须在 `mh-policy` 层强制拦截 `127.0.0.1`、`localhost`、`::1`、私网 IP（`10.x`、`172.16-31.x`、`192.168.x`）与链路本地地址，防止屏幕内 Prompt Injection 反向攻击本机守护进程。
3. **上下文与隐私底线**：
   - 保持 `messages[0]` 系统提示词不可变，以保护大模型 KV Prefix Cache；动态记忆与匹配 Skill 只注入 Turn User Preamble。
   - 保留 `ui_tree.rs` 解析期 `password="true"` 文本脱敏与 `privacy_blocked_packages` 阻断；禁止在记忆/Skill/定时任务/轨迹中持久化明文密码、API Key 或破坏性命令。
4. **大文件先拆后改**：
   - `MainActivity.java`（3,701 行）、`UiSheets.java`（2,686 行）、`FloatingControlService.java`（2,415 行）已属超长单文件（`agent/dispatch.rs` 已于 `v0.5.2 M0` 拆分为 `agent/dispatch/{mod, workspace, orchestration, personal_scheduler, device_exec}.rs`）；在其中叠加大型特性前，必须先按职责拆分子模块或落入独立文件。

## 4. 跨对话工程协作协议

- **长期演进蓝图**：见 `docs/ROADMAP.md`
- **当前版本实施计划与进度**：见 `docs/v0.5.2-plan.md`（历史基线见 `docs/v0.5.0-plan.md` 与 `docs/v0.6.0-plan.md`）
- **推进规则**：
  1. 严格按「一个子阶段（M0 / M1 / M2 ...）一个干净新对话」推进，不在长对话里堆叠多个阶段。
  2. 新对话启动时，先阅读对应计划文件的当前勾选状态与底部 `交接记录 (Handoff)` 再动手。
  3. 每个子阶段结束或准备收尾关闭对话前，必须更新计划文件的完成状态、`交接记录 (Handoff)` 及实测结果。
