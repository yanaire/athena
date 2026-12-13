# iOS Simulator용 읽기 전용 화면 시험

**앱 배포판이 아니다.** T3 Code의 Rust 화면을 Apple Silicon의 iPhone 시뮬레이터 창에
올리기 위한 최소 시험판이다. 한 개의 예시 대화만 메모리에 둔다. 실계정, 서버, 셸, 네트워크,
데스크톱 런타임, 사용자 프로필, 원본 React 앱과 무관하다. 서명·배포·실기기는 대상이 아니다.

- `src/screen.rs`가 합성 관측을 준비한 후 스플래시를 해제하고 기존 `mobile-view::host::Host`의
  Home과 읽기 전용 대화를 그린다. 내비게이션과 버튼 판정은 기존 Rust 화면을 사용한다.
  `Action::Opened`와 `Returned`는 해당 입력이 끝난 뒤 확정된다. 화면이 바뀐 경우 새 화면에 해당하는 입력 토큰으로
  다시 그린 픽셀을 반환한다. 목록에 실제 접속 정보나 변경 가능한 버튼은 없다.
- `src/lib.rs`의 C 경계는 화면 측정값과 포인터 좌표만 받는다. 터치는 단일 손가락에
  한정한다. 취소, 영역 밖 놓기, 누르는 중 크기 변경은 탭으로 처리하지 않는다.
  유효한 화면은 인셋을 제외한 200×240pt 이상, 배율 1~4, 최대 4,194,304픽셀이다.
  화면과 좌표가 유한하지 않거나 범위를 벗어난 프레임 요청은 실패할 수 있다.
- `src/paint.rs`는 egui 메시와 폰트 텍스처를 CPU에서 RGBA8로 그리는 시험용 렌더러다.
  그리지 않는 중간 프레임에서도 텍스처를 반영한다. 외부 텍스처·그리기 콜백·동영상·
  연속 애니메이션, 관성 스크롤 성능이나 GPU 최적화는 대상이 아니다.
- `ios/App.m`은 단일 UIKit 창을 열어 안전 영역, 배율과 터치를 전달하고 CoreGraphics로
  픽셀을 표시한다. 반환된 메모리는 같은 스레드에서 다음 호출 전에 즉시 복사한다.
  iOS 하드웨어와 다른 CPU는 빌드를 거부한다. 기존 데스크톱·웹·모바일 패키지나 CI를
  수정하지 않으며, 의존성은 기존 두 Rust 크레이트와 같은 버전의 egui뿐이다.

## 1. 호스트 검사

저장소의 `native/t3-code/mobile-sim`에서 실행한다. Rust와 기존에 캐시한 의존성이 필요하다.
`ios/check-host`는 64비트 Linux 또는 macOS의 컴파일러로 **실제 정적 라이브러리**를
C 호출자와 링크한다. 이 검사가 통과해도 UIKit을 빌드했거나 iOS 앱을 설치했다는 의미는 아니다.

```sh
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline
./ios/check-host
```

## 2. Apple Silicon macOS의 별도 시험 환경에서만

Xcode 전체 설치, iOS Simulator SDK, iPhone 런타임, Rust의
[`aarch64-apple-ios-sim` 표준 라이브러리](https://doc.rust-lang.org/rustc/platform-support/apple-ios.html),
잠긴 의존성 캐시가 필요하다. 스크립트는 누락된 도구를 설치하거나 시뮬레이터를 시작하지 않는다.
[UIKit 장면 설정](https://developer.apple.com/documentation/uikit/specifying-the-scenes-your-app-supports)은
`ios/Info.plist`에 있다. `xcrun`이 선택한 Xcode와 빌드가 동일한 SDK를 사용해야 한다.

```sh
set -eu
xcodebuild -version
xcrun --sdk iphonesimulator --show-sdk-path
rustup target list --installed | grep -x aarch64-apple-ios-sim
APP=$(T3_SIM_FRAME_TRACE=1 ./ios/build-simulator)
printf 'Simulator bundle: %s\n' "$APP"
xcrun simctl list devicetypes
xcrun simctl list runtimes
```

`build-simulator`는 Rust staticlib와 UIKit 진입점만 링크한다. 임시 디렉터리에 별도
`T3SimFixture.app`을 만들고 plist, arm64, Mach-O 시뮬레이터 플랫폼을 검사한다.
인증서·프로비저닝·기기용 SDK·수동 서명 명령을 사용하지 않는다.
`T3_SIM_FRAME_TRACE=1`은 화면을 그린 직후 장면 번호와 창·안전 영역·배율·픽셀 치수만
로컬 콘솔에 표시하는 선택 사항이다. 기본값은 꺼짐이다.

## 3. 설치·탭 확인은 빌드와 별개

위 목록에서 서로 호환되는 iPhone 유형과 사용 가능한 iOS 런타임 ID를 고른다.
예를 들어 두 변수를 `com.apple.CoreSimulator.SimDeviceType.iPhone-16`,
`com.apple.CoreSimulator.SimRuntime.iOS-18-5`로 설정할 수 있지만 실제 목록에 있을 때만 쓴다.
**기존 기기나 `booted` 별칭을 사용하지 않는다.** 아래 명령은 새로 만든 시험용 시뮬레이터에 한정한다.

```sh
: "${DEVICE_TYPE:?choose an installed iPhone device type}"
: "${RUNTIME:?choose an available iOS runtime}"
SIM=$(xcrun simctl create "T3Fixture-$$" "$DEVICE_TYPE" "$RUNTIME")
printf 'New disposable simulator: %s\n' "$SIM"
xcrun simctl bootstatus "$SIM" -b
xcrun simctl install "$SIM" "$APP"
xcrun simctl launch "$SIM" dev.t3code.simfixture
```

Simulator에서 **위 UUID에 해당하는 창**을 연다. 자동 검사가 필요한 환경에서는 별도
XCUITest 호출자가 실제 터치를 주입해야 한다. 앱이 스스로 탭하지 않으며, 단지 PID가
나왔거나 장면 번호가 맞는 것만으로 성공 처리하지 않는다.

1. 첫 화면은 `T3 Code`, `Editor walkthrough`, `Simulator example`을 포함한다.
   좌표 원점은 창의 왼쪽 위다. 안전 영역 안쪽의 폭을 W, 왼쪽·위 인셋을 L·T라 하면
   행의 예시 탭 위치는 (L + W/2, T + 96)pt다.
2. 실제로 행을 누르고 놓으면 제목 아래 `Read only`, 질문
   `Where does my draft go when I switch threads?`와 예시 답변을 볼 수 있다.
   작은 화면에서는 세로로 스크롤한다. 입력창이나 발송 동작은 없어야 한다.
3. 왼쪽 위 화살표 (L + 28, T + 29)pt를 누르고 놓으면 동일 목록으로 복귀한다.
   이전 본문이 남거나 첫 화면이 뒤집혀 보이거나 빈 프레임·종료·멈춤이 발생하면 실패다.
4. 각 단계에서 새 파일명으로 `xcrun simctl io "$SIM" screenshot "$FILE"`을 실행해
   렌더링을 확인한다. 로그를 켰다면 `T3Sim draw`의 마지막 장면이 각 단계에서
   1, 2, 1이고 픽셀 치수가 창의 pt×배율(올림)과 일치하는지 대조한다.
   콘솔은 `xcrun simctl spawn "$SIM" log show --last 3m --style compact --predicate 'process == "T3SimFixture" AND eventMessage CONTAINS "T3Sim draw"'`로 확인할 수 있다.
   마친 뒤 새로 만든 시험용 UUID만 종료한다: `xcrun simctl shutdown "$SIM"`.

## 독립 실행기에서 두 번 탭하기

위의 수동 확인과 독립적으로 검증한다. Apple Silicon Mac과 Xcode 16.3 이상,
캐시한 Rust iOS Simulator 빌드 의존성이 필요하다. 먼저 이 시험 전용으로 만든
iPhone 16을 기본 배율·세로 화면으로 부팅한다. 이름은 `T3RustFixture-숫자` 또는
`T3Navigation-숫자`여야 한다. `$SIM`은 해당 기기 UUID, `$OUT`은 비어 있는 임시 상위
폴더의 절대 경로다. 같은 실행 기록을 재사용하지 않도록 하위 폴더를 미리 만들지 않는다.

~~~sh
./ios/test-navigation "$SIM" "$OUT/navigation"
~~~

실행기는 이 목적지에서만 코드 서명 없이
[build-for-testing과 test-without-building](https://developer.apple.com/library/archive/technotes/tn2339/_index.html)을
수행한다. 시뮬레이터 생성·정리와 캐시 준비는 호출자의 몫이다. 앱은 한 번만 실행한다.
앱 안에 시험 동작을 심지 않고, 별도 XCUITest 타깃이 전체 창의
[좌표](https://developer.apple.com/documentation/xcuiautomation/xcuielement/coordinate%28withnormalizedoffset%3A%29)를
기준으로 목록 첫 행과 대화 왼쪽 위의 뒤로 가기를 각각 탭한다. 앱 쪽의
`T3_SIM_UI_PROBE`는 테스트 빌드에서만 현재 그림과 UIKit 입력 관측값을 제공하며,
화면을 바꾸거나 이벤트를 생성하지 않는다. 수동 빌드에는 관측값이 없다.

- 393×852pt, 3배율, 같은 프로세스·창에서 첫 홈 → 대화 → 복귀 홈이 그려져야 한다.
  누를 때는 이전 화면이어야 하고, 손을 뗀 뒤에만 다음 화면을 인정한다.
- 앱의 그리기 크기는 1179×2556으로 고정한다. XCUIScreen의 원본 PNG만
  1179×2556 또는 1178×2556을 허용한다. 한 열이 짧을 때는 폴더나 뒤로 가기 아이콘의
  첫 픽셀 위치로 왼쪽·오른쪽 중 잘린 쪽을 한 번 정한다. 위치가 불분명하면 실패한다.
  각 단계에서 같은 폭·위치의 두 장이 연속으로 기존 영역 검사를 통과해야 한다.
  [UIImage의 CGImage](https://developer.apple.com/documentation/uikit/uiimage/cgimage)는 없을 수도 있다.
  따라서 첨부하는 PNG 자체를 [ImageIO](https://developer.apple.com/documentation/imageio/cgimagesource)로
  읽어 머리말과 실제 디코딩 치수를 대조한다. EXIF 방향은 미지정(기록상 0) 또는 정방향(1)만
  허용하고 회전·리사이즈 없이 안전 영역 기준의 글자·아이콘 분포, 화살표 방향과 잔상을 검사한다.
  `ScreenMask.h`는 고정 예시용 텍스트 배치 검사다. OCR이나 원본 앱과의 픽셀 비교는 아니다.
- [테스트 첨부물](https://developer.apple.com/documentation/xctest/adding-attachments-to-tests-activities-and-issues)의
  PNG 바이트와 관측 기록을 SHA-256으로 짝지어 판정한다. 하나의 테스트가 통과하고
  세 단계가 모두 확인된 경우에만 `01-home.png`, `02-thread.png`, `03-return.png`,
  `navigation.json`을 내보낸다. 빌드 해시와 SDK·기기 종류는 같은 폴더에 둔다.
  실패 시 상세 로그와 결과 묶음은 출력한 별도 작업 폴더에서만 확인한다.
  앞서 수동으로 얻은 시작 프레임이나 Linux 합성 렌더를 섞지 않는다.

## 남아 있는 경계

OS 접근성 트리와 실제 키보드·한글 입력, 데이터 연결·권한·동기화, 백그라운드 수명,
영구 저장, 푸시, 앱스토어 배포는 포함하지 않는다. UIKit이 없는 호스트에서는 Rust와 C,
plist 정합성 및 셸 문법만 검사할 수 있다. 설치·터치·실행 결과는 이를 수행한 별도
시뮬레이터 실행 기록이 있을 때만 보고한다.
