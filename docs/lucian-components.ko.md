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
| [#440 First-run empty state](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/440.txt) | 빈 작업공간에서 첫 프로젝트 생성 CTA를 보여 주는 패턴이다. | `ui/native-workspace-bridge.js`의 `navigation()`이 첫 실행 시 실제 프로젝트 생성 양식, 열기, 데이터 가져오기 및 모델 설정으로 연결한다. |
| [#417 Collapsible sidebar](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/417.txt) | 선택 항목 강조, 아이콘 레일 접기/펼치기, reduced-motion을 포함한다. 원본에는 별도 방향키 이동 요구가 없다. | `native-desktop.js`가 기존 연구팀과 대화 동작을 같은 셸로 옮긴다. `native-workspace-bridge.js`의 48px 아이콘 레일은 Explorer 내용을 전환하며 Inspector와 Explorer는 독립적으로 접을 수 있다. |
| [#101 Split workspace](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/101.txt) | 포인터로 분할자를 조절하고 ←/→, Esc로 폭을 조절·초기화한다. | `setSplit()`은 pane 배열을 바꾸며, `setPanel()` resize handle은 패널 크기를 저장한다. 두 편집기 사이의 `editor-divider`는 포인터 및 화살표로 20–80%를 조절하고 Esc 또는 더블클릭으로 균등 분할을 복원한다. |
| [#102 Nested file tree](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/102.txt) | 폴더를 열고 닫아 파일을 고르고 선택 표시를 유지한다. | `workspace-shell.js`의 `renderTree()`는 프로젝트 아래 실제 자료를 종류별 폴더로 묶는다. 판본과 자료 종류를 보존하고 다시 그릴 때 폴더의 개폐 상태를 유지한다. |
| [#046 Command palette](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/046.txt) | 검색, ↑↓/Enter 선택, Esc 닫기, Ctrl/⌘+K 다시 열기. | `ui/command-palette.js`의 `AthenaCommandPalette.mount()`; 실제 capability-gated action만 제공한다. |
| [#416 Tabs](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/416.txt) | 탭 선택, ←/→ 및 Home/End 이동, 선택 패널 표시. | `renderTabs()`가 tablist와 키보드 선택을 제공한다. 닫기, 선택 표시 및 우클릭·Shift+F10·더보기 메뉴를 제공한다. 이동과 고정은 같은 메뉴에서 프로젝트별 tab/layout identity를 유지한다. |
| [#273 Detail side panel](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/273.txt) | 선택 행을 강조한 채 이전/다음 레코드로 이동하고 Esc/바깥 클릭으로 닫는 drawer다. | Inspector는 현재 선택의 provenance와 좌표를 표시한다. 목록 행 기반 master-detail drawer, 이전/다음 및 해당 닫기 동작은 확인되지 않았다. |
| [#032 Drag-and-drop upload](https://lucianlabs.dev/uxui-prompt/#032) | 파일별 진행률과 실패별 재시도. | `motion/composer.js`의 `AthenaComposer.mount()` 파일 선택/첨부 UI, `integrations/native-desktop.js`의 첨부 처리. 파일 검증과 업로드/IPC 상태가 기준이다. |
| [#452 AI prompt box](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/452.txt) | 자동 높이 입력과 전송/중지 상태. | `motion/composer.js`의 `AthenaComposer.mount()` 및 submit/stop callback을 사용한다. 실제 응답 완료와 버튼 복귀는 runtime 연결 검증이 필요하다. |
| [#451 Mention picker](https://lucianlabs.dev/uxui-prompt/#451) | `@` 위치에 고정된 후보, 필터, ↑↓/Enter, 선택된 mention chip 삭제. | `motion/composer.js`의 mention parser/picker와 `app.js`의 `onMention`; Athena의 실제 bot/resource 선택만 노출 |
| [#454 Agent task steps](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/454.txt) | 에이전트 진행 순서와 단계 완료/결과를 보여 준다. 원본의 자동 재실행은 데모 동작이다. | `ui/workspace-chrome.js`가 task/tool/process 이벤트를 표시한다. 실시간 순서와 복구 상태는 통합 runtime snapshot에서 확인해야 한다. |
| [#455 Tool call approval](https://github.com/Seokwoooo/lucian-uxui-prompt/blob/8749838ddc0987a0f7356ba9e2968fe419e7e06a/api/v1/en/e/455.txt) | terminal 명령과 영향 정보를 제시하고 Allow/Deny 결과를 보여 준다. 원본의 Always allow와 테스트 완료는 시뮬레이션이다. | `ui/workspace-chrome.js`는 범위·영향·명령을 표시하고 연결된 TaskManager 결정 경로를 호출한다. 자동 영구 허용은 채택하지 않는다. |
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
