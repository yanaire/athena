# Rust 모바일 Home 뷰

이 크레이트는 **실제로 그려지고 입력을 받는 egui 화면 컴포넌트**다. iOS 또는 Android에 설치되는 앱, 대화 송수신기, 기존 데스크톱 앱의 기능 플래그가 아니다. 직접 의존성은 egui 0.33.3과 옆의 `t3-mobile-state`뿐이다. 기존 패키지 매니페스트, 단축키, 서버와 권한은 건드리지 않는다.

## Home을 여는 순서

1. 호스트가 인증된 현재 사용자에 허용된 환경의 스냅샷만 `t3_mobile_state::home::project`에 넘긴다. 목록과 똑같은 `Filter`, 각 `ThreadKey`에 대응하는 표시용 `Labels`, 로딩 여부에 맞는 `Empty`를 준비한다. 표시값에는 URL·내부 식별자·세션 정보나 개인 경로를 넣지 않는다. 현재 프레임의 유효한 정보만 사용한다.
2. `Home::show(ui, &app)`를 세로로 배치된 안전 영역의 `egui::Ui`에서 호출한다. `Scene::Home` 밖에는 아무것도 그리지 않는다. 본문과 목록의 글자 배율은 0.8~2.0 사이로 제한한다. 테마·대체 폰트(한글 포함)는 호스트가 주입한다. 최소 뷰포트는 200×120pt, 작성 버튼은 높이 240pt 이상이다.
3. 가능한 동작만 `Commands`에 허용한다. 기본은 모두 꺼진 상태이며 키보드가 열리거나 편집 권한이 없으면 `new_thread`를 끈다. 검색·필터·환경·작성 버튼은 동작 의도만 반환한다. 이 컴포넌트가 검색 화면을 열거나 환경과 통신하지는 않는다.
4. 결과로 받은 `Intent`의 대상·로그인 수명·권한이 여전히 유효한지 **같은 프레임에서** 호스트가 재확인한다. `Open`은 환경 ID와 대화 ID를 함께 담는다. `Toggle`은 앱의 필터만 갱신한 후 다시 투영한다. 누름과 뗌 사이의 변경을 구분하도록 비밀값이 아닌 일회성 `scope`를 대화 목록 방문·프로필 전환 때 교체한다. 로그아웃 시 상태, 라벨, egui 메모리와 렌더러가 보관한 프레임 모두 폐기한다.
5. 입력과 렌더 루프의 실행 예시는 `tests/home.rs`의 `Screen::frame`이다. 플랫폼 트리 대신 egui 자체의 `WidgetInfo`, `FocusGained`, `Clicked` 및 실제 도형을 검사한다. Tab/Enter, 포인터, 스크롤, 화면 회전, 안전 여백, 두 줄 제목, 하단 버튼이 마지막 행을 가리지 않는지 확인한다.

## 네이티브 호스트 경계

- iOS의 뷰 수명·safe area·배율, Android의 창 수명·WindowInsets·밀도를 공통 `RawInput` 좌표계(pt)로 맞춘다. 배율은 `native_pixels_per_point`로 한 번만 전달한다. 플랫폼이 이미 잘라낸 영역을 중복 차감하지 않는다. 활성 포인터를 놓치거나 앱이 배경으로 가면 누름·포커스 상태를 취소한다.
- 화면 호스트는 `Context::run` 뒤 `textures_delta.set`을 먼저 반영하고, `Context::tessellate`가 만든 클립 영역과 메시를 렌더링한 후 `textures_delta.free`를 처리해야 한다. 이 모듈은 창·GPU·키보드·접근성 브리지를 초기화하지 않는다.
- UIKit/Android 창, 실제 키보드·IME, 기기별 스크롤, VoiceOver/TalkBack, 계정·캐시 저장·연결·푸시 알림·배포는 아직 별도 구현/검증 대상이다. 리눅스의 합성 egui 프레임은 설치본 또는 기기 검증이 아니다.

## 기준과 범위

T3 Code v0.1.15의 `apps/mobile/src/features/layout/workspace/WorkspaceListHeader.android.tsx`, `features/home/{HomeScreen.tsx,AndroidHomeFab.android.tsx}`, `features/threads/thread-list-v2-{items.tsx,row-appearance.android.ts}`, `packages/client-runtime/src/{threadRowLayout.ts,state/workspace.ts}`를 대조했다. Android 단일 패널의 헤더, 두 줄 목록, 세 섹션 접기, 비어 있는 상태와 새 대화 버튼을 다룬다. 접힌 섹션도 현재 따로 선택된 대화는 기존 상태 투영을 따른다.

원본의 사용자별 슬롯·네이티브 메뉴·제스처·애니메이션·iOS 전용 탐색선·더 오래된 대화 추가 로드·서버 전체 개수는 구현했다고 간주하지 않는다. 숫자는 현재 투영에 포함된 개수다. 프로젝트별 아이콘 대신 폴더/고정 기호, 시스템 서체·원본 로고 대신 호스트 폰트와 텍스트를 사용한다. 상태 표시는 공급자보다 우선하고, 항목이 가려지지 않도록 하단 작성 버튼 영역을 스크롤 영역과 구분한다.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

## 대화 읽기

`conversation::Conversation`은 Home을 연 것과 같은 egui 호스트에서 사용한다.
`Intent::Open(key)`에 대응하는 `open_thread` 방문을 열고, 현재 포커스와 권한이 반영된
`observe` 이후에만 `bind_timeline`으로 읽기표를 받는다. 새 방문·재연결·권한 전환이나
이력의 기준 스냅샷 교체 시에는 이전 프레임, 지연 응답과 입력을 버리고 `scope`를 바꾼다.
현재 표의 `Snapshot`과 운영자에 한한 `LocalRead`를 `Conversation::show`에 넘긴다.
외부에서 임의로 조립한 분리된 피드가 아니라 **이번 프레임에 검증한 읽기**만 그린다.
읽기표가 만료되거나 환경·대화가 섞이면 제목도 그리지 않고 `FeedError`를 반환한다.
호스트는 오류 시 이전 프레임을 그대로 노출해서는 안 된다.

- 원본 `apps/mobile/src/features/threads/ThreadFeed.tsx`의 단일 창 16pt 좌우 여백,
  사용자 말풍선 폭 상한 85%와 우측 배치, 연속 입력 사이 간격, 왼쪽 답변을 따른다.
  기본 본문은 `apps/mobile/src/lib/typography.ts`의 16pt/23pt다. 현재 테마의
  전경색과 패널 색상에서 말풍선 배색을 구한다. 정적 텍스트는 명령이나 URL로 해석하지 않는다.
- `pending-thread-feed.ts`의 대기 접힘, 전송 중/시작 중을 구분한다. 구조화된 문맥은
  자리표시자, 첨부는 존재 여부만 표시한다. 게스트 승인 전·후, 작업 공간 준비 재시도 가능 여부,
  승인 및 입력 요청은 표시 전용이다. 본문·알림을 눌러도 승인, 전송, 다운로드, 재시도가 일어나지 않는다.
- 상단의 이전 활동과 뒤로 가기는 호스트가 명시적으로 활성화해야 한다. 각각
  `conversation::Intent::LoadEarlier`와 `Back`만 반환한다. 이전 활동을 누른 경우에만
  호스트가 동일한 `history(&reader)`에서 `begin`을 실행하고, 반환한 시도 표로
  `apply` 또는 `failed`를 호출한다. 표시만으로 요청하거나 실패를 자동 재시도하지 않는다.
  아래쪽에서 새 본문을 따라가되 사용자가 위로 스크롤했다면 마지막 줄로 강제 이동하지 않는다.

이 단계는 읽기 화면이다. 작성창·키보드·파일 미리보기·Markdown 렌더링·시간·동적 애니메이션,
작업 상세·카드 접기, 실제 이력 전송과 과거 페이지 병합 후 픽셀 단위 위치 복원은 별도 과제다.
기기 설치나 실계정 동작 확인을 대신하지 않는다.

## 단일 창 호스트

`host::Host`는 위 두 컴포넌트를 실제 **하나의 egui Context**에서 연결한다. OS 창,
백엔드, 계정 또는 연결을 생성하지 않는다. 원본의 `HomeRouteScreen.tsx`(환경+대화 키),
`ThreadScreenHost.tsx`(화면에 묶인 콜백), `ThreadRouteScreen.tsx`와
`components/LoadingScreen.tsx`(열기·오류 화면과 뒤로가기)를 기준으로 삼았다.

1. 현재 계정의 시작 화면 처리를 마친 `Scene::Home`에서만 `Host::at_home(app)`으로
   시작한다. `context()`에 서체와 테마를 설정한다. 이 Context를 다른 계정에 넘기지 않는다.
2. 입력을 받거나 자료를 읽기 **시작할 때** `ticket()`을 잡아 둔다. 이 표는 화면의 수명만
   비교한다. 서버 권한이나 응답의 최신 순서를 증명하지 않는다. 현재 사용자에게 허용된 관측을
   순서대로 제공하는 것은 상위 호스트의 책임이다. 늦은 결과에 새 표를 붙이지 않는다.
3. `run(&ticket, raw_input, Page::Home(&home), text_scale)`에 현재 목록을 전달한다.
   `Action::Opened(key)`는 전환을 이미 적용한 결과이므로 다시 열지 않는다.
   나머지 `Action::List`는 상위 호스트에 위임한다. 새 상태로 다시 그릴 때까지는
   `Page::Pending`으로 이전 대화의 본문이나 제목을 재사용하지 않는다.
4. 현재 표를 사용해 `observe`로 화면·접속·선택·열람 범위를 전달하고, 갱신된 표를 받아
   그 읽기에 한해 `Page::Thread`를 전달한다. `thread_deadline()`이 있으면 해당 단조 시각에
   최신 관측을 다시 평가한다. 열기·연결 대기·사용 불가 상태에도 목록 복귀 버튼이 있다.
   `Action::LoadEarlier`는 의도만 표시하며 `history(&ticket)`가 여전히 유효할 때만 처리한다.
   플랫폼 뒤로가기도 `back(&ticket)`으로 같은 화면에만 적용한다.
5. 권한·데이터 출처가 바뀌거나 기준 스냅샷을 교체하면 바로 `invalidate()`하고 새로 관측한다.
   운영자·열람자 전환, 포커스 상실, 다른 대화로 이동하면 이전 표로는 본문을 그리지 못한다.
   화면이 가려졌거나 입력을 거부한 경우에도 **새 빈 프레임을 표시**하고 이전 스크린을 버린다.
   백그라운드 복귀에는 포커스를 회복한 입력 프레임과 대화의 새 관측이 필요하다.
   로그아웃하면 Host와 관련 Context, 플랫폼 입력, 보관한 출력·텍스처를 모두 폐기한다.

`tests/host.rs`는 실제 RawInput의 누름·놓기, Tab/Enter, 안전 영역, 두 환경의 같은 대화 ID,
동일 키 재방문, 권한 변경 중 지연 입력, 명시적 이력 요청과 거부 프레임을 검사한다.
이 경로는 단일 창에서 선택한 대화의 읽기까지만 연결한다. 원본의 분할 창·검사기·새 초안으로
자동 교체·환경 추가·재연결 실행·스크롤 위치 저장·OS 전환 애니메이션은 아직 없다.
열기 화면에는 브랜드 이미지 대신 텍스트와 egui의 진행 표시를 쓴다.
