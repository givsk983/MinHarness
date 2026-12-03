<div align="center">

# MinHarness

Root 化された Android（Android 11–16 / KernelSU）向けの軽量 Rust 製 AI GUI & Root/KernelSU 自動化ハーネスです。DeepSeek Harness（`dsh`）に着想を得て設計されています。

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--16%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

[English](README.md) &nbsp;·&nbsp; [简体中文](README.zh-CN.md) &nbsp;·&nbsp; [한국어](README.ko.md) &nbsp;·&nbsp; **日本語**

</div>

## 主な特徴

- **シナリオ別プロファイル・ディスク溢写・KV キャッシュ安全チェックポイント圧縮**:
  - 5 つのシナリオプロファイル（`full`、`gui_minimal`、`lspilot`、`kvm`、`dev`）によりツールスキーマとプロンプトを動的に削減します（`gui_minimal` では実機ベンチマークで初回 Prompt Token を約 58% 削減）。
  - 巨大なシステム/フォレンジック/リバース解析出力を自動でセッションディスク（`spills/spill_*.txt`）へ退避し、`read_spilled_output` で行スライス・キーワード検索が可能。さらにステップ毎の `checkpoints.jsonl` により KV Prefix Cache を壊さない `/compact` 圧縮と `sessions fork` 分岐に対応します。
- **永続デバイス/アプリ記憶（「スマホメモ帳」）& インタラクティブ UX**:
  - 原子的 `MemoryStore`（`memory_save` / `memory_search` / `memory_delete`、CLI `memory`、`/api/memories`）が `messages[0]` を不変のまま保ちつつターン前置きへ関連記憶を注入し、`mh_policy::audit_persisted_text` で危険な指示の混入を遮断します。
  - リアルタイム `update_todo` チェックリスト（Android アプリ & Android 16 Live Updates 進捗連動）、`ask_user(options)` クイック返信チップ、同一スコープのセッション内自動許可（`allow_session_scope`）、`done(action_cards)` フォローアップボタンを搭載しています。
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
  - JSON-RPC 2.0 準拠の MCP サーバー（`protocolVersion: "2024-11-05"`）を Bearer 認証付き HTTP Streamable（`POST /mcp`）および `minharness mcp`（`stdio`）で提供し、`mh-policy` で保護された 12 種類のツール（`android_kvm`・`android_pilot` 追加）と 4 種類の読み取り専用リソースを外部 AI クライアントに公開します。
  - 読み取り専用の `forensics`（`minharness forensics`）により、バッテリー電圧/電流/消費電力（W）、CPU/GPU 周波数、カーネル `/sys/class/wakeup/*` および `batterystats` のウェイクアップ要因/アラーム、`gfxinfo`/リフレッシュレート、`thermalservice` の CPU サーマルスロットリングを解析します。
- **マルチ AI プロトコル・カスタム待ち受けポート・履歴整合性保護（`mh-model`）**:
  - **OpenAI Codex**（`/v1/responses` および `~/.codex/auth.json` を用いる `codex_oauth` 自動更新）、**Anthropic Claude**（`/v1/messages`、Extended Thinking、プロンプトキャッシュ）、**Google Gemini**（`generateContent` / SSE 思考バジェット・ビジョン）、**DeepSeek / OpenAI Chat / OpenRouter / Ollama・カスタムリレー**に対応し、`sanitize_tool_call_history` と同一バッチ `tool_result` の原子的補完により中断後も安全に継続できます。
  - CLI（`--port`）、環境変数（`MH_BIND`/`MH_PORT`）、Android アプリ、`ksu-module/service.sh` から待ち受け IP とポート（`1024–65535`）を柔軟に設定できます。
- **自己育成型 Skill システム（`mh-core` Skill ワークショップ）& スマート HITL 承認（`mh-policy`）**:
  - 標準的な `SKILL.md` + `meta.json` + 不変バージョン履歴（ロールバック対応）により、実行履歴からの蒸留、一言 AI 生成、練習モードのフィードバック進化（`Lv.1`–`Lv.4`）、プロンプトインジェクション静的監査を実現します。
  - クォート対応の静的シェル解析器により読み取り専用（`Low`）と変更/Root コマンド（`High`/`Critical`）を識別し、Android アプリ・Web UI・自動透過フローティングカプセル上で折りたたみ可能なコマンドプレビューを表示します。
- **オールインワン ネイティブ Android APK（`MinHarness.apk`）+ Android 16 Live Updates**:
  - 軽量化された ARM64 Rust デーモン（`libminharness.so`）を内蔵し KernelSU グローバルマウント名前空間（`su -M`）での自動起動・更新再起動に対応。ライト/ダークチャット UI、Android 16（`API 36`）Live Updates チップ（`LiveUpdateNotifier`）、フローティングオーバーレイ、AI ファースト LSPilot/KVM シート、Web コンソールを備えています。

## アーキテクチャ

- **`crates/mh-android`**: デュアルトランスポート Android バックエンド（`adb` / `local`）、常駐 `DeviceBridge` RPC クライアント（VirtualDisplay・マルチディスプレイ UiAutomation 含む）、`quick-xml` UI ツリープルーナー、純 Rust DEX/ARSC 解析器（`dex_analyzer.rs`）、`LSPilot`（`pilot.rs`）、`L3 物理 AI KVM`（`usb_kvm.rs`）、端末内ビルダー（`dev_builder.rs`）、Root/KSU・フォレンジックプローブ、`AsyncFd` ハードウェアキルスイッチ。
- **`crates/mh-policy`**: 3 段階安全モード（`observe_only` / `safe_gui` / `full_auto`）、4 段階リスク分類（`low` / `medium` / `high` / `critical`）、クォート対応読み取り専用シェル解析、バイパス防止・Skill/Memory 永続化監査、機密 UI/パッケージ保護（LSPilot・KVM・外部 MCP 含む）、HITL ゲート。
- **`crates/mh-model`**: マルチプロトコル AI エンジン（純 `rustls`、OpenSSL 不要）— `openai_chat`、`openai_responses`、`codex_oauth`、`anthropic`、`gemini` 対応、SSE ストリーミング、ビジョン、`sanitize_tool_call_history`、指数バックオフ再試行、リモートモデル一覧取得。
- **`crates/mh-core`**: マルチターン Agent Loop（`HarnessProfile` 削減、`SpillStore` ディスク退避、キャッシュ安全圧縮 `compaction.rs`、`MemoryStore`、`JobManager`、`delegate_subagent`、`McpClientStore`、VirtualDisplay 自動ルーティング、LSPilot/KVM ツール、`tool_result` 原子的復旧）、`SkillStore` & `SkillCultivator`、ループ検知、`ApprovalBroker`（セッション単位承認含む）、アトミック JSONL `TrajectoryStore`（`checkpoints.jsonl`・`fork_session` 対応）。
- **`crates/mh-daemon`**: 単一バイナリ CLI + Bearer 認証・`validate_server_bind` 付き Axum HTTP/SSE/WebSocket デーモン、標準 JSON-RPC 2.0 MCP サーバー（12 ツール、HTTP `/mcp` & `stdio`）、Memory/Jobs/Fork/Compact/外部 MCP REST API、組み込み Web UI（LSPilot・KVM・メモリ・MCP モーダル含む）。
- **`android-app/`**：純 Android SDK ビルド（Gradle/Maven 不要）ネイティブアプリ + `DeviceBridge` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService`（Todo 進捗、`options` チップ、同一スコープ許可、`action_cards`）+ Android 16 `LiveUpdateNotifier`。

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

# 4. AI プロバイダー・Skill・永続メモリ・外部 MCP クライアント・セッション分岐/圧縮を管理
cargo run -- providers list
cargo run -- skills cultivate --goal "毎朝未読メッセージを確認してタスクをまとめる"
cargo run -- memory list
cargo run -- mcp-clients list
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
