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

- **マルチ AI プロトコル対応 & ワンタップモデル切替（`mh-model`）**:
  - **OpenAI Codex（Responses API `/v1/responses`）**: `gpt-5.3-codex`、`gpt-5.2-codex`、`gpt-5.1-codex`、`codex-mini-latest`、`gpt-5` をネイティブサポート（SSE ストリーミング・推論サマリー対応）。
  - **Codex CLI / ChatGPT OAuth（`codex_oauth`）**: `~/.codex/auth.json`（Mac/Linux/Termux で自動検出、または Web UI / Android アプリから貼り付けインポート）を使って `chatgpt.com/backend-api/codex/responses` に直接接続し、JWT の `chatgpt_account_id` 自動抽出および OAuth `refresh_token` の自動更新に対応。
  - **Anthropic Claude（`/v1/messages`）**: ネイティブ Tool Use、Extended Thinking バジェット、Base64 ビジョン、プロンプトキャッシュ計測に対応。
  - **Google Gemini ネイティブ（`generateContent` / `streamGenerateContent?alt=sse`）**: ネイティブ `functionDeclarations` とスキーマ正規化、Thinking バジェット、インライン画面スクリーンショットに対応。
  - **DeepSeek / OpenAI Chat / OpenRouter / Ollama・カスタムリレー**: OpenAI 互換プロトコルに完全対応。ローカルのキー不要 Ollama / LM Studio やオンラインモデル一覧取得（`/api/providers/:id/models`）もサポート。
  - CLI・Web UI・Android アプリのいずれからでも、会話の途中を含めいつでもシームレスにプロバイダーとモデルを切り替え可能です。
- **自己育成型 Skill システム（`mh-core` Skill ワークショップ）**:
  - 標準的な `SKILL.md`（YAML Frontmatter + Markdown SOP）+ `meta.json` + 不変バージョン履歴（`history/vN.md`、ロールバック対応）で構成。
  - **4 つの Skill 育成方法**:
    1. **実行履歴からの蒸留**: 実際に完了したスマホ操作の軌跡をワンタップで再利用可能な Skill に変換、または既存 Skill に新たな注意点・ノウハウを追記。
    2. **一言 AI ブートストラップ**: やりたい作業を一言で伝えるだけで、現在の AI モデルが構造化された v1 `SKILL.md` を自動生成。
    3. **練習モード & フィードバック進化**: 練習モードで実行しながら現場の知見（`record_skill_lesson`）を蓄積し、ユーザーからの改善指示を取り込んで `v1 -> v2 -> v3` へ進化。
    4. **手動編集 & `SKILL.md` インポート/エクスポート**: フル編集と標準フォーマットでの持ち運びに対応。
  - **XP・熟練度システム**: 実行回数・成功率・経験値（`Lv.1` → `Lv.2` → `Lv.3` → `Lv.4`）を自動追跡。Prefix-Cache フレンドリーな段階的開示と `mh-policy` によるプロンプトインジェクション静的監査を備えています。
- **分かりやすい HITL シェル承認 & 読み取り専用静的解析（`mh-policy` + UI）**:
  - `shell` ツール呼び出し時に平易な操作目的（`purpose`）を付与。クォートを認識する静的解析器により、純粋な読み取り専用調査（`Low`）・変更の可能性があるコマンド（`High`）・Root 権限コマンド（`High` / `Critical`）を的確に分類します。
  - Android アプリ・フローティングオーバーレイ・Web UI のすべてで、色分けされたリスクバッジ、人間向けの要約説明、折りたたみ式コマンドプレビュー（タップで全文確認）を表示し、承認/キャンセルボタンが画面外に押し出されないように設計されています。
- **オールインワン ネイティブ Android APK（`MinHarness.apk`）**:
  - 軽量化された ARM64 Rust デーモン（`libminharness.so`）を単一 APK に同梱。APK の上書きアップデート時は旧デーモンを自動検出してシームレスに再起動します。
  - 会話型チャット UI（ライト/ダークテーマ、Markdown 描画、マルチターン継続、リアルタイム思考プレビュー）、上部モデル切替ピル、下部 Skill クイック選択、操作時に自動透過するフローティングカプセル、インライン HITL 承認カードを搭載。
- **常駐 DEX 高速ブリッジ（`DeviceBridge`）& 拡張 Root / KernelSU パワーユーザーツール**:
  - 常駐 `UiAutomation`・圧縮 JPEG キャプチャ・`IClipboard`（元のクリップボード自動復元）を提供し、制限された ROM では Shell チャネルへ透過的にフォールバック。
  - 承認不要の読み取り専用 `probe_system` でバッテリー燃料計の実寿命、CPU 周波数テーブル、WALT スケジューラ、`cpu_boost`、`msm_performance`、Adreno KGSL 電力レベル、I/O スケジューラ、サーマルポリシー、KernelSU 環境を一括取得。純 Rust 製の KSU モジュール ZIP パッケージ生成や SHA-256 検証付き GitHub Release ダウンロードにも対応します。

## アーキテクチャ

- **`crates/mh-android`**: デュアルトランスポート Android バックエンド（`adb` / `local`）、常駐 `DeviceBridge` RPC クライアント、`quick-xml` 画面回転対応 UI ツリープルーナー、動的アプリ名解決、Root/KSU ツール、`AsyncFd` ハードウェアキルスイッチ。
- **`crates/mh-policy`**: 3 段階安全モード（`observe_only` / `safe_gui` / `full_auto`）、4 段階リスク分類（`low` / `medium` / `high` / `critical`）、クォート対応読み取り専用シェル解析、バイパス防止シェル/スクリプト・Skill 監査、機密 URI/要素/パッケージ保護、HITL ゲート。
- **`crates/mh-model`**: マルチプロトコル AI エンジン（純 `rustls`、OpenSSL 不要）。`openai_chat`、`openai_responses`、`codex_oauth`、`anthropic`、`gemini` に対応し、SSE ストリーミング、ビジョン、指数バックオフ再試行、Codex OAuth 更新、リモートモデル一覧取得を実装。
- **`crates/mh-core`**: マルチターン Agent Loop、`SkillStore` & `SkillCultivator`、コンテキスト圧縮、ループ/停滞検知、`ApprovalBroker`、アトミック JSONL `TrajectoryStore`。
- **`crates/mh-daemon`**: 単一バイナリ CLI + Bearer Token 認証付き Axum HTTP/SSE/WebSocket デーモン & 組み込み Web UI（AI プロバイダー管理・Skill ワークショップ搭載）。
- **`android-app/`**: 純 Android SDK ビルド（Gradle/Maven 不要）のネイティブアプリ + `FeatureSheets`（マルチ AI & Skill ワークショップ）+ `DeviceBridge` + `FloatingControlService`。

## クイックスタート

### 方法 1: Android APK を直接インストール（Root 端末推奨）

1. [Releases](https://github.com/givsk983/MinHarness/releases) から `MinHarness.apk` をダウンロードして Root 化された Android 端末にインストールし、KernelSU / Magisk / APatch でスーパーユーザー（Root）権限を付与します。
2. 上部のモデルピル、または **メニュー → 設定 → AI プロバイダー管理** から DeepSeek / OpenAI Codex / Codex OAuth（`auth.json`）/ Claude / Gemini / Ollama を設定し、ワンタップでモデルを切り替えます。
3. ドロワーまたは入力バーから **Skill ワークショップ** を開いて Skill を育成するか、タスク完了後に **再利用可能な Skill に蒸留** をタップします。

### 方法 2: Mac / Linux から ADB 経由で実行

```bash
# 環境変数（または minharness.toml）で任意のプロバイダーを設定
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. AI プロバイダー管理とモデル切替
cargo run -- providers list
cargo run -- providers import-codex              # ~/.codex/auth.json を自動インポート
cargo run -- providers use codex --model gpt-5.3-codex
cargo run -- --provider anthropic --model claude-sonnet-4-5 run "バッテリーの実寿命を確認"

# 2. Skill の管理・育成
cargo run -- skills list
cargo run -- skills cultivate --goal "毎朝未読メッセージを確認してタスクをまとめる"
cargo run -- skills cultivate --from-session <session_id> --feedback "起動広告は先にスキップする"
cargo run -- run "未読メッセージを整理して" --skill wechat-unread-digest

# 3. 認証付き Web UI を起動（AI プロバイダー管理 & Skill ワークショップ内蔵）
cargo run -- serve --bind 127.0.0.1:18080
```

### ソースから Android ARM64 バイナリ & APK をビルド

```bash
./scripts/build-apk.sh --rebuild-rust
# 出力: dist/MinHarness.apk
```

## ハードウェアキルスイッチ

Root 端末でローカル実行（`--transport local`）している際、**1.5 秒以内に音量ダウンボタンを 3 回連続で押す**と実行中のエージェントループを即座に強制停止できます。
