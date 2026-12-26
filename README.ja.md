<div align="center">

# MinHarness

[ソース版 v0.5.4 · Android versionCode 9](docs/v0.5.4.md)

Root 化された Android（Android 11–17 / KernelSU）向けの軽量 Rust 製 AI GUI & Root/KernelSU 自動化ハーネスです。DeepSeek Harness（`dsh`）に着想を得て設計されています。

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--17%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

[English](README.md) &nbsp;·&nbsp; [简体中文](README.zh-CN.md) &nbsp;·&nbsp; [한국어](README.ko.md) &nbsp;·&nbsp; **日本語**

</div>

## 主な特徴

- **個人コスト・トークン・効率ダッシュボード（`AnalyticsSheet` / Web / CLI）**。日別推移、キャッシュ節約、P95 レイテンシ、予算管理、`USD`/`CNY` 切替、モデル別単価設定（`local_fallback` は `$0.00` 計上）。
- **Skill 決定論的ステップマクロとシームレスな LLM フォールバック**。過去の軌跡からゼロトークンで監査済み GUI マクロを生成（`0` LLM 呼び出しで完結、要素不在やポリシー拒否時は LLM へ自動引き継ぎ）。
- **暗号化クロスネットワークペアリング・純ネイティブ QR コード・ローカル LLM フォールバック**。`tokio-rustls` HTTPS/WSS、SHA-256 ループバック証明書ピン留め、LAN/Tailscale/WireGuard Origin 許可リスト、使い捨て `#pair=` + `HttpOnly; SameSite=Strict; Secure` Cookie、権限分離と SSE/WS 即時失効、ゼロ依存 QR（`QrCodeRenderer.java` / `qr-render.js`）、`local_fallback`（`offline_only`/`privacy_force_local` fail-closed）および外部 `llama-server`/`.gguf` 管理（`LocalLlmSheet.java`）。
- **オンデバイスホーム画面ウィジェット & マイクロツールテンプレート（`dev_builder/`）**。ゼロ Gradle で `widget`（`AppWidgetProvider`）と `micro_tool` を生成・ビルド可能。

- **異種高速/低速モデルルーティング（`planner_model` / `executor_model` / `vision_model`）& Set-of-Mark（SoM）**:
  - 軽量ルーティング状態機械（`agent/router.rs`）により初回計画・復旧は `planner_model`、通常 GUI 操作は低遅延 `executor_model`、画像・視覚フォールバックは `vision_model` へ自動振り分けし、`messages[0]` 不変による KV Prefix Cache 保護と未設定時の単一モデル透過フォールバックを両立します（`ModelRoutingSheet`）。
  - ネイティブ `DeviceBridge.screenshot_som`（`som.rs`）が高コントラストな `[1] [2] ...` 番号枠を画面へ直接描画して `inspect_visual` と自動視覚フォールバックに供給し、`tap_element` によるラベルなしアイコンの正確なタップと `privacy_blocked_packages` 遮断を徹底します。
- **スマホ ↔ デスクトップ / NAS 双方向連携（MCP Fleet + 公開鍵 SSH + 強化 `/mcp`）**:
  - 外部 MCP Fleet（`mcp_client.rs`）に `desktop` / `nas` / `server` グループ、タグ、ワイルドカード `tool_allowlist`、120 秒 TTL キャッシュ、並列 `probe_fleet` を追加しました。
  - 公開鍵専用 SSH（`ssh_hosts.rs` + `RemoteHostsSheet`）は `ssh_list_hosts` / `ssh_exec`（`BatchMode=yes`、`SpillStore` 退避、パスワード認証禁止）を提供し、`mh-policy` の `shell_audit` と HITL 承認ゲートで保護されます。
  - 受信側 MCP サーバー（`/mcp` & `stdio`）を `14` ツール（`android_install_apk`、`android_logcat`、`android_observe(som)`、`android_action(display_id)` 追加）と `5` 読み取り専用リソース（`minharness://remote/hosts` 追加）へ拡張しました。
- **リモートメッセージングチャネル（`Telegram` / `Feishu` / `Matrix` / `Webhook`）**:
  - パブリック IP 不要のゲートウェイ（`channels/` + `ChannelsSheet`）により **Telegram Bot**（`getUpdates` + `InlineKeyboard`）、**Feishu / Lark**（公式 `tokio-tungstenite` WS `pbbp2` + インタラクティブカード）、**Matrix**（`/sync` ロングポーリング）、**Webhook**（Bearer + HMAC-SHA256 リプレイ防止検証 & SSRF 保護コールバック）を接続します。
  - `allowed_chat_ids` / `allowed_user_ids` によるデフォルト拒否、`/new` / `/stop` / `/status` / `/approve` / `/reject`、実行中 `steer` 介入、スクリーンショット・承認・結果返信、および Cron / ローカルセンチネルからの自動通知配信に対応します。

- **遅延画面取得 `assistant` プロファイル・実行中ステアリング・デュアル画面同時実行**:
  - 6 種類のシナリオプロファイル（`full`、`assistant`、`gui_minimal`、`lspilot`、`kvm`、`dev`）と `observe_mode`（`auto | always | lazy`）、オンデマンド `observe_screen` により、純粋な質問・Web 検索・メモリ・個人データ照会では初回の画面取得をスキップして高速応答・トークン大幅削減を実現します。
  - 実行中のリアルタイム介入（`POST /api/tasks/:session_id/steer`、`HarnessEvent::UserSteered`）により、チャット欄・フローティングカプセル・Web UI からタスクを強制終了せず軌道修正できます。
  - パラメータ化された `DisplayTarget::{Main, Virtual(u32)}` と 4 系統の細粒度ロック（`main_display_lock`、`virtual_display_lock`、`clipboard_lock`、`kvm_lock`）により、**メイン画面 GUI + バックグラウンド VirtualDisplay GUI + 複数チャット/検索/メモリ/MCP セッション**の同時実行と同一パッケージ競合防止を両立しました。
- **SQLite + FTS5 第二の脳メモリ（`MemoryStore`）& KV キャッシュ安全圧縮**:
  - WAL モード `memory.db`（旧 `memories.json` から自動原子的移行）へ刷新し、日英中混合 FTS5 検索（`unicode61` + CJK n-gram）、`hit_count` と指数時間減衰ランキング、`maintain` 整理、LLM 支援 `memory_consolidate` を搭載。`messages[0]` 不変と `mh_policy::audit_persisted_text` 監査を維持します。
  - 巨大なシステム/フォレンジック/リバース解析出力を自動でセッションディスク（`spills/spill_*.txt`）へ退避し、`read_spilled_output` で行スライス・キーワード検索が可能。さらにステップ毎の `checkpoints.jsonl` により KV Prefix Cache を壊さない `/compact` 圧縮と `sessions fork` 分岐に対応します。
- **ネイティブ Web 検索/取得・プライバシー保護・サンドボックス化された個人データツール**:
  - 内蔵 `web_fetch`（HTML 除去・`SpillStore` 連携）と `web_search`（Tavily / Brave / SearXNG / キー不要 DuckDuckGo フォールバック）を備え、`mh-policy` 層でループバック・プライベート IP・DNS 解決・リダイレクト先の SSRF を厳格に遮断します。
  - `privacy_blocked_packages`（パスワード管理・2FA・銀行アプリ）に対する UI ツリー/スクリーンショット送信と通知センチネル転送の自動遮断に加え、API キー・Bearer トークン・SMS 認証コード・カード/ID 番号を送出前にマスクする `redact_pii_before_llm` を選択可能です。
  - 読み取り専用個人データツール：`calendar_list_events`（繰り返し予定展開）、キーワード限定の `contacts_search`、および `local_docs_search` / `local_docs_read`（純 Rust `.docx`/`.xlsx`/`.epub` 解析、ネイティブ `PdfRenderer` PDF 描画、ディレクトリ許可リスト検証）。
- **永続スケジューラ & ゼロトークン・ローカルセンチネル（`mh-scheduler`）**:
  - SQLite 永続化 5 フィールド Cron（Linux `timerfd` `CLOCK_BOOTTIME_ALARM` による Deep Doze 復帰 + Android `AlarmManager` 補完）と 4 種のゼロトークンセンチネル（自己ループ・機密アプリ除外付き**通知**、**バッテリー/温度**、**USB uevent**、**Wi-Fi SSID**）を搭載し、クールダウン・夜間静穏・日次上限・トークン予算ガードレール下でバックグラウンド `VirtualDisplay` 自律実行を行います（`scheduler_*` ツール + `SchedulerSheet`）。
- **マルチモーダル添付・OS レベルゼロ摩擦入口・音声/画面質問オーバーレイ**:
  - 入力バーを `+`（**カメラ / 写真 / ファイル**）、安全モード、思考深度へ整理。画像はマルチモーダル入力（主モデル非対応時は `vision_model` へ自動フォールバック）、長文は `SpillStore` へ自動退避します。
  - Android システム連携として `ACTION_SEND` / `ACTION_SEND_MULTIPLE`・`ACTION_PROCESS_TEXT`（`ShareIntentRouter`）、クイック設定タイル `QuickAskTileService`、長押し音声入力（`SpeechRecognizer`）とワンタップ「現在の画面を質問」を備えたフローティングカプセル / ダイナミックアイランドを提供します。
  - リアルタイム `update_todo` チェックリスト（Android アプリ & Android 16+ Live Updates 進捗連動）、`ask_user(options)` クイック返信チップ、同一スコープのセッション内自動許可（`allow_session_scope`）、`done(action_cards)` フォローアップボタンを搭載しています。
- **バックグラウンドジョブ・サブエージェント委譲・外部 MCP クライアント管理**:
  - 非同期 `JobManager`（`job_start` / `job_status` / `job_cancel`、`/api/jobs`）、深度制限付き `delegate_subagent`（`profile`・`subagent_model`・`virtual_display` 指定可）、および外部 HTTP/SSE JSON-RPC 2.0 `McpClientStore`（`mcp_list_tools` / `mcp_call_tool`、CLI `mcp-clients`、`/api/mcp/clients`）を備えます。
- **LSPilot · Root AI リバース解析 & 動的 Hook Co-Pilot**:
  - 純 Rust 製オフライン APK/DEX/ARSC 静的解析器（`dex_analyzer.rs`: Manifest、マルチ DEX `classes*.dex`、`const-string` 相互参照、クラス/メソッド検索、Dalvik 逆アセンブリ、ARSC リソース）と AI Co-Pilot（`pilot_status` ヘルスチェック、スコープ案内、分かりやすいログ診断）を内蔵しています。
  - 再コンパイル不要の宣言的 JSON Hook ルール（`trace`、`replace_return`、`modify_args`、`nop` — ホットリロード・ルール別ログ上限対応）および端末内シングル DEX `InMemoryDexClassLoader` Java スクリプト（ART 上で `ecj` + `d8` ビルド、`PilotBridge` & `PilotShimDex` により難読化 LSPosed にも対応）を `mh-policy` ガードレール付きで実行できます。
- **L3 物理 AI KVM（`カメラ視覚 · USB-C HID · ISO 仮想ドライブ`）**:
  - USB ConfigFS（`usb_kvm.rs`）と `CameraCaptureHelper` により、Root 端末を外付け物理 AI KVM として動作させます。背面/前面カメラで外部 PC/BIOS 画面を読み取り、物理 HID キーボード/マウス（`rel`/`abs`/タイピング/jiggle）を入力し、`f_mass_storage` で起動可能 ISO/IMG をマウントして安全な UDC 復元検証まで行えます。
- **バックグラウンド・ヘッドレス `VirtualDisplay` 実行（`DeviceBridge` + Agent）**:
  - 隔離されたバックグラウンド `VirtualDisplay`（`DisplayManager` + `ImageReader` RGBA フレーム取得 + マルチディスプレイ `UiAutomation` + `input -d <id>` + `am start --display <id>`）上で GUI 自動化を不可視実行し、物理メイン画面（`display 0`）を一切妨げません。
  - CLI（`--virtual-display`）、Web UI、Android アプリ設定ハブ（リアルタイム仮想画面プレビュー付き）、または MCP ツールから切り替えでき、完了後は自動的に破棄してディスプレイ `0` に復帰します。
- **端末内ネイティブ Android アプリ & `LSPosed` モジュールファクトリ（Gradle 不要）**:
  - Android ART 上で `aapt2` + `ecj` + `d8` + `apksigner` によるコンパイル・DEX 化・Zipalign・v3 署名・インストールを端末単体で完結できます（ツールチェーン `minharness-dev-sdk-arm64.tar.gz` 同梱）。
  - 自己完結した `compileOnly` 版 `lib/xposed-api-82.jar`、`template="lsposed"` ひな形（`assets/xposed_init`、`HookEntry.java`、`res/values/arrays.xml` `xposedscope`、Manifest メタデータ）、およびパッケージ情報・Top Activity ビュー階層・Zygisk LSPosed ログを取得する読み取り専用 `dev_inspect_app` を搭載しています。
- **標準 MCP サーバー（`POST /mcp` & `stdio`）& Root 電力・サーマル・FPS フォレンジック**:
  - JSON-RPC 2.0 準拠の MCP サーバー（`protocolVersion: "2024-11-05"`）を Bearer 認証付き HTTP Streamable（`POST /mcp`）および `minharness mcp`（`stdio`）で提供し、`mh-policy` で保護された 14 種類のツール（`android_install_apk`・`android_logcat`・`android_kvm`・`android_pilot` 含む）と 5 種類の読み取り専用リソースを外部 AI クライアントに公開します。
  - 読み取り専用の `forensics`（`minharness forensics`）により、バッテリー電圧/電流/消費電力（W）、CPU/GPU 周波数、カーネル `/sys/class/wakeup/*` および `batterystats` のウェイクアップ要因/アラーム、`gfxinfo`/リフレッシュレート、`thermalservice` の CPU サーマルスロットリングを解析します。
- **マルチ AI プロトコル・カスタム待ち受けポート・履歴整合性保護（`mh-model`）**:
  - **OpenAI Codex**（`/v1/responses` および `~/.codex/auth.json` を用いる `codex_oauth` 自動更新）、**Anthropic Claude**（`/v1/messages`、Extended Thinking、プロンプトキャッシュ）、**Google Gemini**（`generateContent` / SSE 思考バジェット・ビジョン）、**DeepSeek / OpenAI Chat / OpenRouter / Ollama・カスタムリレー**に対応し、`sanitize_tool_call_history` と同一バッチ `tool_result` の原子的補完により中断後も安全に継続できます。
  - CLI（`--port`）、環境変数（`MH_BIND`/`MH_PORT`）、Android アプリ、`ksu-module/service.sh` から待ち受け IP とポート（`1024–65535`）を柔軟に設定できます。
- **自己育成型 Skill システム（`mh-core` Skill ワークショップ）& スマート HITL 承認（`mh-policy`）**:
  - 標準的な `SKILL.md` + `meta.json` + 不変バージョン履歴（ロールバック対応）により、実行履歴からの蒸留、一言 AI 生成、練習モードのフィードバック進化（`Lv.1`–`Lv.4`）、プロンプトインジェクション静的監査を実現します。
  - クォート対応の静的シェル解析器により読み取り専用（`Low`）と変更/Root コマンド（`High`/`Critical`）を識別し、Android アプリ・Web UI・自動透過フローティングカプセル上で折りたたみ可能なコマンドプレビューを表示します。
- **オールインワン ネイティブ Android APK（`MinHarness.apk`）+ Android 16+ Live Updates**:
  - 16 KB ページアラインメント対応の軽量化 ARM64 Rust デーモン（`libminharness.so`）を内蔵し Android 17（`API 37`）をターゲットとして KernelSU グローバルマウント名前空間（`su -M`）での自動起動・更新再起動に対応。ライト/ダークチャット UI、Android 16+（`API 36–37`）Live Updates チップ（`LiveUpdateNotifier`）、フローティングオーバーレイ、AI ファースト LSPilot/KVM シート、Web コンソールを備えています。

## アーキテクチャ

- **`crates/mh-android`**: デュアルトランスポート Android バックエンド（`adb` / `local`、`DisplayTarget` パラメータ化）、常駐 `DeviceBridge` RPC クライアント（VirtualDisplay・マルチディスプレイ UiAutomation・Set-of-Mark `som.rs`・カレンダー/連絡先/PDF 連携含む）、`quick-xml` UI ツリープルーナー、純 Rust DEX/ARSC & サンドボックス化 `local_docs` 解析器、`LSPilot`（`pilot`）、`L3 物理 AI KVM`（`kvm`）、端末内ビルダー（`dev`）、Root/KSU・フォレンジックプローブ、`AsyncFd` ハードウェアキルスイッチ。
- **`crates/mh-policy`**: 3 段階安全モード（`observe_only` / `safe_gui` / `full_auto`）、4 段階リスク分類（`low` / `medium` / `high` / `critical`）、クォート対応読み取り専用シェル & 制御下 SSH 解析、SSRF 検証、機密アプリ遮断・PII マスク、バイパス防止・Skill/Memory/Scheduler 永続化監査、個人データ・機密 UI/パッケージ保護、HITL ゲート。
- **`crates/mh-model`**: マルチプロトコル AI エンジン（純 `rustls`、OpenSSL 不要）— `openai_chat`、`openai_responses`、`codex_oauth`、`anthropic`、`gemini` 対応、SSE ストリーミング、ビジョン、`sanitize_tool_call_history`、指数バックオフ再試行、リモートモデル一覧取得。
- **`crates/mh-core`**: マルチターン Agent Loop（`agent/dispatch/` 分割、`agent/router.rs` 高速/低速ルーティング、`HarnessProfile` 削減、`ObserveMode`、実行中ステアリング、`DeviceResourceLocks`、`SpillStore`、キャッシュ安全圧縮 `compaction.rs`、SQLite + FTS5 `MemoryStore`、`web_tools`、`JobManager`、`delegate_subagent`、グループ化 `McpClientStore`、公開鍵専用 `SshHostStore`、VirtualDisplay 自動ルーティング、LSPilot/KVM/個人データ/スケジューラツール、`tool_result` 原子的復旧）、`SkillStore` & `SkillCultivator`、ループ検知、`ApprovalBroker`（セッション単位承認含む）、アトミック JSONL `TrajectoryStore`（`checkpoints.jsonl`・`fork_session` 対応）。
- **`crates/mh-scheduler`**: SQLite 永続化 5 フィールド Cron スケジューラ（`cron.rs`）、ゼロトークン・ローカルセンチネル評価器（`sentinel.rs`）、Linux `timerfd` / `NETLINK_KOBJECT_UEVENT` 監視（`wakeup.rs`）。
- **`crates/mh-daemon`**: 単一バイナリ CLI + Bearer 認証・`validate_server_bind` 付き Axum HTTP/SSE/WebSocket デーモン、標準 JSON-RPC 2.0 MCP サーバー（14 ツール / 5 リソース、HTTP `/mcp` & `stdio`）、リモートチャネルゲートウェイ（`channels/` — Telegram / Feishu / Matrix / Webhook）、同時実行タスク/ステアリング/スケジューラ/センチネル/Memory/Jobs/Fork/Compact/リモートホスト・チャネル REST API、`scheduler_runner`、組み込み Web UI。
- **`android-app/`**：純 Android SDK ビルド（Gradle/Maven 不要）ネイティブアプリ + `DeviceBridge` + `PersonalDataBridge` + `ShareIntentRouter` + `QuickAskTileService` + `MinHarnessNotificationListener` + `SentinelMonitor` + `SchedulerTickReceiver` + `SchedulerSheet` + `ModelRoutingSheet` + `RemoteHostsSheet` + `ChannelsSheet` + `ComposerController` + `AttachmentHelper` + `AssistantTurnView` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService`（Todo 進捗、`options` チップ、同一スコープ許可、`action_cards`）+ Android 16+ `LiveUpdateNotifier`。

## クイックスタート

### 方法 1: Android APK を直接インストール（Root 端末推奨）

1. [Releases](https://github.com/givsk983/MinHarness/releases) から `MinHarness.apk` をダウンロードして Root 化された Android 端末にインストールし、KernelSU / Magisk / APatch でスーパーユーザー（Root）権限を付与します。
2. （任意・端末内 APK / LSPosed モジュールビルド用）[Releases](https://github.com/givsk983/MinHarness/releases) から `minharness-dev-sdk-arm64.tar.gz` を取得して `/data/local/tmp/mh-sdk/` に展開するか、**設定 → MCP & LSPosed SDK** からインポートします。
3. **メニュー → 設定 → AI プロバイダー管理** でモデルを設定後、**バックグラウンド仮想ディスプレイ** や **電力・FPS フォレンジック** をいつでも利用できます。

### 方法 2: Mac / Linux から ADB 経由で実行

```bash
# 環境変数（または minharness.toml）で任意のプロバイダーを設定
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. メイン画面を邪魔せずバックグラウンド VirtualDisplay 上で GUI タスクを実行（--profile gui_minimal でトークン節約も可能）
cargo run -- --transport adb run --virtual-display --profile gui_minimal "設定を開いてストレージ使用量を確認して"

# 2. リアルタイム消費電力・カーネルウェイクアップ要因・FPS・サーマルスロットリングを解析
cargo run -- --transport adb forensics --focus all --sample-secs 3

# 3. Root 端末を標準 MCP サーバーとして公開（stdio または HTTP POST /mcp）
cargo run -- --transport adb mcp
cargo run -- --transport adb serve --bind 127.0.0.1:18080 --port 18080

# 4. AI プロバイダー・Skill・永続メモリ・外部 MCP クライアント・SSH ホスト・セッション分岐/圧縮を管理
cargo run -- providers list
cargo run -- skills cultivate --goal "毎朝未読メッセージを確認してタスクをまとめる"
cargo run -- memory list
cargo run -- mcp-clients list
cargo run -- ssh-hosts list
cargo run -- sessions fork <session_id> --step 2
cargo run -- sessions compact <session_id>
```

### ソースから Android APK と端末内ビルド SDK をビルド

```bash
./scripts/build-apk.sh --rebuild-rust
# 出力: dist/MinHarness.apk

./scripts/build-dev-sdk.sh
# 出力: dist/minharness-dev-sdk-arm64.tar.gz（lib/xposed-api-82.jar 同梱）
```

## ハードウェアキルスイッチ

Root 端末でローカル実行（`--transport local`）している際、**1.5 秒以内に音量ダウンボタンを 3 回連続で押す**と実行中のエージェントループを即座に強制停止し、保持中の USB HID KVM キーもすべて緊急解放します。
