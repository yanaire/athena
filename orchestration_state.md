# Athena v0.4.0 M2 인계 기록

2026년 12월 4일(KST) GitHub에 게시된 커밋과 PR을 기준으로 작업을 인수했다. 기존 체크아웃의 파일을 수정하지 않고 별도 worktree를 사용했다. 접근 가능한 작업 폴더에는 이전 orchestration_state.md가 없었다.

## 인수 당시 원격 상태

main은 `f8f7496eea534524264c60fa6ff3c091e275cee7`, 소스 버전은 0.3.0이었다. 공개된 최신 프리릴리스는 v0.2.0, GitHub가 Latest로 표시한 정식 릴리스는 v0.0.1이었다. 아래 9개 PR의 미해결 리뷰 스레드는 인수 당시 모두 0건이었다. main 규칙의 필수 상태 검사는 history-secrets, browser-chat, desktop-mac-arm64, desktop-windows-x64다. integration에 직접 적용되는 저장소 규칙은 없었다.

| PR | base | 인수한 HEAD | 당시 상태 | 작업 |
|---|---|---|---|---|
| [#64](https://github.com/yanaire/athena/pull/64) | main | `a71d3b762281a20c8e53c6775a893caf1acde954` | open · draft | 독립 Draft |
| [#74](https://github.com/yanaire/athena/pull/74) | main | `5edbffa2c5bb96d30874aa3c95209c3893d13ed3` | open · draft | 인수 시점의 중앙 Draft |
| [#75](https://github.com/yanaire/athena/pull/75) | integration/athena-v0.4.0 | `3a75c8d5d4afc49eac82b223075b89a3fbcb6437` | integration 병합 b2063e9c3f | 워크스페이스 |
| [#76](https://github.com/yanaire/athena/pull/76) | integration/athena-v0.4.0 | `4859de32874269d0ced79a8ea8a048b94f6bd2e4` | integration 병합 e141bdc0c1 | 노트북 |
| [#77](https://github.com/yanaire/athena/pull/77) | integration/athena-v0.4.0 | `cdb693bf80d1bb79f808dde0ca77f973edb4c090` | integration 병합 42ccd8bc23 | 플러그인 |
| [#78](https://github.com/yanaire/athena/pull/78) | integration/athena-v0.4.0 | `49e528dbd8a32151f9c13ec885e126c588faf2a7` | integration 병합 deb1e9ccd4 | 원격 연산 |
| [#79](https://github.com/yanaire/athena/pull/79) | integration/athena-v0.4.0 | `52772323b0c389f5ab489881a9131c4c38df5a22` | integration 병합 5edbffa2c5 | 로컬 AI |
| [#80](https://github.com/yanaire/athena/pull/80) | integration/athena-v0.4.0 | `dd46f4e6cb4b0496bc8425acab0815ebc1089e58` | open · draft | Engineering v2 |
| [#81](https://github.com/yanaire/athena/pull/81) | integration/athena-v0.4.0 | `16ca1772c6b331e4d9c4af854429eaf5070b7fbf` | open · draft | Research Bundle |

#80의 분기점은 `42ccd8b`, #81의 분기점은 `deb1e9c`였다. 두 PR은 base 브랜치 이름만 같았고 출발 커밋은 달랐다. #81에서 복원과 재현 판정을 먼저 고친 뒤 #80의 승인 및 solver 검증을 통합했다. #80 검수 후 HEAD는 `8c8ad5b56bc0abab12e45bbcb74f6d733144f81a`, #81은 `9dcd3220e9ee86a21bc03e58f4589bc4db880d46`이다. #64는 main을 대상으로 하는 별도 PR이다.

## 통합 및 검토 결과

#81은 `bf35b5ce63e1f422608f28bed0752ee29bc4e917`, #80은 `126ee204a2cea08cff0ba39ed45d11ad2c3b0c39`에서 통합했다. GitHub는 두 PR을 MERGED로 표시한다. 검수한 원래 PR의 HEAD가 두 병합의 부모다. #64의 정확한 HEAD에서 기존 전용 Rust 테스트 37개가 통과했다. macOS AX·Windows UIA 실제 입력 인수는 보류한다.

현재 Codex 세션이 통합을 맡았다. 성공한 위임에는 `gpt-6.2-sol`, `gpt-6.1-terra`, `gpt-6-luna`를 사용했다. 요청한 Astra 워커는 이 환경의 선택 목록에 없어서 제품 화면 통합은 주 세션에서 맡았다. 인수한 과거 PR의 작성자 표기는 이번 실행의 모델 근거로 사용하지 않았다.

## 실패와 수정

| 관측 | 원인과 조치 |
|---|---|
| [인수한 CI](https://github.com/yanaire/athena/actions/runs/47105507672)에서 UI 작업 3개 중단 | #76에서 Notebook Surface의 복원과 출력 발행을 바꿨지만 생성 JS는 이전 상태였다. build.py로 미리보기와 설치용 번들을 다시 생성했다. 선언 생성 검사와 TypeScript 검사도 실행했다. |
| Gitleaks 전체 이력 검사 실패 | #78 테스트가 사용하는 SSH 호스트 공개키의 합성 바이트를 generic-api-key 규칙이 검출했다. 테스트는 동일한 바이트를 생성하며, 예외는 과거 커밋의 해당 파일·줄·규칙 지문 하나에 한정했다. 원격 브랜치와 태그를 포함한 전체 이력 검사를 유지했다. |
| 생성 검사 복구 직후 DOM QA에서 데스크톱 테스트 바이너리 준비 실패 | macOS에서는 실제 패키지 준비 후 DOM 검사를 실행한다. Linux에서는 GTK·WebKit, 고정 Rust, 과학 Python 의존성과 테스트용 Tauri 설정을 준비한다. Linux용 플러그인 전송 계약은 Linux에서 전부 실행하고 macOS에서는 실제 미지원 판정을 검사한다. [복구 실행](https://github.com/yanaire/athena/actions/runs/47225237198) |
| Windows 데스크톱 테스트 컴파일 실패 | 모든 플랫폼에서 실행하는 프로젝트 범위 테스트가 Unix 전용으로 선언된 요청 생성기를 호출했다. 생성기를 플랫폼 공통으로 옮겼다. |
| Windows의 MCP 취소 시험이 드물게 시간 초과 | CLI가 보낸 요청·취소·세션 종료 순서를 fixture가 모두 기록하고 요청 ID와 저장된 감사를 검증하도록 바꿨다. [기존 실행](https://github.com/yanaire/athena/actions/runs/47230528536)의 Windows 패키징은 후속 커밋 때문에 취소됐다. |
| Windows 번들 복구 시험의 저장소 도우미 경로 | 테스트 프로세스와 복구용 자식 프로세스가 CI가 준비한 ACL 도우미를 명시적으로 사용한다. |
| 제품 코드가 있어도 UI에서 호출할 수 없었음 | 설치 진입점, JS 생성 목록, Tauri 핸들러, 로컬 창 권한 목록을 함께 연결했다. Notebook·Bundle·Engineering·Compute의 실행 및 데이터 접근 권한은 각 서비스가 확인한다. |

## 로컬 환경과 판정 근거

macOS 27.2 ARM64, CPU 18코어, 메모리 64 GiB. 작업 시작 시 여유 공간은 369 GiB였다. Rust·Cargo 1.99.1, Git 2.54.0, 시스템 Python 3.9.6, 별도 과학 검증 환경 CPython 3.12.14를 사용했다. Node 24.22.3 고정 런타임과 기본 Homebrew Node 26.5.0에서 각각 검사했다. ngspice 47과 로컬 Ollama/Qwen 모델을 사용했다. FreeCAD 실행 근거는 없다. GitHub CLI에서 소유 저장소를 조회하고 통합 브랜치에 push했다.

- [제품 연결 및 지원 범위](docs/m2-product-connectivity.ko.md)
- [독립 보안 검수와 수정 후 판정](docs/integration/m2-security-audit.ko.md)
- [Variant 구현 계약](docs/m2-variant-contract.ko.md)
- [합성 EMG의 피험자 분리와 번들 재현](docs/research/biomedical-roundtrip-acceptance.ko.md)
- [엔지니어링과 기존 연구 흐름의 실제 실행 기록](docs/engineering/m2-execution.ko.md)

## 인수 시험과 릴리스 권고

- Workspace 복원은 macOS의 별도 식별자와 임시 데이터로 패키징한 QA 앱에서 시험했다. 저장 디렉터리를 일시적으로 읽기 전용으로 바꾸자 닫기 요청이 실패하고 창과 대화 초안이 남았다. 쓰기 권한을 복구하고 다시 닫은 뒤 재실행하자 노트북·대화 두 탭, 세로 분할과 동일한 초안이 복원됐다.
- 같은 macOS QA 앱(`d90c134`, 실행 파일 SHA-256 `1901f410f456727baf67f4ebff7ba1acceb0cee14146f398368bf6f5abc2e5e7`)에서 파일 선택기로 1,024바이트 Float32 신호를 가져와 두 채널, 32 Hz로 등록했다. Signal Viewer는 채널 A의 −1~1, B의 −0.5~0.5 범위를 표시했다. A에서 0.5~1.5초를 선택해 Bot 동작을 누르자 작성창에 정확한 채널·구간·데이터 SHA-256이 들어갔다. 종료 후 등록 파일 해시가 원본과 일치했고 저널에는 전송 메시지와 실행이 각각 0건이었다.
- Ubuntu에서 실제 ngspice, SciPy, NumPy STL 생성·Rust 재검증, scikit-learn, 네이티브 승인과 결과 영수증·Bode PNG 재열기가 통과했다. 같은 통합 실행에서 Linux 플러그인 생명주기와 브라우저 검사도 통과했다. [Ubuntu 실솔버](https://github.com/yanaire/athena/actions/runs/47232788165/job/144704122158) · [Linux 제품·브라우저](https://github.com/yanaire/athena/actions/runs/47232788165/job/144704122205)
- 실 CPU 작업과 로컬 Slurm fixture에서 로그·취소·재연결·부분 다운로드·SHA-256 검증·발행을 점검했다. 등록한 실제 SSH/Slurm 엔드포인트는 호스트 키 승인 이후에도 원격 제출을 보류하는 제품 상태다. 연구실 계정에 접근하지 않았다.
- 추천 RC 범위는 워크스페이스, 지원 OS의 로컬 노트북·엔지니어링 실행, 검증된 결과 발행과 번들 복원이다. 최종 커밋과 각 작업 결과는 [중앙 PR](https://github.com/yanaire/athena/pull/74)에서 확인한다. 설치한 Windows 앱의 사람 주도 사용성 검토와 아래 실장비 항목은 공개 승인 전에 남는다.

## 릴리스 동결

버전과 공개 배포는 현재 상태로 유지한다. Computer Use는 기본 비활성이며 Windows 외부 solver, GPU 백엔드 실기기, 실제 HPC/Slurm 및 상용 모델은 인수 대기다. Crossref 공개 메타데이터 조회는 기존 로컬 연구 시나리오에서 일부 확인했다. 플랫폼 전체 문헌 API 인수 및 Dependabot 경고 #1의 소유자 검토는 별도다. 의존성 PR 다섯 건도 유지보수 트랙에 남겼다.

## 인수한 변경 파일

파일 목록은 인수 당시 각 PR의 실제 분기점과 HEAD를 비교한 결과다. #74는 당시 main과 비교했다. 이후 통합 브랜치 파일은 PR의 Files changed에서 확인할 수 있다.

<details><summary>#64 · 24개 파일 · 공통 조상 f8f7496eea</summary>

- `.gitleaksignore`
- `crates/athena-tooling/src/cad_mesh.rs`
- `crates/athena-tooling/src/computer_use/ax_probe.swift`
- `crates/athena-tooling/src/computer_use/cad_fallback.rs`
- `crates/athena-tooling/src/computer_use/contracts.rs`
- `crates/athena-tooling/src/computer_use/control.rs`
- `crates/athena-tooling/src/computer_use/dispatch.rs`
- `crates/athena-tooling/src/computer_use/helper_protocol.rs`
- `crates/athena-tooling/src/computer_use/macos.rs`
- `crates/athena-tooling/src/computer_use/mod.rs`
- `crates/athena-tooling/src/computer_use/native.rs`
- `crates/athena-tooling/src/computer_use/observation.rs`
- `crates/athena-tooling/src/computer_use/probe.rs`
- `crates/athena-tooling/src/computer_use/simulated_helper.py`
- `crates/athena-tooling/src/computer_use/uia_probe.cpp`
- `crates/athena-tooling/src/computer_use/windows.rs`
- `crates/athena-tooling/src/lib.rs`
- `crates/athena-tooling/tests/moonshot_cad_mesh_bench.rs`
- `crates/athena-tooling/tests/native_computer_use.rs`
- `crates/athena-tooling/tests/native_computer_use_backends.rs`
- `crates/athena-tooling/tests/native_computer_use_dispatch.rs`
- `crates/athena-tooling/tests/native_computer_use_helper_protocol.rs`
- `docs/computer-use/m2-hardening-compatibility.md`
- `docs/computer-use/platform-backends-acceptance.md`

</details>

<details><summary>#74 · 84개 파일 · 공통 조상 f8f7496eea</summary>

- `.gitleaksignore`
- `athena-backend-handoff/athena-codex-ui/athena-preview.html`
- `athena-backend-handoff/athena-codex-ui/build.py`
- `athena-backend-handoff/athena-codex-ui/qa/local-ai-product-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/notebook-native-ipc-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/plugin-product-lifecycle-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/plugin-surface-fixture.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/plugin-surface-sdk-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/remote-compute-product-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/scientific-notebook-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/workspace-product-integration-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/workspace-shell-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/mcp-app-host.js`
- `athena-backend-handoff/athena-codex-ui/ui/native-compute.js`
- `athena-backend-handoff/athena-codex-ui/ui/native-local-ai.js`
- `athena-backend-handoff/athena-codex-ui/ui/native-notebook.js`
- `athena-backend-handoff/athena-codex-ui/ui/native-plugin-sdk.js`
- `athena-backend-handoff/athena-codex-ui/ui/native-workspace-bridge.js`
- `athena-backend-handoff/athena-codex-ui/ui/surface-notebook.js`
- `athena-backend-handoff/athena-codex-ui/ui/surface-sdk.js`
- `athena-backend-handoff/athena-codex-ui/ui/workspace-shell.css`
- `athena-backend-handoff/athena-codex-ui/ui/workspace-shell.js`
- `crates/athena-core/src/lib.rs`
- `crates/athena-core/src/surface.rs`
- `crates/athena-core/src/v040.rs`
- `crates/athena-providers/src/lib.rs`
- `crates/athena-providers/src/local_runtime.rs`
- `crates/athena-providers/tests/local_ai_runtime.rs`
- `crates/athena-runtime/src/engineering_v2_harness.rs`
- `crates/athena-runtime/src/lib.rs`
- `crates/athena-storage/src/desktop.rs`
- `crates/athena-storage/src/lib.rs`
- `crates/athena-storage/src/research_bundle.rs`
- `crates/athena-storage/tests/reproducible_research_bundle.rs`
- `crates/athena-tooling/src/compute/mod.rs`
- `crates/athena-tooling/src/compute/slurm.rs`
- `crates/athena-tooling/src/compute/ssh.rs`
- `crates/athena-tooling/src/compute/transfer.rs`
- `crates/athena-tooling/src/engineering_v2/mod.rs`
- `crates/athena-tooling/src/engineering_v2/pipeline.rs`
- `crates/athena-tooling/src/engineering_v2/stl_verify.rs`
- `crates/athena-tooling/src/engineering_v2/workflows.rs`
- `crates/athena-tooling/src/lib.rs`
- `crates/athena-tooling/src/notebook/kernel.rs`
- `crates/athena-tooling/src/notebook/mod.rs`
- `crates/athena-tooling/src/notebook/model.rs`
- `crates/athena-tooling/src/notebook/python_worker.py`
- `crates/athena-tooling/src/plugins/mod.rs`
- `crates/athena-tooling/src/plugins/sdk.rs`
- `crates/athena-tooling/tests/engineering_automation_v2.rs`
- `crates/athena-tooling/tests/plugin_sdk.rs`
- `crates/athena-tooling/tests/remote_compute_broker.rs`
- `crates/athena-tooling/tests/scientific_notebook.rs`
- `docs/compute/product-integration.md`
- `docs/compute/remote-compute-broker.md`
- `docs/engineering/automation-v2.md`
- `docs/engineering/support.md`
- `docs/notebook/native-ipc.md`
- `docs/notebook/scientific-notebook-runtime.md`
- `docs/plugins/product-lifecycle.md`
- `docs/plugins/sdk-guide.md`
- `docs/providers/local-ai-product-integration.md`
- `docs/providers/local-ai-runtime.md`
- `docs/research/reproducible-bundle.md`
- `docs/workspace/product-integration.md`
- `docs/workspace/variant-ui-contract.md`
- `examples/plugins/biosignal-stats/plugin.json`
- `examples/plugins/biosignal-stats/surface.html`
- `examples/plugins/biosignal-stats/tool.py`
- `examples/plugins/csv-experiment-compare/plugin.json`
- `examples/plugins/csv-experiment-compare/surface.html`
- `examples/plugins/csv-experiment-compare/tool.py`
- `examples/plugins/rc-circuit-analyzer/plugin.json`
- `examples/plugins/rc-circuit-analyzer/surface.html`
- `examples/plugins/rc-circuit-analyzer/tool.py`
- `src-tauri/frontend/native-assets/workspace.css`
- `src-tauri/frontend/native-assets/workspace.js`
- `src-tauri/src/native.rs`
- `src-tauri/src/native/compute.rs`
- `src-tauri/src/native/engineering_v2.rs`
- `src-tauri/src/native/local_ai.rs`
- `src-tauri/src/native/notebook.rs`
- `src-tauri/src/native/plugin_sdk.rs`
- `src-tauri/src/native/research_bundle.rs`

</details>

<details><summary>#75 · 3개 파일 · 공통 조상 796aa4e4b8</summary>

- `athena-backend-handoff/athena-codex-ui/qa/workspace-product-integration-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/native-workspace-bridge.js`
- `docs/workspace/product-integration.md`

</details>

<details><summary>#76 · 6개 파일 · 공통 조상 796aa4e4b8</summary>

- `athena-backend-handoff/athena-codex-ui/qa/notebook-native-ipc-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/native-notebook.js`
- `athena-backend-handoff/athena-codex-ui/ui/surface-notebook.js`
- `crates/athena-storage/src/desktop.rs`
- `docs/notebook/native-ipc.md`
- `src-tauri/src/native/notebook.rs`

</details>

<details><summary>#77 · 6개 파일 · 공통 조상 796aa4e4b8</summary>

- `athena-backend-handoff/athena-codex-ui/qa/plugin-product-lifecycle-test.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/plugin-surface-fixture.cjs`
- `athena-backend-handoff/athena-codex-ui/qa/plugin-surface-sdk-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/native-plugin-sdk.js`
- `docs/plugins/product-lifecycle.md`
- `src-tauri/src/native/plugin_sdk.rs`

</details>

<details><summary>#78 · 6개 파일 · 공통 조상 b2063e9c3f</summary>

- `athena-backend-handoff/athena-codex-ui/qa/remote-compute-product-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/native-compute.js`
- `crates/athena-tooling/src/compute/ssh.rs`
- `crates/athena-tooling/tests/remote_compute_broker.rs`
- `docs/compute/product-integration.md`
- `src-tauri/src/native/compute.rs`

</details>

<details><summary>#79 · 5개 파일 · 공통 조상 e141bdc0c1</summary>

- `athena-backend-handoff/athena-codex-ui/qa/local-ai-product-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/native-local-ai.js`
- `crates/athena-storage/src/desktop.rs`
- `docs/providers/local-ai-product-integration.md`
- `src-tauri/src/native/local_ai.rs`

</details>

<details><summary>#80 · 5개 파일 · 공통 조상 42ccd8bc23</summary>

- `athena-backend-handoff/athena-codex-ui/qa/engineering-agent-v2-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/native-engineering-v2.js`
- `crates/athena-runtime/src/engineering_v2_harness.rs`
- `docs/engineering/agent-execution-v2.md`
- `src-tauri/src/native/engineering_v2.rs`

</details>

<details><summary>#81 · 8개 파일 · 공통 조상 deb1e9ccd4</summary>

- `athena-backend-handoff/athena-codex-ui/qa/research-bundle-product-test.cjs`
- `athena-backend-handoff/athena-codex-ui/ui/native-research-bundle.js`
- `athena-backend-handoff/athena-codex-ui/ui/native-workspace-bridge.js`
- `crates/athena-storage/src/desktop.rs`
- `crates/athena-storage/src/research_bundle.rs`
- `crates/athena-storage/tests/reproducible_research_bundle.rs`
- `docs/research/bundle-product-integration.md`
- `src-tauri/src/native/research_bundle.rs`

</details>

## 최종 후보를 구성한 검증

Windows 초기 통합 실행은 11개 중 10개가 통과했다. 실패한 데스크톱 번들 시험 8개는 모두 테스트용 ACL 도우미 경로에서 멈췄다. Windows 전체 빌드, 네이티브 엔진과 별도 MCP 회귀는 통과했다. 후속 후보는 동일한 도우미를 테스트와 복구 subprocess에 명시적으로 전달한다. [실패한 Windows 단계](https://github.com/yanaire/athena/actions/runs/47232788165/job/144704122061)

macOS의 통합 소스에서 Rust workspace·desktop, 두 manifest의 fmt·Clippy, 선언·타입·생성 JS, SBOM 2종과 npm release contracts를 검사했다. 별도로 실제 Wasmtime 도우미와 Python·QuickJS 게스트, 등록 데이터셋을 첨부하는 합성 EMG, 로컬 Ollama 모델의 검색 및 스트리밍을 실행했다. DesktopStore 레이아웃 복원에는 기존 DB 스키마와 별도인 프로젝트별 비공개 JSON 파일을 사용한다. 공개 승인 판단은 최종 후보 SHA의 중앙 PR 검사와 남은 플랫폼 범위를 함께 따른다.

### Windows 설치 앱 경로 재검증

통합 후보 `8829346`에서 Windows의 데스크톱 Rust 시험 59개가 통과했다. 앞선 실행에서 실패했던 ACL 도우미와 복구 자식 프로세스 시험도 이 결과에 포함된다. 설치 파일의 네이티브 페이로드 검사 뒤 WebView2 시험이 첫 화면에 없는 대화 입력창을 기다리다 멈췄다. 실패 시점의 화면에는 프로젝트 생성과 Workspace·Conversation 전환이 표시됐다. [Windows 설치 시험 로그](https://github.com/yanaire/athena/actions/runs/47236586489/job/144717314778)

`4a55312`에서 설치 검사를 현재 사용 경로에 맞췄다. 첫 실행은 Workspace에서 프로젝트를 만들고 Conversation을 연다. 재실행은 복원된 프로젝트와 대화를 확인하고 해당 대화를 연다. 기존의 모델 응답·취소, 추론 없는 재생, PDF 페이지 실제 렌더링 검사는 그대로 실행한다. 같은 드라이버의 로컬 Chromium 시험에서는 첫 실행과 재실행의 추론 요청이 각각 2건과 0건이었고, 복원한 PDF 두 번째 페이지에서 어두운 픽셀 25,048개를 확인했다. 최종 후보의 두 운영체제 설치 결과와 영수증은 중앙 PR의 최종 검증 기록에 남긴다.

같은 `8829346`에서 Linux 네이티브 승인과 실제 solver, 합성 EMG 재현, 3개 OS 엔진, 브라우저 및 코드 검사가 통과했다. 독립 검토자는 권한 회수 시 고정 플러그인 탭을 정리하는 P2 수정도 다시 확인했다. [Linux 실제 실행과 입력·출력 해시](https://github.com/yanaire/athena/actions/runs/47236586489/job/144717314651)

GitHub가 기본 CodeQL을 먼저 등록하고 통합 PR 검사를 늦게 등록하는 동안, 통합 브랜치의 현재 SHA로 Verify Athena를 직접 실행할 수 있게 했다. `fc8bf50`에서 11개 작업이 모두 시작됐고, 뒤이어 같은 SHA의 정규 PR 실행도 등록됐다. 자동 검사는 기존 PR 경로를 쓰고, 수동 실행에서는 후보용 CodeQL 두 언어와 Linux 실솔버도 함께 실행한다. [직접 요청한 실행](https://github.com/yanaire/athena/actions/runs/47241305952) · [같은 SHA의 정규 PR 실행](https://github.com/yanaire/athena/actions/runs/47242373669)

### macOS 외부 도구 취소 영수증

통합 후보 `fc8bf50`에서 디버그 빌드의 macOS engineering 시험 파일을 기본 병렬 설정으로 반복했다. 독립 검토자의 보강 진단에서 80회 중 6회 취소 영수증의 출력 수집이 미완료였다. 여섯 번 모두 취소가 표시됐고 시간 초과는 없었으며 stderr 11바이트가 보존됐다. 기록한 테스트 자식은 반환 직후 종료된 상태였다. 다른 프로젝트에 대한 영향은 확인되지 않았다.

`0414116`은 macOS Engineering의 공통 실행 경로에서 프로세스를 생성하는 순간만 직렬화한다. 실행은 계속 병렬이며 대기 중 취소·기한 만료 시에는 자식을 시작하지 않는다. EOF를 확인하지 못했을 때 250ms 뒤 미완료로 표시하는 경계도 유지했다. 구현 담당자의 일반 시험 파일 반복에서는 수정 전 60회 중 3회, 수정 후 100회 중 0회가 실패했다. 대기 중 취소·기한 만료의 영수증 및 자식 미시작을 별도 단위 시험으로 확인했다. 범위는 같은 Engineering 실행 경로이며 노트북이나 임의 외부 프로세스 전체에 대한 OS 보장은 아니다.

### 설치 검사에서 실제 Python 계산과 화면 표시 구분

`511295b` 정규 PR의 첫 실행에서는 Windows 설치·재시작과 세 운영체제 엔진, Linux 실솔버가 통과했다. Mac에서는 실제 Python이 `drawing now`를 출력했지만, 15초 안에 노트북 화면에서 첫 PNG를 찾지 못해 DOM 시험이 중단됐다. 이 기록만으로 Python 계산, 프레임 전달, 렌더링 중 지연된 단계를 특정할 수는 없다. [첫 Mac 실행](https://github.com/yanaire/athena/actions/runs/47245308686/job/144747131434)

같은 커밋에서 로컬 실제 Python 시험 20회와 CI의 Node 24.22.3·해시 고정 과학 패키지를 사용한 별도 12회는 모두 통과했다. 각각 새 Matplotlib 설정 디렉터리를 사용했다. 별도 로컬 계측에서 표준 출력 후 첫 PNG가 10.0–11.7초, 같은 커널의 두 번째 PNG가 약 0.27초에 도착했다. 첫 실행에서 macOS 글꼴 목록을 조회하는 것도 관측했다. 호스팅된 첫 실패의 정확한 기전은 확인되지 않았다.

`0338d72`는 이 시험에서 커널 시작, 각 셀의 실제 실행, 완료 뒤 화면 표시를 따로 확인한다. 시작 기한 15초, 셀 실행 기한 30초는 네이티브 제품의 기본값을 따른다. PNG·표의 DOM 검사는 기존 15초와 바이트·해시·내용 검사를 유지한다. Python 오류나 조기 종료는 셀 이름과 실패 단계로 즉시 보고한다. 과학 Python을 지정하지 않았고 지원되는 환경도 없으면 기존 fixture를 허용한다. 명시한 Python이나 실제 설치한 패키지가 고장 난 경우 시험은 오류를 드러낸다.
