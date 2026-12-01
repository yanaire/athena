# Athena M7 cutover and v0.2.0 release status

Athena v0.2.0 — Native Rust Developer Preview uses the Native Rust Engine as the default and sole desktop runtime. Phase 5–8 work is complete in the candidate tree. The public prerelease still needs staging from the final merged `main` commit.

| Phase | Completed work |
| --- | --- |
| 5 · Native-only cutover | Replaced the legacy Tauri sidecar and retired the Pi SDK and Node host. Removed the legacy cookie code that triggered CodeQL `rust/insecure-cookie` Alert #3. See the dependency audit below. |
| 6 · Security and licensing | Recorded OSV, CodeQL and Gitleaks results, the CycloneDX 1.5 SBOMs for both targets, and the MPL-2.0 §3.2 source supplement. `rusqlite` 0.43.0 and `libsqlite3-sys` 0.40.0 remediate `RUSTSEC-2026-0459`. [Security and license clearance](../release/v0.2.0-security-license-clearance.md) · [Third-party notices](../../THIRD_PARTY_NOTICES.md) |
| 7 · Installed acceptance and benchmarks | Recorded the macOS Apple Silicon and Windows x64 installed-app receipts and the Dual-Engine vs Native-Only comparison, including installer size, idle memory and matched CLI measurements. [Acceptance and benchmarks](../release/v0.2.0-acceptance-and-benchmarks.md) |
| 8 · Version and documentation | Product manifests, lockfiles, launcher and both About shells agree on `0.2.0`. All nine language READMEs describe the Native Rust Developer Preview. [README](../../README.md) · [Release distribution tests](../../tests/release-distribution.test.mjs) |

## Pi and Node dependency audit

- The Pi SDK, legacy `runtime/` host, `athena-node` desktop sidecar, Photon WASM and `proxy-agent-negotiate` were removed from the desktop build and payload. The root npm lock has **0 production dependencies**. Node.js is used for development tooling and the separately distributed launcher. [npm lock](../../package-lock.json) · [Third-party notices](../../THIRD_PARTY_NOTICES.md)
- The cutover deleted the legacy `sidecar.rs` and `show_workspace` loopback cookie path. The CodeQL finding for that path, Alert #3 (`rust/insecure-cookie`), is fixed. The recorded Rust CodeQL job passed and the open-alert capture returned zero. [CodeQL and payload receipts](../release/v0.2.0-security-license-clearance.md#verified-ci--payload-receipts)
- Browser UI QA uses Native frontend assets and controlled Tauri fixtures. The historical session parser supports workspace migration and does not run a Pi engine. [Migration and rollback](migration-plan.md#storage-transition-and-rollback)

## Candidate build and installed checks

Build on Apple Silicon with `npm ci --ignore-scripts` and `npm run desktop:build`, or use `npm run desktop:build:windows` after installing dependencies on Windows x64. The payload contains the Tauri frontend, Rust engine, SQLite and the WASI helper with Python and QuickJS. Windows also bundles the first-party .NET Framework 4.8 storage ACL helper.

The recorded PR #54 receipts cover a Native-only Apple Silicon DMG and Windows x64 NSIS installer from the Phase 5 candidate. Both installed inventories recorded zero forbidden legacy files. macOS exercised installed launch and restart with one desktop process and no Node sidecar. Windows exercised install, WebView2, controlled inference and cancellation, restart replay, PDF rendering and uninstall. These receipts predate the Phase 6 upgrade and Phase 8 documentation. [Installed acceptance and benchmarks](../release/v0.2.0-acceptance-and-benchmarks.md)

## Runtime and migration coverage

| Area | Coverage and limits |
| --- | --- |
| Models and networking | Native provider contract and credential-broker tests, local Ollama and controlled loopback runs cover the recorded acceptance scope. Live commercial cloud account authorization and metered inference still require operator-supplied accounts. [Acceptance scope](../release/v0.2.0-acceptance-and-benchmarks.md#honest-scope--unverified-gates) |
| Research and extensions | The native workspace supports Research Bots, Team, numerical missions, versioned evidence, manuscript editing, PDF.js, MCP with stdio and Streamable HTTP, and WASI Code Mode. Screenshots and individual workflow receipts document the exercised paths. [Integration evidence](../integration/acceptance-report.md#browser-and-desktop-captures) · [MCP parity](parity-and-mcp.md) |
| Engineering SDK | Windows managed subprocess isolation for external solvers reports `unsupported`. Consult the support matrix for evidence per tool and platform. [Engineering support](../engineering/support.md) |
| Workspace migration | Import is opt-in in **Settings → Files & history** when legacy data is detected, or through `athena-native migration`. The importer uses a WAL-consistent backup, preserves the source and requires provider reauthorization and applicable grant reapproval. [Migration and rollback](migration-plan.md#review-and-import-a-legacy-workspace) |

## Release evidence and availability

- **Final staging and GitHub Release pending.** Run full verification on the final merged `main` commit, then use `stage-desktop-release.yml` with the successful push run ID. Both Native-only receipts must match that commit, tree and run attempt. Review the resulting DMG, NSIS installer, `SHA256SUMS.txt`, `release-manifest.json` and accompanying notice delivery before the authorized public `v0.2.0` prerelease. The legacy `v0.0.1` release is source-only. [Staging workflow](../../.github/workflows/stage-desktop-release.yml) · [Release checklist](../release-checklist.md)
- **Developer signing deferred.** The preview uses macOS ad hoc signing without Apple notarization and unsigned Windows NSIS (`NotSigned`). Keep Gatekeeper and SmartScreen active and verify published installer digests before launch.
- **Package registries pending.** npm/Bun launcher, Homebrew cask and WinGet metadata are prepared in-repo. External publication and channel acceptance require owner access or upstream submissions. [Distribution workflow](../desktop-distribution.md)
- **Linux is a development platform.** The Native CLI, Rust workspace tests and browser UI QA are in scope. v0.2.0 has no packaged Linux desktop installer.
