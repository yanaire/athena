<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>以本地工作区为核心的 AI 研究工具。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.2.0 **Native Rust Developer Preview** 默认使用 Native Rust Engine 作为唯一的桌面运行时。桌面版不包含 Pi SDK 或 Node.js 辅助进程（`athena-node`）。

- **模型与网络。** 提供 15 种适配器，包括 OpenAI Chat Completions 和 Responses、Anthropic、Gemini、Azure、Ollama 等。Credential Broker 通过操作系统文件权限限制凭据文件的访问。多模态图像输入完全由 Rust 处理。模型提供方和 HTTP MCP 共用支持企业代理及自定义 CA 证书的网络策略。远程推理会将输入发送给所选提供方。
- **研究流程。** 将数值任务委派给 Research Bots，在 Team 中跟进进度，并在 Research Inspector 中检查测量值和引用。可在论文编辑器中查看草稿，并使用 PDF.js 预览 PDF。
- **工具与工程。** 通过 stdio 或 Streamable HTTP 连接 MCP 服务器，运行 QuickJS 和 Python WASI Code Mode，并在 Engineering Surfaces 中查看工程结果。[Engineering SDK](docs/engineering/README.md)

## Native 桌面工作区

![Native Research Inspector 展示合成 EMG 研究计划和记录的执行者、审核者任务。](docs/integration/evidence/native-research-board.png)

截图来自在 Chromium 中运行的打包版 Native 桌面前端，使用受控的 Tauri 响应显示合成 EMG 研究记录。Research Inspector 可查看研究计划、测量数据和验证状态。论文编辑器可查看引用证据和审核结论，PDF.js 可预览生成的论文。[论文编辑器截图](docs/integration/evidence/native-manuscript-editor.png) · [截图证据](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [已安装应用验收与基准](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全与许可证审查](docs/release/v0.2.0-security-license-clearance.md)

## 快速开始

### 选项 A — 发布版安装程序或启动器

v0.2.0 Developer Preview 尚未公开发布。发布后，可从 GitHub Releases 选择 Apple Silicon DMG 或 Windows x64 NSIS `-setup.exe`。现有 v0.0.1 发行版仅含源码归档。[GitHub Releases](https://github.com/yanaire/athena/releases)

启动器及其软件包元数据已在仓库中准备好，仍待发布到外部软件包注册表。[分发说明](docs/desktop-distribution.md)

| 渠道 | 发布后的命令 |
| --- | --- |
| npm 或 Bun | `npx @yanaire/athena` 或 `bunx @yanaire/athena`。要使用 Developer Preview 标签，请在包名后加上 `@preview`。 |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### 选项 B — 从源码构建

请在目标操作系统上准备 Node.js 24 或更高版本、Python 3、Rust 和相应平台工具。macOS 需要 Xcode Command Line Tools。Windows 需要 Visual Studio C++ 构建工具和 Windows SDK。在 Apple Silicon 上运行：

```sh
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs
```

第一条命令构建 `Athena.app`，第二条命令创建并验证源码构建的 DMG。Windows x64 上先运行 `npm ci --ignore-scripts`，再运行 `npm run desktop:build:windows`。运行 `cargo run -p athena-cli -- --help` 查看 Native CLI 帮助。

打开 Athena 后，在 **Settings → Models & connections** 中配置并验证工作区使用的模型。

## 平台支持

| 平台 | v0.2.0 桌面分发 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG 目标。先用 `npm run desktop:build` 构建 `Athena.app`，再创建本地 DMG。不支持 Intel Mac（x86_64）。 |
| Windows 10/11 x64 | NSIS `-setup.exe` 目标。使用 `npm run desktop:build:windows` 构建。需要 `.NET Framework 4.8` 或更高版本及 WebView2。 |
| Linux | 用于 Native CLI、Rust workspace 测试和浏览器 UI QA 的开发平台。v0.2.0 不提供桌面安装程序。 |

Windows 上外部 Engineering SDK 求解器的受管子进程隔离报告为 `unsupported`。[Engineering 支持矩阵](docs/engineering/support.md)

### 首次启动与安装程序验证

macOS Developer Preview 使用 **ad hoc 签名**，未经 Apple 公证。Windows NSIS 安装程序**未签名**（Authenticode `NotSigned`）。请保持 **Gatekeeper 和 SmartScreen 开启**。打开安装程序前，请计算 SHA-256，并与发行版的 `SHA256SUMS.txt` 和 `release-manifest.json` 中的摘要核对。[分发说明](docs/desktop-distribution.md)

## 迁移现有工作区

迁移是可选操作，原工作区会保留。Athena 检测到旧版数据后，**Settings → Files & history** 会提供迁移计划供检查和批准，然后才开始导入。SQLite 备份包含已提交的 WAL 数据。凭据和秘密不会在未提示时复制。请重新连接模型提供方，并明确批准迁移的权限。

CLI 使用 `athena-native migration` 下的 `plan-workspace`、`import-workspace`、`verify-workspace`。符合条件的导入可通过 `rollback-workspace` 撤销。[迁移与恢复命令](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 发布证据与声明

- [已安装应用验收与基准](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全与许可证审查](docs/release/v0.2.0-security-license-clearance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [第三方声明](THIRD_PARTY_NOTICES.md) · [Apache-2.0 许可证](LICENSE) · [隐私与数据](PRIVACY.md)
