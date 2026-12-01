<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>以本地工作区为核心的 AI 辅助研究工具。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena 将模型对话、Research Bot、项目和研究成果集中在一个桌面应用中。通过 Research Inspector 的 **Team**、**Flow**、**Results** 和 **Tools**，可以跟踪委派任务、查看运行记录和下载成果。模型、插件、MCP、技能和设备可在工作区和 Settings 中管理。使用远程模型时，推理所需的输入会发送给提供方。

## 浏览器端运行演示

![Athena 接收 CSV 和电路文件、执行计算，并在 Research Inspector 中显示流程和保存的结果。](ui-evidence/recordings/athena-live-workflow.gif)

录制自 Linux 上实际运行的 Athena 浏览器端。CSV 和 RC 电路工具计算得到平均值 **19 mV**、时间常数 **1 ms**。保存的统计文件随后通过浏览器下载。录制中使用了测试模型响应。[浏览器验收测试](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## 快速开始

**Athena v0.2.0 开发者预览版**正在准备发布。现有 v0.0.1 发行版提供源码归档，桌面安装程序及下列分发渠道尚待公开。[GitHub Releases](https://github.com/yanaire/athena/releases) · [集成验收记录](docs/integration/unified-engineering-release-acceptance.md)

M7 原生 Rust 候选版可在 Apple Silicon 和 Windows x64 上使用 `npm run desktop:build:native` 单独构建。公开发布前仍需验证模型提供商及认证功能、工作区迁移、实际安装和再分发合规性。[M7 状态与构建说明](docs/native-engine/m7-cutover.md)

在 macOS 或 Linux 上运行此版本需要 Node.js 24.22.3、Python 3 和支持流式输出及工具调用的 OpenAI 兼容模型服务器。请将地址和模型 ID 替换为服务器的实际配置。

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

打开 <http://127.0.0.1:4317>，在 **Settings → Models & connections** 选择模型、验证连接并保存配置。打开或创建项目，启动研究对话。Windows PowerShell 命令和其他模型的设置见[源码安装指南](docs/installation.md)及[模型指南](docs/model-providers.md)。

## 桌面安装与平台支持

| 平台 | 源码构建 | 计划提供的安装文件 |
| --- | --- | --- |
| macOS 13.5 或更高版本 · Apple Silicon | `npm run desktop:build` | Apple Silicon DMG |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | 浏览器端和开发测试 | 暂无桌面安装程序 |

安装[构建依赖](docs/installation.md)后，在对应平台上构建。macOS 用户将完整的 `Athena.app` 复制到“应用程序”，再通过 Finder、Launchpad 或 Spotlight 打开。Windows 用户运行生成的 NSIS 安装程序，然后从“开始”菜单打开 **Athena**。Windows 需要 .NET Framework 4.8 或更高版本及 WebView2。公开下载的安装、更新和卸载仍需在各目标平台验收。

| 渠道 | 当前状态 |
| --- | --- |
| npm 和 Bun | `@yanaire/athena` 待发布 |
| Homebrew | `yanaire/tap/athena` Cask 待发布 |
| WinGet | `Yanaire.Athena` 待公开登记 |
| GitHub Releases | v0.0.1 仅提供源码。桌面版发布后，请选择与架构匹配的安装程序并核对 SHA-256。 |

计划提供的 `athena doctor` 命令可检查平台兼容性和安装状态。发布前请参阅[构建要求](docs/installation.md)和[已知限制](docs/known-limitations.md)。

### 首次启动、安全提示与数据保留

- **macOS.** 候选版本采用临时签名（ad hoc），尚未通过 Apple 公证。若 Gatekeeper 提示风险，请先核对来源和 SHA-256，再参考 Apple 指引。[Apple 支持](https://support.apple.com/zh-cn/102445)
- **Windows.** 候选 NSIS 安装程序未签名，SmartScreen 或 Smart App Control 可能发出警告或阻止运行。请核对发布者和已公布的 SHA-256。[Microsoft 指引](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **更新与卸载.** 使用原来的安装渠道。源码构建版可在 macOS 上替换应用，在 Windows 上用新版 NSIS 更新、通过“已安装的应用”卸载。请先备份工作区。Pi 默认使用 `~/.athena/workspace`，可用 `ATHENA_DATA_DIR` 修改。请保留独立的 Native Rust 工作区及自定义项目目录，以保留对话、设置和研究成果。[隐私与数据](PRIVACY.md)

## 工程插件与 Surfaces

Pi 是默认引擎。启用可选的 Native Rust 引擎后可使用 Engineering SDK 和内置 Surfaces。参阅 [SDK 指南](docs/engineering/README.md)，使用 `athena-native plugin` 查看目录，选择已批准的 CPython 3.12 或受支持的本地可执行文件，安装指定版本的插件并在项目中启用。每次执行前请检查并批准请求。[支持列表](docs/engineering/support.md)记录 Linux 实测范围、macOS 待验收内容以及 Windows 上标为 `unsupported` 的插件包。

[开发文档](docs/development.md) · [已知限制](docs/known-limitations.md) · [Apache-2.0 许可证](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md) · [发布前检查](docs/oss-preview-status.md) · [分发准备](docs/desktop-distribution.md)
