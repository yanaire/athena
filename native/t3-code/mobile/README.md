# 네이티브 모바일 상태 코어

T3 Code v0.1.15 (`4a68c84103da3859d8b363a009216590b1b795ed`)의
`apps/mobile`에서 화면을 결정하는 **일부 로직**을 옮겼다. 이 라이브러리는
화면을 그리지 않는다. 기존 Rust 데스크톱·웹과 별도 Cargo 워크스페이스이며
표준 라이브러리만 사용한다. 앱 설치, 기기 실행, 계정 연결, 실제 대화 전송은
검증 범위가 아니다.

## 호스트와의 경계

1. 계정마다 새 `MobileState`를 만든다. 최초 목적지는 Home이다. 캐시된
   목록이 배치되기 전 `hold_home_rows`로 대기를 등록하고, 표시·해제 시
   반환값을 버린다. 초기 배치가 완전히 끝나면 `settle_home_rows`를 호출한다.
   처음부터 다른 화면을 열면 목록 대기만 끝난다.
2. 앱 시작 후 경과 시간, 외관 설정 준비 여부, 저장된 환경을
   `try_hide_splash`에 전달한다. `None`은 아직 읽지 않은 목록이고 빈 슬라이스는
   읽기를 마친 빈 목록이다. 활성 환경의 캐시와 목록 배치만 1.5초 제한이 있다.
   외관 설정은 제한과 관계없이 필요하다. 반환값이 처음 참일 때만 스플래시를 내린다.
3. `sections`는 직접 연결, 저장된 T3 Connect, 아직 저장하지 않은 Connect
   환경을 원래 순서대로 분리한다. 비활성 Connect도 이미 저장된 환경이다.
   이 함수는 연결을 시작하지 않는다.
4. `open_thread`에서 받은 방문 표와 **그 시점의 환경·대화에 해당하는**
   전체 스냅샷을 `observe`에 전달한다. `Readiness`는 대화 런타임의 현재
   관측값으로, 시작할 때 사용한 목록 캐시와 별개다. 과거 방문의 표, 다른
   환경·대화의 선택, 역행한 관측 시각은 거절한다. 같은 방문에서 들어온 델타의
   병합·정렬은 호스트 몫이다. `detail_error`는 오류 문구 대신 발생별 ID다.
5. `thread_deadline`이 있으면 그 단조 시각에 최신 스냅샷으로 다시 관측한다.
   1초 내 회복하거나 캐시가 먼저 나타난 경우 불필요한 재시도 화면을 피한다.
   `scene`이 반환하는 `ReplaceWithDraft`와 `CloseReopened`는 탐색 의도다.
   실제 동작 전에 호스트가 현재 방문과 포커스를 다시 확인한다. 사용자의
   초안을 전송하지 않으며, 이미 성공한 제출 결과만 `submitted`로 넘긴다.
   초안을 다른 환경으로 바꾸면 그 환경의 새 방문 표를 발급한다.

## Home 목록 읽기

`home::project`는 권한·삭제·태그 필터를 이미 적용한 셸 스냅샷을 환경별로
하나씩 받는다. 원본 시간은 유효한 Unix 밀리초로 정규화한다. 캐시·동기화 중·실시간
출처를 각 행에 남기며, 비활성 환경과 빈 셸은 건너뛴다. 같은 대화 ID라도 환경이
다르면 다른 행이다. 한 환경의 중복 스냅샷, 잘못된 환경에 속한 행, 필터 내 중복
키는 결과를 섞지 않고 오류로 돌려준다.

- 환경과 (환경, 프로젝트) 범위를 먼저 적용한다. 보관함·하위 작업·보조 대화·
  워크플로 단계는 제외하고, 이동한 대화는 목적지도 목록에 남을 때만 출발지를
  숨긴다. 다른 환경에서 위임한 작업은 부모도 보이는 경우에만 하위 작업으로 넘긴다.
- 승인·입력·게스트 요청은 연결·실행 배지보다 우선한다. 완료만으로 정리함으로
  옮기지 않는다. 사용자가 보지 않은 완료 표시는 Ready 상태에서만 보인다.
- `Filter.working_expanded`는 미사용이면 `None`, 사용하면 접힘·펼침을 담는다.
  정리한 대화는 처음 10개와 추가로 선택된 행까지만 표시하며,
  `hidden_settled`는 현재 메모리 안의 나머지 행 수다. 서버상의 전체 개수가 아니다.
- 호스트가 같은 순위의 ID를 비교하는 함수를 넘긴다. 정리함은 서버 경계와 맞추기
  위해 항상 UTF-16 코드 단위 순으로 비교한다. 대화로 이동할 때는 반환된
  `row.thread.key`를 쓴다.

이 단계에서는 이미 준비된 행의 한 시점만 다룬다. 원격 더보기, 검색 순위, 폴더,
로컬 미전송 카드, 드래그, 종료 직후의 일시적 위치 유지, 상태 갱신 타이머는 제외한다.

## 대화 내용 읽기

호스트는 이미 허용된 대화에 한해 화면이 보이고 `ThreadView::Chat`이 되면
`bind_timeline`을 호출한다. 읽는 사람이나 권한이 변경될 때마다 다시 호출한다.
이 함수는 권한을 주거나 확인하는 수단이 아니다. 스플래시가 떠 있거나 포커스가
없으면 바인딩할 수 없다. 다른 대화로 이동하거나, 선택·포커스를 잃거나, 게스트
화면으로 전환하면 이전 표는 폐기된다. 같은 환경·대화로 돌아와도 새 표가 필요하다.

`timeline`은 이 표와 같은 환경·대화의 전체 스냅샷을 받아 표시할 행과 알림을
빌려준다. 읽던 본문·요청·제안은 탐색 상태에 저장하지 않는다. 뒤늦은 읽기에
새 표를 붙이지 말고, 같은 방문 안의 순서·중복 전송은 호스트에서 정리한다.

- 호스트가 일반 본문과 구조화된 문맥을 구분한다. 전자는 't3-context:' 같은
  예시도 유지하며, 후자는 `Body::Structured`로만 표시한다. 게스트가 보낸
  확정 글에서는 전달용 문구 대신 보낸 사람과 본인의 글만 표시한다.
- 사용자가 직접 쓴 연속된 글만 묶는다. 호스트가 표시하는 별도 구분선·작업 묶음
  등은 `Entry::Boundary`로 넘긴다. 빈 취소 답변과 첨부만을 위한 내부 문구는
  구분하되, 첨부 여부 자체는 남긴다.
- 승인 대기 수와 사용자 답변 대기는 동시에 표시될 수 있다. 작업공간 준비
  재시도 표시는 같은 실행의 종료 상태·준비 유형과 실패/중단 항목이 맞을 때만
  나온다. 문구가 비슷한 일반 말풍선은 재시도 근거가 아니다.
- 운영자가 처리하기 전인 게스트 제안은 제출 순서대로 본문 뒤에 붙인다.
  읽기 전용은 이 목록을 받지 않으며 `read_only`가 참이다. 게스트용 대화
  뷰어는 구현하지 않았다. 승인·재시도·전송 동작이나 도구·링크 처리는 없다.

## 같은 대화의 전송 대기 표시

운영자만 `pending_timeline`으로 로컬 표시 상태를 합칠 수 있다. `LocalRead`는
한 시점의 읽기 결과다. 실제 전송, 재시도, 초안 변경, 대기열에서 삭제, 파일
열기·업로드를 수행하지 않는다. 계정 변경 시 이전 앱 상태와 입력을 버린다.

- 계정의 접수 내역만 여러 환경·대화가 섞여 있을 수 있다. 환경과 대화가 모두
  맞는 행만 사용한다. 나머지 목록·순번·대기 메시지는 현재 대화 전용이다.
  `projected_ids`는 취소·되돌리기로 가려진 메시지를 포함한 현재 데이터의
  ID이고, `hidden_feed_ids`는 접힘 등으로 표시되지 않은 전체 피드의 ID다.
- 접수 순번에 도달했거나 해당 ID가 이미 데이터에 있으면 접수 행을 숨긴다.
  순번을 제공하지 않은 접수는 ID로 대조한다. 창에서 밀려난 과거 접수의
  영구 정리와 이전 순번으로 되돌아가는 읽기의 배제는 호스트가 담당한다.
- 첫 메시지의 시간순 위치는 호스트가 정한다. 같은 ID와 본문을 가진 첫 행에
  첨부 유무만 보완하고 이중 표시하지 않는다. 원본 행이 없으면 아직 반영되지
  않은 첫 메시지를 뒤에 붙인다. 첨부 내용이나 파일 경로는 받지 않는다.
- 뒤에 붙는 접수 행보다 대기열에 같은 ID가 있으면 대기열을 우선한다. 나머지는
  접수 순서, 대기열 순서대로 붙인다. 마지막 대기 메시지에는 전송 중, 접수
  메시지에는 시작 중 표시를 둔다. 첫 메시지·문맥 정리 명령·진행 중인 작업은
  예외다. Zen에서는 접힘 자리를 두지 않는다. 게스트 제안은 마지막이다.

## 이전 활동 더보기

`history`는 현재 읽기 표가 유효한 동안만 사용할 수 있다. 호스트가 확정한 새
스냅샷에 `replace`를 한 번 적용하면 커서가 같아도 앞서 발급한 요청은 무효다.
`control`은 버튼·로딩·실패 표시만 반환한다. 최초 읽기나 네트워크 요청은 없다.

- 버튼을 누른 경우에만 `begin`으로 요청 표를 만든다. 같은 표는 한 번만
  처리한다. 실패하면 `failed`로 잠금을 풀고 사용자가 다시 누를 때까지 기다린다.
- `apply`에는 현재 화면의 행 ID와 해당 요청으로 받은 연속된 과거 행을 넘긴다.
  같은 환경·같은 대화의 행만 허용한다. 호스트는 최신 취소·되돌리기·권한
  상태를 먼저 반영해 `eligible`을 설정한다. 중복은 현재 행을 우선하고 남은
  과거 행은 바로 뒤에서 겹치는 행 앞에 끼운다. 호스트는 반환된 위치 목록을
  **입력한 두 배열에 즉시 적용**한다. 본문·첨부·저장소는 수정하지 않는다.
- `follow_up`은 같은 클릭에서 다음 페이지가 필요한지 나타낸다. 이전 사용자
  메시지가 더 있다는 신호가 없으면 알림, 사람의 입력 또는 새 턴에서 멈춘다.
  16페이지, 4,000개 원시 항목, 직렬화한 항목 배열의 UTF-16 단위 합계
  8,388,608 중 하나에 도달하면 받은 페이지까지 반영하고 멈춘다. 이 단위는 원본의
  `JSON.stringify(items).length`로, UTF-8 바이트 수가 아니다.
- 범위가 분리된 페이지, 빈 커서와 같은 클릭 중 재방문한 커서는 적용하지 않는다.
  원본의 중간 구간 채우기·특정 항목 이동·다른 대화에서 이어받은 행·스크롤 자동
  조회는 대상이 아니다. 잘못된 응답은 일반적인 더보기에서 엄격히 거절한다.

## 비교한 원본

- `apps/mobile/src/App.tsx`, `Stack.tsx`, `state/shell.ts`,
  `features/home/home-launch-splash.ts`: 첫 화면과 캐시·목록 대기.
- `apps/mobile/src/features/connection/environmentSections.ts`: 직접 연결과 Connect 구분.
- `apps/mobile/src/features/threads/{thread-route-state.ts,thread-route-hydration.ts,ThreadRouteScreen.tsx}`:
  주 대화 화면의 복원, 연결 대기, 누락·삭제 및 초안 상태.
- `apps/mobile/src/features/{home/HomeScreen.tsx,threads/threadListV2.ts,threads/thread-list-v2-items.tsx}`,
  `packages/client-runtime/src/state/{threadList,threadInbox,threadStatus,threadSort,threadSettled}.ts`:
  기본 Home 목록 및 행 상태.
- `packages/client-runtime/src/delayedStatus.ts`: 표시 지연과 최소 표시 시간.
- `apps/mobile/src/features/threads/{ThreadDetailScreen.tsx,ThreadFeed.tsx,pending-thread-feed.ts,thread-work-log.tsx}`,
  `packages/client-runtime/src/{userMessage.ts,state/turnItemPresentation.ts}`:
  대화 발신자·본문, 인접 행 묶기, 게스트 제안, 승인·입력 및 준비 재시도 표시.
- `apps/mobile/src/state/{use-thread-composer-state.ts,pending-thread-creation.ts}`와
  `packages/client-runtime/src/state/threadState.ts`: 현재 대화의 접수·대기 행 선택.
  `pending-thread-feed.ts`와 `ThreadFeed.tsx`: 순서, 중복 제거, 대기 표시.
- `apps/mobile/src/features/threads/{ThreadRouteScreen.tsx,ThreadFeed.tsx}` 및
  `packages/client-runtime/src/state/{threadHistoryMerge,threads}.ts`:
  이전 활동 표시와 연속된 페이지의 중복·진행·중단 판단.

딥링크 문자열 파싱, 화면 스택 전체·별도 검사기 화면, 영구 저장소, 알림,
실제 캐시·네트워크·인증, 메시지 렌더링, iOS/Android 호스트와 패키징은
포함하지 않는다. 경로 입력은 호스트에서 정규화한 ID를 사용한다.

## 로컬 검사

상위 `native/t3-code`에서 다음 명령으로 별도 실행한다. 상위 워크스페이스의
`cargo test --workspace`에는 포함되지 않는다.

```sh
cargo fmt --manifest-path mobile/Cargo.toml --check
cargo clippy --manifest-path mobile/Cargo.toml --offline --locked --all-targets -- -D warnings
cargo test --manifest-path mobile/Cargo.toml --offline --locked
```
