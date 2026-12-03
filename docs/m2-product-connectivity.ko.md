# M2 제품 연결성 감사

기준: `origin/integration/athena-v0.4.0` (`5edbffa`, 2026-12-04 로컬 checkout). 이 문서는 코드가 확인되는 연결과 기존 문서가 주장하는 QA를 구분한다. `docs/workspace/product-integration.md`의 TAP 표는 이 브랜치의 기존 명세이며, 이번 감사에서 전체 UI QA를 재실행하지 않았다.

## M2 통합 트랙 #70–#81

PR 메타데이터와 현재 checkout(`5edbffa`)의 코드/기존 문서를 함께 확인했다. #70–#79의 주요 변경은 integration history에 들어와 있지만 #80/#81은 checkout의 base SHA와 동일한 open Draft PR로, 아직 이 checkout 소스에 포함되지 않았다. #74는 개별 기능이 아니라 통합 PR이므로 아래 12행은 PR 트랙 수이며, 12개의 독립 런타임 기능 수라는 뜻은 아니다.

| PR | 기능 / 화면 → IPC | 런타임 → 결과 및 저장 | checkout 판정 |
|---|---|---|---|
| #70 | Remote Compute Broker core; 아직 UI/IPC 없음 | SSH/Slurm route, pinning, bounded transfer core | 코드가 포함됨. 실 HPC/Slurm은 Pending |
| #71 | Local AI Runtime core; 아직 UI/IPC 없음 | loopback discovery, capability probes, permission lifecycle, benchmark | 코드가 포함됨. MLX/CUDA/ROCm hardware는 Pending |
| #72 | `project.athena` bundle core; 아직 제품 UI/IPC 없음 | versioned archive, hash seal, validation, atomic staging/recovery | 코드가 포함됨. 저장 계층은 구현, native product path는 #81에서 별도 연결 |
| #73 | Engineering Automation v2 core; agent UI/IPC 연결은 #80 | grants + host tools/ngspice/SciPy/STL/ML, `ExecutionReceipt` 및 artifact publication | core가 포함됨; Windows external solver unsupported, FreeCAD 실행파일은 환경별 |
| #74 | 통합 umbrella: #67–#73 범위 요약 및 release gates | 개별 runtime이 아닌 여러 트랙의 통합/QA | open Draft umbrella. PR description 기준 physical device, hosted API, registry 등 gate는 pending |
| #75 | Workspace shell 및 17 surface bridge; project commands와 catalog service | Renderer mount, project-scoped lifetime, handoff, layout/draft restore | 구현 및 fixture QA가 checkout에 있음. 기존 결과: product 25/25, shell 10/10 |
| #76 | Notebook UI adapter가 `native_notebook_*` 호출 | NotebookService: 저장/열기, ipynb import/export, Python kernel, cell stream, history, output publication | 소스 모듈/adapter는 있음. **`main.rs` invoke handler에 `native_notebook_*`가 없어 desktop IPC 연결 누락** |
| #77 | Plugin surface SDK adapter; `native_plugin_sdk_*` | project grants, guest invoke/read, sandboxed opaque-origin iframe, published artifact receipt | 코드/handler 등록 확인. 플랫폼 불가 상태는 fail-closed라고 PR handoff에 기록 |
| #78 | Remote Compute UI 및 `native_compute_*` 10 commands | 승인 host pin → discovery/job → cancel/reconnect/download; hash-verified `DesktopStore::publish` | code path가 integration에 있음. 실 HPC/Slurm acceptance는 Pending |
| #79 | Settings > Models, `native_local_ai_*` 7 commands | Local runtime discovery/probe/benchmark/project profile | code path가 integration에 있음. MLX/Metal/CUDA/ROCm PendingHardware |
| #80 | Engineering agent UI, 4 project-scoped native IPC command wrappers | `EngineeringV2Service`는 selected-project check, plan digest check, native confirmation, one-shot grant 후 harness execute; receipts 읽기 제공 | fetched source에 있음. **명령은 `src-tauri/src/main.rs`에 미등록**(모듈 주석도 “Wave 8 registers the commands”). 현재 native invoke path/fixture QA와 구분 필요 |
| #81 | Project Explorer의 research bundle UI, 5 native IPC command wrappers | project-scoped export/import preview, atomic import, verify/reproduction; `project.athena` 저장 및 receipts | fetched source에 있음. **명령은 `src-tauri/src/main.rs`에 미등록**. UI/서비스 fixture 통과가 Tauri 실제 invoke 등록을 증명하지 않음 |

PR #80 head `dd46f4e6…`, #81 head `16ca1772…`의 실제 branch 소스를 `git show origin/<branch>:<path>`로 확인했다. #80 `native/engineering_v2.rs`는 4개의 `#[tauri::command]` wrapper를 정의하고, 서비스 실행은 project selection과 digest-bound preview confirmation을 검사한다. #81 `native/research_bundle.rs`는 5개 command wrapper와 project-scoped bundle service를 정의한다. 두 branch의 `src-tauri/src/main.rs` 모두 `generate_handler!`에 이 명령을 등록하지 않는다. 각 모듈은 명령 등록을 “Wave 8”에 남겼다고 주석 처리한다. 따라서 PR 설명에 적힌 portable UI/native product QA는 handler가 연결된 실제 desktop end-to-end acceptance와 같지 않다. PR branch 별도 fixture QA 결과(각 PR description의 테스트 수)는 코드에서 독립 재실행하지 않았다.

M1/M2 native capability 확인: `crates/athena-core/src/desktop.rs::NativeCapabilities`와 `src-tauri/src/native.rs::native_snapshot`에는 `engineeringV2`, `researchBundle`, `notebook`, `pluginSdk`, `remoteCompute`, `localAi`, `computerUse` capability flag가 없다. `optimize`, `extensions`, `engineeringRuns`는 이전 native workflow 기능이며 이 새 IPC track의 등록 여부를 나타내지 않는다. Tauri `main.rs`에서도 notebook/engineering_v2/bundle 명령이 누락되어 있다. UI가 별도 `invoke` capability probe를 하지 않는 한 snapshot flags만으로 이 M2 기능 존재를 feature-gate할 수 없다.

## 기존 제품 연결 기능별 UI → IPC → runtime → receipt/persistence

| 기능 | UI → IPC | 런타임·결과 | 영속성·판정 |
|---|---|---|---|
| 프로젝트 탐색·전환 | `native-workspace-bridge`의 `bootstrap`, `create_project`, `select_project` | Rust native host가 선택 프로젝트 스냅샷 제공 | workspace DB가 프로젝트/세션 소유. UI 카탈로그는 스냅샷에서 재구성. 경로 연결 확인 |
| 탭·분할·도킹 | shell controller; 제품 bridge의 renderer mount | 뷰는 project-scoped lifetime과 abort signal 사용 | 레이아웃/초안은 `athena:workspace-product:v1:<projectId>` 로컬 저장. 현재 native IPC가 레이아웃을 저장하지 않음 |
| 채팅 | `native_send`, `native_cancel`, `native_replay`; conversation ID는 session ID | native runtime/provider가 모델 실행, event stream 및 replay 제공 | 세션/메시지 이력은 native store. bridge의 채팅 draft는 별도 UI 저장 |
| 연구 Inspector / handoff | shell의 `sendToAgent`·`sendToTool`; 선택은 명시적 IPC가 아니라 renderer callback 경로 | artifact edition pin과 선택 provenance를 bridge/shell이 검증 | 선택 자체는 저장하지 않음. 프로젝트/버전/hash 일치 검증 경로 문서화됨 |
| Dataset catalog / 등록 | `native_blob_list`, `native_blob_register_dataset`, `native_blob_metadata` | Rust blob store가 포맷과 edition metadata 제공 | blob edition은 프로젝트 저장소, UI catalog는 재조회. receipt 수준 연결 확인 |
| CSV viewer | `native_blob_read_range` | 범위 reader로 CSV surface에 필요한 구간 전달 | 등록된 immutable blob edition에서 읽음. selection handoff는 row range/columns; receipt는 원 edition |
| Biomedical signal | `native_blob_signal_viewport` | signal viewer에 채널 viewport 전달 | blob edition에 고정. selection은 channels와 선택적 seconds interval |
| NIfTI viewer | `native_blob_nifti_slice` 및 등록된 MIP/overview/MPR 명령 | Rust가 요청 plane/overview/MPR를 계산·반환 | blob edition/hash가 원본 pin, plane manifest digest는 provenance. 실제 렌더링은 surface |
| PDF/publication | `native_publication_list`, `native_publication_read`, `native_publication_pdf` | byte count/hash 검증 후 PDF mount | project/name/version/hash publication receipt로 읽기 고정. mismatch 시 unavailable 처리 |
| Manuscript / engineering result | publication reader와 `native_engineering_*`; open-result callback가 receipt 대조 | engineering run/config/status/submit/chat가 runtime에 연결되고 output은 publication receipt로 발행 | project-scoped publication receipt 및 실행 입력 pin. 서로 다른 edition은 별도 탭 |
| Literature / research flow | `native_paper_search`, `native_research_board`, citation/research API; flow inspector는 graph node 선택 | discovery receipts와 workflow renderer 결합 | 저장된 discovery/research receipts. flow UI 전체가 native 명령 하나로 구동되는 구조는 아니며 여러 command/API 결합 |
| Notebook / Plugin surfaces | Notebook IPC 존재(아래 주의); plugin surface는 SDK/bridge mount | notebook runtime은 커널 승인·실행·stream 이벤트와 산출물 생성; plugin guest는 SDK lifecycle | notebook document/output은 프로젝트 저장 + publication receipt. plugin grant/guest document의 native durable receipt 경로는 이 감사에서 완전 추적하지 못함 |

### 구현 경계와 누락

- `src-tauri/src/main.rs`의 Tauri handler 목록에는 blob, publication, engineering, research API와 core chat 명령이 등록되어 있다. 이는 호출 가능성의 증거이며 화면에서 모두 도달된다는 단독 증거는 아니다.
- `src-tauri/src/native.rs`에는 `notebook` 모듈이 있으나 현재 `main.rs`의 `generate_handler!` 목록에는 `native_notebook_*`가 보이지 않는다. 따라서 notebook Rust 구현을 Tauri IPC 경로 완성으로 판정하지 않는다. UI의 `native-notebook.js`가 호출하려는 명령이 실제 desktop handler에 등록되었는지 해결이 필요하다.
- #64는 open Draft, mergeable, base `main`, head `a71d3b762281…`인 독립 track이다. fetched source에서 `#![forbid(unsafe_code)]`, helper-backed AX/SCK와 UIA/WGC probe, `DisabledByDefault` backend descriptor 및 Linux `UnverifiedOnLinuxHost` 상태를 확인했다. 코드 주석은 이 모듈이 native input hooks를 설치하거나 desktop connection을 열지 않는다고 명시한다. Dispatch는 window scope + exclusive expiring lease, fresh single-use observation, digest/action/target/lease bound approval, risk gate, cooldown, serialized emergency-stop gate를 확인하고 매 시도 receipt를 감사 이력에 남긴다. uncertain delivery는 lease를 revoke하고 해당 receipt sequence에 대한 operator review 전 dispatch를 막는다. FreeCAD fallback은 진입 시 lease/grant를 revoke하고 takeover 시 cancellation, recovery 때 task ladder 재-probe를 요구한다. CAD/STL verifier는 별도 pure Rust bounded parser로 geometry summary와 input SHA-256을 반환한다; 이 verifier output 자체가 publication receipt라는 근거는 확인하지 않았다. PR description은 Linux test/benchmark pass를 주장하지만 physical macOS AX/SCK와 Windows UIA/WGC acceptance는 **pending**이며 기능은 기본 비활성이다. 현재 CI checks/review thread를 조회하지 않아 green 판정하지 않는다. [PR #64](https://github.com/yanaire/athena/pull/64)
- #80/#81은 open Draft이며 integration base SHA `5edbffa…`가 이 checkout HEAD와 같다. 실제 source files는 존재하지만 `main.rs` invoke handler 등록이 빠져 있으므로 native Tauri 경로는 미완성이다. [#80](https://github.com/yanaire/athena/pull/80) · [#81](https://github.com/yanaire/athena/pull/81)
- 외부 managed blob store, 실제 패키지 앱의 macOS/Windows end-to-end 및 모든 plugin guest persistence는 이 문서에서 증명하지 않는다. UI 문서의 Node fixture QA는 native app 실기기 통합 결과와 동일하지 않다.

## 확인한 기존 명세

- [Workspace product integration](workspace/product-integration.md): 17개 기능 registry, ArtifactRef/SelectionContext, 프로젝트 격리, restart persistence 및 fixture QA 주장.
- [Variant UI contract](workspace/variant-ui-contract.md): shell DOM, accessibility, layout state, selection schema 및 theme tokens.
- [M2 acceptance](M2-ACCEPTANCE.md)와 [M2 process contract](M2-PROCESSES.md): 구형 PI 기반 M2 orchestration acceptance. v0.4.0 제품 shell의 현재 IPC 연결을 증명하는 문서는 아니다.

`12개 M2 기능`이라는 별도 canonical 목록은 이 checkout 문서에서 찾지 못했다. 표는 기존 registry의 제품 경로를 감사 목적으로 묶어 제시하며, 기능 개수를 새 acceptance 기준으로 선언하지 않는다.
