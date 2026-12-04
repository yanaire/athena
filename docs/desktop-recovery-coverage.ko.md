# Desktop Recovery 제품 연결 범위

기준: 이 작업 트리의 `e706201` 기반 소스와 작업 중인 변경사항을 정적으로 확인했다. 아래는 코드 경로의 존재 및 기존 문서에 기록된 증거다. **이번 recovery 빌드의 설치 앱 실기기 통과 결과가 아니다.** 각 실제 검증 결과는 빌드 식별자, 환경, 조작과 관찰을 별도로 기록해야 한다. 자세한 이전 근거는 [M2 제품 연결성](m2-product-connectivity.ko.md), [지원 범위](engineering/support.md), 이전 후보의 `m2-candidate-e706201/검증결과.md`를 참조한다.

## 요청과 현재 연결

| 영역 | 현재 코드에서 확인한 경로 | 남은 범위와 증거 구분 |
|---|---|---|
| 앱 셸 | 48px 아이콘 레일, 프로젝트 폴더와 연구팀을 전환하는 Explorer, 중앙 편집기 및 선택형 Inspector를 같은 셸에 배치한다. 기존 대화도 같은 중앙 영역을 사용한다. | 기존 프로젝트별 탭, 분할, 데이터 판본과 세션 식별자를 그대로 복원한다. 빈 편집 그룹은 단일 창으로 복구한다. |
| Agents와 시간순 활동 | `src-tauri/src/main.rs`에 bot CRUD/session/send, team 및 conversation send가 등록돼 있다. `integrations/native-desktop.js`에는 bot 역할 선택과 runtime 상태 처리가 있다. 이전 M2 문서는 대화·bot 저장, 미션 checkpoint 및 fixture 기반 채팅 검사를 기술한다. | 등록된 IPC나 bot selector는 실행 이벤트를 실제 시간순으로 통합하고 병렬 worker, 승인, 중간 산출물을 각각 보여준다는 증거가 아니다. 이벤트 출처와 순서를 검토하고 모델이 작성한 계획과 실행 영수증을 구별해야 한다. 숨겨진 추론이나 시스템 프롬프트는 표시하지 않는다. |
| Scientific data | `native_blob_*` 등록에는 import, dataset 등록, range, signal viewport, NIfTI slice/MIP/overview/MPR, 취소와 무결성 검사가 있다. Workspace는 CSV·signal·NIfTI 선택의 프로젝트, 판본, 해시 및 좌표를 검증한다. | 이 코드만으로 모든 대용량 파일, UI zoom/pan, oblique 조작, 실제 장비 정확도 또는 임상 사용을 검증한 것은 아니다. 이전 후보의 macOS 합성 2채널 선택 전달과 Rust/UI 검사는 해당 조건의 이력이다. |
| Notebook | `ui/surface-notebook.js`에는 Run All, interrupt, restart, output publication 제어가 있고 `main.rs`는 create/open, kernel, execute, variables, history, 첨부 및 publication IPC를 등록한다. | 이전 후보에서 실제 Python 실행과 중단·재시작 등을 확인했으나 recovery 앱의 GUI→IPC→실행→저장 검증은 별도다. 커널과 메모리 변수는 앱 재시작 후 복원되지 않으며 임의 Python은 OS 사용자 권한으로 실행된다. |
| Engineering | `native_engineering_v2_*` capability/plan/execute/receipts가 등록돼 있다. 기존 문서는 native 승인, receipt와 판본이 연결된 결과 surface 및 Linux 실 solver 범위를 기록한다. | 설치 여부·플랫폼별 지원을 실제 capability에 근거해 표시한다. Windows 외부 solver 격리는 미지원이다. 기존 Linux/macOS solver 결과는 이 빌드에서 모든 도구가 검증됐다는 뜻이 아니다. |
| Literature | `native_paper_search` 등 연구 API와 기존 evidence/PDF 연결 경로가 있다. 기존 문서는 project/edition에 묶인 evidence, PDF 해시 검사와 citation 검사를 설명한다. | 이전 live 실행은 Crossref 메타데이터 2건 범위다. 전체 제공자, 최신 네트워크 상태, 모든 citation과 논문 주장 진실성은 검증되지 않았다. |
| Plugins와 승인 | `native_plugin_sdk_*`는 discovery, validation, install, permission, enable, invoke, surface, read 및 uninstall을 등록한다. 기존 surface host 문서는 opaque-origin iframe과 MessageChannel broker 경계를 설명한다. | 승인 UI는 실제 broker의 결과에 연결되어야 하며 표시만으로 권한을 부여하면 안 된다. 기존 문서의 plugin 실행 flag는 Linux 대상이다. macOS WebKit의 해당 조건은 검증된 읽기 전용 결과 fallback이며 활성 guest 성공이 아니다. 신규 빌드에서 보안 경계와 lifecycle을 재검증해야 한다. |
| Devices와 compute | `native_compute_*`는 target 등록, host key 승인, discovery, submit, 상태·로그·취소·재연결·download를 등록한다. `native_local_ai_*`는 검색, probe, 모델 선택과 하드웨어 상태를 제공한다. | 기존 문서상 원격 제출은 승인 후에도 `compute_pending`이다. 실제 SSH/HPC/Slurm 제출 및 GPU 가속은 이력에서도 미확인이다. 등록된 target이나 local profile을 연결됨으로 표시하지 않는다. |
| Settings | `ui/settings.js`와 native settings 경로가 존재하며 local AI IPC가 등록돼 있다. | 각 설정 항목의 실제 저장, 비밀값 처리, 재시작 복원과 모든 요청 카테고리 연결은 각각 검증해야 한다. 화면의 입력 필드만으로 저장 성공을 주장하지 않는다. |

## 실제 수정과 근거

[Lucian의 고정 원본과 Athena 구현 위치](lucian-components.ko.md)에 컴포넌트별 채택 범위를 기록했다. 프로젝트 탐색과 대화에서 독립적으로 만들어지던 두 사이드바는 실제 연구팀 컨트롤을 한 Explorer로 옮겨 통합했다. 탭 작업을 문맥 메뉴로 옮기고 두 번째 자료가 있을 때 편집기를 나눌 수 있도록 했다.

코드·Markdown 셀의 추가와 편집은 Rust의 버전 검증을 거쳐 저장된다. 이전 출력은 과거 판본에서 유지되고, 바뀐 코드의 오래된 출력은 현재 판본에서 제거된다. 커널 실행과 영구 저장은 각기 별도의 동작이다. 외부 유료 모델이나 원격 장치의 연결 상태는 이 UI 검사로 판정하지 않는다.
