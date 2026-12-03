<div align="center">

# MinHarness

루팅된 Android(Android 11–16 / KernelSU)를 위한 경량 Rust 기반 AI GUI 및 Root/KernelSU 자동화 하네스입니다. DeepSeek Harness(`dsh`)에서 영감을 받아 설계되었습니다.

[![Release](https://img.shields.io/github/v/release/givsk983/MinHarness?style=flat-square&label=Release)](https://github.com/givsk983/MinHarness/releases/latest)
[![Android](https://img.shields.io/badge/Android-11--16%20%7C%20Root%20%2F%20KernelSU-3DDC84?style=flat-square&logo=android&logoColor=white)](https://github.com/givsk983/MinHarness/releases/latest)
[![Rust](https://img.shields.io/badge/Engine-Rust-DEA584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Telegram](https://img.shields.io/badge/Telegram-Channel-26A5E4?style=flat-square&logo=telegram&logoColor=white)](https://t.me/mbazhuan)

[English](README.md) &nbsp;·&nbsp; [简体中文](README.zh-CN.md) &nbsp;·&nbsp; **한국어** &nbsp;·&nbsp; [日本語](README.ja.md)

</div>

## 주요 기능

- **시나리오 프로필 · 디스크 스필 저장소 · 프리픽스 캐시 안전 체크포인트 압축**:
  - 5가지 시나리오 프로필(`full`, `gui_minimal`, `lspilot`, `kvm`, `dev`)로 도구 스키마와 시스템 프롬프트를 동적으로 축소합니다(`gui_minimal` 기준 실기기 벤치마크에서 첫 스텝 Prompt Token 약 58% 절감).
  - 대용량 시스템·포렌식·리버스 분석 출력을 세션 디스크(`spills/spill_*.txt`)로 자동 오프로드하여 `read_spilled_output`으로 행 단위/키워드 검색을 지원하며, 스텝별 `checkpoints.jsonl`로 KV Prefix Cache를 깨지 않는 `/compact` 압축 및 `sessions fork` 분기를 제공합니다.
- **영구 기기/앱 메모리("스마트폰 메모장") & 인터랙티브 작업 UX**:
  - 원자적 `MemoryStore`(`memory_save` / `memory_search` / `memory_delete`, CLI `memory`, `/api/memories`)가 `messages[0]` 불변을 유지한 채 턴 프리앰블에 관련 노트를 주입하며, `mh_policy::audit_persisted_text`로 위험한 명령 주입을 차단합니다.
  - 실시간 `update_todo` 체크리스트(Android 앱 카드 및 Android 16 Live Updates 진행률 동기화), `ask_user(options)` 빠른 응답 칩, 세션 범위 동일 작업 자동 승인(`allow_session_scope`), `done(action_cards)` 후속 작업 카드를 지원합니다.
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
  - JSON-RPC 2.0 표준 MCP 서버(`protocolVersion: "2024-11-05"`)를 인증된 HTTP Streamable(`POST /mcp`)과 `minharness mcp`(`stdio`)로 제공하며, `mh-policy`가 보호하는 12개 도구(`android_kvm`, `android_pilot` 추가)와 4개 읽기 전용 리소스를 외부 AI 클라이언트에 노출합니다.
  - 읽기 전용 `forensics`(`minharness forensics`)로 실시간 배터리 전압/전류/소비전력(W), CPU/GPU 주파수, 커널 `/sys/class/wakeup/*` 및 `batterystats` 웨이크락/알람, `gfxinfo`/화면 주사율, `thermalservice` CPU 스로틀링 상태를 진단합니다.
- **멀티 AI 프로토콜 · 커스텀 데몬 포트 · 도구 호출 안정성 (`mh-model`)**:
  - **OpenAI Codex**(`/v1/responses` 및 `~/.codex/auth.json` 기반 `codex_oauth` 자동 갱신), **Anthropic Claude**(`/v1/messages`, Extended Thinking, 프롬프트 캐시), **Google Gemini**(`generateContent` / SSE 사고 예산 및 비전), **DeepSeek / OpenAI Chat / OpenRouter / Ollama 및 커스텀 프록시**를 지원하며, `sanitize_tool_call_history`와 동일 배치 `tool_result` 원자적 복구로 다중 턴 중단 시에도 안정적으로 이어집니다.
  - CLI(`--port`), 환경 변수(`MH_BIND`/`MH_PORT`), Android 앱, `ksu-module/service.sh`에서 데몬 수신 IP와 포트(`1024–65535`)를 자유롭게 지정할 수 있습니다.
- **자가 육성 Skill 시스템 (`mh-core` Skill 워크숍) & 스마트 HITL 안전장치 (`mh-policy`)**:
  - 표준 `SKILL.md` + `meta.json` + 불변 버전 이력(롤백 지원) 구조로 실행 궤적 추출, 한 문장 AI 생성, 연습 모드 피드백 진화(`Lv.1`–`Lv.4`) 및 프롬프트 인젝션 정적 감사를 지원합니다.
  - 인용문을 인식하는 정적 셸 분석기로 읽기 전용(`Low`)과 변경/Root 명령(`High`/`Critical`)을 구분하며, Android 앱·Web UI·터치 투과 플로팅 오버레이에서 접이식 명령 미리보기를 제공합니다.
- **올인원 네이티브 Android APK (`MinHarness.apk`) + Android 16 Live Updates**:
  - 경량화된 ARM64 Rust 데몬(`libminharness.so`)을 내장하고 KernelSU 전역 마운트 네임스페이스(`su -M`) 실행 및 업그레이드 자동 재시작을 지원하며, 라이트/다크 채팅 UI, Android 16(`API 36`) 상태 표시줄 Live Updates 칩(`LiveUpdateNotifier`), 플로팅 오버레이, AI 우선 LSPilot/KVM 시트, Web 콘솔을 제공합니다.

## 아키텍처

- **`crates/mh-android`**: 듀얼 전송 Android 백엔드(`adb` / `local`), 상주 `DeviceBridge` RPC 클라이언트(VirtualDisplay 및 멀티 디스플레이 UiAutomation 포함), `quick-xml` UI 트리 프루너, 순수 Rust DEX/ARSC 분석기(`dex_analyzer.rs`), `LSPilot`(`pilot.rs`), `L3 물리 AI KVM`(`usb_kvm.rs`), 온디바이스 빌드 엔진(`dev_builder.rs`), Root/KSU·포렌식 프로브, `AsyncFd` 하드웨어 킬 스위치.
- **`crates/mh-policy`**: 3단계 보안 모드(`observe_only` / `safe_gui` / `full_auto`), 4단계 위험도 분류(`low` / `medium` / `high` / `critical`), 인용문 인식 읽기 전용 셸 분석기, 우회 방지 및 Skill/메모리 영구 저장 감사, 민감 UI/패키지 차단(LSPilot·KVM·외부 MCP 포함) 및 HITL 게이트.
- **`crates/mh-model`**: 멀티 프로토콜 AI 엔진(순수 `rustls`, OpenSSL 불필요) — `openai_chat`, `openai_responses`, `codex_oauth`, `anthropic`, `gemini` 지원, SSE 스트리밍, 비전, `sanitize_tool_call_history`, 지수 백오프 재시도 및 원격 모델 탐색.
- **`crates/mh-core`**: 멀티턴 Agent Loop(`HarnessProfile` 스키마 축소, `SpillStore` 오프로드, 캐시 안전 `compaction.rs`, `MemoryStore`, `JobManager`, `delegate_subagent`, `McpClientStore`, 자동 VirtualDisplay 라우팅, LSPilot/KVM 도구, `tool_result` 원자적 복구), `SkillStore` & `SkillCultivator`, 반복/정체 감지, `ApprovalBroker`(세션 범위 승인 포함), 원자적 JSONL `TrajectoryStore`(`checkpoints.jsonl` 및 `fork_session` 지원).
- **`crates/mh-daemon`**: 단일 바이너리 CLI + Bearer Token 인증 및 `validate_server_bind` 적용 Axum HTTP/SSE/WebSocket 데몬, 표준 JSON-RPC 2.0 MCP 서버(12개 도구, HTTP `/mcp` 및 `stdio`), Memory/Jobs/Fork/Compact/외부 MCP REST API 및 내장 Web UI(LSPilot·KVM·메모리·MCP 모달 포함).
- **`android-app/`**: 순수 Android SDK 빌드(Gradle/Maven 불필요) 네이티브 앱 + `DeviceBridge` + `PilotHookEntry`/`PilotBridge`/`PilotShimDex` + `CameraCaptureHelper` + `UiSheets` + `su -M` `DaemonManager` + `FloatingControlService`(Todo 진행률, 빠른 옵션 칩, 세션 범위 승인 및 `action_cards`) + Android 16 `LiveUpdateNotifier`.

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

# 4. AI 공급자 · Skill · 영구 메모리 · 외부 MCP 클라이언트 · 세션 분기/압축 관리
cargo run -- providers list
cargo run -- skills cultivate --goal "매일 읽지 않은 메시지를 확인하고 할 일을 정리하기"
cargo run -- memory list
cargo run -- mcp-clients list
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
