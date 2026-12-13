# Dot 인수인계 · T3 Code Rust 포팅

2026-12-12 기준 · [작업 브랜치](https://github.com/yanaire/athena/tree/rust/t3-code/native/t3-code) · [구현 커밋 094932e](https://github.com/yanaire/athena/commit/094932e2a3b9567d7b184f4aad40c5d667f7e543) · [비교 대상 T3 Code v0.1.15](https://github.com/pingdotgg/t3code/tree/4a68c84103da3859d8b363a009216590b1b795ed)

**이 문서는 `53d7491`의 역사적 인수인계입니다.** 현재 작업과 검증 상태는 [동등성 확인표](PARITY.md)를 참조하세요.

당시 첫 작업은 관리 정책을 읽고 적용하는 서버 경로를 완성하는 것이었습니다. 현재 브랜치는 개발 체크포인트입니다. 관리 정책 스키마와 초안만 들어 있고, 실행 중인 앱은 이 정책을 강제하지 않습니다. 아래 [관리 정책 작업 순서](#관리-정책-작업-순서)를 먼저 읽어 주세요.

## 범위와 작업 위치

사용자가 정한 순서는 기존 T3 Code의 모든 기능과 UI를 Rust로 구현한 뒤 Athena 기능을 결합하는 것입니다. 현 단계에서는 원본과 동작을 비교하고 차이를 줄이는 데 집중합니다. Athena 연구 기능, ADE 통합, 브랜딩 변경은 이후 단계입니다.

- `yanaire/athena`의 `main` 커밋 `bc35f6e`에서 분기했습니다. 이번 변경은 **`native/t3-code/` 한 곳**에 있습니다. 루트의 Athena 앱과 빌드는 별도입니다.
- `pingdotgg/t3code`는 동작과 프로토콜의 비교 대상입니다. Rust 코드를 받으려면 아래 공개 브랜치를 사용하세요.
- 기준 소스와 계약 목록이 일치해도 각 기능의 예외 처리와 화면까지 검증됐다는 뜻은 아닙니다. 진행률은 검증된 시나리오로 관리하세요.

```sh
git clone --single-branch --branch rust/t3-code https://github.com/yanaire/athena.git athena-rust
cd athena-rust
git merge-base --is-ancestor 094932e2a3b9567d7b184f4aad40c5d667f7e543 HEAD
git apply --check native/t3-code/handoff/managed-policy.patch
cd native/t3-code
cargo build --locked --workspace
```

[실행 안내](README.md)에 빈 임시 프로젝트로 데스크톱과 웹을 여는 명령이 있습니다. Rust 기본 프로필은 `~/.t3-rust`이며 DB 파일명은 `t3-code.sqlite`입니다. 테스트마다 새 `--base-dir`을 사용하세요. 원본의 `~/.t3/userdata`와 실행 중인 DB는 그대로 두세요. 가져오기를 검증할 때만 별도의 일관된 SQLite 백업을 만들어 빈 프로필에서 `--import-t3`에 전달합니다. [가져오기 코드](server/src/db/import.rs)는 WAL이나 저널이 남아 있는 원본을 거부합니다.

## 구현을 따라가는 법

| 작업 | 첫 진입점 | 이번에 확인한 동작 |
| --- | --- | --- |
| 데스크톱 | [main](src/main.rs) → [app](src/app.rs) → [jobs](src/jobs.rs) → [NativeHost](server/src/native.rs) | egui/eframe 창에서 프로젝트, 대화, 승인, 설정, 파일, diff, 터미널을 사용합니다. 로컬 호출은 프로세스 안에서 처리합니다. |
| 웹과 모바일 폭 UI | [web](web/src/lib.rs) → [app](web/src/app.rs) → [RPC](web/src/app/rpc.rs) | Rust/Yew Wasm에서 페어링, 여러 브라우저 동기화, 초안 복원, 첨부, 읽기 전용 세션, 게스트 제안을 확인했습니다. |
| 서버와 저장 | [server](server/src/server.rs), [RPC](server/src/rpc.rs), [DB](server/src/db.rs), [worker](server/src/worker.rs) | 인증과 권한, SQLite 기록, 큐, 재시작 복구, 승인, 세션 재개를 다룹니다. [제공자 설정](server/src/config/providers.rs)과 [어댑터](server/src/worker/)에서 Codex, Claude, ACP, Pi, Muse 등을 연결합니다. |
| 개발 도구 | [Git](server/src/git.rs), [forge](server/src/forge.rs), [PTY](server/src/terminal.rs), [미리보기](server/src/preview.rs), [기기](server/src/device.rs) | 작업 트리 인계, PR·이슈, 브라우저 제어, 파일 전송과 녹화 경로가 있습니다. 기기와 호스팅 서비스 일부는 모의 응답으로 검증했습니다. |
| 자동화 | [MCP](server/src/mcp.rs), [워크플로](server/src/workflow/runtime.rs), [스케줄](server/src/schedule.rs) | 도구 호출, 하위 작업, 예약·웹훅, 재실행 복구를 다룹니다. TS 워크플로는 Oxc로 변환하고 Boa로 실행합니다. 외부 모듈과 Node·Effect API 호환 범위는 더 확인해야 합니다. |
| 원격 연결 | [CLI](server/src/bin/t3.rs), [service](server/src/service.rs), [peer](server/src/peer.rs), [cloud](server/src/cloud.rs), [guest](server/src/guest.rs) | CLI 페어링, 권한 축소와 해제, 원격 인계, 릴레이 재접속, 소유자 승인 경로가 있습니다. |
| 음성 | [데스크톱](src/voice.rs), [웹](web/src/app/voice.rs), [서버](server/src/voice.rs), [오디오 프로세스](server/src/bin/t3-audio.rs) | CPU에서 Whisper 받아쓰기와 Piper 읽기를 확인했습니다. `t3-audio`는 실행 파일 옆에 있어야 합니다. |

## 관리 정책 작업 순서

[정책 스키마](server/contracts/policy.json)와 [생성기](server/contracts/policy.mjs), Windows 템플릿은 커밋에 포함했습니다. [초안 패치](handoff/managed-policy.patch)는 `server/src/policy.rs`와 `server/src/policy/settings.rs`를 복원합니다. **적용 가능 여부만 검증했습니다.** 현재 빌드에는 연결하지 않았습니다. 기본 검사를 마친 뒤 저장소 루트에서 별도 작업 브랜치에 적용하세요.

```sh
git switch -c rust/managed-policy
git apply --check native/t3-code/handoff/managed-policy.patch
git apply native/t3-code/handoff/managed-policy.patch
cd native/t3-code
```

1. 원본의 `apps/server/src/policy/`와 해당 테스트, `apps/server/src/cli/policy.ts`, `packages/contracts/src/managedPolicy.ts`, `packages/shared/src/managedPolicyFile.ts`에서 정책 우선순위와 오류 동작부터 확인합니다.
2. 초안에서 선언한 `platform`, `providers`, `tools` 모듈이 비어 있습니다. 플랫폼별 읽기, 허용 제공자와 실행 인수 제한, CLI 검사와 템플릿 출력을 구현하고 [lib.rs](server/src/lib.rs)에 연결합니다. macOS plist 및 Windows 레지스트리용 의존성은 구현 시 대상별로 추가합니다. 원본의 `T3CODE_DEV_MANAGED_POLICY_PATH`는 개발 환경에서만 사용합니다.
3. [DB](server/src/db.rs)의 `settings_from`과 `update_settings`에서 저장된 사용자 설정과 정책 적용값을 분리합니다. 정책 제거 후 재시작하면 기존 사용자 설정이 복원되어야 합니다. 잠긴 필드 변경은 서버에서 거절하고 네이티브와 웹 UI에 잠금 이유를 표시합니다.
4. [제공자 설정](server/src/config/providers.rs)의 `stored`, `driver`, `runtime`, `modes`와 [worker](server/src/worker.rs)의 `claim`까지 추적합니다. 새 요청, 대기열 복구, 원격 위임, 하위 작업 모두에서 제공자와 환경 변수, 실행 인수, `maxRuntimeMode`를 확인합니다.
5. 잘못된 정책으로 시작하는 경우, 원격 클라이언트 거부, 권한 상한 초과, 웹훅·텔레메트리·미리보기 터널·업데이트 제한을 테스트합니다. 기존 정책이 없는 경우의 기본 동작도 회귀 검사에 포함합니다.

다음 단계는 데스크톱과 웹에서 같은 작업을 수행해 원본과 차이를 기록하는 것입니다. 우선 세션 복구, 권한 요청, 키보드와 한글 입력, 작은 화면, 접근성을 비교하세요. 이후 실제 서비스 인증과 OS별 서비스 등록·업데이트·패키징을 별도 환경에서 검증합니다. 모바일 폭의 웹 화면을 테스트했으며 iOS·Android 네이티브 앱 배포는 미검증입니다.

## 검증 절차

이하 명령은 `native/t3-code/`에서 실행합니다. 확인한 환경은 macOS Apple Silicon, Rust 1.100.1, Node.js 26.14.0, pnpm 12.26.0, Codex CLI 0.177.3입니다. Node와 원본 체크아웃은 기본 데스크톱 빌드에 필요하지 않습니다.

### Rust와 UI

```sh
scripts/build-web
cargo build --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown -p t3-web -- -D warnings
cargo test --locked --workspace --all-targets --all-features
scripts/smoke-native
```

- 웹 UI를 바꾸면 `scripts/build-web` 후 호스트를 다시 빌드합니다. `target/web-dist`가 생성되어야 서버가 Wasm과 로더를 내장합니다.
- [데스크톱 검사](scripts/smoke-native)는 GUI 세션, Git, Node, Chrome 또는 Chromium이 필요합니다. 임시 프로젝트와 모의 제공자를 준비하고 `target/desktop-smoke.*/out/`에 화면을 저장합니다. 이 검사는 화면 상태 진입과 렌더링을 검증합니다. 원본과 시각적으로 일치하는지는 별도 확인이 필요합니다.
- 별도 입력 검사: `scripts/smoke-native --widget-input`은 새 임시 프로필에서 egui 입력 이벤트로 ‘새 대화’와 작성창을 클릭하고, 완성된 한글 한 문장을 입력한 뒤 모델 선택기를 클릭합니다. Esc로 닫은 뒤 초안과 모델 설정이 그대로인지 확인하고 작성창을 다시 클릭해 Enter를 누릅니다. 같은 프로젝트의 새 대화 하나와 읽기 전용 모의 응답 한 건만 허용합니다. 성공 시 `target/desktop-input.*/out/`에 전후 화면 5장과 `input.json`이 생깁니다. 설치판이나 운영체제 IME, 외부 계정의 동작을 검증하는 시험은 아닙니다.

### 원본 클라이언트와의 호환성

아래 예시는 원본 소스를 별도 경로에 받습니다. 이미 동일 커밋의 원본이 있다면 `T3_SOURCE`에 그 절대 경로를 지정하세요. Athena 저장소 루트를 가리키면 원본 TypeScript 패키지를 찾을 수 없습니다.

```sh
export T3_SOURCE="$(mktemp -d)/t3code"
git clone --depth 1 --branch v0.1.15 https://github.com/pingdotgg/t3code.git "$T3_SOURCE"
test "$(git -C "$T3_SOURCE" rev-parse HEAD)" = 4a68c84103da3859d8b363a009216590b1b795ed
(cd "$T3_SOURCE" && pnpm install --frozen-lockfile)
scripts/check-contracts
T3_TEST_WEB=1 node server/tests/client.mjs --with-codex
```

[계약 검사](scripts/check-contracts)는 RPC와 단축키, MCP 도구, 음성 모델, 릴레이 버전, 관리 정책, GraphQL 문서, 워크플로 가이드를 비교합니다. [통합 검사](server/tests/client.mjs)는 원본 Effect 클라이언트와 Rust 서버를 연결합니다. Chromium과 원본 웹 패키지의 Playwright가 필요합니다. 자동 감지가 안 되면 `T3_RUST_BROWSER`와 `T3_TEST_CHROME`에 브라우저 실행 파일의 절대 경로를 지정하세요.

`--with-codex`는 설치된 Codex 실행 파일, 임시 프로필, 로컬 모의 Responses 서버를 사용합니다. Codex가 없다면 해당 옵션을 빼고 실행하세요. `CARGO_TARGET_DIR`을 변경했다면 `T3_SERVER_BINARY`에 빌드한 `t3-server`의 절대 경로를 지정합니다.

### 선택 검사 · 로컬 음성

모델과 녹음 파일은 저장소에 없습니다. [고정 목록](server/contracts/voice.json)의 OS별 런타임, Whisper Tiny, Silero VAD, Piper Lessac, eSpeak 데이터를 원래 파일명으로 한 캐시 디렉터리에 준비합니다. 브라우저와 데스크톱은 여기에 영어 문장 “The quick brown fox jumps over the lazy dog.”를 합성한 `phrase.raw`도 사용합니다. 형식은 16 kHz, 모노, 리틀 엔디언 Float32 PCM입니다. 실제 마이크는 사용하지 않습니다.

```sh
export T3_TEST_VOICE_CACHE=/absolute/path/to/voice-cache
T3_VOICE_CACHE="$T3_TEST_VOICE_CACHE" cargo test --locked -p t3-server --lib installed_models_round_trip -- --ignored
scripts/smoke-native
T3_TEST_WEB=1 node server/tests/client.mjs --with-codex
```

### 체크포인트 검증 결과

| 항목 | 2026-12-12 확인 결과 |
| --- | --- |
| 빌드와 정적 검사 | 데스크톱·서버·CLI·Wasm 빌드, Rustfmt, 호스트와 Wasm Clippy 통과 |
| Rust 테스트 | 기본 실행에서 138개 통과. 별도 캐시가 필요한 1개도 오프라인 모델로 통과 |
| 데스크톱 | 기본 67개, 음성 캐시 포함 69개 상태 렌더링 |
| 원본 클라이언트 | 웹, 로컬 음성, Codex를 포함한 72개 시나리오 통과 |
| 계약 일치 | 프로토콜 2, RPC 권한 274개, 단축키 95개, MCP 도구 선언 99개, 음성 인식 모델 59개, 합성 모델 37개, 관리 설정 114개, 드라이버 10개 |
| 별도 원본 저장소 검사 | `vp run check:changed HEAD --compact` 미통과. 아래 참고 |

**검증 한계**

프록시, 원격 로그인, Git 호스팅, 기기, OS 서비스 관리자 등은 로컬 모의 서버나 실행 파일로 확인한 경로가 많습니다. 실제 계정 연결, 과금 API, 실기기, Windows·Linux 설치 및 서명된 배포판의 동작은 보장하지 않습니다. 페어링 URL, 사용자 DB, 인증 정보, 음성 캐시, 검사 로그는 공개 커밋에 포함하지 마세요.

웹 음성 검사에서 MP3 플레이어가 준비되기까지 기다리는 [6.8초 제한](server/tests/voice-web.mjs#L89)에 한 차례 걸렸습니다. 같은 커밋과 원본 버전으로 전체 검사를 재실행하자 72개가 모두 통과했습니다. 원인은 아직 확인되지 않았습니다. 재현 시 `target/workspace-speech-error.png`와 합성 요청의 완료 시점을 함께 확인하세요.

원본 T3 작업 폴더의 `vp` 검사는 무시된 빌드 파일을 열거하다 호출 스택 한도를 넘었습니다. 원본을 별도 경로에 복제해 Rust 폴더만 추가한 재검사에서도 포맷, oxlint 플러그인 로딩, Knip, 번역, 타입 검사와 `AgentContextBudget.test.ts`가 실패했습니다. 수기 작성 파일에 포매터를 적용했고 생성된 JSON은 생성기 결과와의 일치를 유지했습니다. 원본 전체 검사 통과는 아직 확인하지 못했습니다.
