<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>A local-first workspace for AI-assisted research.</strong></p>
  <p><strong>English</strong> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena brings model chat, Research Bots, project workspaces and research results into one desktop app. Use the Research Inspector’s **Team**, **Flow**, **Results** and **Tools** tabs to follow delegated work, inspect recorded steps and download artifacts. Models, Plugins, MCP, Skills and Devices are managed from the workspace and Settings. With a remote model, inference inputs are sent to its provider.

## Browser demo

![Athena receives CSV and circuit files, runs calculations, and displays the workflow and saved results in the Research Inspector.](ui-evidence/recordings/athena-live-workflow.gif)

Recorded from the running Athena browser host on Linux. The CSV and RC workers computed a mean of **19 mV** and a time constant of **1 ms**, and the browser downloaded the saved statistics. Model responses were controlled for this recording. [Browser acceptance test](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## Quick start

**Athena v0.2.0 Developer Preview** is being prepared. The existing v0.0.1 release contains source archives. The desktop installers and the package-manager channels below are pending. [GitHub Releases](https://github.com/yanaire/athena/releases) · [Integration acceptance](docs/integration/unified-engineering-release-acceptance.md)

The M7 Native Rust candidate builds separately for Apple Silicon and Windows x64 with `npm run desktop:build:native`. Its release depends on provider and workspace migration parity, installation tests, and redistribution review. [M7 status and native build](docs/native-engine/m7-cutover.md)

To try the current checkout on macOS or Linux, use Node.js 24.22.3, Python 3 and an OpenAI-compatible server that supports streaming and tool calls. Replace the endpoint and model ID with the ones your server provides.

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

Open <http://127.0.0.1:4317>. In **Settings → Models & connections**, select and verify a model, save its profile, then create or open a project and start a research conversation. Windows PowerShell commands and more providers are covered in the [source installation guide](docs/installation.md) and [model guide](docs/model-providers.md).

## Desktop installation and platform support

| Platform | Source build | Planned download |
| --- | --- | --- |
| macOS 13.5+ · Apple Silicon | `npm run desktop:build` | Apple Silicon DMG |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | Browser host and development tests | Desktop installer unavailable |

Build on the matching platform after installing the [desktop prerequisites](docs/installation.md). On macOS, copy the complete `Athena.app` into Applications and open it via Finder, Launchpad or Spotlight. On Windows, run the generated NSIS installer and open **Athena** from Start. Windows requires .NET Framework 4.8+ and WebView2. Public-download installation, upgrades and removal still require acceptance on each target.

| Channel | Availability |
| --- | --- |
| npm and Bun | The `@yanaire/athena` launcher is pending publication. |
| Homebrew | The `yanaire/tap/athena` cask is pending publication. |
| WinGet | `Yanaire.Athena` is pending public registration. |
| GitHub Releases | v0.0.1 has source archives. Look for your architecture’s installer and published SHA-256 in a future desktop release. |

The planned launcher’s `athena doctor` command will check platform support and installation state. Until the launcher is published, check the [source prerequisites](docs/installation.md) and [known limitations](docs/known-limitations.md).

### First launch, security and data

- **macOS.** Candidate builds use ad hoc signing and are not Apple-notarized. Read the Gatekeeper message and verify the source and SHA-256 before following Apple’s guidance. [Apple support](https://support.apple.com/en-us/102445)
- **Windows.** The candidate NSIS installer is unsigned. SmartScreen or Smart App Control may warn or block it. Check the publisher information and the published digest when one is available. [Microsoft guidance](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **Updates and removal.** Use the same installation channel to replace or remove the app. For a source-built app, replace the app bundle on macOS, or use the generated NSIS installer and Windows **Installed apps** on Windows. Back up your workspace first. The default Pi workspace is `~/.athena/workspace` and can be set with `ATHENA_DATA_DIR`. The native engine uses a separate workspace. Keep those locations and any configured project folders to retain conversations, models, plugin settings and artifacts. [Privacy and data](PRIVACY.md) · [Native engine](docs/integration/unified-engineering-release-acceptance.md)

## Engineering plugins and Surfaces

Pi is the default engine. The opt-in Native Rust engine exposes the Engineering SDK and first-party Surfaces. In the [SDK guide](docs/engineering/README.md), use the `athena-native plugin` commands to inspect the catalog, install a pinned plugin with approved CPython 3.12 or a supported local executable, and enable it for a project. Review and approve each executable request. The [support matrix](docs/engineering/support.md) records verified Linux coverage, pending macOS live acceptance and Windows packs that report `unsupported`.

[Development](docs/development.md) · [Known limitations](docs/known-limitations.md) · [Apache-2.0 license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md) · [Open distribution gates](docs/oss-preview-status.md) · [Distribution setup](docs/desktop-distribution.md)
