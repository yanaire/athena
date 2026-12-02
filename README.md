<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>A local-first workspace for AI-assisted research.</strong></p>
  <p><strong>English</strong> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.2.0 — Native Rust Developer Preview** uses the Native Rust Engine by default as its sole desktop runtime. The desktop ships without the Pi SDK or the Node.js sidecar (`athena-node`).

- **Models and networking.** Connect through 15 provider adapters, including OpenAI Chat Completions and Responses, Anthropic, Gemini, Azure and Ollama. The Credential Broker uses OS permissions to protect credentials. Multimodal image processing runs in pure Rust. Providers and HTTP MCP share a network policy for enterprise proxies and custom CA certificates. Remote inference sends inputs to the selected provider.
- **Research workflow.** Delegate numerical missions to Research Bots, follow work in Team, and review measurements and citations in the Research Inspector. Open drafts in the manuscript editor and PDFs in the built-in PDF.js preview.
- **Tools and engineering.** Connect MCP servers over stdio or Streamable HTTP, run QuickJS and Python in WASI Code Mode, and review engineering results in Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Native desktop workspace

![Native Research Inspector showing the synthetic EMG research plan and recorded worker and reviewer attempts.](docs/integration/evidence/native-research-board.png)

The screenshot shows the packaged Native desktop frontend captured in Chromium with controlled Tauri responses and recorded data from a synthetic EMG study. The Research Inspector lets you review the plan, measurements and their verification status. The manuscript editor shows cited evidence and the review decision, and PDF.js previews the compiled manuscript. [Manuscript editor capture](docs/integration/evidence/native-manuscript-editor.png) · [Capture evidence](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Installed-app acceptance and benchmarks](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Security and license clearance](docs/release/v0.2.0-security-license-clearance.md)

## Quick start

### Option A — Release installer or launcher

The public `v0.2.0` Developer Preview is pending. Once published, choose the Apple Silicon DMG or the Windows x64 NSIS `-setup.exe` from GitHub Releases. The legacy `v0.0.1` release contains source archives only. [GitHub Releases](https://github.com/yanaire/athena/releases)

The launcher and package metadata are prepared in the repository. These channels require external registry publication before use. [Distribution setup](docs/desktop-distribution.md)

| Channel | Command after publication |
| --- | --- |
| npm or Bun | `npx @yanaire/athena` or `bunx @yanaire/athena`. Append `@preview` to the package name for the Developer Preview tag. |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### Option B — Build from source

Build on the target platform with Node.js 24+, Python 3, Rust and the platform toolchain (Xcode Command Line Tools on macOS, or Visual Studio C++ build tools and the Windows SDK on Windows). From the checkout on Apple Silicon:

```sh
npm ci --ignore-scripts && npm run desktop:build
```

The macOS build produces `Athena.app`. Run `node scripts/check-macos-dmg.mjs` afterward to create and verify a local DMG. On Windows x64, run `npm ci --ignore-scripts`, then `npm run desktop:build:windows`. For the Native CLI, run `cargo run -p athena-cli -- --help`.

After installation, open Athena and use **Settings → Models & connections** to configure and verify a model for your workspace.

## Platform support

| Platform | v0.2.0 desktop distribution |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG installer target. Build `Athena.app` with `npm run desktop:build` before creating a local DMG. Intel Macs (x86_64) are unsupported. |
| Windows 10/11 x64 | NSIS `-setup.exe` target. Build with `npm run desktop:build:windows`. Requires .NET Framework 4.8+ and WebView2. |
| Linux | Development platform for the Native CLI, Rust workspace tests and browser UI QA. No packaged desktop installer in v0.2.0. |

On Windows, managed subprocess isolation for external Engineering SDK solvers reports `unsupported`. [Engineering support matrix](docs/engineering/support.md)

### First launch and installer verification

The macOS Developer Preview uses **ad hoc signing** and has no Apple notarization. The Windows NSIS installer is **unsigned** (Authenticode `NotSigned`). Keep **Gatekeeper and SmartScreen active**. Before opening an installer, compute its SHA-256 and compare it with the digest in the release's `SHA256SUMS.txt` and `release-manifest.json`. [Distribution setup](docs/desktop-distribution.md)

## Migrate a legacy workspace

Migration is opt-in and leaves the legacy workspace intact. When Athena detects legacy data, **Settings → Files & history** offers a plan to review and approve before importing. SQLite backups include committed WAL data. Credentials and secrets are never copied silently. Reconnect providers and approve migrated permissions explicitly when prompted.

From the CLI, use `athena-native migration` with `plan-workspace`, `import-workspace`, `verify-workspace` and, for eligible imports, `rollback-workspace`. [Migration commands and recovery](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Release evidence and notices

- [Installed-app acceptance and benchmarks](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Security and license clearance](docs/release/v0.2.0-security-license-clearance.md) · [Remaining release gates](docs/oss-preview-status.md)
- [CycloneDX SBOM for macOS ARM64](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [CycloneDX SBOM for Windows x64](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [Third-party notices](THIRD_PARTY_NOTICES.md) · [Apache-2.0 license](LICENSE) · [Privacy and data](PRIVACY.md)
