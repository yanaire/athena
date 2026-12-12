# Code · Rust

[T3 Code v0.1.15](https://github.com/pingdotgg/t3code/tree/4a68c84103da3859d8b363a009216590b1b795ed)의 기능을 Rust로 옮기는 비공식 포크입니다. T3 Tools의 공식 배포본과 별개입니다. 원본에서 가져온 문서와 계약 자료에는 [T3 Tools의 MIT 라이선스](server/contracts/LICENSE)가 적용됩니다.

이 디렉터리가 독립된 Cargo 워크스페이스입니다. 데스크톱은 egui/eframe, 서버와 CLI는 Rust, 웹 UI는 Yew와 WebAssembly로 구현합니다. 웹에서는 HTML과 CSS, wasm-bindgen이 생성하는 JavaScript 로더도 사용합니다. 원본과의 호환성 검사에는 Node.js를 사용합니다.

**개발 중인 체크포인트입니다.** 원본의 모든 기능과 화면을 검증하기 전입니다. 관리 정책을 강제해야 하는 환경에는 아직 배포하지 마세요. 다음 작업과 검증 범위는 [Dot 인수인계 문서](DOT_HANDOFF.md)에 정리했습니다.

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

## 기본 검사

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-targets --all-features
```

전체 UI와 음성 모델, 원본 클라이언트 호환성 검사의 준비물은 [인수인계 문서](DOT_HANDOFF.md#검증-절차)에 있습니다. 실행 파일, 테스트 프로필, 캡처와 모델은 커밋에 포함하지 않습니다.
