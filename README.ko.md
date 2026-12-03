<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>내 컴퓨터에서 관리하는 AI 연구 작업 공간.</strong></p>
  <p><a href="README.md">English</a> · <strong>한국어</strong> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.3.0 **Native Rust Release Candidate / Developer Preview**의 유일한 데스크톱 런타임은 Native Rust Engine입니다. 데스크톱 패키지에는 Pi SDK와 Node.js 사이드카(`athena-node`)가 포함되지 않습니다.

- **모델과 네트워크.** OpenAI Chat Completions 및 Responses, Anthropic, Gemini, Azure, Ollama 등을 포함한 15개 어댑터를 지원합니다. Credential Broker는 OS 파일 권한으로 자격 증명 파일 접근을 제한합니다. 멀티모달 이미지 입력은 순수 Rust로 처리합니다. 모델 제공자와 HTTP MCP는 엔터프라이즈 프록시 및 사용자 지정 CA 인증서를 위한 네트워크 정책을 공유합니다. 원격 추론 입력은 선택한 제공자에게 전송됩니다.
- **연구 흐름.** Research Bots에 수치 미션을 위임하고 Team에서 진행을 살펴보며 Research Inspector에서 측정값과 인용을 검토할 수 있습니다. 원고 편집기에서 초안을 열고 PDF.js로 PDF를 미리 봅니다.
- **도구와 엔지니어링.** MCP stdio 또는 Streamable HTTP 서버를 연결하고 QuickJS 및 Python WASI Code Mode를 실행하며 Engineering Surfaces에서 결과를 검토할 수 있습니다. [Engineering SDK](docs/engineering/README.md)

## v0.3.0의 새 기능

- **Optimize.** 설정한 모델 제공자를 통해 자율 연구를 반복 실행합니다. 이전 측정값에 따라 다음 실험 조건을 조정하고, Athena를 다시 열면 저장된 체크포인트에서 연구를 이어갈 수 있습니다.
- **크로스 플랫폼 엔지니어링.** 고정된 실행 정책에 따른 솔버 진단 결과를 확인하고, 지원되는 플랫폼에서 승인한 솔버를 격리 실행할 수 있습니다. Windows x64에서 외부 솔버 격리는 여전히 `unsupported`입니다. [Engineering 지원표](docs/engineering/support.md)
- **과학 데이터와 뷰어.** 프로젝트 안에서 대용량 CSV를 탐색할 수 있습니다. 8채널 EMG/ECG/EEG/EDA 신호 뷰어는 최솟값·최댓값 피라미드를 사용해 배율을 바꿔도 신호의 극값을 보존합니다. 3D NIfTI 뷰어는 `.nii.gz`를 읽고 실제 복셀 간격을 반영하며 Single Slice, Slab MIP, 4× Overview, Oblique MPR 보기를 제공합니다.
- **문헌과 로컬 근거 자료.** TLS 인증서를 엄격히 검증하는 문헌 클라이언트로 7개 제공처를 검색하고, PDF의 특정 구절을 근거로 인용하고, 참고문헌을 BibTeX 또는 CSL-JSON으로 내보낼 수 있습니다. 프로젝트별 SQLite FTS5 색인은 검색 결과를 BM25 관련도순으로 보여줍니다.

Computer Use는 v0.4.0에서 다루는 기능으로, v0.3.0에서는 비활성화되어 있습니다. [PR #64](https://github.com/yanaire/athena/pull/64)

## Native 데스크톱 작업 공간

![합성 EMG 연구 계획과 기록된 작업자·검토자 실행 내역을 보여주는 Native Research Inspector.](docs/integration/evidence/native-research-board.png)

패키징된 Native 데스크톱 프런트엔드를 Chromium에서 실행해, 제어된 Tauri 응답으로 합성 EMG 연구 기록을 표시한 화면입니다. Research Inspector에서 연구 계획, 측정값, 검증 상태를 확인할 수 있습니다. 원고 편집기에는 인용 근거와 검토 결과가 표시되며, PDF.js로 생성된 PDF를 열 수 있습니다. [원고 편집기 캡처](docs/integration/evidence/native-manuscript-editor.png) · [캡처 증거](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [설치 앱 인수 및 벤치마크 (v0.2.0)](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [보안 및 라이선스 검토 (v0.2.0)](docs/release/v0.2.0-security-license-clearance.md)

## 빠른 시작

### 옵션 A — 설치 및 업데이트

v0.3.0은 아직 GitHub Releases에 공개되지 않았습니다. 공개하려면 Apple Silicon Mac과 Windows 11 x64 PC 실기기에서 GUI 인수 테스트를 마치고, 실제 모델 및 API 연동을 확인한 뒤 최종 보안 승인을 받아야 합니다. 공개 후에는 Apple Silicon용 DMG 또는 Windows x64용 NSIS `-setup.exe`를 선택하세요. [GitHub Releases](https://github.com/yanaire/athena/releases)

v0.2.0 또는 v0.2.1에서 업그레이드하면 기존 로컬 SQLite 작업 공간(`PRAGMA user_version = 1`)이 보존됩니다. 새 과학 데이터 세트와 프로젝트별 근거 자료 색인은 작업 공간 데이터베이스와 나란히 별도 파일로 저장됩니다.

npm/Bun, Homebrew, WinGet을 통한 배포도 아직 대기 중입니다. [배포 안내](docs/desktop-distribution.md)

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

| 플랫폼 | v0.3.0 릴리스 후보의 데스크톱 배포 대상 |
| --- | --- |
| macOS 13.5 이상 · Apple Silicon (ARM64) | DMG 대상. `npm run desktop:build`로 `Athena.app`을 만든 다음 로컬 DMG를 생성합니다. Intel Mac (x86_64)은 지원하지 않습니다. |
| Windows 10/11 x64 | NSIS `-setup.exe` 대상. `npm run desktop:build:windows`로 빌드합니다. `.NET Framework 4.8` 이상과 WebView2가 필요합니다. |
| Linux | Native CLI, Rust 워크스페이스 테스트와 브라우저 UI QA용 개발 플랫폼. v0.3.0 데스크톱 설치 파일은 없습니다. |

### 최초 실행 및 설치 파일 확인

이 릴리스 후보의 macOS Developer ID 서명 및 Apple 공증 여부와 Windows Authenticode 서명 여부는 아직 확인되지 않았습니다. **Gatekeeper와 SmartScreen을 계속 켜 두세요.** 설치 파일이 공개되면 열기 전에 SHA-256을 계산해 `SHA256SUMS.txt`와 `release-manifest.json`의 값과 대조하세요. [배포 안내](docs/desktop-distribution.md)

## 기존 작업 공간 이전

이전은 선택 사항이며 원래 작업 공간을 그대로 보존합니다. Athena가 기존 데이터를 감지하면 **Settings → Files & history**에서 계획을 확인하고 승인한 뒤 가져오기를 시작할 수 있습니다. SQLite 백업에는 커밋된 WAL 데이터가 포함됩니다. 자격 증명과 비밀은 사용자 모르게 복사되지 않습니다. 모델 제공자에 다시 연결하고 이전된 권한은 별도로 승인하세요.

CLI에서는 `athena-native migration`의 `plan-workspace`, `import-workspace`, `verify-workspace`를 사용하고, 조건을 충족하는 가져오기는 `rollback-workspace`로 되돌릴 수 있습니다. [이전 및 복구 명령](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 릴리즈 증거 및 고지

- [v0.3.0 릴리스 후보](docs/release/v0.3.0-release-candidate.md) · [실기기 인수 테스트 점검표](docs/release/phase3-real-device-acceptance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [설치 앱 인수 및 벤치마크](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [보안 및 라이선스 검토](docs/release/v0.2.0-security-license-clearance.md) · [오픈 소스 프리뷰 현황](docs/oss-preview-status.md)
- [제3자 고지](THIRD_PARTY_NOTICES.md) · [Apache-2.0 라이선스](LICENSE) · [개인정보 안내](PRIVACY.md)
