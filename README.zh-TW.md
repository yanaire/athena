<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>以本機工作區為核心的 AI 研究工具。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <strong>繁體中文</strong> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.2.0 **Native Rust Developer Preview** 預設使用 Native Rust Engine 作為唯一的桌面執行環境。桌面版不包含 Pi SDK 或 Node.js 輔助程序（`athena-node`）。

- **模型與網路。** 提供 15 種介接器，包括 OpenAI Chat Completions 和 Responses、Anthropic、Gemini、Azure、Ollama 等。Credential Broker 透過作業系統檔案權限限制憑證檔案的存取。多模態影像輸入完全由 Rust 處理。模型供應商和 HTTP MCP 共用支援企業代理伺服器及自訂 CA 憑證的網路政策。遠端推論會將輸入傳送給所選供應商。
- **研究流程。** 將數值任務委派給 Research Bots，在 Team 中追蹤進度，並在 Research Inspector 檢視測量值與引用。可在論文編輯器中查看草稿，並使用 PDF.js 預覽 PDF。
- **工具與工程。** 透過 stdio 或 Streamable HTTP 連接 MCP 伺服器、執行 QuickJS 和 Python WASI Code Mode，並在 Engineering Surfaces 檢視工程結果。[Engineering SDK](docs/engineering/README.md)

## Native 桌面工作區

![Native Research Inspector 顯示合成 EMG 研究計畫和記錄的執行者、審查者工作。](docs/integration/evidence/native-research-board.png)

畫面擷取自 Chromium 中執行的打包版 Native 桌面前端，並以受控的 Tauri 回應呈現合成 EMG 研究紀錄。Research Inspector 可查看研究計畫、量測資料與驗證狀態。論文編輯器顯示引用證據及審查結果，PDF.js 則可預覽產生的論文。[論文編輯器畫面](docs/integration/evidence/native-manuscript-editor.png) · [畫面證據](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [已安裝應用程式驗收與基準](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全與授權審查](docs/release/v0.2.0-security-license-clearance.md)

## 快速開始

### 選項 A — 發佈版安裝程式或啟動器

v0.2.0 Developer Preview 尚未公開發佈。發佈後，可從 GitHub Releases 選擇 Apple Silicon DMG 或 Windows x64 NSIS `-setup.exe`。現有 v0.0.1 僅提供原始碼壓縮檔。[GitHub Releases](https://github.com/yanaire/athena/releases)

啟動器及其套件中繼資料已在儲存庫備妥，仍待發佈至外部套件登錄站。[發佈說明](docs/desktop-distribution.md)

| 管道 | 發佈後的指令 |
| --- | --- |
| npm 或 Bun | `npx @yanaire/athena` 或 `bunx @yanaire/athena`。若要指定 Developer Preview 標籤，請在套件名稱後加上 `@preview`。 |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### 選項 B — 從原始碼建置

請在目標作業系統準備 Node.js 24 或更新版本、Python 3、Rust 和平台工具。macOS 需要 Xcode Command Line Tools。Windows 需要 Visual Studio C++ 建置工具和 Windows SDK。在 Apple Silicon 上執行：

```sh
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs
```

第一個指令建置 `Athena.app`，第二個指令建立並驗證原始碼建置的 DMG。在 Windows x64 先執行 `npm ci --ignore-scripts`，再執行 `npm run desktop:build:windows`。執行 `cargo run -p athena-cli -- --help` 查看 Native CLI 說明。

開啟 Athena 後，在 **Settings → Models & connections** 設定並驗證工作區使用的模型。

## 平台支援

| 平台 | v0.2.0 桌面發佈 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG 目標。先用 `npm run desktop:build` 建置 `Athena.app`，再建立本機 DMG。不支援 Intel Mac（x86_64）。 |
| Windows 10/11 x64 | NSIS `-setup.exe` 目標。使用 `npm run desktop:build:windows` 建置。需要 `.NET Framework 4.8` 以上版本與 WebView2。 |
| Linux | 用於 Native CLI、Rust workspace 測試和瀏覽器 UI QA 的開發平台。v0.2.0 不提供桌面安裝程式。 |

Windows 上外部 Engineering SDK 求解器的受管理子程序隔離回報為 `unsupported`。[Engineering 支援矩陣](docs/engineering/support.md)

### 首次啟動與安裝程式驗證

macOS Developer Preview 使用 **ad hoc 簽署**，未經 Apple 公證。Windows NSIS 安裝程式**未簽署**（Authenticode `NotSigned`）。請保持 **Gatekeeper 和 SmartScreen 開啟**。開啟安裝程式前，請計算 SHA-256，並與發佈版 `SHA256SUMS.txt` 和 `release-manifest.json` 中的摘要核對。[發佈說明](docs/desktop-distribution.md)

## 移轉既有工作區

移轉為選擇性操作，會保留原工作區。Athena 偵測到舊資料後，**Settings → Files & history** 會提供移轉計畫供檢視與核准，之後才開始匯入。SQLite 備份包含已提交的 WAL 資料。憑證和秘密不會在未告知的情況下複製。請重新連接模型供應商，並明確核准移轉的權限。

CLI 使用 `athena-native migration` 下的 `plan-workspace`、`import-workspace`、`verify-workspace`。符合條件的匯入可用 `rollback-workspace` 復原。[移轉與復原指令](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 發佈證據與聲明

- [已安裝應用程式驗收與基準](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全與授權審查](docs/release/v0.2.0-security-license-clearance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [第三方聲明](THIRD_PARTY_NOTICES.md) · [Apache-2.0 授權](LICENSE) · [隱私權與資料](PRIVACY.md)
