<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>A local-first AI research workspace with unified chat, multi-bot autonomous studies, and a 5-tab engineering workbench.</strong></p>
  <p><strong>English</strong> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
  <p>
    <a href="docs/release/v0.6.0-developer-preview.md"><strong>v0.6.0 Release Notes</strong></a> ·
    <a href="https://github.com/yanaire/athena/releases"><strong>Downloads</strong></a> ·
    <a href="docs/native-engine/autonomous-study.md"><strong>Autonomous Research</strong></a> ·
    <a href="docs/engineering/README.md"><strong>Engineering SDK</strong></a>
  </p>
</div>

<p align="center">
  <img src="assets/athena-v060-demo.gif" alt="Athena v0.6.0 live walkthrough showing local project folders, unified chat with inline SVG verification charts, and the 5-tab Engineering Workbench Side View" width="100%">
</p>

**Athena v0.6.0 — Developer Preview** runs on a single **Native Rust Engine** (Tauri desktop, `#![forbid(unsafe_code)]`, strict CSP `default-src 'none'`, zero Node.js sidecar). Your projects, conversations, literature evidence, and reproducible `.athena` research bundles live on your own machine.

Run `npm run athena:t3` from the repository root to try [Athena in T3 chat](athena-t3/README.md). Describe a research topic in the normal composer. The active chat model coordinates literature review and experiments, with papers, CAD models and charts in the Outputs tab. The [native T3 guide](athena-t3/native/README.md) covers the separate Rust build, testing and project migration.

## How Athena Works

1. **Organize real local project folders.** Create a project backed by `~/Documents/AthenaProjects/<project>` (or pick any local directory). Every conversation automatically syncs to `chats/<session>/{chat.md, chat.json, artifacts/*}`, with Trash-safe deletion and automatic background title summarization.
2. **Research from a unified chat canvas.** Connect **ChatGPT OAuth (`gpt-6-luna`)**, a local **Ollama** model, or any of 15 provider adapters (OpenAI, Anthropic, Gemini, Azure, and more). Once a thread begins, the composer collapses into a compact bar so your conversation, **inline SVG quantitative charts** (`verification_report.json`, `baseline.json`, `proposed.json`), and **inline Markdown manuscript previews** stay front and center.
3. **Coordinate 5 specialist bots with human-in-the-loop approvals.** In Research mode, five specialists (`paper-explorer`, `chief`, `data-analyst`, `engineering-bot`, `research-verifier`) search Crossref and Europe PMC, freeze an experiment protocol, execute Python comparisons, replay them in a fresh Python kernel, and author an 8-section academic manuscript with verified quantitative tables and real DOI references. Every external query and tool input requires your explicit approval.
4. **Inspect evidence beside your chat in the 5-tab Side View.** Click the Side View toggle (or `⌘\` / `Ctrl+\`) to open the **Engineering Workbench** without leaving your conversation:
   - **Browser Use**: Inspect live web sessions and approved literature sources.
   - **Paper**: Read, annotate, and translate manuscripts and built-in PDF.js pages.
   - **Workflow**: Track live multi-bot DAG tasks, checkpoints, and run outcomes.
   - **Terminal**: Monitor command execution and fresh-kernel verification logs.
   - **Canvas**: Inspect CAD models, SPICE circuits, 8-channel physiological signals, and plots.

<p align="center">
  <img src="assets/athena-v060-workspace.png" alt="Athena v0.6.0 unified chat workspace with project folder tree, inline SVG verification chart, and 5-tab Engineering Workbench Side View" width="100%">
</p>

## Key Capabilities

- **Multi-provider & Credential Security**: 15 provider adapters (ChatGPT OAuth, OpenAI Responses/Chat Completions, Anthropic, Gemini, Azure, Ollama, and more), OS-permissioned Credential Broker, pure-Rust multimodal image handling, and shared enterprise proxy / custom CA policy across providers and HTTP MCP.
- **Reproducible Research Bundles**: Every study pins exact dataset editions, SHA-256 digests, approved tool receipts, and fresh-kernel verification outputs into a portable `project.athena` bundle.
- **Scientific & Engineering Tools**:
  - **Literature & Local Evidence**: Strict-TLS search across seven academic sources, PDF passage citations, BibTeX/CSL-JSON export, and per-project SQLite FTS5 (BM25) search.
  - **Signals, Imaging & Solvers**: 8-channel EMG/ECG/EEG/EDA viewer with min-max peak-preserving pyramid, 3D NIfTI (`.nii.gz`) slice/MIP/MPR viewer, `ngspice` circuit simulation, 3D CAD viewer, and WASI Code Mode (QuickJS + Python) backed by Wasmtime 51.0.1.
  - **MCP, Plugins & Skills**: Connect MCP servers over stdio or Streamable HTTP with project-scoped permissions. [Engineering support matrix](docs/engineering/support.md)

## Quick Start

### Option A — Install after v0.6.0 publication

Download official builds from [GitHub Releases](https://github.com/yanaire/athena/releases) and verify the SHA-256 digest against `SHA256SUMS.txt` and `release-manifest.json`. [Distribution status](docs/desktop-distribution.md)

**macOS Apple Silicon or Windows x64 (Node.js 22+)**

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

**Direct Download**

- **macOS ARM64**: Download `Athena-aarch64-apple-darwin.dmg` and `SHA256SUMS.txt`, verify with `shasum -a 256 Athena-aarch64-apple-darwin.dmg`, then copy **Athena** to Applications.
- **Windows x64**: Download `Athena-windows-x64-setup.exe` and `release-manifest.json`, verify with `Get-FileHash .\Athena-windows-x64-setup.exe -Algorithm SHA256`, then run the installer.

### Option B — Build from source

Requires Node.js 24+, Python 3, Rust, and the platform toolchain (Xcode Command Line Tools on macOS; Visual Studio C++ Build Tools + Windows SDK on Windows).

```sh
# macOS Apple Silicon
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs

# Windows x64
npm ci --ignore-scripts && npm run desktop:build:windows

# Native CLI
cargo run -p athena-cli -- --help
```

After launching, open **Settings → Models & connections** to sign in with ChatGPT OAuth or connect a local Ollama endpoint. [Provider compatibility](docs/native-engine/provider-matrix.md)

## Platform Support

| Platform | v0.6.0 Developer Preview |
| --- | --- |
| **macOS 13.5+ · Apple Silicon (ARM64)** | DMG installer (`npm run desktop:build`). Intel Macs (`x86_64`) are unsupported. |
| **Windows 10/11 x64** | NSIS `-setup.exe` installer (`npm run desktop:build:windows`). Requires .NET Framework 4.8+ and WebView2. External solver isolation remains `unsupported`. |
| **Linux** | Development platform for Native CLI, Rust workspace tests, and browser UI QA. Desktop installers are excluded due to the upstream Linux `glib 0.18.5` advisory ([GHSA-wrw7-89jp-8q8g](https://github.com/advisories/GHSA-wrw7-89jp-8q8g)). |

> **First launch note:** Developer Preview builds use ad hoc macOS signing (not notarized) and an unsigned Windows installer. Keep Gatekeeper and SmartScreen enabled, verify the exact SHA-256 digest against the official release manifest, and only approve files you trust. [Apple guidance](https://support.apple.com/en-us/102445) · [Microsoft SmartScreen guidance](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation)

## Workspace Data & Migration

- **Local project folders**: Stored by default under `~/Documents/AthenaProjects/<project>` (or your chosen directory), with `chats/<session>/{chat.md, chat.json, artifacts/*}`.
- **Native app database**: Stored in `~/Library/Application Support/com.athena.desktop-native` (macOS) or `%LOCALAPPDATA%\com.athena.desktop-native` (Windows), overridable via `ATHENA_NATIVE_DATA_DIR`.
- **Legacy migration**: Opt-in under **Settings → Files & Storage** or via `athena-native migration` (`plan-workspace`, `import-workspace`, `verify-workspace`, `rollback-workspace`). [Migration guide](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Release Evidence & Security

- [v0.6.0 Developer Preview Release Notes](docs/release/v0.6.0-developer-preview.md) · [PR #91 Verification Record](https://github.com/yanaire/athena/pull/91)
- [CycloneDX SBOM (macOS ARM64)](docs/release/sbom/athena-0.6.0-aarch64-apple-darwin.cdx.json) · [CycloneDX SBOM (Windows x64)](docs/release/sbom/athena-0.6.0-x86_64-pc-windows-msvc.cdx.json)
- [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Third-Party Notices](THIRD_PARTY_NOTICES.md) · [Apache-2.0 License](LICENSE) · [Privacy](PRIVACY.md)
