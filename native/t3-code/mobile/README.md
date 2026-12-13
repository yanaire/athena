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

## 비교한 원본

- `apps/mobile/src/App.tsx`, `Stack.tsx`, `state/shell.ts`,
  `features/home/home-launch-splash.ts`: 첫 화면과 캐시·목록 대기.
- `apps/mobile/src/features/connection/environmentSections.ts`: 직접 연결과 Connect 구분.
- `apps/mobile/src/features/threads/{thread-route-state.ts,thread-route-hydration.ts,ThreadRouteScreen.tsx}`:
  주 대화 화면의 복원, 연결 대기, 누락·삭제 및 초안 상태.
- `packages/client-runtime/src/delayedStatus.ts`: 표시 지연과 최소 표시 시간.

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
