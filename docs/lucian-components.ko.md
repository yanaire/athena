# Lucian UX/UI 컴포넌트 참고 기록

이 문서는 Athena v0.4.1 복구 작업에서 참고하도록 지정된 Lucian 요소 18개의 실제 카탈로그 설명과 HTML/CSS/JS 레코드를 Athena 코드 구조에 연결한다. 구현 시 채택할 동작 패턴만 정리했으며 Lucian의 마크업, 스타일, 스크립트 또는 데모 동작을 복사하지 않았다.

## 확인한 원본

- 갤러리: [Lucian UX/UI Prompt](https://lucianlabs.dev/uxui-prompt/)
- 컴포넌트 원본: [Seokwoooo/lucian-uxui-prompt](https://github.com/Seokwoooo/lucian-uxui-prompt), `api/v1/en/e/NNN.txt`
- 확인한 저장소 트리: `8749838ddc0987a0f7356ba9e2968fe419e7e06a`
- 라이선스: 저장소 [MIT LICENSE](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/main/LICENSE), Copyright (c) 2026 Seokwoooo

각 컴포넌트의 실제 레코드에는 `--ux-*` 토큰을 사용하는 HTML/CSS/JS, 키보드 또는 포인터 이벤트, 접근성 속성이 있다. 갤러리의 자동 재생, 예시 데이터, 반복 실행 handler는 프로덕션 패턴으로 취급하지 않는다.

## 컴포넌트와 Athena 연결 지점

| Lucian | 원본에서 확인한 동작 | Athena의 기존 연결 지점 |
|---|---|---|
| [#440 First-run empty state](https://lucianlabs.dev/uxui-prompt/#440) | 빈 작업공간의 다음 행동을 제시하고 완료 상태를 보여 준다. | `app.js`의 프로젝트 목록 렌더링 및 프로젝트 생성 callback; `ui/workspace-shell.js`의 `AthenaWorkspaceShell.mount()` |
| [#417 Collapsible sidebar](https://lucianlabs.dev/uxui-prompt/#417) | 항목 선택과 접힌 아이콘 레일, 키보드 이동, reduced-motion 처리. | `ui/workspace-shell.js`의 activity bar와 project explorer; `ui/workspace-shell.css` |
| [#101 Split workspace](https://lucianlabs.dev/uxui-prompt/#101) | 포인터로 분할 폭을 바꾸고 화살표/Home/End 및 Esc로 조정·복원한다. | `ui/workspace-shell.js`의 `setSplit()`, 분할 패널 크기 조절 및 layout persistence |
| [#102 Nested file tree](https://lucianlabs.dev/uxui-prompt/#102) | 접고 펼치는 계층과 선택된 항목을 유지한다. | `ui/workspace-shell.js`의 `renderTree()`와 catalog resource 참조; 실제 프로젝트 리소스만 표시 |
| [#046 Command palette](https://lucianlabs.dev/uxui-prompt/#046) | 검색, ↑↓/Enter 선택, Esc 닫기, Ctrl/⌘+K 열기. | `ui/command-palette.js`의 `AthenaCommandPalette.mount()`; 기능은 기존 capability-gated action 사용 |
| [#416 Tabs](https://lucianlabs.dev/uxui-prompt/#416) | 탭 선택과 방향키/Home/End 이동, 선택된 패널 표시. | `ui/workspace-shell.js`의 `renderTabs()`; project-scoped tab/layout 계약 유지 |
| [#273 Detail side panel](https://lucianlabs.dev/uxui-prompt/#273) | 목록의 선택을 보존한 세부 패널, 이전/다음, Esc 및 바깥 클릭 닫기. | `ui/workspace-shell.js`의 Inspector와 선택 context; 리소스 상세 렌더링은 `ui/workspace-views.js` |
| [#032 Drag-and-drop upload](https://lucianlabs.dev/uxui-prompt/#032) | 파일별 진행률과 실패별 재시도. | `motion/composer.js`의 `AthenaComposer.mount()` 파일 선택/첨부 UI, `integrations/native-desktop.js`의 첨부 처리. 파일 검증과 업로드/IPC 상태가 기준이다. |
| [#452 AI prompt box](https://lucianlabs.dev/uxui-prompt/#452) | 자동 높이 입력, 전송/중지 상태, 실제 응답 완료 후 버튼 복구. | `motion/composer.js`의 `AthenaComposer.mount()`; `app.js`와 `integrations/native-desktop.js`의 `onSubmit`/`onStop` callback |
| [#451 Mention picker](https://lucianlabs.dev/uxui-prompt/#451) | `@` 위치에 고정된 후보, 필터, ↑↓/Enter, 선택된 mention chip 삭제. | `motion/composer.js`의 mention parser/picker와 `app.js`의 `onMention`; Athena의 실제 bot/resource 선택만 노출 |
| [#454 Agent task steps](https://lucianlabs.dev/uxui-prompt/#454) | 실행 순서와 진행/완료/실패를 단계별로 나타낸다. | `ui/workspace-chrome.js`의 `AthenaWorkspaceChrome.mount()`와 workspace task/activity 상태; 실제 이벤트 시간순 표시 |
| [#455 Tool call approval](https://lucianlabs.dev/uxui-prompt/#455) | 승인 대상과 영향 범위를 보여 주고 허용/거절 결과를 명확히 표시한다. | `ui/workspace-chrome.js`의 approval dialog, `workspace-shell.js`의 권한 capability 계약. 승인 callback은 연결된 Permission Broker/TaskManager를 통과해야 한다. |
| [#023 Expanding notification settings](https://lucianlabs.dev/uxui-prompt/#023) | 설정 스위치와 연관 옵션을 disclosure로 확장한다. | `ui/settings.js`의 `AthenaSettings.mount()`; 실제 저장 가능한 설정과 기존 persistence만 노출 |
| [#430 Searchable assignee select](https://lucianlabs.dev/uxui-prompt/#430) | 검색 가능한 combobox, 방향키/Enter 선택, 선택 상태 표시. | `ui/chat-model-picker.js`, `ui/model-settings.js`, `ui/provider-profiles.js`의 기존 provider/model 선택 계약에 맞춰 적용 |
| [#090 Error widget that plugs back in](https://lucianlabs.dev/uxui-prompt/#090) | 오류, 재시도 가능 여부, 재시도 상태를 함께 표시한다. 원본의 자동 재시도는 데모 시뮬레이션이다. | 실패를 소유한 실제 operation의 error/retry callback; `app.js`/관련 surface에서 원인과 재시도 가능 여부 표시. 임의 자동 재시도 금지 |
| [#435 Toast notifications](https://lucianlabs.dev/uxui-prompt/#435) | 완료/오류 알림, 제한된 스택, Undo affordance. | `app.js`의 `toast(message)`와 `#ac-toast`; 기존 toast는 단일 메시지/자동 숨김이므로 Undo는 원복 callback이 있는 작업에만 사용 |
| [#436 Delete confirmation](https://lucianlabs.dev/uxui-prompt/#436) | 파괴적 작업 전 확인, 취소 및 Esc 닫기. | `app.js`의 `dialog()`/`closeDialog()`와 실제 삭제 action callback; 포커스 반환과 inert/overlay 규칙 유지 |
| [#096 Stock line that splits as you scrub](https://lucianlabs.dev/uxui-prompt/#096) | 포인터/키보드로 시간점을 훑고 그 시점의 값과 선택 상태를 갱신한다. | `ui/workspace-views.js`의 `plotSVG()` 및 chart artifact view; 시계열 원본값·단위·provenance에 연결하고 금융 예시 데이터는 가져오지 않는다. |

## 적용 경계

- Lucian 패턴은 화면 구조와 상호작용 참고용이다. Athena의 project-scoped resource identity, native IPC, 권한 검증, 실제 실행 상태, 단위와 provenance를 대체하지 않는다.
- busy/approval/error/success 표시는 모델이 작성한 계획이 아니라 Athena runtime이 확인한 상태를 사용한다. 승인 UI만 바꾸어 권한을 부여하지 않는다.
- 키보드 조작, 명확한 focus 표시, `aria-*`, reduced-motion, 오류와 비활성 상태 안내를 유지한다. 애니메이션은 실제 상태 변화에 종속시킨다.
- #032의 파일별 진행/재시도 UI는 실제 파일 읽기·검증·전송 진행 상태와 연결한다. #096의 scrub 값은 저장된 결과를 읽어야 하며 임의 생성 값을 표시하지 않는다.

## 라이선스 판단

현재 복구 작업에서 적용 대상으로 기록한 것은 상호작용 아이디어와 동작 설명이며, Lucian 소스 코드의 실질적인 부분을 복사하지 않았다. 따라서 이번 문서만으로 `THIRD_PARTY_NOTICES.md`에 Lucian 구현을 포함된 third-party component로 추가하지 않았다. 이후 실제 HTML/CSS/JS의 일부를 복사하거나 실질적으로 수정해 포함하면 MIT LICENSE의 저작권 및 허가 고지를 해당 배포물에 포함하고, 소스 출처 주석과 `THIRD_PARTY_NOTICES.md`를 갱신해야 한다.
