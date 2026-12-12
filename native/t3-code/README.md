# Code · Rust

[T3 Code v0.1.15](https://github.com/pingdotgg/t3code/tree/4a68c84103da3859d8b363a009216590b1b795ed)의 기능을 Rust로 옮기는 비공식 포크입니다. T3 Tools의 공식 배포본과 별개입니다. 원본에서 가져온 문서와 계약 자료에는 [T3 Tools의 MIT 라이선스](server/contracts/LICENSE)가 적용됩니다.

이 디렉터리가 독립된 Cargo 워크스페이스입니다. 데스크톱은 egui/eframe, 서버와 CLI는 Rust, 웹 UI는 Yew와 WebAssembly로 구현합니다. 웹에서는 HTML과 CSS, wasm-bindgen이 생성하는 JavaScript 로더도 사용합니다. 원본과의 호환성 검사에는 Node.js를 사용합니다.

**개발 중인 체크포인트입니다.** 서버·CLI와 네이티브 및 웹 설정에 관리 정책을 연결했으나 원본 기능과 화면의 전체 동등성은 아직 확인되지 않았습니다. 관리에 의존하는 환경에는 검증이 끝나기 전에 배포하지 마세요. 최신 검증 기준과 남은 항목은 [동등성 확인표](PARITY.md), 포팅 시작 시점의 기준은 [인수인계 문서](DOT_HANDOFF.md)를 참고하세요.

## 데스크톱 실행

macOS Apple Silicon, Rust 1.100.1에서 확인했습니다. Rust 도구 체인과 Git, 네이티브 빌드 도구가 필요합니다. 저장소 루트에서 시작하세요.

```sh
cd native/t3-code
cargo build --locked --workspace
trial=$(mktemp -d)
git init -q -b main "$trial/project"
target/debug/t3-code "$trial/project" --base-dir "$trial/desktop"
```

빈 프로젝트와 임시 프로필을 사용합니다. 실제 에이전트를 실행할 때는 해당 제공자의 CLI와 인증이 추가로 필요합니다. 기본 프로필은 `~/.t3-rust`입니다. 원본 앱의 사용자 데이터 폴더를 공유하지 마세요.

## 웹 UI 실행

같은 터미널에서 데스크톱을 종료한 뒤 아래 명령을 실행하세요. `scripts/build-web`은 필요한 경우 rustup으로 Wasm 타깃을 추가하고 wasm-bindgen-cli 0.2.130을 로컬에 설치합니다. 다음 Cargo 빌드가 웹 리소스를 서버에 포함합니다.

```sh
scripts/build-web
cargo build --locked --workspace
target/debug/t3 --base-dir "$trial/web" serve "$trial/project"
```

터미널에 표시되는 일회용 페어링 링크를 같은 컴퓨터에서 여세요. 링크에 인증 정보가 포함되므로 로그나 이슈에 붙여 넣지 마세요. 서버 종료는 Ctrl+C입니다.

## 관리 정책 확인

이 브랜치에서는 [인수인계 초안](handoff/managed-policy.patch)을 이미 반영했습니다. 다시 적용하지 마세요. 정책은 호스트를 시작할 때 한 번 읽습니다. 파일이 없으면 기존 설정을 그대로 사용하고, 잘못된 정책이나 중복된 배포 경로가 있으면 새 호스트를 시작하지 않습니다(종료 코드 77). 정책을 바꾸거나 제거했다면 앱과 백그라운드 호스트를 재시작하세요. 잠긴 값은 사용자 설정에 덮어쓰지 않습니다.

실제 기기 정책을 바꾸지 않고 임시 프로필에서 검사하려면 위의 디버그 빌드와 `trial` 경로를 사용하세요.

```sh
cat > "$trial/policy.json" <<'JSON'
{
  "schemaVersion": 1,
  "organization": "Example Lab",
  "settings": {"defaultAutoPull": {"locked": true, "value": false}},
  "limits": {
    "clients": ["desktop", "local-browser"],
    "maxRuntimeMode": "approval-required",
    "telemetry": false,
    "webhookTasks": false,
    "previewTunnel": false,
    "updates": {"mode": "off"}
  }
}
JSON
target/debug/t3 --base-dir "$trial/policy-test" policy check "$trial/policy.json"
T3CODE_DEV_MANAGED_POLICY_PATH="$trial/policy.json" \
  target/debug/t3 --base-dir "$trial/policy-test" policy show
T3CODE_DEV_MANAGED_POLICY_PATH="$trial/policy.json" \
  target/debug/t3-code "$trial/project" --base-dir "$trial/policy-test"
```

- `policy settings`는 관리 가능한 설정을, `policy show`는 설치된 정책과 실행 중인 호스트의 적용 상태를 보여 줍니다. `policy templates "$trial/templates" --policy "$trial/policy.json"`은 배포용 초안 파일만 만듭니다. 정책에는 비밀 키나 인증 정보를 넣지 마세요.
- 개발용 경로 변수는 디버그 빌드에서만 사용합니다. 일반 경로는 Linux `/etc/t3code/policy.json`, macOS `/Library/Application Support/T3Code/policy.json`, Windows `C:\Program Files\T3Code\policy.json`입니다. macOS 관리 환경설정 또는 Windows 그룹 정책을 쓴다면 파일 방식과 중복하지 마세요.
- 테스트: `cargo test --locked -p t3-server --lib`와 `cargo test --locked -p t3-server --test policy_cli`. 후자의 실행 중 호스트 검사는 사설 로컬 소켓 또는 명명된 파이프를 열 수 있는 환경이 필요합니다. 지원 환경에서 원격 연결과 실제 OS 정책 배포 동작을 별도로 검증해야 합니다.

## 기본 검사

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-targets --all-features
```

전체 UI와 음성 모델, 원본 클라이언트 호환성 검사의 준비물은 [인수인계 문서](DOT_HANDOFF.md#검증-절차)에 있습니다. 실행 파일, 테스트 프로필, 캡처와 모델은 커밋에 포함하지 않습니다.
