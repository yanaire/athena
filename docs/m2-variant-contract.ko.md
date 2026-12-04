# Variant implementation handoff — integrated Workspace

기준은 `863084a`의 [workspace shell](../athena-backend-handoff/athena-codex-ui/ui/workspace-shell.js), [native product bridge](../athena-backend-handoff/athena-codex-ui/ui/native-workspace-bridge.js), [desktop host integration](../athena-backend-handoff/athena-codex-ui/integrations/native-desktop.js), [structural CSS](../athena-backend-handoff/athena-codex-ui/ui/workspace-shell.css), [native state adapter](../athena-backend-handoff/athena-codex-ui/ui/native-workspace-state.js)다. 구조/accessibility/selection의 상세 schema는 [기존 contract](workspace/variant-ui-contract.md)을 따른다.

## Mount와 ownership

Desktop host는 root `AthenaNativeWorkspaceBridge.mount(host, services)`를 호출하고 `bridge.ready`를 기다린다. `native-desktop.js`는 다음 services를 실제로 주입한다.

| Service | 계약 |
|---|---|
| `snapshot` | 현재 native bootstrap 결과. `workspaceShell`이 켜져 있을 때 Workspace 진입 버튼을 보여준다. |
| `invoke(command, args)` | `native_` prefix를 붙여 Tauri core invoke. Project/chat/publication/workspace-state service 경로. |
| `invokeNative(command, args)` / `invokeBlob(command, args)` | Tauri native 또는 blob command를 직접 호출. 해당 adapter가 필요한 renderer에 한해 전달. |
| `navigate(command, args)` | 기존 desktop navigation/controller로 프로젝트 또는 세션 변경. |
| `workspaceState` | 프로젝트별 `read`, coalescing `queue`, `flush`를 제공하는 `AthenaNativeWorkspaceState`. |
| `onSendToAgent(selection)` / `askBot(text)` | SelectionContext를 chat composer로 넘기는 host callback. 이 데스크톱 host에서는 JSON selection을 composer에 넣는다. 자체 Agent/Tool 실행으로 오해하지 말 것. |
| `mountChat(host, context)` | 선택된 conversation tab 안에 독립 transcript, draft, Send 버튼, Full conversation 이동을 붙인다. `send(value, {workspaceTab:true})`는 transcript를 해당 탭에 표시하면서 full composer의 초안을 보존한다. |

Shell은 여섯 direct slot과 탭·split·dock·resize·keyboard behavior를 소유한다. Bridge는 project catalog, IPC와 renderer lifecycle을 소유하고, 각 viewer/renderer는 surface host 내부 UI를 소유한다. Variant는 shell의 DOM을 다시 만들거나 callback을 대체하지 않고, presentation과 사용자에게 보이는 상태 문구를 구현한다.

Project boundary는 hard requirement다. Project switch/close 시 bridge는 해당 project scope와 surface signal을 retire하고 늦게 끝난 renderer mount/callback을 폐기한다. Bridge가 제공한 project API와 `tab` 값은 복사본이며, 선택·artifact handoff의 project/version/hash를 바꾸지 않는다.

## Exact UI and data interface

| UI contract | 정확한 식별자/행동 |
|---|---|
| Shell root | `section[data-athena-component="workspace-shell"]`; host는 bounded block size 제공 |
| Direct slots 순서 | `activity-bar`, `project-explorer`, `workspace-center`, `inspector`, `execution-panel`, `status-bar`; slot과 component 값이 각 slot 이름 |
| Work areas | Activity별 resource kind filter. Explorer resource button은 `open-resource`; center tablist는 `role=tablist`; tab은 `role=tab`; surface는 `role=tabpanel` |
| Layout controls | `data-athena-split="single|horizontal|vertical"`; `primary|secondary` groups. Shell controller가 split, panel, tab, docking 상태를 변경 |
| Panel geometry | controller `setPanel("explorer"|"inspector"|"execution", { sizeRatio, collapsed })`; shell은 `--athena-explorer-track`, `--athena-center-track`, `--athena-inspector-track`, `--athena-main-track`, `--athena-execution-track`을 계산해 inline style로 설정 |
| Tab/surface state | `data-athena-kind`, `data-athena-tab-id`, `data-athena-pinned`, `data-athena-dirty`; surface `data-athena-state="loading|ready|unavailable"` |
| Main actions | `activity`, `split`, `open-resource`, `activate-tab`, `pin-tab`, `close-tab`, `move-tab`, `dock-chat`, `undock-chat`, `toggle-panel`, `send-to-agent`, `send-to-tool`; bridge는 renderer 내부 명령도 `data-athena-action` 사용 |
| Job result | `job-status` 행과 receipt별 `data-athena-action="open-execution-result"`. open handler는 receipt를 검증하고 같은 edition tab을 재사용 |
| Selection | `setSelection`, `sendToAgent`, `sendToTool`; `ArtifactRef` project/artifact/version/hash pin 및 provenance schema는 [selection contract](workspace/variant-ui-contract.md#selectioncontext-handoff) 그대로 사용 |

Shell CSS가 직접 필요로 하는 세 inherited theme tokens는 `--ac-canvas`, `--ac-text`, `--ac-accent`다. Surface CSS도 현재 host theme의 `--ac-surface`, `--ac-surface-subtle`, `--ac-surface-hover`, `--ac-text-secondary`, `--ac-muted`, `--ac-line`, `--ac-border`, `--ac-status-ok[-bg]`, `--ac-status-err[-bg]`를 참조한다. 이 값은 앱의 light/dark theme root에서 온다. 새 토큰 이름을 도입할 때는 두 theme와 surface CSS 사용처를 함께 맞춘다.

Boolean data attribute는 문자열 `"true"`/`"false"`; state는 `hidden`와 위에 적힌 lifecycle 값을 사용한다. CSS에서 `[hidden]`을 되살리지 말 것. Shell의 accessible name, role, order는 고정이다. Tab list는 Left/Right, Home/End로 탐색하고 tab focus는 roving tabindex. Resize handle은 focusable `role=separator`, orientation/value, pointer capture와 Arrow key resize를 유지한다. Panel toggle `aria-expanded`; activity/split/pin `aria-pressed`와 visible focus를 보존한다.

## Persistence, receipts, and permissions

Desktop production path는 localStorage-only가 아니다. Bridge state 변경은 native workspace state adapter가 debounce/coalesce하고 `native_workspace_state_save`로 저장한다. Restore는 `native_workspace_state_load`, app shutdown handshake는 flush 후 `native_workspace_state_flushed`를 호출한다. Rust는 active project/session, state version/schema, 탭 reference 수/길이, panel ratios 및 draft 소유권을 확인한다. State는 SQLite가 아니라 private project directory의 hash-named JSON file에 기록한다. 임시 파일을 같은 디렉터리에 만들고 내용을 sync한 다음 atomic persist한다. Renderer state, selection, process handles, live Python kernel은 저장하지 않는다. Restart 후 layout/drafts 복구, catalog 재조회, receipt-backed resource remount가 가능하다. Missing/foreign reference는 unavailable/거부로 표시한다.

Workspace 저장에 실패하면 기존 탭/context를 닫거나 project navigation으로 버리지 않는다. Close handshake는 request ID와 save 결과를 native host에 답하며 실패/timeout이면 종료를 막고 다시 시도하게 한다. `167ea87`의 자동 browser fixture는 저장 실패와 retry를 확인했다. Worker의 packaged macOS acceptance는 close failure 뒤 창을 유지하고 성공적인 retry 후 재시작했을 때 tab 2개, split, draft가 되살아나는 것을 직접 확인했다. 재시작 복구 대상은 파일에 저장된 layout과 draft이며 renderer나 실행 중 process 상태는 포함하지 않는다.

Variant가 보여주는 permission/confirmation UI는 실제 service outcome을 따라야 한다. Engineering 실행은 digest-bound plan preview와 native operator approval 후 one-shot grant를 발급한다. Notebook local Python은 사용자가 선택한 interpreter/kernel을 명시적으로 시작 승인하며 Python 자체는 OS account와 같은 trust boundary다. Plugin은 plugin manifest의 scoped grants 및 opaque-origin surface bridge를 사용한다. Remote compute는 승인된 SSH host key, non-replayable job, chunk size/hash 검사를 사용한다. Research bundle은 export/import preview digest에 대한 동의와 path/secret/quota validation을 거친다. Loading, denied, interrupted, failed, integrity mismatch, completed states를 success로 합치지 않는다.

## Responsive behavior and evidence

Shell stylesheet에는 breakpoint 수치가 정의돼 있지 않다. Slots는 `minmax(0, …)`, `min-inline-size: 0`, `overflow: auto`로 좁아지는 패널에서 content scroll을 허용한다. Activity/navigation, tab focus, split-pane 선택은 shell controller가 제공한다. Variant handoff는 새로운 자동 panel-collapse breakpoint나 모바일 nav pattern을 contract로 요구하지 않는다. 만약 디자인에서 추가한다면, native host의 narrow width에서 focus order와 resize/split controls가 계속 조작되는 viewport 캡처 및 실제 interaction proof를 함께 제공해야 한다.

각 surface는 empty, loading, unavailable, permission denied, interrupted/error, successful artifact/receipt state를 사용자에게 구분해 보여야 한다. Receipt/hash/edition 정보를 확인할 수 있는 위치를 제공하되, 이를 과학적 정확성 badge로 표현하지 않는다. Variant 작업 완료 evidence는 native desktop 창 캡처와 좁은 viewport, mouse/keyboard 탭·dock·panel 조작, permission refusal 및 저장오류 상태를 포함한다. 현재 source의 narrow viewport 계약에는 고정 breakpoint 수치가 없다. 통합 commit의 기존 tests/fixture 숫자는 미실행 상태에서 이 디자인 acceptance를 대체하지 않는다.

### 네이티브 플러그인 탭

활성화한 플러그인이 승인된 호출 결과를 열면 그 호출 ID와 패키지 SHA-256을 기준으로 Workspace 탭을 연다. 저장한 탭을 복원할 때도 native broker가 현재 권한과 결과를 다시 조회한다. 서드파티 콘텐츠에 Tauri API를 넘기지 않는다. 불투명 출처의 게스트가 보안 확인을 통과하면 메시지 포트로 승인된 데이터와 선택을 교환한다. 하위 프레임에서 네이티브 IPC가 보이면 검증된 결과를 호스트의 읽기 전용 화면으로 표시한다.
