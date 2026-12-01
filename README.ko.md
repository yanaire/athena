<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>내 컴퓨터에서 관리하는 AI 연구 작업 공간.</strong></p>
  <p><a href="README.md">English</a> · <strong>한국어</strong> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.2.0 **Native Rust Developer Preview**는 Native Rust Engine을 기본이자 유일한 데스크톱 런타임으로 사용합니다. 데스크톱에는 Pi SDK나 Node.js 사이드카(`athena-node`)가 포함되지 않습니다.

- **모델과 네트워크.** OpenAI Chat Completions 및 Responses, Anthropic, Gemini, Azure, Ollama 등을 포함한 15개 어댑터를 지원합니다. Credential Broker는 OS 파일 권한으로 자격 증명 파일 접근을 제한합니다. 멀티모달 이미지 입력은 순수 Rust로 처리합니다. 모델 제공자와 HTTP MCP는 엔터프라이즈 프록시 및 사용자 지정 CA 인증서를 위한 네트워크 정책을 공유합니다. 원격 추론 입력은 선택한 제공자에게 전송됩니다.
- **연구 흐름.** Research Bots에 수치 미션을 위임하고 Team에서 진행을 살펴보며 Research Inspector에서 측정값과 인용을 검토할 수 있습니다. 원고 편집기에서 초안을 열고 PDF.js로 PDF를 미리 봅니다.
- **도구와 엔지니어링.** MCP stdio 또는 Streamable HTTP 서버를 연결하고 QuickJS 및 Python WASI Code Mode를 실행하며 Engineering Surfaces에서 결과를 검토할 수 있습니다. [Engineering SDK](docs/engineering/README.md)

## Native 데스크톱 작업 공간

![합성 EMG 연구 계획과 기록된 작업자·검토자 실행 내역을 보여주는 Native Research Inspector.](docs/integration/evidence/native-research-board.png)

패키징된 Native 데스크톱 프런트엔드를 Chromium에서 실행해, 제어된 Tauri 응답으로 합성 EMG 연구 기록을 표시한 화면입니다. Research Inspector에서 연구 계획, 측정값, 검증 상태를 확인할 수 있습니다. 원고 편집기에는 인용 근거와 검토 결과가 표시되며, PDF.js로 생성된 PDF를 열 수 있습니다. [원고 편집기 캡처](docs/integration/evidence/native-manuscript-editor.png) · [캡처 증거](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [설치 앱 인수 및 벤치마크](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [보안 및 라이선스 검토](docs/release/v0.2.0-security-license-clearance.md)

## 빠른 시작

### 옵션 A — 릴리즈 설치 파일 또는 런처

v0.2.0 Developer Preview는 공개를 앞두고 있습니다. 공개되면 GitHub Releases에서 Apple Silicon DMG 또는 Windows x64 NSIS `-setup.exe`를 선택하세요. 기존 v0.0.1 릴리즈는 소스 아카이브만 제공합니다. [GitHub Releases](https://github.com/yanaire/athena/releases)

런처와 패키지 메타데이터는 저장소에 준비되어 있지만 각 외부 레지스트리에 아직 게시되지 않았습니다. [배포 안내](docs/desktop-distribution.md)

| 채널 | 게시 후 명령 |
| --- | --- |
| npm 또는 Bun | `npx @yanaire/athena` 또는 `bunx @yanaire/athena`. Developer Preview 태그를 지정하려면 패키지 이름 뒤에 `@preview`를 붙이세요. |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### 옵션 B — 소스 빌드

대상 플랫폼에서 Node.js 24 이상, Python 3, Rust 및 플랫폼 도구를 준비하세요. macOS에는 Xcode Command Line Tools, Windows에는 Visual Studio C++ 빌드 도구와 Windows SDK가 필요합니다. Apple Silicon에서 다음 명령을 실행하세요.

```sh
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs
```

첫 명령은 `Athena.app`을 빌드하고 두 번째 명령은 소스 빌드 DMG를 생성하고 확인합니다. Windows x64에서는 `npm ci --ignore-scripts` 후 `npm run desktop:build:windows`를 실행하세요. Native CLI 도움말은 `cargo run -p athena-cli -- --help`로 확인할 수 있습니다.

앱을 연 뒤 **Settings → Models & connections**에서 작업 공간에 사용할 모델을 설정하고 연결을 확인하세요.

## 플랫폼 지원

| 플랫폼 | v0.2.0 데스크톱 배포 |
| --- | --- |
| macOS 13.5 이상 · Apple Silicon (ARM64) | DMG 대상. `npm run desktop:build`로 `Athena.app`을 만든 다음 로컬 DMG를 생성합니다. Intel Mac (x86_64)은 지원하지 않습니다. |
| Windows 10/11 x64 | NSIS `-setup.exe` 대상. `npm run desktop:build:windows`로 빌드합니다. `.NET Framework 4.8` 이상과 WebView2가 필요합니다. |
| Linux | Native CLI, Rust 워크스페이스 테스트와 브라우저 UI QA용 개발 플랫폼. v0.2.0 데스크톱 설치 파일은 없습니다. |

Windows에서 외부 Engineering SDK 솔버를 위한 관리형 하위 프로세스 격리는 `unsupported`로 보고됩니다. [Engineering 지원표](docs/engineering/support.md)

### 최초 실행 및 설치 파일 확인

macOS Developer Preview는 **ad hoc 서명**을 사용하며 Apple 공증을 받지 않았습니다. Windows NSIS 설치 파일은 서명되지 않았습니다(Authenticode `NotSigned`). **Gatekeeper와 SmartScreen을 계속 켜 두세요.** 설치 파일을 열기 전에 SHA-256을 계산해 릴리즈의 `SHA256SUMS.txt` 및 `release-manifest.json`과 비교하세요. [배포 안내](docs/desktop-distribution.md)

## 기존 작업 공간 이전

이전은 선택 사항이며 원래 작업 공간을 그대로 보존합니다. Athena가 기존 데이터를 감지하면 **Settings → Files & history**에서 계획을 확인하고 승인한 뒤 가져오기를 시작할 수 있습니다. SQLite 백업에는 커밋된 WAL 데이터가 포함됩니다. 자격 증명과 비밀은 사용자 모르게 복사되지 않습니다. 모델 제공자에 다시 연결하고 이전된 권한은 별도로 승인하세요.

CLI에서는 `athena-native migration`의 `plan-workspace`, `import-workspace`, `verify-workspace`를 사용하고, 조건을 충족하는 가져오기는 `rollback-workspace`로 되돌릴 수 있습니다. [이전 및 복구 명령](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 릴리즈 증거 및 고지

- [설치 앱 인수 및 벤치마크](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [보안 및 라이선스 검토](docs/release/v0.2.0-security-license-clearance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [제3자 고지](THIRD_PARTY_NOTICES.md) · [Apache-2.0 라이선스](LICENSE) · [개인정보 안내](PRIVACY.md)
