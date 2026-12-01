<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>내 컴퓨터에서 관리하는 AI 연구 작업 공간.</strong></p>
  <p><a href="README.md">English</a> · <strong>한국어</strong> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena는 모델 채팅, Research Bot, 프로젝트, 연구 결과를 한 데스크톱 앱에 모읍니다. Research Inspector의 **Team**, **Flow**, **Results**, **Tools** 탭에서 위임한 작업과 실행 흐름을 확인하고 결과물을 내려받을 수 있습니다. 모델, Plugins, MCP, Skills, Devices는 작업 공간과 Settings에서 관리합니다. 원격 모델을 연결하면 추론에 필요한 입력이 해당 제공자에게 전송됩니다.

## 브라우저 실행 데모

![Athena가 CSV와 회로 파일을 받아 계산하고, Research Inspector에 작업 흐름과 저장된 결과를 표시하는 화면.](ui-evidence/recordings/athena-live-workflow.gif)

Linux에서 실행한 Athena 브라우저 호스트를 녹화했습니다. CSV와 RC 도구가 계산한 평균은 **19 mV**, 시정수는 **1 ms**이며, 저장된 통계 파일을 브라우저에서 내려받았습니다. 녹화에서는 테스트용 모델 응답을 사용했습니다. [브라우저 인수 테스트](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## 빠른 시작

**Athena v0.2.0 개발자 프리뷰**를 준비 중입니다. 기존 v0.0.1 릴리즈에는 소스 압축 파일이 올라와 있습니다. 데스크톱 설치 파일과 아래 패키지 배포 경로는 공개 대기 상태입니다. [GitHub Releases](https://github.com/yanaire/athena/releases) · [통합 인수 기록](docs/integration/unified-engineering-release-acceptance.md)

M7 Native Rust 후보는 Apple Silicon과 Windows x64에서 `npm run desktop:build:native`로 별도 빌드합니다. 공개 전에는 모델·인증 기능과 작업 공간 이전, 실제 설치, 재배포 고지를 검증해야 합니다. [M7 진행 상황 및 빌드](docs/native-engine/m7-cutover.md)

macOS 또는 Linux에서 이 체크아웃을 실행하려면 Node.js 24.22.3, Python 3, 스트리밍과 도구 호출을 지원하는 OpenAI 호환 모델 서버가 필요합니다. 아래 주소와 모델 ID를 서버 설정에 맞게 바꾸세요.

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

<http://127.0.0.1:4317>을 열고 **Settings → Models & connections**에서 모델을 선택해 연결을 확인하세요. 프로필을 저장한 뒤 프로젝트를 만들거나 열고 새 연구 대화를 시작하세요. Windows PowerShell 명령과 다른 모델 설정은 [소스 설치 안내](docs/installation.ko.md)와 [모델 안내](docs/model-providers.md)를 참고하세요.

## 데스크톱 설치와 지원 플랫폼

| 플랫폼 | 소스 빌드 | 배포 예정 파일 |
| --- | --- | --- |
| macOS 13.5 이상 · Apple Silicon | `npm run desktop:build` | Apple Silicon DMG |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | 브라우저 호스트 및 개발 테스트 | 데스크톱 설치 파일 미지원 |

[빌드 요구사항](docs/installation.ko.md)을 설치한 뒤 대상과 같은 플랫폼에서 빌드하세요. macOS에서는 `Athena.app` 전체를 응용 프로그램 폴더로 복사한 뒤 Finder, Launchpad 또는 Spotlight에서 엽니다. Windows에서는 생성한 NSIS 설치 파일을 실행한 후 시작 메뉴에서 **Athena**를 엽니다. Windows에는 .NET Framework 4.8 이상과 WebView2가 필요합니다. 공개 다운로드를 통한 설치·업데이트·제거는 플랫폼별 인수 검증이 필요합니다.

| 배포 경로 | 현재 상태 |
| --- | --- |
| npm 및 Bun | `@yanaire/athena` 런처 게시 대기 |
| Homebrew | `yanaire/tap/athena` Cask 게시 대기 |
| WinGet | `Yanaire.Athena` 공개 등록 대기 |
| GitHub Releases | v0.0.1에서 소스만 다운로드할 수 있습니다. 데스크톱 릴리즈가 나오면 아키텍처별 설치 파일과 공개 SHA-256을 확인하세요. |

배포 예정인 런처의 `athena doctor` 명령은 플랫폼 지원 여부와 설치 상태를 확인합니다. 게시 전에는 [소스 빌드 요구사항](docs/installation.ko.md)과 [알려진 제한사항](docs/known-limitations.md)을 확인하세요.

### 최초 실행, 보안, 데이터 보존

- **macOS.** 후보 빌드는 Ad-hoc 서명을 사용하며 Apple 공증을 받지 않았습니다. Gatekeeper 경고가 뜨면 파일 출처와 SHA-256을 확인한 뒤 Apple 공식 안내를 따르세요. [Apple 지원](https://support.apple.com/ko-kr/102445)
- **Windows.** 후보 NSIS 설치 파일은 미서명 상태입니다. SmartScreen 또는 Smart App Control이 경고를 표시하거나 실행을 차단할 수 있습니다. 게시자 정보와 공개된 SHA-256을 확인하세요. [Microsoft 안내](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **업데이트와 제거.** 설치할 때 사용한 경로로 앱을 교체하거나 제거하세요. 소스 빌드는 macOS에서 앱 번들을 교체하고, Windows에서는 새 NSIS 설치 파일로 업데이트하거나 **설치된 앱**에서 제거합니다. 먼저 연구 데이터를 백업하세요. Pi 작업 공간은 기본적으로 `~/.athena/workspace`에 있으며 `ATHENA_DATA_DIR`로 바꿀 수 있습니다. Native Rust는 별도의 작업 공간을 사용합니다. 대화, 모델 설정, 플러그인 설정, 결과물을 보존하려면 두 작업 공간과 별도로 지정한 프로젝트 폴더를 유지하세요. [개인정보와 데이터](PRIVACY.md) · [Native Rust 인수 기록](docs/integration/unified-engineering-release-acceptance.md)

## 엔지니어링 플러그인과 Surfaces

기본 엔진은 Pi입니다. 선택적으로 Native Rust를 켜면 Engineering SDK와 기본 Surfaces를 사용할 수 있습니다. [SDK 안내](docs/engineering/README.md)에 따라 `athena-native plugin` 명령으로 카탈로그를 확인하고, 승인한 CPython 3.12 또는 지원하는 로컬 실행 파일로 플러그인의 지정 버전을 설치한 후 프로젝트에서 활성화하세요. 도구를 실행할 때는 요청마다 입력과 권한을 확인하고 승인합니다. [지원표](docs/engineering/support.md)에는 Linux 실검증 범위, macOS 검증 대기 항목, Windows에서 `unsupported`로 표시되는 팩이 나와 있습니다.

[개발 안내](docs/development.md) · [알려진 제한사항](docs/known-limitations.md) · [Apache-2.0 라이선스](LICENSE) · [제3자 고지](THIRD_PARTY_NOTICES.md) · [배포 전 남은 검증](docs/oss-preview-status.md) · [배포 준비 안내](docs/desktop-distribution.md)
