<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>以本機工作區為核心的 AI 研究工具。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <strong>繁體中文</strong> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.3.0 **Native Rust Release Candidate / Developer Preview** 以 Native Rust Engine 作為唯一的桌面執行環境。桌面版不含 Pi SDK 或 Node.js 輔助程序（`athena-node`）。

- **模型與網路。** 提供 15 種介接器，包括 OpenAI Chat Completions 和 Responses、Anthropic、Gemini、Azure、Ollama 等。Credential Broker 透過作業系統檔案權限限制憑證檔案的存取。多模態影像輸入完全由 Rust 處理。模型供應商和 HTTP MCP 共用支援企業代理伺服器及自訂 CA 憑證的網路政策。遠端推論會將輸入傳送給所選供應商。
- **研究流程。** 將數值任務委派給 Research Bots，在 Team 中追蹤進度，並在 Research Inspector 檢視測量值與引用。可在論文編輯器中查看草稿，並使用 PDF.js 預覽 PDF。
- **工具與工程。** 透過 stdio 或 Streamable HTTP 連接 MCP 伺服器、執行 QuickJS 和 Python WASI Code Mode，並在 Engineering Surfaces 檢視工程結果。[Engineering SDK](docs/engineering/README.md)

## v0.3.0 新功能

- **Optimize。** 透過已設定的模型供應商執行自主研究迴圈，依據先前的量測結果調整下一輪實驗參數。重新啟動 Athena 後，可以從儲存的檢查點繼續。
- **跨平台工程。** 可查看依固定執行政策產生的求解器診斷結果，並在支援的平台上隔離執行已核准的求解器。Windows x64 的外部求解器隔離仍為 `unsupported`。[Engineering 支援矩陣](docs/engineering/support.md)
- **科學資料與檢視器。** 可在專案內瀏覽大型 CSV 檔案。8 通道 EMG/ECG/EEG/EDA 訊號檢視器利用最小值與最大值金字塔，在縮放時保留訊號的峰值與谷值。3D NIfTI 檢視器可讀取 `.nii.gz`，依實際體素間距顯示影像，並提供 Single Slice、Slab MIP、4× Overview 及 Oblique MPR 四種檢視模式。
- **文獻與本機佐證資料。** 文獻用戶端透過嚴格的 TLS 憑證驗證查詢 7 個文獻來源。可引用 PDF 中的特定段落作為佐證，並將書目資料匯出為 BibTeX 或 CSL-JSON。每個專案各有獨立的 SQLite FTS5 全文索引，搜尋結果依 BM25 相關性排序。

Computer Use 屬於 v0.4.0 的開發範圍，在 v0.3.0 中未啟用。[PR #64](https://github.com/yanaire/athena/pull/64)

## Native 桌面工作區

![Native Research Inspector 顯示合成 EMG 研究計畫和記錄的執行者、審查者工作。](docs/integration/evidence/native-research-board.png)

畫面擷取自 Chromium 中執行的打包版 Native 桌面前端，並以受控的 Tauri 回應呈現合成 EMG 研究紀錄。Research Inspector 可查看研究計畫、量測資料與驗證狀態。論文編輯器顯示引用證據及審查結果，PDF.js 則可預覽產生的論文。[論文編輯器畫面](docs/integration/evidence/native-manuscript-editor.png) · [畫面證據](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [已安裝應用程式驗收與基準（v0.2.0）](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全與授權審查（v0.2.0）](docs/release/v0.2.0-security-license-clearance.md)

## 快速開始

### 選項 A — 安裝與更新

v0.3.0 尚未在 GitHub Releases 公開發佈。發佈前須在 Apple Silicon Mac 與 Windows 11 x64 電腦上完成 GUI 實機驗收、驗證實際的模型與 API 呼叫，並通過最終安全審查。發佈後，請選擇 Apple Silicon 版 DMG 或 Windows x64 版 NSIS 安裝程式（`-setup.exe`）。[GitHub Releases](https://github.com/yanaire/athena/releases)

從 v0.2.0 或 v0.2.1 升級會保留本機 SQLite 工作區（`PRAGMA user_version = 1`）。新增的科學資料集與專案佐證索引會以獨立檔案儲存在工作區資料庫旁。

npm/Bun、Homebrew 和 WinGet 管道也仍待發佈。[發佈說明](docs/desktop-distribution.md)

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

| 平台 | v0.3.0 候選版的桌面發佈目標 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG 目標。先用 `npm run desktop:build` 建置 `Athena.app`，再建立本機 DMG。不支援 Intel Mac（x86_64）。 |
| Windows 10/11 x64 | NSIS `-setup.exe` 目標。使用 `npm run desktop:build:windows` 建置。需要 `.NET Framework 4.8` 以上版本與 WebView2。 |
| Linux | 用於 Native CLI、Rust workspace 測試和瀏覽器 UI QA 的開發平台。v0.3.0 不提供桌面安裝程式。 |

### 首次啟動與安裝程式驗證

此候選版的 macOS Developer ID 簽署、Apple 公證及 Windows Authenticode 簽署皆未經驗證。請保持 **Gatekeeper 和 SmartScreen 開啟**。安裝程式發佈後，請在開啟前計算其 SHA-256，並與 `SHA256SUMS.txt` 及 `release-manifest.json` 中的值逐一核對。[發佈說明](docs/desktop-distribution.md)

## 移轉既有工作區

移轉為選擇性操作，會保留原工作區。Athena 偵測到舊資料後，**Settings → Files & history** 會提供移轉計畫供檢視與核准，之後才開始匯入。SQLite 備份包含已提交的 WAL 資料。憑證和秘密不會在未告知的情況下複製。請重新連接模型供應商，並明確核准移轉的權限。

CLI 使用 `athena-native migration` 下的 `plan-workspace`、`import-workspace`、`verify-workspace`。符合條件的匯入可用 `rollback-workspace` 復原。[移轉與復原指令](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 發佈證據與聲明

- [v0.3.0 候選版本說明](docs/release/v0.3.0-release-candidate.md) · [實機驗收檢查表](docs/release/phase3-real-device-acceptance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [已安裝應用程式驗收與基準](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全與授權審查](docs/release/v0.2.0-security-license-clearance.md) · [開源預覽版狀態](docs/oss-preview-status.md)
- [第三方聲明](THIRD_PARTY_NOTICES.md) · [Apache-2.0 授權](LICENSE) · [隱私權與資料](PRIVACY.md)
