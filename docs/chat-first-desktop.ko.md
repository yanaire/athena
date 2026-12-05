# Athena Desktop 대화 화면

새 라이브러리에서 앱을 열면 연구 질문과 입력창이 나타난다. 첫 메시지를 보낼 때 로컬 프로젝트와 대화를 만든다. 프로젝트가 있으면 해당 프로젝트를 사용한다. 기존 라이브러리를 다시 열면 저장된 대화 기록을 재생한다. 노트북과 편집기 탭은 Workspace에서 복원한다.

| 사용자 동작 | 구현과 데이터 경로 |
| --- | --- |
| 파일 첨부와 실행 | `integrations/native-desktop.js`가 입력창의 + 메뉴를 기존 네이티브 파일 선택 및 세션별 첨부 핸들에 연결한다. 보내기와 중단은 기존 Native Engine의 승인·취소 상태를 따른다. |
| 모델 찾기 | `ui/native-chat-controls.js`가 활성 제공자의 실제 카탈로그를 검색한다. 모델별 기능은 discovery 결과로 표시한다. 비활성 프로필은 모델 관리 화면에서 설정한다. |
| 프로젝트와 대화 | 프로젝트 목록, 최근 대화, 검색, 이름 변경이 같은 프로젝트 선택을 사용한다. 이름 변경은 대화 저널을 수정하지 않는다. 사이드바 상태는 기존 장치 설정에 저장한다. |
| 이전 작업 복구 | `ui/native-migration.js`의 한 줄 안내에서 Review를 누르면 Files & history의 복구 대화상자가 열린다. 안내 닫기는 원본 지문별로 저장한다. 검토·백업·가져오기는 기존 명시적 확인을 거친다. |
| 작업 공간과 대화 전환 | 같은 대화 DOM을 편집기 옆에 배치해 입력한 초안, 모델, 첨부와 진행 중인 응답을 연결한다. 전문 도구는 기존 Workspace, Explorer, Inspector를 사용한다. |
| 결과물과 워크플로 | `ui/engine-adapter.js`와 `ui/conversation-stream.js`가 저널 순번에 맞춰 메시지·도구·위임·결과·실패를 표시한다. Artifact 카드는 프로젝트의 버전 고정 영수증을 연다. DAG는 기록된 위임과 입력 의존성만 그린다. |
| MCP | + 메뉴의 Run an MCP tool에서 사전 등록된 로컬 도구를 고른다. 네이티브 확인창에 도구, 주소와 인수가 표시된다. 승인 후 실제 결과와 감사 영수증을 같은 프로젝트·대화에 저장한다. `src-tauri/src/native/chat_mcp.rs`가 등록 해시와 현재 세션을 다시 확인한다. |

경로가 짧게 표시된 JavaScript 파일은 모두 `athena-backend-handoff/athena-codex-ui/` 아래에 있다. 빈 화면의 Find papers, Analyze data, Run simulation, Write code는 사용자가 편집할 수 있는 질문을 채운다. 사용자가 제출할 때 실행을 시작한다.

## 실행 경계

- 대화 MCP는 자격 증명 없는 루프백 HTTP 등록에 한해 사용자가 직접 요청하고 호출마다 승인한다. 도구에 따라 로컬 상태를 변경할 수 있다. 임의 외부 서버 등록이나 모델의 자동 MCP 호출은 이 경로에 포함되지 않는다.
- 작업 시간이 없는 네이티브 저널은 순번을 사용한다. 모델이나 소요 시간이 기록되지 않은 작업은 상세 화면에 미기록으로 표시한다.
- 복구 안내의 닫힘 상태는 최근 32개 원본 지문에 적용된다. Settings에서 복구 상세에 다시 접근할 수 있다.
- Computer Use의 미검증 기능은 비활성 상태다. 공개 배포·서명 상태는 기존 무료 Developer Preview 정책을 따른다. [무료 배포 및 서명 조건](free-distribution.ko.md)

## macOS에서 확인한 동작

Apple Silicon의 Athena.app에 별도 데이터 폴더를 지정해 검사했다. 아래 사진은 1280 × 800pt 창을 같은 크기로 축소한 것이다. 이전 사진은 기존 Workspace, 새 사진은 신규 대화 첫 화면이다.

[이전 화면](workspace/evidence/chat-first-before.jpg) · [새 대화](workspace/evidence/chat-first-new.jpg) · [Workflow와 에이전트 기록](workspace/evidence/chat-first-workflow.jpg) · [이전 작업 검토 대화상자](workspace/evidence/chat-first-review.jpg)

- 실제 모델 목록에서 로컬 Ollama의 `qwen3:0.6b`를 검색하고 선택했다. 신규 대화의 시작 버튼으로 작성한 초안을 편집할 수 있었다.
- macOS 파일 선택기로 CSV를 첨부했다. 한글 초안과 줄바꿈, 파일을 유지한 채 Workspace에 갔다가 대화로 돌아와 전송했다. 도구 실행이 끝났고 로컬 모델은 12, 16, 23의 평균을 17.0으로 답했다.
- 다음 응답을 생성하는 도중 중단했다. 화면과 저널에서 취소 상태를 확인했고 이전 응답은 대화에 남았다. 한글 조합 중 Enter가 전송되지 않는 경우는 자동 회귀 검사로 검증했다.
- 루프백 MCP의 같은 덧셈 요청을 시스템 확인창에서 한 번 거절하고 다시 승인했다. 거절 시 실행하지 않았고, 승인한 호출의 결과는 51이었다. 대화 카드와 로컬 저장소에 해당 호출의 감사 파일과 판본이 남았다.
- 저장된 Team 실행을 다시 열어 Workflow에서 두 위임 관계와 담당 에이전트의 실제 출력을 확인했다. 복구 배너의 Review는 설정의 Files & history로 연결됐다.
- Notebook 실행과 분할, 탭 이동, Inspector 복원은 동일 브랜치의 앞선 네이티브 검사에서 확인했다. [Notebook과 Workspace 검증 내역](desktop-recovery-coverage.ko.md)
