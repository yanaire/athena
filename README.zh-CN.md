<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>以本地工作区为核心的 AI 研究工具。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.3.0 **Native Rust Release Candidate / Developer Preview** 以 Native Rust Engine 作为唯一的桌面运行时。桌面版不含 Pi SDK 或 Node.js 辅助进程（`athena-node`）。

- **模型与网络。** 提供 15 种适配器，包括 OpenAI Chat Completions 和 Responses、Anthropic、Gemini、Azure、Ollama 等。Credential Broker 通过操作系统文件权限限制凭据文件的访问。多模态图像输入完全由 Rust 处理。模型提供方和 HTTP MCP 共用支持企业代理及自定义 CA 证书的网络策略。远程推理会将输入发送给所选提供方。
- **研究流程。** 将数值任务委派给 Research Bots，在 Team 中跟进进度，并在 Research Inspector 中检查测量值和引用。可在论文编辑器中查看草稿，并使用 PDF.js 预览 PDF。
- **工具与工程。** 通过 stdio 或 Streamable HTTP 连接 MCP 服务器，运行 QuickJS 和 Python WASI Code Mode，并在 Engineering Surfaces 中查看工程结果。[Engineering SDK](docs/engineering/README.md)

## v0.3.0 新功能

- **Optimize。** 通过已配置的模型提供方运行自主研究循环，根据已有测量结果调整下一轮实验参数。重启 Athena 后，可从已保存的检查点继续。
- **跨平台工程。** 查看基于固定执行策略的求解器诊断结果，并在支持的平台上隔离运行已获批准的求解器。Windows x64 上的外部求解器隔离仍为 `unsupported`。[Engineering 支持矩阵](docs/engineering/support.md)
- **科学数据与查看器。** 在项目内浏览大型 CSV 文件。8 通道 EMG/ECG/EEG/EDA 信号查看器使用最小值和最大值金字塔，缩放时也能保留信号峰谷。3D NIfTI 查看器可读取 `.nii.gz`，按实际体素间距显示图像，并提供 Single Slice、Slab MIP、4× Overview 和 Oblique MPR 四种视图。
- **文献与本地证据。** 文献客户端通过严格的 TLS 证书验证查询 7 个文献来源。可引用 PDF 中的具体段落，并以 BibTeX 或 CSL-JSON 导出参考文献。每个项目都有独立的 SQLite FTS5 全文索引，搜索结果按 BM25 相关度排序。

Computer Use 属于 v0.4.0 的开发范围，在 v0.3.0 中未启用。[PR #64](https://github.com/yanaire/athena/pull/64)

## Native 桌面工作区

![Native Research Inspector 展示合成 EMG 研究计划和记录的执行者、审核者任务。](docs/integration/evidence/native-research-board.png)

截图来自在 Chromium 中运行的打包版 Native 桌面前端，使用受控的 Tauri 响应显示合成 EMG 研究记录。Research Inspector 可查看研究计划、测量数据和验证状态。论文编辑器可查看引用证据和审核结论，PDF.js 可预览生成的论文。[论文编辑器截图](docs/integration/evidence/native-manuscript-editor.png) · [截图证据](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [已安装应用验收与基准（v0.2.0）](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全与许可证审查（v0.2.0）](docs/release/v0.2.0-security-license-clearance.md)

## 快速开始

### 选项 A — 安装与更新

v0.3.0 尚未在 GitHub Releases 公开发布。发布前须在 Apple Silicon Mac 和 Windows 11 x64 电脑上完成 GUI 真机验收，验证实际模型和 API 调用，并通过最终安全审查。发布后，请选择 Apple Silicon 版 DMG 或 Windows x64 版 NSIS 安装程序（`-setup.exe`）。[GitHub Releases](https://github.com/yanaire/athena/releases)

从 v0.2.0 或 v0.2.1 升级会保留本地 SQLite 工作区（`PRAGMA user_version = 1`）。新增的科学数据集和项目证据索引以独立文件存放在工作区数据库旁。

npm/Bun、Homebrew 和 WinGet 渠道也仍待发布。[分发说明](docs/desktop-distribution.md)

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

| 平台 | v0.3.0 候选版的桌面分发目标 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG 目标。先用 `npm run desktop:build` 构建 `Athena.app`，再创建本地 DMG。不支持 Intel Mac（x86_64）。 |
| Windows 10/11 x64 | NSIS `-setup.exe` 目标。使用 `npm run desktop:build:windows` 构建。需要 `.NET Framework 4.8` 或更高版本及 WebView2。 |
| Linux | 用于 Native CLI、Rust workspace 测试和浏览器 UI QA 的开发平台。v0.3.0 不提供桌面安装程序。 |

### 首次启动与安装程序验证

此候选版的 macOS Developer ID 签名、Apple 公证和 Windows Authenticode 签名均未经验证。请保持 **Gatekeeper 和 SmartScreen 开启**。安装程序发布后，请在打开前计算其 SHA-256，并与 `SHA256SUMS.txt` 和 `release-manifest.json` 中的值逐一核对。[分发说明](docs/desktop-distribution.md)

## 迁移现有工作区

迁移是可选操作，原工作区会保留。Athena 检测到旧版数据后，**Settings → Files & history** 会提供迁移计划供检查和批准，然后才开始导入。SQLite 备份包含已提交的 WAL 数据。凭据和秘密不会在未提示时复制。请重新连接模型提供方，并明确批准迁移的权限。

CLI 使用 `athena-native migration` 下的 `plan-workspace`、`import-workspace`、`verify-workspace`。符合条件的导入可通过 `rollback-workspace` 撤销。[迁移与恢复命令](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## 发布证据与声明

- [v0.3.0 候选版本说明](docs/release/v0.3.0-release-candidate.md) · [真机验收清单](docs/release/phase3-real-device-acceptance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [已安装应用验收与基准](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [安全与许可证审查](docs/release/v0.2.0-security-license-clearance.md) · [开源预览版状态](docs/oss-preview-status.md)
- [第三方声明](THIRD_PARTY_NOTICES.md) · [Apache-2.0 许可证](LICENSE) · [隐私与数据](PRIVACY.md)
