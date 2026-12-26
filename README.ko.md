<div align="center">

# MinHarness

[소스 버전 v0.5.4 · Android versionCode 9](docs/v0.5.4.md)

루팅된 Android(Android 11–17 / KernelSU)를 위한 경량 Rust 기반 AI GUI 및 Root/KernelSU 자동화 하네스입니다. DeepSeek Harness(`dsh`)에서 영감을 받아 설계되었습니다.

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--17%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

[English](README.md) &nbsp;·&nbsp; [简体中文](README.zh-CN.md) &nbsp;·&nbsp; **한국어** &nbsp;·&nbsp; [日本語](README.ja.md)

</div>

## 주요 기능

- **개인 비용·토큰·효율 대시보드(`AnalyticsSheet` / Web / CLI)**. 일별 추세, 캐시 절약액, P95 지연, 월 예산, `USD`/`CNY` 전환 및 커스텀 단가(`local_fallback` 호출은 `$0.00` 집계).
- **Skill 결정론적 스텝 매크로 및 LLM 자동 폴백**. 기록된 궤적에서 0 토큰으로 보안 감사된 GUI 매크로를 생성(`0` LLM 호출 완료, 요소 누락/정책 차단 시 LLM으로 즉시 폴백).
- **암호화 크로스 네트워크 페어링·순수 네이티브 QR·오프라인 로컬 LLM 폴백**. `tokio-rustls` HTTPS/WSS, SHA-256 루프백 인증서 피닝, LAN/Tailscale/WireGuard Origin 허용 목록, 일회용 `#pair=` + `HttpOnly; SameSite=Strict; Secure` 쿠키, 권한 분리 및 SSE/WS 즉시 해지, 무의존성 QR(`QrCodeRenderer.java` / `qr-render.js`), `local_fallback`(`offline_only`/`privacy_force_local` fail-closed) 및 외부 `llama-server`/`.gguf` 관리(`LocalLlmSheet.java`).
- **온디바이스 홈 화면 위젯 및 마이크로 도구 템플릿(`dev_builder/`)**. 무 Gradle `widget`(`AppWidgetProvider`) 및 `micro_tool` 템플릿 지원.

- **이종 고속/저속 모델 라우팅(`planner_model` / `executor_model` / `vision_model`) & Set-of-Mark(SoM)**:
  - 경량 라우팅 상태 머신(`agent/router.rs`)이 초기 계획·복구는 `planner_model`, 일반 GUI 실행은 저지연 `executor_model`, 시각·폴백 단계는 `vision_model`로 자동 분배하며 `messages[0]` 불변 KV Prefix Cache 보호와 미설정 시 단일 모델 투명 폴백을 유지합니다(`ModelRoutingSheet`).
  - 네이티브 `DeviceBridge.screenshot_som`(`som.rs`)이 고대비 `[1] [2] ...` 번호 박스를 스크린샷에 직접 그려 `inspect_visual` 및 자동 시각 폴백에 전달하며, `tap_element` 기반 라벨 없는 아이콘 정밀 탭과 `privacy_blocked_packages` 차단을 엄격히 준수합니다.
- **모바일 ↔ 데스크톱/NAS 양방향 협업(MCP Fleet + 공개키 제어 SSH + 강화된 `/mcp`)**:
  - 외부 MCP Fleet(`mcp_client.rs`)에 `desktop`/`nas`/`server` 그룹화, 태그, 와일드카드 `tool_allowlist`, 120초 TTL 캐시, 병렬 `probe_fleet`를 추가했습니다.
  - 공개키 전용 SSH(`ssh_hosts.rs` + `RemoteHostsSheet`)는 `ssh_list_hosts`/`ssh_exec`(`BatchMode=yes`, `SpillStore` 연동, 비밀번호 인증 금지)를 제공하며 `mh-policy` `shell_audit` 및 HITL 승인 게이트로 보호됩니다.
  - 인바운드 MCP 서버(`/mcp` & `stdio`)가 `14`개 보호 도구(`android_install_apk`, `android_logcat`, `android_observe(som)`, `android_action(display_id)` 포함)와 `5`개 읽기 전용 리소스(`minharness://remote/hosts` 추가)로 확장되었습니다.
- **원격 메시징 채널(`Telegram` / `Feishu` / `Matrix` / `Webhook`)**:
  - 공인 IP 없이 동작하는 게이트웨이(`channels/` + `ChannelsSheet`)가 **Telegram Bot**(`getUpdates` + `InlineKeyboard`), **Feishu / Lark**(공식 `tokio-tungstenite` WS `pbbp2` + 대화형 카드), **Matrix**(`/sync` 롱 폴링), **Webhook**(Bearer + HMAC-SHA256 재전송 방지 검증 및 SSRF 차단 콜백)을 지원합니다.
  - `allowed_chat_ids`/`allowed_user_ids` 기본 거부 화이트리스트, `/new`/`/stop`/`/status`/`/approve`/`/reject`, 실행 중 `steer` 개입, 스크린샷/승인/결과 회신 및 Cron·로컬 센티넬 능동 보고를 제공합니다.

- **지연 화면 캡처 `assistant` 프로필 · 실행 중 스티어링 · 듀얼 화면 동시 실행**:
  - 6가지 시나리오 프로필(`full`, `assistant`, `gui_minimal`, `lspilot`, `kvm`, `dev`)과 `observe_mode`(`auto | always | lazy`), 온디맨드 `observe_screen`으로 순수 질의응답·웹 검색·메모리·개인 데이터 조회 시 초기 화면 캡처를 생략해 즉시 응답과 토큰 대폭 절감을 달성합니다.
  - 실행 중 실시간 개입(`POST /api/tasks/:session_id/steer`, `HarnessEvent::UserSteered`)으로 채팅 입력창, 플로팅 오버레이, Web UI에서 작업을 강제 종료하지 않고 즉시 경로를 수정할 수 있습니다.
  - 매개변수화된 `DisplayTarget::{Main, Virtual(u32)}`와 4계통 세분화 잠금(`main_display_lock`, `virtual_display_lock`, `clipboard_lock`, `kvm_lock`)으로 **메인 화면 GUI + 백그라운드 VirtualDisplay GUI + 다중 채팅/웹/메모리/MCP 세션**을 동시 실행하며 동일 패키지 화면 충돌도 방지합니다.
- **SQLite + FTS5 세컨드 브레인 메모리(`MemoryStore`) & 프리픽스 캐시 안전 압축**:
  - WAL 모드 `memory.db`(기존 `memories.json` 자동 원자적 마이그레이션)로 업그레이드하여 한영 혼합 FTS5 검색(`unicode61` + CJK n-gram), `hit_count` 및 지수 시간 감쇠 랭킹, `maintain` 정리, LLM 기반 `memory_consolidate`를 지원하며 `messages[0]` 불변과 `mh_policy::audit_persisted_text` 감사를 유지합니다.
  - 대용량 시스템·포렌식·리버스 분석 출력을 세션 디스크(`spills/spill_*.txt`)로 자동 오프로드하여 `read_spilled_output`으로 행 단위/키워드 검색을 지원하며, 스텝별 `checkpoints.jsonl`로 KV Prefix Cache를 깨지 않는 `/compact` 압축 및 `sessions fork` 분기를 제공합니다.
- **네이티브 웹 검색/조회 · 프라이버시 가드레일 · 샌드박스 개인 데이터 도구**:
  - 내장 `web_fetch`(HTML 정제 및 `SpillStore` 연동)와 `web_search`(Tavily / Brave / SearXNG / 키 없는 DuckDuckGo 폴백)를 제공하며 `mh-policy` 계층에서 루프백·사설 IP·DNS·리다이렉트 SSRF를 엄격히 차단합니다.
  - `privacy_blocked_packages`(비밀번호 관리자·2FA·은행 앱)에 대해 UI 트리·스크린샷 업로드 및 알림 센티넬 전달을 차단하며, API 키·Bearer 토큰·SMS 인증번호·카드/신분증 번호를 전송 전 마스킹하는 `redact_pii_before_llm` 옵션을 제공합니다.
  - 읽기 전용 구조화 개인 데이터 도구: `calendar_list_events`(반복 일정 전개), 키워드 전용 `contacts_search`, `local_docs_search` / `local_docs_read`(순수 Rust `.docx`/`.xlsx`/`.epub` 파싱, 네이티브 `PdfRenderer` PDF 렌더링, 경로 허용 목록 샌드박스).
- **영구 스케줄러 & 제로 토큰 로컬 센티넬(`mh-scheduler`)**:
  - SQLite 기반 5필드 Cron 스케줄러(Linux `timerfd` `CLOCK_BOOTTIME_ALARM` Deep Doze 웨이크업 + Android `AlarmManager` 폴백)와 4종 제로 토큰 로컬 센티넬(자기 루프·프라이버시 앱 차단 포함 **알림**, **배터리/온도**, **USB uevent**, **Wi-Fi SSID**)을 지원하며 쿨다운·방해 금지 시간·일일 횟수·토큰 예산 가드레일 아래 백그라운드 `VirtualDisplay`에서 자율 실행합니다(`scheduler_*` 도구 + `SchedulerSheet`).
- **멀티모달 첨부 · OS 수준 제로 프릭션 진입점 · 플로팅 음성/화면 질문**:
  - 하단 바를 `+`(**카메라 / 사진 / 파일**), 안전 모드, 사고 깊이로 단순화했습니다. 이미지는 멀티모달 입력(기본 모델 미지원 시 `vision_model` 자동 폴백), 대용량 텍스트는 `SpillStore`로 오프로드됩니다.
  - 시스템 진입점: `ACTION_SEND` / `ACTION_SEND_MULTIPLE` 및 `ACTION_PROCESS_TEXT`(`ShareIntentRouter`), 빠른 설정 타일 `QuickAskTileService`, 길게 눌러 음성 입력(`SpeechRecognizer`)과 원탭 "현재 화면 질문"을 지원하는 업그레이드된 플로팅 캡슐/다이내믹 아일랜드를 제공합니다.
  - 실시간 `update_todo` 체크리스트(Android 16+ Live Updates 진행률 동기화), `ask_user(options)` 빠른 응답 칩, 세션 범위 동일 작업 자동 승인(`allow_session_scope`), `done(action_cards)` 후속 작업 카드를 지원합니다.
- **백그라운드 비동기 작업 · 서브에이전트 위임 · 외부 MCP 클라이언트 클러스터**:
  - 비동기 `JobManager`(`job_start` / `job_status` / `job_cancel`, `/api/jobs`), 깊이 제한이 적용된 `delegate_subagent`(`profile`, `subagent_model`, `virtual_display` 지정 가능), 외부 HTTP/SSE JSON-RPC 2.0 `McpClientStore`(`mcp_list_tools` / `mcp_call_tool`, CLI `mcp-clients`, `/api/mcp/clients`)를 제공합니다.
- **LSPilot · Root AI 리버스 분석 및 동적 Hook 코파일럿**:
  - 순수 Rust 오프라인 APK/DEX/ARSC 정적 분석기(`dex_analyzer.rs`: Manifest, 멀티 DEX `classes*.dex`, `const-string` 상호 참조, 클래스/메서드 검색, Dalvik 역어셈블, ARSC 리소스)와 AI 코파일럿(`pilot_status` 사전 점검, 스코프 안내, 로그 해석)을 내장했습니다.
  - 재컴파일 없는 선언적 JSON Hook 규칙(`trace`, `replace_return`, `modify_args`, `nop` — 핫 리로드 및 규칙별 로그 할당량)과 온디바이스 단일 DEX `InMemoryDexClassLoader` Java 스크립트(`ecj` + `d8` 빌드, 난독화된 LSPosed까지 지원하는 `PilotBridge` & `PilotShimDex`)를 `mh-policy` 민감 앱 가드레일 아래 안전하게 실행합니다.
- **L3 물리 AI KVM (`카메라 비전 · USB-C HID · ISO 가상 드라이브`)**:
  - USB ConfigFS(`usb_kvm.rs`)와 `CameraCaptureHelper`를 결합해 루팅된 스마트폰을 대역 외 물리 AI KVM으로 전환합니다. 후면/전면 카메라로 외부 PC/BIOS 화면을 포착하고 물리 HID 키보드/마우스(`rel`/`abs`/타이핑/jiggle)를 입력하며 `f_mass_storage`로 부팅 가능한 ISO/IMG를 마운트하고 안전한 UDC 복구 검증까지 수행합니다.
- **백그라운드 헤드리스 `VirtualDisplay` 실행 (`DeviceBridge` + Agent)**:
  - 격리된 백그라운드 `VirtualDisplay`(`DisplayManager` + `ImageReader` RGBA 프레임 캡처 + 멀티 디스플레이 `UiAutomation` + `input -d <id>` + `am start --display <id>`)에서 GUI 자동화를 보이지 않게 실행하여 사용자의 메인 물리 화면(`display 0`)을 방해하지 않습니다.
  - CLI(`--virtual-display`), Web UI, Android 앱 설정 허브(실시간 가상 화면 미리보기 포함), MCP 도구에서 손쉽게 전환할 수 있으며 작업 종료 시 자동으로 디스플레이 `0`을 복원합니다.
- **온디바이스 네이티브 Android 앱 & `LSPosed` 모듈 팩토리 (무 Gradle)**:
  - Android ART 환경에서 직접 `aapt2` + `ecj` + `d8` + `apksigner`로 독립형 APK 및 **LSPosed / Xposed 모듈**을 컴파일·DEX 변환·v3 서명·설치합니다(`minharness-dev-sdk-arm64.tar.gz` 제공).
  - 자체 포함된 `compileOnly` `lib/xposed-api-82.jar`, `template="lsposed"` 스캐폴딩(`assets/xposed_init`, `HookEntry.java`, `res/values/arrays.xml` `xposedscope`, Manifest 메타데이터), 그리고 패키지 메타데이터·Top Activity 뷰 계층·Zygisk LSPosed 모듈 로그를 조회하는 읽기 전용 `dev_inspect_app`을 포함합니다.
- **표준 MCP 서버 (`POST /mcp` & `stdio`) 및 Root 전력·열 제어·FPS 포렌식**:
  - JSON-RPC 2.0 표준 MCP 서버(`protocolVersion: "2024-11-05"`)를 인증된 HTTP Streamable(`POST /mcp`)과 `minharness mcp`(`stdio`)로 제공하며, `mh-policy`가 보호하는 14개 도구(`android_install_apk`, `android_logcat`, `android_kvm`, `android_pilot` 포함)와 5개 읽기 전용 리소스를 외부 AI 클라이언트에 노출합니다.
  - 읽기 전용 `forensics`(`minharness forensics`)로 실시간 배터리 전압/전류/소비전력(W), CPU/GPU 주파수, 커널 `/sys/class/wakeup/*` 및 `batterystats` 웨이크락/알람, `gfxinfo`/화면 주사율, `thermalservice` CPU 스로틀링 상태를 진단합니다.
- **멀티 AI 프로토콜 · 커스텀 데몬 포트 · 도구 호출 안정성 (`mh-model`)**:
  - **OpenAI Codex**(`/v1/responses` 및 `~/.codex/auth.json` 기반 `codex_oauth` 자동 갱신), **Anthropic Claude**(`/v1/messages`, Extended Thinking, 프롬프트 캐시), **Google Gemini**(`generateContent` / SSE 사고 예산 및 비전), **DeepSeek / OpenAI Chat / OpenRouter / Ollama 및 커스텀 프록시**를 지원하며, `sanitize_tool_call_history`와 동일 배치 `tool_result` 원자적 복구로 다중 턴 중단 시에도 안정적으로 이어집니다.
  - CLI(`--port`), 환경 변수(`MH_BIND`/`MH_PORT`), Android 앱, `ksu-module/service.sh`에서 데몬 수신 IP와 포트(`1024–65535`)를 자유롭게 지정할 수 있습니다.
- **자가 육성 Skill 시스템 (`mh-core` Skill 워크숍) & 스마트 HITL 안전장치 (`mh-policy`)**:
  - 표준 `SKILL.md` + `meta.json` + 불변 버전 이력(롤백 지원) 구조로 실행 궤적 추출, 한 문장 AI 생성, 연습 모드 피드백 진화(`Lv.1`–`Lv.4`) 및 프롬프트 인젝션 정적 감사를 지원합니다.
  - 인용문을 인식하는 정적 셸 분석기로 읽기 전용(`Low`)과 변경/Root 명령(`High`/`Critical`)을 구분하며, Android 앱·Web UI·터치 투과 플로팅 오버레이에서 접이식 명령 미리보기를 제공합니다.
- **올인원 네이티브 Android APK (`MinHarness.apk`) + Android 16+ Live Updates**:
  - 16 KB 페이지 정렬이 적용된 경량 ARM64 Rust 데몬(`libminharness.so`)을 내장하고 Android 17(`API 37`)을 타겟팅하며 KernelSU 전역 마운트 네임스페이스(`su -M`) 실행 및 업그레이드 자동 재시작을 지원합니다. 라이트/다크 채팅 UI, Android 16+(`API 36–37`) 상태 표시줄 Live Updates 칩(`LiveUpdateNotifier`), 플로팅 오버레이, AI 우선 LSPilot/KVM 시트, Web 콘솔을 제공합니다.

## 아키텍처

- **`crates/mh-android`**: 듀얼 전송 Android 백엔드(`adb` / `local`, 매개변수화된 `DisplayTarget`), 상주 `DeviceBridge` RPC 클라이언트(VirtualDisplay·멀티 디스플레이 UiAutomation·Set-of-Mark `som.rs`·캘린더/연락처/PDF 브리지 포함), `quick-xml` UI 트리 프루너, 순수 Rust DEX/ARSC 및 샌드박스 `local_docs` 분석기, `LSPilot`(`pilot`), `L3 물리 AI KVM`(`kvm`), 온디바이스 빌드 엔진(`dev`), Root/KSU·포렌식 프로브, `AsyncFd` 하드웨어 킬 스위치.
- **`crates/mh-policy`**: 3단계 보안 모드(`observe_only` / `safe_gui` / `full_auto`), 4단계 위험도 분류, 인용문 인식 읽기 전용 셸 및 제어 SSH 분석기, SSRF 검증, 프라이버시 패키지 차단 및 PII 마스킹, 우회 방지 및 Skill/메모리/스케줄러 영구 저장 감사, 개인 데이터·민감 UI 차단 및 HITL 게이트.
- **`crates/mh-model`**: 멀티 프로토콜 AI 엔진(순수 `rustls`, OpenSSL 불필요) — `openai_chat`, `openai_responses`, `codex_oauth`, `anthropic`, `gemini` 지원, SSE 스트리밍, 비전, `sanitize_tool_call_history`, 지수 백오프 재시도 및 원격 모델 탐색.
- **`crates/mh-core`**: 멀티턴 Agent Loop(`agent/dispatch/` 분할, `agent/router.rs` 고속/저속 라우팅, `HarnessProfile` 스키마 축소, `ObserveMode`, 실행 중 스티어링, `DeviceResourceLocks`, `SpillStore`, 캐시 안전 `compaction.rs`, SQLite + FTS5 `MemoryStore`, `web_tools`, `JobManager`, `delegate_subagent`, 그룹화 `McpClientStore`, 공개키 `SshHostStore`, 자동 VirtualDisplay 라우팅, LSPilot/KVM/개인 데이터/스케줄러 도구, `tool_result` 원자적 복구), `SkillStore` & `SkillCultivator`, `ApprovalBroker`, 원자적 JSONL `TrajectoryStore`.
- **`crates/mh-scheduler`**: SQLite 기반 5필드 Cron 스케줄러(`cron.rs`), 제로 토큰 로컬 센티넬 평가기(`sentinel.rs`), Linux `timerfd` / `NETLINK_KOBJECT_UEVENT` 모니터(`wakeup.rs`).
- **`crates/mh-daemon`**: 단일 바이너리 CLI + Bearer Token 인증 및 `validate_server_bind` 적용 Axum HTTP/SSE/WebSocket 데몬, 표준 JSON-RPC 2.0 MCP 서버(14개 도구 / 5개 리소스, HTTP `/mcp` 및 `stdio`), 원격 메시징 게이트웨이(`channels/` — Telegram / Feishu / Matrix / Webhook), 동시 작업/스티어링/스케줄러/센티넬/Memory/Jobs/Fork/Compact/원격 호스트·채널 REST API, 백그라운드 `scheduler_runner`, 내장 Web UI.
- **`android-app/`**: 순수 Android SDK 빌드(Gradle/Maven 불필요) 네이티브 앱 + `DeviceBridge` + `PersonalDataBridge` + `ShareIntentRouter` + `QuickAskTileService` + `MinHarnessNotificationListener` + `SentinelMonitor` + `SchedulerTickReceiver` + `SchedulerSheet` + `ModelRoutingSheet` + `RemoteHostsSheet` + `ChannelsSheet` + `ComposerController` + `AttachmentHelper` + `AssistantTurnView` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService` + Android 16+ `LiveUpdateNotifier`.

## 빠른 시작

### 방법 1: Android APK 직접 설치 (루팅된 스마트폰 권장)

1. [Releases](https://github.com/givsk983/MinHarness/releases)에서 `MinHarness.apk`를 다운로드해 루팅된 Android 기기에 설치하고 KernelSU / Magisk / APatch에서 슈퍼유저(Root) 권한을 부여합니다.
2. (선택, 온디바이스 APK/LSPosed 빌드용) [Releases](https://github.com/givsk983/MinHarness/releases)에서 `minharness-dev-sdk-arm64.tar.gz`를 내려받아 `/data/local/tmp/mh-sdk/`에 압축 해제하거나 **설정 → MCP & LSPosed SDK**에서 가져옵니다.
3. **메뉴 → 설정 → AI 공급자 관리**에서 모델을 설정한 뒤, 필요할 때 **백그라운드 가상 디스플레이** 또는 **전력/FPS 포렌식**을 바로 실행할 수 있습니다.

### 방법 2: Mac / Linux에서 ADB로 실행

```bash
# 환경 변수(또는 minharness.toml)로 원하는 AI 공급자 설정
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. 메인 화면을 건드리지 않고 백그라운드 VirtualDisplay에서 GUI 작업 실행 (--profile gui_minimal로 토큰 절약 가능)
cargo run -- --transport adb run --virtual-display --profile gui_minimal "설정 앱을 열고 저장 공간 사용량 확인하기"

# 2. 실시간 소비전력, 커널 웨이크업 소스, FPS 및 열 제어 스로틀링 진단
cargo run -- --transport adb forensics --focus all --sample-secs 3

# 3. 루팅된 기기를 표준 MCP 서버로 노출 (stdio 또는 HTTP POST /mcp)
cargo run -- --transport adb mcp
cargo run -- --transport adb serve --bind 127.0.0.1:18080 --port 18080

# 4. AI 공급자 · Skill · 영구 메모리 · 외부 MCP 클라이언트 · SSH 호스트 · 세션 분기/압축 관리
cargo run -- providers list
cargo run -- skills cultivate --goal "매일 읽지 않은 메시지를 확인하고 할 일을 정리하기"
cargo run -- memory list
cargo run -- mcp-clients list
cargo run -- ssh-hosts list
cargo run -- sessions fork <session_id> --step 2
cargo run -- sessions compact <session_id>
```

### 소스에서 Android APK 및 온디바이스 빌드 SDK 생성

```bash
./scripts/build-apk.sh --rebuild-rust
# 출력 파일: dist/MinHarness.apk

./scripts/build-dev-sdk.sh
# 출력 파일: dist/minharness-dev-sdk-arm64.tar.gz (lib/xposed-api-82.jar 포함)
```

## 하드웨어 킬 스위치

루팅된 Android 기기에서 로컬 실행(`--transport local`) 중 **1.5초 이내에 볼륨 아래 버튼을 3번 연속 누르면** 실행 중인 에이전트 루프가 즉시 강제 중단되고 활성화된 모든 USB HID KVM 키 입력이 긴급 해제됩니다.
