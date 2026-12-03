# Variant 구현 handoff: Athena workspace

기준 구현은 [workspace shell contract](workspace/variant-ui-contract.md), [product bridge](workspace/product-integration.md), [shell source](../athena-backend-handoff/athena-codex-ui/ui/workspace-shell.js), [bridge source](../athena-backend-handoff/athena-codex-ui/ui/native-workspace-bridge.js)다. Variant는 이 계약을 스타일링하고 화면별 빈 상태/오류 표시를 보완한다. DOM 구조와 명령 이름을 새로 정하지 않는다.

## 소유권과 구성요소

| 영역 | 구현 소유자 | Variant 작업 |
|---|---|---|
| 6개 shell slot: activity bar, project explorer, workspace center, inspector, execution panel, status bar | shell | slot/component/data 속성으로 스타일링. 순서와 접근성 역할 유지 |
| 프로젝트/catalog 연결 및 renderer mount | native workspace bridge | project 상태/edition을 읽고 UI 데이터는 bridge API에서 소비 |
| CSV, signal, NIfTI, PDF, literature, manuscript, notebook 등 surface 본문 | 해당 renderer | surface host 내부만 스타일링. unmount 및 unavailable 상태는 호스트 의미 보존 |
| 탭/분할/도킹/패널 크기/키보드 포커스 | shell controller | 외형만 변경. interaction을 CSS 장식으로 대체하지 않음 |
| 실행 상태 및 receipt 열기 | bridge + shell job panel | `job-status`, `open-execution-result` action으로 표시 |

shell controller는 `window.AthenaWorkspaceShell.mount(host, { projectId, ...options })` 반환값을 통해 `setPanel`, 탭, selection, job 동작을 노출한다. 구조를 직접 재생성하거나 shell 버튼의 동작을 덮어쓰지 않는다. Bridge는 `window.AthenaNativeWorkspaceBridge.mount(host, services)` 후 `ready`를 기다리고, `project.listResources()`/project API를 사용한다. 프로젝트 전환 시 API 객체는 retire되므로 이전 project API를 캐시해 쓰면 안 된다.

## 스타일 계약

- 필수 theme tokens: `--ac-canvas` (배경), `--ac-text` (전경), `--ac-accent` (키보드 focus와 resize 강조). 상속 변수로 shell root에 제공한다.
- 안정적 selector: `data-athena-slot`, `data-athena-component`, `data-athena-action`, `data-athena-kind`, `data-athena-state`, `data-athena-collapsed`, `data-athena-split`, `data-athena-active`.
- 상태 값은 문자열 boolean (`"true"`/`"false"`)이다. `hidden`은 실제 접힘/비활성 panel과 surface 상태에 쓰이며 CSS에서 노출 상태를 임의 override하지 않는다.
- geometry는 shell의 다섯 grid track custom property가 제어한다. 크기 조절은 controller `setPanel(panel, { sizeRatio, collapsed })`; 트랙을 CSS에서 고정해 resize를 끊지 않는다.
- surface는 host의 `data-athena-state="loading|ready|unavailable"`를 따른다. 장착 전, 리소스 부재, 검증 실패를 각각 사용자에게 식별 가능하게 표시한다. bridge가 탭을 unavailable로 만든 경우 내용을 추측해 복구하지 않는다.

## 데이터/선택 handoff

Artifact edition pin은 `{ projectId, artifactId, version, sha256 }`를 사용하며 SHA-256은 lowercase 64 hex다. Renderer selection은 mounted edition을 검증한 뒤 Inspector의 `send-to-agent` 또는 `send-to-tool` callback에 전달한다. selection은 여섯 required field (`projectId`, `artifactId`, `artifactVersion`, `sha256`, `sourceKind`, `provenance`)와 kind별 좌표를 갖는다. UI에서 가공해 project/version/hash를 바꾸지 않는다. 지원하는 선택 종류는 CSV range, signal interval/channels, NIfTI slice, literature passage, manuscript section, research graph node, engineering artifact, experiment result다. Selection은 layout persistence 대상이 아니다.

Notebook adapter의 호출 규약은 `native_notebook_*`이나, 감사한 기준 `main.rs` handler 목록에는 notebook 명령 등록이 없다. 이 연결을 desktop 실행 가능하다고 디자인 산출물에서 약속하지 말고, native command registration이 해결된 뒤 QA에서 확인한다.

## 반응형 및 접근성 제약

현재 shell contract에는 breakpoint 숫자나 자동 재배치 breakpoint가 정의돼 있지 않다. 그러므로 특정 px 값을 acceptance로 단정하지 않는다. Variant는 host에 bounded block size를 주고, 사용 가능한 폭이 줄어도 shell의 panel collapse, single/split 전환, scroll 및 overflow가 조작 가능하도록 시안을 맞춘다. 최종 breakpoint와 좁은 화면에서의 자동 collapse 여부는 UI owner가 구현과 viewport 증거로 확정할 항목이다.

- 기존 tablist의 ArrowLeft/ArrowRight, Home/End, roving tabindex를 보존한다.
- panel toggle의 `aria-expanded`, activity/split/pin의 `aria-pressed`, resize separator의 orientation/value를 숨기거나 중복된 포커스 대상으로 만들지 않는다.
- 키보드 focus indicator는 `--ac-accent`를 이용해 식별 가능해야 한다. 버튼 hit area를 아이콘만큼으로 축소하지 않는다.
- `data-athena-component` 구조를 보존한다. 테스트가 확인하는 shell DOM/role/name 계약은 [variant-ui-contract.md](workspace/variant-ui-contract.md)에 있다.

## 완료 증거

Variant PR에서 최소한 desktop 및 narrow viewport 캡처, 탭 이동/분할/도킹/패널 resize를 마우스와 키보드로 확인한 결과, loading/unavailable 상태, focus 및 aria 상태 확인을 남긴다. 기존 문서가 기록한 workspace product QA 25/25와 shell QA 10/10은 별도 fixture 실행 결과이며 이번 Variant 변경의 검증으로 재사용할 수 없다.
