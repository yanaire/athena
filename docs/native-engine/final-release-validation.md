# Native-only release validation

## Integration state

The review began at main `de1b59050d3a8501672412e8e049f131a0d9e04e`, integration `dc3c7bd0d06a98ad857ceb60b44e8e424bb1dac2` and M7 `e7d1fdb9721cd3cdca2a891c451d2a31d54a575e`. PR #48 contains the reviewed UI, native engine, bot-first workflow, Engineering SDK, and the #50 distribution merge. PR #51 targets #48's integration branch. Complete its cutover review before combining release preparation with that branch. [Integration PR](https://github.com/yanaire/athena/pull/48) · [M7 PR](https://github.com/yanaire/athena/pull/51) · [Universal Distribution PR](https://github.com/yanaire/athena/pull/50)

On 2026-12-01 the M7 macOS Apple Silicon job verified the installed Native-only payload and WASI digests, launched with the default engine, captured two running process snapshots without the legacy sidecar, reopened the private SQLite workspace and shut down cleanly. Its DMG SHA-256 was `3ce3ef1c3bb1925344ef6b0359a2644794ee51a365a5b485b81e3c6131ff89da`. Its model connection used a loopback fixture. Windows built the Native-only bundle and executed its installer. The installed file-list comparison failed because the walker and expectation used different sort orders. This branch normalizes the complete relative paths for that comparison. The full Windows smoke and uninstall require independent rerun. [macOS job](https://github.com/yanaire/athena/actions/runs/46563090294/job/142355381950) · [Windows job](https://github.com/yanaire/athena/actions/runs/46563090294/job/142355381980)

The M7 Rust CodeQL findings gate reported zero High/Critical results. Its extraction summary reported one file error. The earlier #48 report found a High cookie warning in the legacy path. Reassess extraction coverage and review the final rebased scan. [M7 Rust CodeQL](https://github.com/yanaire/athena/actions/runs/46563090294/job/142355381886) · [PR #48 verification](https://github.com/yanaire/athena/actions/runs/46557074988)

## Installed acceptance

Use a disposable account on each supported host and the DMG or NSIS EXE from the same exact revision. Record installer and installed-app paths, architecture, SHA-256, version, signature status, and checkout. Retain logs and screenshots from synthetic workspaces. Capture a Native-only GIF from the installed release candidate once the tested workflow is stable. The nine localized README files retain the separately labelled browser demo.

| Acceptance scenario | Evidence to retain |
| --- | --- |
| Install, first launch and runtime identity | Run the installer and open Athena normally. Inspect installed files and a process snapshot before and during work. Confirm the default Rust app and the absence of Pi, the Node sidecar, Photon WASM and the npm proxy package. |
| Connection, chat and stream | Connect a local model and a supported provider, then record selection and streamed output. Track credentials and provider test mode separately. Record a real account check only with the account owner's consent, and record auth expiry and recovery without sharing credentials. |
| Research Bot, tool call and actual engine | Run a Research Bot via Team, Flow, Results and Tools. Record grant approval, actual CSV/EMG or platform-supported engineering invocation, and the resulting execution receipt. Preserve the Windows unsupported states. |
| Artifact, Surfaces and reanalysis | Retain the artifact digest and rendered result. Select an input from the Surface, rerun and verify that it publishes a distinct artifact version. Record relevant literature or manuscript output alongside this workflow when available. |
| Cancellation and restart | Cancel in-flight work and confirm its stopped state. Close and reopen Athena. Inspect the restored project, conversation, result and permissions. |
| Migration and recovery | Start from a redacted legacy copy with known counts and digests. Record the dry run, explicit approval, backup and migration result. Verify existing project history, model and bot settings, MCP and Skills, approvals and artifacts. Exercise rerun and rollback and verify the retained original and reauthentication path. |
| Removal and data retention | Uninstall through the actual channel. Confirm app removal and separately compare the saved workspace's data before and after. Record update and rollback only if two approved binaries are available. |

## Release and source evidence

The release workflow accepts the installer receipts and a separate artifact named `athena-release-compliance-<commit>` from the selected successful Verify Athena push run. Its `distribution-evidence.json` records `sourceCommit`, `sourceTree`, numeric `verificationRun` and `verificationAttempt`, `installerHashes` keyed by `mac-arm64` and `windows-x64`, and `files` mapping the distribution files to SHA-256 digests. Include `SBOM.spdx.json`, `THIRD_PARTY_NOTICES.md` and `SOURCE_OFFER.md`. Include `MPL-SOURCES.tar.gz` when supplying a matching archive. The source offer can describe another accessible route to covered source.

Review actual linked Rust and WASI components, PDF.js, the original artwork and motion rights, and the covered source. Match the notices and SBOM to both installed payloads. The workflow validates association and checksums. The audit still requires independent review of the contents and applicable rights. The current M7 jobs emit test evidence; the final release compliance artifact remains pending. [M7 audit](m7-cutover.md) · [Current third-party obligations](../../THIRD_PARTY_NOTICES.md)

The v0.0.1 tag points to `8dda39ea5c53da8b4e2fba4b7bc3934f27cf28bf`. The v0.2.0 tag, public DMG/EXE and package-manager distribution are pending. Use the npm package owner's **Settings → Trusted Publisher** configuration for `yanaire/athena`, `publish-launcher.yml` and environment `npm` once the verified public release exists. Validate Homebrew and WinGet metadata against the same public checksums. [v0.0.1 release](https://github.com/yanaire/athena/releases/tag/v0.0.1) · [npm Trusted Publishing](https://docs.npmjs.com/trusted-publishers/)
