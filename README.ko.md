<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>통합 채팅, 멀티봇 자율 연구, 5-탭 엔지니어링 워크벤치를 갖춘 로컬 퍼스트 AI 연구 작업 공간.</strong></p>
  <p><a href="README.md">English</a> · <strong>한국어</strong> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
  <p>
    <a href="docs/release/v0.6.0-developer-preview.md"><strong>v0.6.0 릴리스 노트</strong></a> ·
    <a href="https://github.com/yanaire/athena/releases"><strong>다운로드</strong></a> ·
    <a href="docs/native-engine/autonomous-study.md"><strong>자율 연구 흐름</strong></a> ·
    <a href="docs/engineering/README.md"><strong>Engineering SDK</strong></a>
  </p>
</div>

<p align="center">
  <img src="assets/athena-v060-demo.gif" alt="로컬 프로젝트 폴더 트리, 인라인 SVG 검증 차트가 포함된 통합 채팅, 5-탭 엔지니어링 워크벤치 Side View를 보여주는 Athena v0.6.0 실제 작동 데모" width="100%">
</p>

**Athena v0.6.0 — Developer Preview**는 Node.js 사이드카 없이 단일 **Native Rust Engine**(Tauri 데스크톱, `#![forbid(unsafe_code)]`, 엄격한 CSP `default-src 'none'`)으로 동작합니다. 프로젝트 폴더, 대화 기록, 문헌 근거, 재현 가능한 `.athena` 연구 번들이 모두 내 컴퓨터에 안전하게 저장됩니다.

**[아테나 내장 T3 채팅](athena-t3/README.md)**은 저장소 루트에서 `npm run athena:t3`로 실행합니다. 채팅에 연구 주제를 적으면 현재 모델이 문헌 검토와 실험을 진행하고, 논문·CAD 모델·실험 차트를 우측 결과물 탭에 저장합니다. Rust 데스크톱은 [별도 빌드와 프로젝트 이전 안내](athena-t3/native/README.md)를 참고하세요.

## Athena 작동 방식

1. **실제 로컬 프로젝트 폴더로 연구 정리.** `~/Documents/AthenaProjects/<project>` 또는 직접 고른 로컬 폴더에 프로젝트를 생성합니다. 모든 대화는 `chats/<session>/{chat.md, chat.json, artifacts/*}`로 자동 동기화되며, 휴지통 기반 안전 삭제와 백그라운드 대화 제목 자동 요약을 지원합니다.
2. **통합 채팅 캔버스에서 바로 연구 실행.** **ChatGPT OAuth (`gpt-6-luna`)**, 로컬 **Ollama**, 그리고 OpenAI·Anthropic·Gemini·Azure 등 15개 모델 어댑터를 연결할 수 있습니다. 대화가 시작되면 입력창이 컴팩트하게 축소되어 대화 흐름과 **인라인 SVG 정량 검증 차트**(`verification_report.json`, `baseline.json`, `proposed.json`), **인라인 Markdown 논문 미리보기**를 한눈에 볼 수 있습니다.
3. **사용자 승인 기반 5-봇 멀티 에이전트 자율 연구.** Research 모드에서는 5명의 전문 에이전트(`paper-explorer`, `chief`, `data-analyst`, `engineering-bot`, `research-verifier`)가 Crossref·Europe PMC 문헌 검색, 실험 프로토콜 고정, Python 비교 실험 및 새 커널 독립 재검증, 정량 표와 실제 DOI 참고문헌이 포함된 8개 섹션 학술 논문 작성까지 협업합니다. 모든 외부 검색과 도구 입력은 사용자의 명시적 승인을 거쳐 실행됩니다.
4. **대화 옆에서 근거를 바로 확인하는 5-탭 Side View.** 상단 Side View 버튼(또는 `⌘\` / `Ctrl+\`)을 누르면 대화 화면을 벗어나지 않고 **엔지니어링 워크벤치**를 열 수 있습니다:
   - **Browser Use**: 라이브 웹 세션과 승인된 문헌 출처 탐색.
   - **Paper**: 논문 원문·번역 및 내장 PDF.js 페이지 열람.
   - **Workflow**: 멀티봇 실행 DAG, 체크포인트, 실행 상태 추적.
   - **Terminal**: 명령 실행 로그 및 새 Python 커널 재검증 출력 확인.
   - **Canvas**: 3D CAD, SPICE 회로, 8채널 생체신호, 차트 아티팩트 정밀 검사.

<p align="center">
  <img src="assets/athena-v060-workspace.png" alt="프로젝트 폴더 트리, 인라인 SVG 검증 차트, 5-탭 엔지니어링 워크벤치 Side View가 열린 Athena v0.6.0 작업 공간" width="100%">
</p>

## 핵심 기능

- **멀티 모델 & 자격 증명 보안**: ChatGPT OAuth, OpenAI Responses/Chat Completions, Anthropic, Gemini, Azure, Ollama 등 15개 어댑터, OS 권한 기반 Credential Broker, 순수 Rust 멀티모달 이미지 처리, 기업 프록시/사용자 CA 공통 네트워크 정책 지원.
- **재현 가능한 연구 번들**: 데이터셋 판본, SHA-256 해시, 사용자 승인 도구 영수증, 새 커널 검증 결과를 하나의 `project.athena` 번들로 봉인해 다른 환경에서도 그대로 검증할 수 있습니다.
- **과학·엔지니어링 도구**:
  - **문헌 & 로컬 근거**: 엄격한 TLS 검증으로 7개 학술 출처 검색, PDF 특정 구절 인용, BibTeX/CSL-JSON 내보내기, 프로젝트별 SQLite FTS5(BM25) 검색.
  - **신호·영상·솔버**: 극값을 보존하는 8채널 EMG/ECG/EEG/EDA 신호 뷰어, 3D NIfTI(`.nii.gz`) 뷰어, `ngspice` 회로 시뮬레이션, 3D CAD 뷰어, Wasmtime 51.0.1 기반 WASI Code Mode(QuickJS + Python).
  - **MCP·플러그인·스킬**: stdio 및 Streamable HTTP MCP 서버를 프로젝트 권한 범위 안에서 연결. [Engineering 지원표](docs/engineering/support.md)

## 빠른 시작

### 옵션 A — v0.6.0 공개 후 설치

[GitHub Releases](https://github.com/yanaire/athena/releases)에서 공식 설치 파일을 받고 `SHA256SUMS.txt` 및 `release-manifest.json`으로 SHA-256 해시를 확인한 뒤 설치하세요. [배포 현황](docs/desktop-distribution.md)

**macOS Apple Silicon / Windows x64 (Node.js 22+)**

```sh
npm install --global @yanaire/athena@preview
athena setup
athena
```

**macOS Apple Silicon (Homebrew)**

```sh
brew tap yanaire/tap
brew install --cask yanaire/tap/athena
brew upgrade --cask yanaire/tap/athena
```

**직접 다운로드**

- **macOS ARM64**: `Athena-aarch64-apple-darwin.dmg`와 `SHA256SUMS.txt`를 받아 `shasum -a 256 Athena-aarch64-apple-darwin.dmg`로 해시를 대조한 뒤 **Athena**를 응용 프로그램 폴더에 복사합니다.
- **Windows x64**: `Athena-windows-x64-setup.exe`와 `release-manifest.json`을 받아 `Get-FileHash .\Athena-windows-x64-setup.exe -Algorithm SHA256`으로 해시를 확인한 뒤 설치합니다.

### 옵션 B — 소스 빌드

Node.js 24+, Python 3, Rust 및 플랫폼 빌드 도구(macOS: Xcode Command Line Tools / Windows: Visual Studio C++ Build Tools + Windows SDK)가 필요합니다.

```sh
# macOS Apple Silicon
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs

# Windows x64
npm ci --ignore-scripts && npm run desktop:build:windows

# Native CLI
cargo run -p athena-cli -- --help
```

실행 후 **Settings → Models & connections**에서 ChatGPT OAuth 로그인 또는 로컬 Ollama를 연결하세요. [모델 연결 안내](docs/native-engine/provider-matrix.md)

## 플랫폼 지원

| 플랫폼 | v0.6.0 Developer Preview |
| --- | --- |
| **macOS 13.5+ · Apple Silicon (ARM64)** | DMG 설치 파일 (`npm run desktop:build`). Intel Mac(`x86_64`)은 미지원. |
| **Windows 10/11 x64** | NSIS `-setup.exe` 설치 파일 (`npm run desktop:build:windows`). `.NET Framework 4.8+` 및 WebView2 필요. 외부 솔버 격리는 `unsupported`. |
| **Linux** | Native CLI, Rust 워크스페이스 테스트 및 브라우저 UI QA용 개발 플랫폼. 상위 `glib 0.18.5` 권고([GHSA-wrw7-89jp-8q8g](https://github.com/advisories/GHSA-wrw7-89jp-8q8g))로 인해 데스크톱 설치 파일은 제외됩니다. |

> **최초 실행 안내:** Developer Preview는 macOS ad hoc 서명(미공증) 및 Windows 미서명 설치본을 사용합니다. Gatekeeper와 SmartScreen을 켜 둔 상태에서 공식 릴리스 명세의 SHA-256 해시를 확인하고 신뢰하는 파일만 승인하세요. [Apple 안내](https://support.apple.com/ko-kr/102445) · [Microsoft SmartScreen 안내](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation)

## 데이터 저장 위치 & 이전

- **로컬 프로젝트 폴더**: 기본값 `~/Documents/AthenaProjects/<project>` (또는 직접 지정한 경로), 대화별 `chats/<session>/{chat.md, chat.json, artifacts/*}` 자동 저장.
- **네이티브 앱 DB**: macOS `~/Library/Application Support/com.athena.desktop-native`, Windows `%LOCALAPPDATA%\com.athena.desktop-native` (`ATHENA_NATIVE_DATA_DIR`로 변경 가능).
- **기존 작업 공간 이전**: **Settings → Files & Storage** 또는 CLI `athena-native migration` (`plan-workspace`, `import-workspace`, `verify-workspace`, `rollback-workspace`). [이전 안내](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 릴리스 검증 자료 및 보안

- [v0.6.0 Developer Preview 릴리스 노트](docs/release/v0.6.0-developer-preview.md) · [PR #91 검증 기록](https://github.com/yanaire/athena/pull/91)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.6.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.6.0-x86_64-pc-windows-msvc.cdx.json)
- [기여 안내](CONTRIBUTING.md) · [보안 제보](SECURITY.md) · [제3자 고지](THIRD_PARTY_NOTICES.md) · [Apache-2.0 라이선스](LICENSE) · [개인정보 안내](PRIVACY.md)
