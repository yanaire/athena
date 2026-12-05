<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>A local-first workspace for AI-assisted research.</strong></p>
  <p><strong>English</strong> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.5.0 — Developer Preview** uses the Native Rust Engine as its sole desktop runtime. The desktop package contains neither the Pi SDK nor the Node.js sidecar (`athena-node`).

- **Models and networking.** Connect through 15 provider adapters, including OpenAI Chat Completions and Responses, Anthropic, Gemini, Azure and Ollama. The Credential Broker uses OS permissions to protect credentials. Multimodal image processing runs in pure Rust. Providers and HTTP MCP share a network policy for enterprise proxies and custom CA certificates. Remote inference sends inputs to the selected provider.
- **Research workflow.** Delegate numerical missions to Research Bots, follow work in Team, and review measurements and citations in the Research Inspector. Open drafts in the manuscript editor and PDFs in the built-in PDF.js preview.
- **Tools and engineering.** Connect MCP servers over stdio or Streamable HTTP, run QuickJS and Python in WASI Code Mode, and review engineering results in Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Research from chat

1. Connect and verify a loopback Ollama model in **Settings → Models & connections**, then select its profile in a project conversation. Choose **Research** or enter `/research`.
2. Attach a registered recording and select the time range and channels in Signal Viewer. Review the proposed public literature queries, sources, hypothesis and protocol. Approve the exact dataset edition and tool inputs before execution.
3. Inspect each channel’s RMS in the selected recording. For a synthetic classification study, Scientific Notebook runs the Python comparison and a fresh kernel repeats it. The report retains the original criterion, results and verification. Follow AI opens the cited edition in Workspace. Pause or resume at a checkpoint and save the sealed Research Bundle. [Study workflow](docs/native-engine/autonomous-study.md)

In the PR #86 synthetic classification run, balanced accuracy improved by 5.50 percentage points and by 3.41 on replication. Both missed the prespecified 15-point improvement. Classification on labeled, measured EMG remains unverified. [Integration record](https://github.com/yanaire/athena/pull/86)

## Research and engineering tools

- **Optimize.** Run an autonomous research loop through your configured model provider. Adaptive optimization uses earlier measurements to choose the next trial, and durable checkpoints let you resume after restarting Athena.
- **Cross-platform engineering.** Inspect solver diagnostics tied to the pinned execution policy and run approved solvers in isolation on supported platforms. On Windows x64, external solver isolation remains `unsupported`. [Engineering support matrix](docs/engineering/support.md)
- **Scientific datasets and surfaces.** Browse large CSV files within a project. The 8-channel EMG/ECG/EEG/EDA signal viewer uses a min-max pyramid to preserve peaks as you zoom. The 3D NIfTI viewer reads `.nii.gz`, respects physical voxel spacing and offers Single Slice, Slab MIP, 4× Overview and Oblique MPR.
- **Literature and local evidence.** The literature client queries seven providers with strict TLS certificate verification. Cite individual PDF passages and export references as BibTeX or CSL-JSON. Each project has its own SQLite FTS5 index, with results ranked by BM25.

The project Browser and Paper Reader can follow an approved source into Side View or the expanded Workspace. Physical Computer Use is disabled. [Research tool permissions](docs/native-engine/research-tool-execution.md) · [PR #64](https://github.com/yanaire/athena/pull/64)

## Native desktop workspace

![Native Research Inspector showing the synthetic EMG research plan and recorded worker and reviewer attempts.](docs/integration/evidence/native-research-board.png)

The screenshot shows the packaged Native desktop frontend captured in Chromium with controlled Tauri responses and recorded data from a synthetic EMG study. The Research Inspector lets you review the plan, measurements and their verification status. The manuscript editor shows cited evidence and the review decision, and PDF.js previews the compiled manuscript. [Manuscript editor capture](docs/integration/evidence/native-manuscript-editor.png) · [Capture evidence](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Installed-app acceptance and benchmarks (v0.2.0)](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Security and license clearance (v0.2.0)](docs/release/v0.2.0-security-license-clearance.md)

## Quick start

### Option A — Install and update after publication

To build this v0.5.0 candidate, follow the source-build instructions below. Public installation from GitHub Releases, npm and Homebrew is pending verification for each channel. Use the commands below once the matching release assets, package or Cask have been published and verified. [GitHub Releases](https://github.com/yanaire/athena/releases) · [Distribution and current status](docs/desktop-distribution.md)

**macOS Apple Silicon or Windows x64 with Node.js 22 or later**

```sh
npm install --global @yanaire/athena@preview
athena setup
athena
```

The launcher selects the supported OS and architecture, requests confirmation and verifies the download against the release manifest. To update the launcher and its managed desktop after a new preview is published, run `npm install --global @yanaire/athena@preview` followed by `athena update`. To remove the managed desktop while keeping research data, run `athena uninstall`, then remove the command with `npm uninstall --global @yanaire/athena`. Use the channel that installed an existing app for its updates and removal.

**macOS Apple Silicon with Homebrew**

```sh
brew tap yanaire/tap
brew install --cask yanaire/tap/athena
brew upgrade --cask yanaire/tap/athena
```

Run `brew uninstall --cask yanaire/tap/athena` to remove the app. Do not use `--zap` if you want to keep app data. The official tap and its Cask must be published first. If Homebrew asks you to trust the Cask, review its source and run `brew trust --cask yanaire/tap/athena`.

**Direct download**

On macOS ARM64, download `Athena-aarch64-apple-darwin.dmg` and `SHA256SUMS.txt` from the same official release. In Terminal, change to the download directory and run `shasum -a 256 Athena-aarch64-apple-darwin.dmg`. Compare the printed digest with the DMG entry in both `SHA256SUMS.txt` and the release manifest, then open the DMG and copy Athena to Applications. On Windows x64, download `Athena-windows-x64-setup.exe` and `release-manifest.json` from the same release. In PowerShell, run `Get-FileHash .\Athena-windows-x64-setup.exe -Algorithm SHA256` and compare it with `installers.windows-x64.sha256` in the manifest before running the installer. Replacing the installed app preserves its separate workspaces and settings. Back up important data before upgrading.

### Option B — Build from source

Build on the target platform with Node.js 24+, Python 3, Rust and the platform toolchain (Xcode Command Line Tools on macOS, or Visual Studio C++ build tools and the Windows SDK on Windows). From the checkout on Apple Silicon:

```sh
npm ci --ignore-scripts && npm run desktop:build
```

The macOS build produces `Athena.app`. Run `node scripts/check-macos-dmg.mjs` afterward to create and verify a local DMG. On Windows x64, run `npm ci --ignore-scripts`, then `npm run desktop:build:windows`. For the Native CLI, run `cargo run -p athena-cli -- --help`.

After installation, open **Settings → Models & connections**, add a provider profile and check its model catalog. Select a model for the project and send a chat message to verify inference. [Provider compatibility](docs/native-engine/provider-matrix.md)

## Platform support

| Platform | v0.5.0 Developer Preview targets |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG installer target. Build `Athena.app` with `npm run desktop:build` before creating a local DMG. Intel Macs (x86_64) are unsupported. |
| Windows 10/11 x64 | NSIS `-setup.exe` target. Build with `npm run desktop:build:windows`. Requires .NET Framework 4.8+ and WebView2. |
| Linux | Development platform for the Native CLI, Rust workspace tests and browser UI QA. The preview excludes Linux desktop packages. Its Linux desktop dependency tree contains the unresolved [glib 0.18.5 advisory](https://github.com/advisories/GHSA-wrw7-89jp-8q8g). |

### First launch and installer verification

The Developer Preview uses an ad hoc macOS signature without Apple notarization and an unsigned Windows installer. Keep **Gatekeeper and SmartScreen active**. On macOS, if you trust the verified download and the system blocks it, Apple documents an app-specific **System Settings → Privacy & Security → Open Anyway** choice after an attempted launch. On Windows, an unsigned download can show an **Open File - Security Warning** with an unknown publisher. After checking the exact file hash and source, approve that file only if you trust it and keep “Always ask” enabled. SmartScreen can warn and Smart App Control or organization policy can block the installer. A package manager does not remove these operating-system checks. [Apple guidance](https://support.apple.com/en-us/102445) · [Microsoft SmartScreen guidance](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation) · [Distribution setup](docs/desktop-distribution.md)

## Workspace data

The native desktop stores its project database (`athena-core.sqlite`) and associated files in `~/Library/Application Support/com.athena.desktop-native` on macOS or `%LOCALAPPDATA%\com.athena.desktop-native` on Windows. An absolute `ATHENA_NATIVE_DATA_DIR` overrides this location. Quit the app and back up the complete directory before moving data.

## Migrate a legacy workspace

Migration is opt-in and leaves the legacy workspace intact. When Athena detects legacy data, **Settings → Files & history** offers a plan to review and approve before importing. SQLite backups include committed WAL data. Credentials and secrets are never copied silently. Reconnect providers and approve migrated permissions explicitly when prompted.

From the CLI, use `athena-native migration` with `plan-workspace`, `import-workspace`, `verify-workspace` and, for eligible imports, `rollback-workspace`. [Migration commands and recovery](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Contributing and release evidence

For a bug report, include the operating system, affected revision and reproducible steps. Follow the contribution and private security-reporting guides. [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)


- [v0.3.0 release candidate](docs/release/v0.3.0-release-candidate.md) · [Real-device acceptance checklist](docs/release/phase3-real-device-acceptance.md)
- [CycloneDX SBOM for macOS ARM64](docs/release/sbom/athena-0.5.0-aarch64-apple-darwin.cdx.json) · [CycloneDX SBOM for Windows x64](docs/release/sbom/athena-0.5.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [Installed-app acceptance and benchmarks](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Security and license clearance](docs/release/v0.2.0-security-license-clearance.md) · [OSS preview status](docs/oss-preview-status.md)
- [Third-party notices](THIRD_PARTY_NOTICES.md) · [Apache-2.0 license](LICENSE) · [Privacy and data](PRIVACY.md)
