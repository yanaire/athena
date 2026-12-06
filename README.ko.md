<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>내 컴퓨터에서 관리하는 AI 연구 작업 공간.</strong></p>
  <p><a href="README.md">English</a> · <strong>한국어</strong> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.5.0 — Developer Preview**의 유일한 데스크톱 런타임은 Native Rust Engine입니다. 데스크톱 패키지에는 Pi SDK와 Node.js 사이드카(`athena-node`)가 포함되지 않습니다.

- **모델과 네트워크.** OpenAI Chat Completions 및 Responses, Anthropic, Gemini, Azure, Ollama 등을 포함한 15개 어댑터를 지원합니다. Credential Broker는 OS 파일 권한으로 자격 증명 파일 접근을 제한합니다. 멀티모달 이미지 입력은 순수 Rust로 처리합니다. 모델 제공자와 HTTP MCP는 엔터프라이즈 프록시 및 사용자 지정 CA 인증서를 위한 네트워크 정책을 공유합니다. 원격 추론 입력은 선택한 제공자에게 전송됩니다.
- **연구 흐름.** Research Bots에 수치 미션을 위임하고 Team에서 진행을 살펴보며 Research Inspector에서 측정값과 인용을 검토할 수 있습니다. 원고 편집기에서 초안을 열고 PDF.js로 PDF를 미리 봅니다.
- **도구와 엔지니어링.** MCP stdio 또는 Streamable HTTP 서버를 연결하고 QuickJS 및 Python WASI Code Mode를 실행하며 Engineering Surfaces에서 결과를 검토할 수 있습니다. [Engineering SDK](docs/engineering/README.md)

## 대화에서 연구 시작하기

1. **Settings → Models & connections**에서 로컬 Ollama 모델을 연결하고 검증한 뒤 프로젝트 대화에서 해당 프로필을 선택하세요. **Research** 모드를 선택하거나 `/research`를 입력하세요.
2. Signal Viewer에서 등록한 신호의 구간과 채널을 선택해 첨부하세요. 공개 문헌 검색어와 출처, 가설, 연구 계획을 검토한 뒤 실행할 도구의 입력과 데이터 판본을 확인하고 승인하세요.
3. 선택한 신호에서는 채널별 RMS를 확인할 수 있습니다. 합성 분류 실험에서는 Scientific Notebook에서 Python으로 두 방법을 비교하고 새 커널에서 재실행합니다. 보고서에는 사전 기준과 결과, 독립 검증이 기록됩니다. Follow AI로 Workspace에서 인용된 판본을 열고, 체크포인트에서 중단·재개하거나 Research Bundle을 저장할 수 있습니다. [자율 연구 흐름](docs/native-engine/autonomous-study.md)

PR #86의 합성 분류 실험에서 균형 정확도 개선 폭은 최초 5.50%p, 재실험 3.41%p로 두 번 모두 사전 기준인 15%p에 미달했습니다. 실제 동작 라벨이 있는 실측 EMG의 분류 성능은 아직 검증되지 않았습니다. [통합 검증 기록](https://github.com/yanaire/athena/pull/86)

## 연구·엔지니어링 도구

- **Optimize.** 설정한 모델 제공자를 통해 자율 연구를 반복 실행합니다. 이전 측정값에 따라 다음 실험 조건을 조정하고, Athena를 다시 열면 저장된 체크포인트에서 연구를 이어갈 수 있습니다.
- **크로스 플랫폼 엔지니어링.** 고정된 실행 정책에 따른 솔버 진단 결과를 확인하고, 지원되는 플랫폼에서 승인한 솔버를 격리 실행할 수 있습니다. Windows x64에서 외부 솔버 격리는 여전히 `unsupported`입니다. [Engineering 지원표](docs/engineering/support.md)
- **과학 데이터와 뷰어.** 프로젝트 안에서 대용량 CSV를 탐색할 수 있습니다. 8채널 EMG/ECG/EEG/EDA 신호 뷰어는 최솟값·최댓값 피라미드를 사용해 배율을 바꿔도 신호의 극값을 보존합니다. 3D NIfTI 뷰어는 `.nii.gz`를 읽고 실제 복셀 간격을 반영하며 Single Slice, Slab MIP, 4× Overview, Oblique MPR 보기를 제공합니다.
- **문헌과 로컬 근거 자료.** TLS 인증서를 엄격히 검증하는 문헌 클라이언트로 7개 제공처를 검색하고, PDF의 특정 구절을 근거로 인용하고, 참고문헌을 BibTeX 또는 CSL-JSON으로 내보낼 수 있습니다. 프로젝트별 SQLite FTS5 색인은 검색 결과를 BM25 관련도순으로 보여줍니다.

프로젝트 Browser와 Paper Reader에서 승인한 자료를 Side View와 확장 Workspace로 열어 볼 수 있습니다. 물리 입력을 제어하는 Computer Use는 비활성 상태입니다. [연구 도구 권한](docs/native-engine/research-tool-execution.md) · [PR #64](https://github.com/yanaire/athena/pull/64)

## Native 데스크톱 작업 공간

![합성 EMG 연구 계획과 기록된 작업자·검토자 실행 내역을 보여주는 Native Research Inspector.](docs/integration/evidence/native-research-board.png)

패키징된 Native 데스크톱 프런트엔드를 Chromium에서 실행해, 제어된 Tauri 응답으로 합성 EMG 연구 기록을 표시한 화면입니다. Research Inspector에서 연구 계획, 측정값, 검증 상태를 확인할 수 있습니다. 원고 편집기에는 인용 근거와 검토 결과가 표시되며, PDF.js로 생성된 PDF를 열 수 있습니다. [원고 편집기 캡처](docs/integration/evidence/native-manuscript-editor.png) · [캡처 증거](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [설치 앱 인수 및 벤치마크 (v0.2.0)](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [보안 및 라이선스 검토 (v0.2.0)](docs/release/v0.2.0-security-license-clearance.md)

## 빠른 시작

### 옵션 A — 공개 후 설치 및 업데이트

v0.5.0 후보를 빌드하려면 아래 소스 빌드 절차를 따르세요. GitHub Releases, npm, Homebrew를 통한 공개 설치는 각 경로의 검증을 기다리고 있습니다. 아래 명령은 해당 버전의 설치 파일과 패키지 또는 Cask가 공개되고 검증된 뒤 사용하세요. [GitHub Releases](https://github.com/yanaire/athena/releases) · [배포 준비와 현재 상태](docs/desktop-distribution.md)

**Node.js 22 이상을 사용하는 macOS Apple Silicon 또는 Windows x64**

```sh
npm install --global @yanaire/athena@preview
athena setup
athena
```

런처는 OS와 아키텍처를 감지하고 확인을 받은 뒤 릴리스 명세와 다운로드 파일의 해시를 대조합니다. 새 프리뷰가 공개되면 `npm install --global @yanaire/athena@preview`를 다시 실행한 다음 `athena update`로 런처와 관리 대상 앱을 업데이트하세요. 앱을 지우려면 `athena uninstall`을 실행하세요. 연구 데이터는 보존됩니다. 이어서 `npm uninstall --global @yanaire/athena`로 명령을 제거할 수 있습니다. 다른 경로로 설치한 앱은 해당 경로로 업데이트하고 제거하세요.

**Homebrew를 사용하는 macOS Apple Silicon**

```sh
brew tap yanaire/tap
brew install --cask yanaire/tap/athena
brew upgrade --cask yanaire/tap/athena
```

앱을 지울 때는 `brew uninstall --cask yanaire/tap/athena`를 사용하세요. 앱 데이터를 보존하려면 `--zap`을 사용하지 마세요. 먼저 공식 Tap과 Cask가 공개되어야 합니다. Homebrew가 Cask 신뢰를 요구하면 소스를 확인한 뒤 `brew trust --cask yanaire/tap/athena`를 실행하세요.

**직접 다운로드**

macOS ARM64에서는 공식 릴리스에서 `Athena-aarch64-apple-darwin.dmg`와 `SHA256SUMS.txt`를 함께 받으세요. 터미널에서 다운로드 폴더로 이동해 `shasum -a 256 Athena-aarch64-apple-darwin.dmg`를 실행하고 출력된 해시를 `SHA256SUMS.txt`의 DMG 항목 및 릴리스 명세와 비교하세요. 그다음 DMG를 열어 Athena를 응용 프로그램 폴더에 복사합니다. Windows x64에서는 같은 릴리스의 `Athena-windows-x64-setup.exe`와 `release-manifest.json`을 받고 PowerShell에서 `Get-FileHash .\Athena-windows-x64-setup.exe -Algorithm SHA256`을 실행하세요. 결과를 명세의 `installers.windows-x64.sha256`과 비교한 뒤 설치 파일을 실행합니다. 앱을 교체해도 별도 작업 공간과 설정은 보존됩니다. 중요한 데이터는 업데이트 전에 백업하세요.

### 옵션 B — 소스 빌드

대상 플랫폼에서 Node.js 24 이상, Python 3, Rust 및 플랫폼 도구를 준비하세요. macOS에는 Xcode Command Line Tools, Windows에는 Visual Studio C++ 빌드 도구와 Windows SDK가 필요합니다. Apple Silicon에서 다음 명령을 실행하세요.

```sh
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs
```

첫 명령은 `Athena.app`을 빌드하고 두 번째 명령은 소스 빌드 DMG를 생성하고 확인합니다. Windows x64에서는 `npm ci --ignore-scripts` 후 `npm run desktop:build:windows`를 실행하세요. Native CLI 도움말은 `cargo run -p athena-cli -- --help`로 확인할 수 있습니다.

앱에서 **Settings → Models & connections**를 열고 제공자 프로필을 만든 뒤 모델 목록을 조회하세요. 프로젝트에 사용할 모델을 선택하고 짧은 메시지를 보내 응답을 확인하세요. [모델 연결 안내](docs/native-engine/provider-matrix.md)

## 플랫폼 지원

| 플랫폼 | v0.5.0 Developer Preview 대상 |
| --- | --- |
| macOS 13.5 이상 · Apple Silicon (ARM64) | DMG 대상. `npm run desktop:build`로 `Athena.app`을 만든 다음 로컬 DMG를 생성합니다. Intel Mac (x86_64)은 지원하지 않습니다. |
| Windows 10/11 x64 | NSIS `-setup.exe` 대상. `npm run desktop:build:windows`로 빌드합니다. `.NET Framework 4.8` 이상과 WebView2가 필요합니다. |
| Linux | Native CLI, Rust 워크스페이스 테스트와 브라우저 UI QA용 개발 플랫폼. 프리뷰의 Linux 데스크톱 의존성에는 [glib 0.18.5 보안 권고](https://github.com/advisories/GHSA-wrw7-89jp-8q8g)가 남아 있으며 Linux 데스크톱 설치 파일은 배포 대상에서 제외합니다. |

### 최초 실행 및 설치 파일 확인

Developer Preview의 macOS 앱은 ad hoc 서명을 사용하고 Apple 공증을 받지 않았으며 Windows 설치본은 미서명입니다. **Gatekeeper와 SmartScreen은 켜 둡니다.** macOS에서 검증한 다운로드를 신뢰하지만 실행이 차단됐다면, 실행을 한 번 시도한 후 **시스템 설정 → 개인정보 보호 및 보안 → 확인 없이 열기**에서 해당 앱의 예외를 선택할 수 있습니다. Windows에서는 미서명 설치본에 **파일 열기 - 보안 경고**와 알 수 없는 게시자가 표시될 수 있습니다. 파일의 출처와 SHA-256을 확인하고 신뢰하는 경우에만 해당 파일의 실행을 승인하며 “이 파일을 열기 전에 항상 확인” 설정은 유지하세요. SmartScreen 경고가 표시되거나 Smart App Control 또는 조직 정책이 설치를 차단할 수도 있습니다. 패키지 관리자를 사용해도 OS 검사는 적용됩니다. [Apple 안내](https://support.apple.com/ko-kr/102445) · [Microsoft SmartScreen 안내](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation) · [배포 안내](docs/desktop-distribution.md)

## 프로젝트 데이터 저장 위치

네이티브 앱은 프로젝트 데이터베이스(`athena-core.sqlite`)와 관련 파일을 macOS의 `~/Library/Application Support/com.athena.desktop-native`, Windows의 `%LOCALAPPDATA%\com.athena.desktop-native`에 저장합니다. 절대 경로로 `ATHENA_NATIVE_DATA_DIR`를 지정하면 해당 위치를 사용합니다. 데이터를 옮길 때는 앱을 종료한 뒤 전체 폴더를 백업하세요.

## 기존 작업 공간 이전

이전은 선택 사항이며 원래 작업 공간을 그대로 보존합니다. Athena가 기존 데이터를 감지하면 **Settings → Files & history**에서 계획을 확인하고 승인한 뒤 가져오기를 시작할 수 있습니다. SQLite 백업에는 커밋된 WAL 데이터가 포함됩니다. 자격 증명과 비밀은 사용자 모르게 복사되지 않습니다. 모델 제공자에 다시 연결하고 이전된 권한은 별도로 승인하세요.

CLI에서는 `athena-native migration`의 `plan-workspace`, `import-workspace`, `verify-workspace`를 사용하고, 조건을 충족하는 가져오기는 `rollback-workspace`로 되돌릴 수 있습니다. [이전 및 복구 명령](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 기여와 릴리스 검증 자료

문제를 제보할 때는 운영체제, 소스 리비전과 재현 절차를 함께 알려 주세요. 코드 기여 및 보안 취약점 비공개 제보 방법은 각 안내에서 확인할 수 있습니다. [기여 안내](CONTRIBUTING.md) · [보안 제보](SECURITY.md)


- [v0.3.0 릴리스 후보](docs/release/v0.3.0-release-candidate.md) · [실기기 인수 테스트 점검표](docs/release/phase3-real-device-acceptance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.5.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.5.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [설치 앱 인수 및 벤치마크](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [보안 및 라이선스 검토](docs/release/v0.2.0-security-license-clearance.md) · [오픈 소스 프리뷰 현황](docs/oss-preview-status.md)
- [제3자 고지](THIRD_PARTY_NOTICES.md) · [Apache-2.0 라이선스](LICENSE) · [개인정보 안내](PRIVACY.md)
