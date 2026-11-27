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

- **멀티 AI 프로토콜 지원 및 즉시 모델 전환 (`mh-model`)**:
  - **OpenAI Codex (Responses API `/v1/responses`)**: `gpt-5.3-codex`, `gpt-5.2-codex`, `gpt-5.1-codex`, `codex-mini-latest`, `gpt-5` 네이티브 지원 (SSE 스트리밍 및 추론 요약 포함).
  - **Codex CLI / ChatGPT OAuth (`codex_oauth`)**: `~/.codex/auth.json`(Mac/Linux/Termux 자동 감지 또는 Web UI / Android 앱에서 붙여넣기)을 사용하여 `chatgpt.com/backend-api/codex/responses`에 직접 연결하며, JWT `chatgpt_account_id` 자동 추출 및 OAuth `refresh_token` 자동 갱신을 지원합니다.
  - **Anthropic Claude (`/v1/messages`)**: 네이티브 Tool Use, Extended Thinking 예산 설정, Base64 비전 및 프롬프트 캐시 추적 지원.
  - **Google Gemini 네이티브 (`generateContent` / `streamGenerateContent?alt=sse`)**: 네이티브 `functionDeclarations` 및 스키마 정리, Thinking 예산 및 인라인 스크린샷 입력 지원.
  - **DeepSeek / OpenAI Chat / OpenRouter / Ollama 및 커스텀 프록시**: OpenAI 호환 프로토콜 완벽 지원, 로컬 무인증 Ollama / LM Studio 지원 및 원격 모델 목록 자동 조회(`/api/providers/:id/models`).
  - CLI, Web UI, Android 앱 어디서든 대화 도중에도 끊김 없이 공급자와 모델을 전환할 수 있습니다.
- **자가 육성 Skill 시스템 (`mh-core` Skill 워크숍)**:
  - 표준 `SKILL.md`(YAML 프론트매터 + Markdown SOP) + `meta.json` + 불변 버전 이력(`history/vN.md`, 롤백 지원) 구조.
  - **4가지 Skill 육성 방식**:
    1. **실행 궤적에서 추출**: 완료된 스마트폰 자동화 작업 기록을 원클릭으로 재사용 가능한 Skill로 변환하거나 기존 Skill에 새로 발견한 주의사항을 보강합니다.
    2. **한 문장 AI 부트스트랩**: 원하는 워크플로를 한 문장으로 설명하면 현재 AI 모델이 구조화된 v1 `SKILL.md`를 자동 작성합니다.
    3. **연습 및 피드백 진화**: 연습 모드로 Skill을 실행하며 현장 교훈(`record_skill_lesson`)을 축적하고, 사용자 피드백을 반영해 `v1 -> v2 -> v3`로 진화시킵니다.
    4. **수동 편집 및 `SKILL.md` 가져오기/내보내기**: 완전한 편집 및 표준 형식 이식성을 제공합니다.
  - **XP 및 숙련도 성장**: 실행 횟수, 성공률, 경험치(`Lv.1` → `Lv.2` → `Lv.3` → `Lv.4`)를 자동 추적하며 Prefix-Cache 친화적 점진 로딩과 `mh-policy`의 프롬프트 인젝션 정적 감사를 지원합니다.
- **스마트 HITL 셸 승인 및 정적 읽기 전용 분석 (`mh-policy` + UI)**:
  - `shell` 도구 호출 시 사람이 바로 이해할 수 있는 작업 목적(`purpose`)을 함께 전달하며, 인용문을 인식하는 정적 분석기가 순수 읽기 전용 조회(`Low`)와 수정 가능 명령(`High`), Root 명령(`High` / `Critical`)을 명확히 구분합니다.
  - Android 앱, 플로팅 오버레이, Web UI 모두 색상별 위험 배지, 이해하기 쉬운 요약 설명, 접이식 명령어 미리보기(탭하여 전체 명령 확인)를 제공하여 승인/취소 버튼이 화면 밖으로 밀리지 않습니다.
- **올인원 네이티브 Android APK (`MinHarness.apk`)**:
  - 경량화된 ARM64 Rust 데몬(`libminharness.so`)이 단일 APK에 내장되어 있으며, APK 업그레이드 시 구버전 데몬을 자동 감지해 무중단 재시작합니다.
  - 대화형 채팅 UI(라이트/다크 테마, Markdown 렌더링, 멀티턴 이어가기, 실시간 스트리밍 사고 미리보기), 상단 모델 전환기, 하단 Skill 빠른 선택기, 터치 자동 투과 플로팅 캡슐 및 인라인 HITL 승인 카드를 제공합니다.
- **상주 DEX 고속 브리지 (`DeviceBridge`) 및 확장된 Root/KernelSU 파워유저 툴킷**:
  - 상주 `UiAutomation`, 압축 JPEG 캡처, `IClipboard`(기존 클립보드 자동 복원)를 제공하며 제한된 ROM에서는 Shell 채널로 투명하게 폴백합니다.
  - 승인 없이 실행되는 읽기 전용 `probe_system`이 배터리 연료 게이지 실제 수명, CPU 주파수 테이블, WALT 스케줄러, `cpu_boost`, `msm_performance`, Adreno KGSL 전력 레벨, I/O 스케줄러, 열 제어 정책 및 KernelSU 환경을 한 번에 조회하며, 순수 Rust 기반 KSU 모듈 ZIP 패키징 및 SHA-256 검증 GitHub Release 다운로드를 지원합니다.

## 아키텍처

- **`crates/mh-android`**: 듀얼 전송 Android 백엔드(`adb` / `local`), 상주 `DeviceBridge` RPC 클라이언트, `quick-xml` 가로/세로 회전 대응 UI 트리 프루너, 동적 앱 이름 해석기, Root/KSU 도구 및 `AsyncFd` 하드웨어 킬 스위치.
- **`crates/mh-policy`**: 3단계 보안 모드(`observe_only` / `safe_gui` / `full_auto`), 4단계 위험도 분류(`low` / `medium` / `high` / `critical`), 인용문 인식 읽기 전용 셸 분석기, 우회 방지 셸/스크립트·Skill 정적 감사, 민감 URI/요소/패키지 차단 및 HITL 게이트.
- **`crates/mh-model`**: 멀티 프로토콜 AI 엔진(순수 `rustls`, OpenSSL 불필요) — `openai_chat`, `openai_responses`, `codex_oauth`, `anthropic`, `gemini` 지원, SSE 스트리밍, 비전, 지수 백오프 재시도, Codex OAuth 갱신 및 원격 모델 탐색 포함.
- **`crates/mh-core`**: 멀티턴 Agent Loop, `SkillStore` & `SkillCultivator`, 컨텍스트 압축, 반복/정체 감지, `ApprovalBroker`, 원자적 JSONL `TrajectoryStore`.
- **`crates/mh-daemon`**: 단일 바이너리 CLI + Bearer Token 인증 Axum HTTP/SSE/WebSocket 데몬 및 내장 Web UI(AI 공급자 관리 및 Skill 워크숍 포함).
- **`android-app/`**: 순수 Android SDK 빌드(Gradle/Maven 의존성 없음) 네이티브 앱 + `FeatureSheets`(멀티 AI 및 Skill 워크숍) + `DeviceBridge` + `FloatingControlService`.

## 빠른 시작

### 방법 1: Android APK 직접 설치 (루팅된 스마트폰 권장)

1. [Releases](https://github.com/givsk983/MinHarness/releases)에서 `MinHarness.apk`를 다운로드해 루팅된 Android 기기에 설치하고, KernelSU / Magisk / APatch에서 슈퍼유저(Root) 권한을 부여합니다.
2. 상단 모델 배지 또는 **메뉴 → 설정 → AI 공급자 관리**에서 DeepSeek / OpenAI Codex / Codex OAuth(`auth.json`) / Claude / Gemini / Ollama를 설정하고 원탭으로 모델을 전환합니다.
3. 사이드바나 입력 바에서 **Skill 워크숍**을 열어 Skill을 육성하거나, 작업 완료 후 **재사용 가능한 Skill로 추출** 버튼을 눌러 즉시 저장할 수 있습니다.

### 방법 2: Mac / Linux에서 ADB로 실행

```bash
# 환경 변수(또는 minharness.toml)로 원하는 AI 공급자 설정
export DEEPSEEK_API_KEY="sk-..."
export OPENAI_API_KEY="sk-..."
export ANTHROPIC_API_KEY="sk-ant-..."
export GEMINI_API_KEY="AIza..."

# 1. AI 공급자 관리 및 모델 전환
cargo run -- providers list
cargo run -- providers import-codex              # ~/.codex/auth.json 자동 가져오기
cargo run -- providers use codex --model gpt-5.3-codex
cargo run -- --provider anthropic --model claude-sonnet-4-5 run "배터리 실제 수명 확인"

# 2. Skill 관리 및 육성
cargo run -- skills list
cargo run -- skills cultivate --goal "매일 읽지 않은 메시지를 확인하고 할 일을 정리하기"
cargo run -- skills cultivate --from-session <session_id> --feedback "시작 광고는 먼저 건너뛰기"
cargo run -- run "읽지 않은 메시지 정리" --skill wechat-unread-digest

# 3. 인증된 Web UI 실행 (AI 공급자 관리 및 Skill 워크숍 내장)
cargo run -- serve --bind 127.0.0.1:18080
```

### 소스에서 Android ARM64 바이너리 및 APK 빌드

```bash
./scripts/build-apk.sh --rebuild-rust
# 출력 파일: dist/MinHarness.apk
```

## 하드웨어 킬 스위치

루팅된 Android 기기에서 로컬 실행(`--transport local`) 중 **1.5초 이내에 볼륨 아래 버튼을 3번 연속 누르면** 실행 중인 에이전트 루프가 즉시 강제 중단됩니다.
