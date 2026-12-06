# M2 Engineering 실행 검증

2026년 12월 4일 macOS 27.2 arm64에서 Rust 1.99.1로 검증했다. 시나리오 A는 네이티브 연구 CLI에서 실제 로컬 모델을 사용했다. 시나리오 B는 이미 macOS를 지원하는 네이티브 ngspice 플러그인으로 실행했다. 아래 Ubuntu 검증에서는 PR #80의 Engineering v2 경로를 직접 실행했다.

## 시나리오 A · 합성 EMG

기존 [합성 EMG 실행 스크립트](../../scripts/accept-native-emg.py)에 자체 생성한 1,000 Hz CSV를 넣었다. Rest와 active에 각각 96개 샘플이 들어갔다. 조건마다 겹치지 않는 32샘플 창 세 개를 사용했다. 전체 RMS와 각 창의 RMS는 rest 0.25 mV, active 0.75 mV였고 독립 수치 검사도 통과했다. 승인한 Mission의 기준은 active 창 RMS 평균 0.75 mV와 허용오차 10⁻⁶ mV였으며 결과는 `goal_met`이었다.

Ollama 0.40.19에서 Qwen3-4B-Instruct-2507 Q4_K_M을 로컬로 실행했다. Worker와 Reviewer는 각자의 실행 기록을 남겼으며 같은 모델 가중치를 사용했다. 스크립트가 고정 검색어로 Crossref에 실제 요청을 보내 메타데이터 2건을 받아 발행했다. 문헌 내용과 관련성은 메타데이터 조회와 별개다. 리뷰어는 문헌과 합성 신호 사이의 근거 부족을 지적했고 원고 초안과 수정본은 모두 `rejected`로 보존됐다.

| 산출물 또는 모델 | SHA-256 |
| --- | --- |
| Qwen3 GGUF | `3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597` |
| 합성 입력 CSV | `ac3f3a413e480370b3c539c944f12dc49272e470a5aa0485e61fbba72f046d64` |
| 조건별 RMS JSON | `3ceda684c1437688fb1d2fc7713aae270378d0de434f7d1ddf57b496fb3037c3` |
| 독립 수치 확인 JSON | `8a6175d12d811fe2145c6d87e93c0e0565097c1dabe986896d4b667e9f946ad7` |
| 실제 Crossref 응답을 저장한 문헌 에디션 | `883f1fec49efd3a0afa3832d2498058af5a322b9f45c4778cf8b848c855959a0` |
| 원고 반려 판정 에디션 | `9b448ccf90e00430ff9f2fc7f4a339123bdf6642b7f1e01370f3cfe9764db0f4` |
| Results에 발행한 PDF | `1760b0f30d54c43f348e29d2ea074762bb9c9074a415eda058f97cde03b62d70` |

Tectonic 0.17.0이 3쪽 PDF를 만들었다. PDF를 포함한 Results 15개 에디션을 별도의 읽기 전용 SQLite 연결에서 열어 길이와 해시를 확인했다. CLI의 별도 내보내기 PDF는 재컴파일되면서 Results PDF와 해시가 달라졌으므로 표에는 실제 발행 에디션의 값을 기록했다.

CSV 스키마는 `condition,time_s,amplitude_mv`만 허용한다. 피험자와 세션 식별자가 없고 이번 시험에는 모델 학습·검증 분할이 없다. 조건 사이 RMS 차이는 미리 정한 진폭을 재현한 결과로 해석한다. Engineering v2의 분류 워크플로는 별도의 Iris 데이터에서 행 기준 90/30/30 분할을 사용한다. 이 분할은 피험자 단위 EMG 검증에 해당하지 않는다. 임상·피험자 간 일반화는 이 결과로 판단할 수 없다. [EMG 입력과 수치 검증](../native-engine/emg-workflow.md) · [Iris 분할 소스](../../crates/athena-tooling/src/plugins/python/iris.py)

## 시나리오 B · RC 저역통과 회로

`athena-native plugin run`의 `ngspice/rc_analysis`에서 승인 전 상태가 `approval_required`인지 확인하고 ngspice 47의 각 호출에 승인했다. 두 호출의 프로세스 기록은 Seatbelt와 프로세스 그룹, 검증 완료, 종료 코드 0을 기록했다. C를 1 µF로 고정했다.

| R | 해석적 차단주파수 | ngspice 표본 수 | 최대 오차 | Bode CSV SHA-256 |
| --- | ---: | --- | --- | --- |
| 1 kΩ | 159.154943 Hz | AC 129, DC 11, 과도 824 | AC 이득 2.78×10⁻¹⁶ V/V, 위상 1.42×10⁻¹⁴°, 과도 5.00 µV | `1c2e975c2f321da1c514abbeec3356fe1e0dda2878c18ca82965d75761ca6b02` |
| 2 kΩ | 79.577472 Hz | AC 129, DC 11, 과도 824 | AC 이득 3.33×10⁻¹⁶ V/V, 위상 2.13×10⁻¹⁴°, 과도 5.00 µV | `69920001dbfb945a97a6390c69bfeafd59d4475ee1f8e7460e17bd0b2e64238b` |

독립적으로 계산한 `1 / (2πRC)`와 각 실행의 차단주파수 기록을 비교했다. 별도의 `engineering rc-low-pass` 호출로 그 주파수에서 0.7071067812 V/V와 −45.0°를 얻었다. AC·DC·과도 CSV, 넷리스트, 결과 JSON 10개 에디션을 다시 읽어 SHA-256을 대조했다. 새 CLI 프로세스의 조회 결과는 원 실행 기록과 일치했다. [재현 스크립트](../../scripts/engineering-acceptance.py)

별도 Scientific Python 플러그인으로 Bode PNG를 생성하려 했으나 이 호스트의 관리형 Python 환경이 저장된 프로필 검사를 통과하지 못했다. 이번 실제 실행에서 확인한 Bode 산출물은 CSV다.

## PR #80 · 승인 경계와 Ubuntu 검증

실행 직전 재탐색한 Solver 목록의 상태, 버전, 경로 및 격리 상태가 승인한 계획과 일치해야 한다. 회귀 테스트에서 승인된 계획과 현재 목록을 다르게 만들었을 때 실패 기록만 남았으며 산출물은 발행되지 않았다. 같은 승인 재사용도 실패했다. macOS 데스크톱 서비스 테스트에서 승인 및 프로젝트 범위 검사를 통과했다. RC/RLC, SciPy, STL, scikit-learn 실행 검사는 이 호스트에서 건너뛰었다. Windows의 Engineering v2 실행은 `unsupported`로 유지한다.

Ubuntu x86_64에서 apt로 관리하는 `/usr/bin/python3`와 그 인터프리터에서 불러오는 NumPy, SciPy, Matplotlib, pandas, scikit-learn, SymPy가 필요하다. Ubuntu의 패키지 이름은 `python3-numpy python3-scipy python3-matplotlib python3-pandas python3-sklearn python3-sympy`다. `ngspice`와 `bubblewrap`도 apt로 설치한다. GitHub Actions의 Python 액션이 PATH에 추가한 인터프리터에는 이 요건을 대신 적용할 수 없다. `/usr/bin/bwrap`이 일반 실행 계정에서 실제 user/PID 네임스페이스를 만들 수 있어야 한다. Ubuntu의 AppArmor나 컨테이너 정책이 이를 막으면 해당 작업은 격리를 허용한 러너에서 수행한다. FreeCAD는 별도 탐지 항목이다. STL 워크플로는 NumPy로 생성한 상자를 Rust에서 다시 읽고 체적·경계·수밀성을 검증한다.

데스크톱 테스트에는 Rust, Node와 잠금 파일의 QA npm 의존성, Tauri용 `libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev` 및 러너의 C/빌드 도구가 필요하다. 설치용 앱의 리소스를 준비했으면 그대로 사용한다. 헤드리스 테스트에는 기존 CI처럼 `TAURI_CONFIG`로 체크인된 프런트엔드를 선택할 수 있다.

```sh
/usr/bin/python3 -I -c 'import numpy, scipy, matplotlib, pandas, sklearn, sympy'
npm ci --prefix athena-backend-handoff/athena-codex-ui/qa --ignore-scripts
export TAURI_CONFIG='{"build":{"frontendDist":"frontend"},"bundle":{"active":false,"externalBin":null,"resources":null}}'
ATHENA_REQUIRE_LIVE_SCIENCE=1 cargo test --locked -p athena-tooling \
  --test engineering_automation_v2 -- --nocapture
ATHENA_REQUIRE_LIVE_SCIENCE=1 cargo test --locked --manifest-path src-tauri/Cargo.toml \
  native::engineering_v2::tests -- --nocapture
ATHENA_REQUIRE_RUST_QA_TRANSPORT=1 node --test \
  athena-backend-handoff/athena-codex-ui/qa/engineering-agent-v2-test.cjs
```

두 Cargo 검사에서는 의존성이 빠지면 실패한다. 마지막 명령은 DOM 상태와 Rust 데스크톱 서비스를 함께 확인하며, 테스트 전송 계층이 `ATHENA_ENGINEERING_RENDERER_TEST=1`을 자식 실행 파일에 설정한다. 네이티브 승인 창 자체는 통합 앱을 실행해 별도로 확인한다. 통합 커밋 `863084a`의 Ubuntu 26.04 실행에서 격리 확인, 네 워크플로, 결과 재발행과 Rust 전송 계층을 사용하는 DOM 검사가 모두 통과했다. ngspice 45.2가 만든 Bode PNG는 29,943바이트이며 SHA-256은 `d8b0ca389e0c18bde2ead17e51dd20132af16466394b3f1be7de6b98f31094ed`였다. FreeCAD 실행 파일은 발견되지 않았다. [실제 Ubuntu 실행 로그](https://github.com/yanaire/athena/actions/runs/47232788165/job/144704122158)
