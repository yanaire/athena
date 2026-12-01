<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>以本機工作區為核心的 AI 輔助研究工具。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <strong>繁體中文</strong> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena 將模型對話、Research Bot、專案和研究成果集中在一個桌面應用程式中。可透過 Research Inspector 的 **Team**、**Flow**、**Results** 和 **Tools** 追蹤委派工作、檢視執行紀錄並下載成果。模型、外掛、MCP、技能和裝置可在工作區和 Settings 中管理。使用遠端模型時，推論所需的輸入會傳送給模型供應商。

## 瀏覽器版執行示範

![Athena 接收 CSV 和電路檔案、執行計算，並在 Research Inspector 中顯示流程和儲存的結果。](ui-evidence/recordings/athena-live-workflow.gif)

錄製自 Linux 上實際執行的 Athena 瀏覽器主機。CSV 和 RC 電路工具算出平均值 **19 mV**、時間常數 **1 ms**，儲存的統計檔案隨後由瀏覽器下載。錄製中使用了測試模型回應。[瀏覽器驗收測試](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## 快速開始

**Athena v0.2.0 開發者預覽版**正在準備公開。現有 v0.0.1 提供原始碼壓縮檔，桌面安裝程式與下列發佈管道仍待公開。[GitHub Releases](https://github.com/yanaire/athena/releases) · [整合驗收紀錄](docs/integration/unified-engineering-release-acceptance.md)

M7 原生 Rust 候選版本可在 Apple Silicon 和 Windows x64 上使用 `npm run desktop:build:native` 獨立建置。公開發佈前仍須驗證模型供應商與驗證功能、工作區移轉、實際安裝及再散布條件。[M7 進度與建置說明](docs/native-engine/m7-cutover.md)

在 macOS 或 Linux 上執行此版本需要 Node.js 24.22.3、Python 3，以及支援串流與工具呼叫的 OpenAI 相容模型伺服器。請將端點和模型 ID 換成伺服器的實際設定。

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

開啟 <http://127.0.0.1:4317>，在 **Settings → Models & connections** 選取模型、驗證連線並儲存設定檔，再開啟或建立專案以開始研究對話。Windows PowerShell 指令和其他模型的設定請見[原始碼安裝指南](docs/installation.md)與[模型指南](docs/model-providers.md)。

## 桌面安裝與平台支援

| 平台 | 從原始碼建置 | 預計提供的安裝檔 |
| --- | --- | --- |
| macOS 13.5 以上 · Apple Silicon | `npm run desktop:build` | Apple Silicon DMG |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | 瀏覽器主機與開發測試 | 無桌面安裝程式 |

安裝[建置所需工具](docs/installation.md)後，在相同的目標平台上建置。在 macOS 上將完整的 `Athena.app` 複製到「應用程式」，再從 Finder、Launchpad 或 Spotlight 開啟。在 Windows 上執行產生的 NSIS 安裝程式，再從「開始」功能表開啟 **Athena**。Windows 需要 .NET Framework 4.8 以上與 WebView2。公開下載版的安裝、更新和解除安裝仍須逐一驗收。

| 管道 | 目前狀態 |
| --- | --- |
| npm 與 Bun | `@yanaire/athena` 尚待發佈 |
| Homebrew | `yanaire/tap/athena` Cask 尚待發佈 |
| WinGet | `Yanaire.Athena` 尚待公開登錄 |
| GitHub Releases | v0.0.1 提供原始碼。桌面版公開後請選擇對應架構的安裝檔並核對 SHA-256。 |

預計提供的 `athena doctor` 可檢查平台支援和安裝狀態。發佈前請參考[建置需求](docs/installation.md)和[已知限制](docs/known-limitations.md)。

### 首次啟動、安全提示與資料保留

- **macOS.** 候選版本採用臨時簽署（ad hoc），尚未取得 Apple 公證。Gatekeeper 若顯示警告，請先核對來源和 SHA-256，再參考 Apple 指引。[Apple 支援](https://support.apple.com/zh-tw/102445)
- **Windows.** 候選 NSIS 安裝程式未簽署，SmartScreen 或 Smart App Control 可能發出警告或封鎖。請核對發佈者和已公布的 SHA-256。[Microsoft 指引](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **更新與移除.** 使用原來的安裝管道。由原始碼建置的版本可在 macOS 替換應用程式，在 Windows 用新版 NSIS 更新並從「已安裝的應用程式」移除。請先備份工作區。Pi 預設使用 `~/.athena/workspace`，可透過 `ATHENA_DATA_DIR` 變更。請保留獨立的 Native Rust 工作區及自行選定的專案目錄，以保留對話、設定和研究成果。[隱私權與資料](PRIVACY.md)

## 工程外掛與 Surfaces

Pi 是預設引擎。選用 Native Rust 引擎後即可使用 Engineering SDK 和內建 Surfaces。依照 [SDK 指南](docs/engineering/README.md)使用 `athena-native plugin` 瀏覽目錄，從經核准的 CPython 3.12 或支援的本機執行檔安裝指定版本的外掛，再於專案中啟用。每次執行前須檢查並核准請求。[支援表](docs/engineering/support.md)列出 Linux 實測範圍、macOS 待驗收項目，以及 Windows 上標示為 `unsupported` 的外掛套件。

[開發文件](docs/development.md) · [已知限制](docs/known-limitations.md) · [Apache-2.0 授權](LICENSE) · [第三方聲明](THIRD_PARTY_NOTICES.md) · [發佈前檢查](docs/oss-preview-status.md) · [發佈準備](docs/desktop-distribution.md)
