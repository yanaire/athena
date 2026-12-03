# Open PR and Dependabot audit

Release engineering reviewed 11 open PRs against Native Rust revision `7308fd5978e8ea0b31d74f88e9ae129d12dd7972` on 2026-12-03. Keep the legacy desktop stack (#28, #29 and #30) out of the merge queue. Carry its FreeCAD acceptance cases into v0.4.0. Retain #52 as a historical redistribution record. Three Cargo updates change the inputs to both committed desktop SBOMs.

## Executive classification

| PR | Classification | Release decision |
| --- | --- | --- |
| [#28](https://github.com/yanaire/athena/pull/28) | Superseded by Native Rust | Close the Pi desktop-control foundation. Carry its scope and revocation requirements into native computer use. |
| [#29](https://github.com/yanaire/athena/pull/29) | Already integrated | The fixed FreeCAD API operation and verified artifacts have a native path. Close the stacked PR and keep its edit and restart cases for acceptance. |
| [#30](https://github.com/yanaire/athena/pull/30) | Requires rewrite | Keep the integrated API worker. Reimplement GUI fallback, takeover and recovery under #64. |
| [#52](https://github.com/yanaire/athena/pull/52) | Security / license blocker | Archive the legacy binary findings. The Native Rust cutover removed the affected payload. |
| [#35](https://github.com/yanaire/athena/pull/35) | Deferred | Evaluate the TypeScript 7 compiler migration separately from release stabilization. |
| [#36](https://github.com/yanaire/athena/pull/36) | Still useful | Refresh the isolated browser QA dependency with its matching Chromium build and rerun browser acceptance. |
| [#46](https://github.com/yanaire/athena/pull/46) | Security / license blocker | Repair both SBOMs and requalify the dialog/filesystem plugin pair on both desktop targets. |
| [#47](https://github.com/yanaire/athena/pull/47) | Security / license blocker | Coordinate the desktop `anyhow` lock update with #49 and regenerate both inventories. |
| [#49](https://github.com/yanaire/athena/pull/49) | Security / license blocker | Include the sandbox lock in that regeneration. This patch alone failed both target SBOM tests despite green PR checks. |
| [#55](https://github.com/yanaire/athena/pull/55) | Still useful | Validate the new pinned artifact uploader through staging and retrieval of release evidence. |
| [#56](https://github.com/yanaire/athena/pull/56) | Still useful | Validate the new Tauri CLI against the pinned Rust stack and both installer formats. |

## Technical findings

All 11 PRs were open in the saved review. Base and head identify the GitHub PR revisions. The saved JSON supplies the target branch, head SHA, mergeability and checks. The GitHub PR record supplies the base SHA for the same head. File lists were checked against the full diffs. `UNKNOWN` is GitHub's saved mergeability state. At the audit revision, `git apply --check` rejected all four legacy diffs and accepted all seven Dependabot diffs individually. For the Dependabot PRs the saved CodeQL matrix was skipped and its rollup was neutral.

### #28 · App-scoped desktop control

Base `main` at `8dda39ea5c53da8b4e2fba4b7bc3934f27cf28bf` → head `feature/athena-desktop-control` at `ff922e1e47cb2eef495e0462017d3f7718cd859b`. GitHub reported `UNKNOWN` (draft).

The Node host grants one input lease per OS user. Its Qt bridge binds a one-use observation to the app process, window and current UI state. Stop and takeover revoke pending input before releasing the lease. Pi carries the PNG to the selected model after a synthetic image and tool-call probe. The shipping desktop removed both the bridge host and the Pi transport. The patch changes no lockfile or target SBOM, but restoring its runtime would invalidate the Native-only inventory. [Native Rust cutover](../native-engine/m7-cutover.md)

The saved checks passed on Apple Silicon, Windows and CodeQL. The Intel Mac job was cancelled. The PR reports no macOS or Windows GUI acceptance. Close without merging. Use the one-use observation and lease tests as requirements for #64.

<details>
<summary>All 9 changed files</summary>

- `runtime/agent-tools.ts`
- `runtime/desktop-control.ts`
- `runtime/desktop-mailbox.ts`
- `runtime/desktop-model.ts`
- `runtime/desktop-process.ts`
- `runtime/desktop-qt.py`
- `runtime/pi.ts`
- `scripts/prepare-desktop.mjs`
- `tests/desktop-control.test.ts`

</details>

### #29 · FreeCAD API authoring and verified artifacts

Base `feature/athena-desktop-control` at `ff922e1e47cb2eef495e0462017d3f7718cd859b` → head `feature/athena-freecad-api` at `0f3eb98f15db0a304cac3a0a70aef8fc1634c996`. GitHub reported `MERGEABLE` (draft).

The stacked change authorizes a project-scoped Pi tool to create a parametric FCStd, edit a verified source artifact into a new output, export STEP and reopen both files in a separate process. The job publishes the two files and a geometry receipt. The native engineering command already confirms the selected project and invokes the fixed worker through `freecad::create_block`. It publishes the FCStd, STEP and verification JSON together. The native Linux receipt records a 40 × 25 × 10 mm block. [Native engineering command](../../src-tauri/src/native/engineering.rs) · [Fixed API adapter](../../crates/athena-tooling/src/freecad.rs) · [Native Linux receipt](../engineering/evidence/freecad-linux.json)

All five saved checks passed against #28. The Linux FreeCAD 1.0.0 run also exercised editing and reopening after restart using a loopback provider. Close without merging. Keep those cases for native acceptance. The old JobRunner, Pi tool and packaging changes depend on the removed Node host and provide no Native-only SBOM update.

<details>
<summary>All 18 changed files</summary>

- `athena-backend-handoff/athena-codex-ui/app.css`
- `athena-backend-handoff/athena-codex-ui/app.html`
- `athena-backend-handoff/athena-codex-ui/athena-preview.html`
- `athena-backend-handoff/athena-codex-ui/integrations/athena-host.js`
- `athena-backend-handoff/athena-codex-ui/integrations/task-manager.d.ts`
- `docs/freecad-automation.md`
- `runtime/agent-tools.ts`
- `runtime/desktop-control.ts`
- `runtime/desktop-process.ts`
- `runtime/freecad-api.py`
- `runtime/freecad.ts`
- `runtime/jobs.ts`
- `runtime/manager.ts`
- `runtime/orchestration-journal.ts`
- `runtime/orchestration.ts`
- `runtime/server.ts`
- `scripts/prepare-desktop.mjs`
- `tests/freecad-acceptance.test.ts`

</details>

### #30 · FreeCAD GUI fallback, takeover and recovery

Base `feature/athena-freecad-api` at `0f3eb98f15db0a304cac3a0a70aef8fc1634c996` → head `feature/athena-freecad-gui` at `206f634973310c0ae7170a7df3b6752488b3ac1f`. GitHub reported `MERGEABLE` (draft).

The patch changes `runtime/freecad-api.py` from blob `190305d` to `2deb045`. The native Rust adapter embeds that exact Python worker, Git blob `2deb0458d612bb08e356effa551a0022cdc522b7`. The native engineering command calls the adapter. The Qt window driver, Pi image transport, writer coordination and restart UI belong to the legacy stack. [Embedded API worker](../../crates/athena-tooling/src/freecad_api.py) · [Native command](../../src-tauri/src/native/engineering.rs)

Apple Silicon and Windows checks failed, Intel Mac was cancelled, and browser and history checks passed. The PR records real Linux GUI execution with a controlled provider. Its configured cloud endpoint returned HTTP 404. Close without merging or copying the legacy packaging. Port the acceptance contract below to #64. Keep the existing worker and Native-only SBOM boundary.

<details>
<summary>All 22 changed files</summary>

- `athena-backend-handoff/athena-codex-ui/app.css`
- `athena-backend-handoff/athena-codex-ui/app.html`
- `athena-backend-handoff/athena-codex-ui/athena-preview.html`
- `athena-backend-handoff/athena-codex-ui/integrations/athena-host.js`
- `athena-backend-handoff/athena-codex-ui/integrations/task-manager.d.ts`
- `docs/freecad-automation.md`
- `runtime/agent-tools.ts`
- `runtime/compatible-model.ts`
- `runtime/desktop-control.ts`
- `runtime/desktop-model.ts`
- `runtime/desktop-process.ts`
- `runtime/desktop-qt.py`
- `runtime/freecad-api.py`
- `runtime/freecad-gui.py`
- `runtime/freecad-window.ts`
- `runtime/freecad.ts`
- `runtime/jobs.ts`
- `runtime/manager.ts`
- `runtime/pi.ts`
- `runtime/server.ts`
- `scripts/prepare-desktop.mjs`
- `tests/freecad-acceptance.test.ts`

</details>

### #52 · Legacy installer redistribution review

Base `integration/athena-unified-engineering-desktop` at `dc3c7bd0d06a98ad857ceb60b44e8e424bb1dac2` → head `feat/athena-binary-clearance` at `a4ffdb03135f65daee8ee7024ec4e3c1a6142da3`. GitHub reported `CONFLICTING` (draft).

This draft targeted the former unified engineering desktop. It changed release and publish gates, added installed npm and WASM audit tools, pinned alternative proxy agents and archived notices. Its `photon-and-proxy` and `history-secrets` checks failed even though the two desktop jobs passed. The legacy release remained blocked pending exact-binary evidence. [Audit report at the reviewed head](https://github.com/yanaire/athena/blob/a4ffdb03135f65daee8ee7024ec4e3c1a6142da3/docs/m42/notices/binary-clearance-2026-12-01.md)

Close the conflicting PR and retain the historical findings below. Keep the Native-only installer checks, notices and target SBOMs as the release evidence. Importing these npm overrides or packaging workflows would restore assumptions about a desktop Node payload that Phase 5 removed.

<details>
<summary>All 21 changed files</summary>

- `.github/workflows/legacy-distribution-audit.yml`
- `.github/workflows/publish-launcher.yml`
- `.github/workflows/stage-desktop-release.yml`
- `.github/workflows/verify.yml`
- `THIRD_PARTY_NOTICES.md`
- `docs/m42/notices/binary-clearance-2026-12-01.md`
- `docs/m42/notices/proxy-agent-negotiate.md`
- `docs/m42/notices/proxy-agents/http-proxy-agent-9.0.0-LICENSE`
- `docs/m42/notices/proxy-agents/https-proxy-agent-9.0.0-LICENSE`
- `package-lock.json`
- `package.json`
- `scripts/audit-installed-node.mjs`
- `scripts/check-desktop-bundle.mjs`
- `scripts/check-photon-rebuild.mjs`
- `scripts/collect-photon-notices.py`
- `scripts/rebuild-photon.sh`
- `scripts/record-release-candidate.mjs`
- `scripts/stage-desktop-release.mjs`
- `tests/desktop-proxy-compatibility.test.mjs`
- `tests/manager.test.ts`
- `tests/release-distribution.test.mjs`

</details>

### #35 · TypeScript 5.9.3 → 7.0.2

Base `main` at `5990bb689b7f5908a35d8f29a6e250d34e60619f` → head `dependabot/npm_and_yarn/typescript-7.0.2` at `ad8731bc50273e5593593ca1d7006878cee9ac07`. GitHub reported `UNKNOWN`.

The root devDependency crosses two major versions. Its lock now selects an optional native compiler package per OS/CPU, raises the compiler package's Node floor to 16.20.0 and drops its `tsserver` binary entry. Athena requires Node 24 and uses `tsc --noEmit` with strict NodeNext settings. This changes CI and editor tooling. The new packages are dev-only and add no component to either shipped SBOM.

Desktop, browser, release-contract and native-engine jobs passed. Defer to a compiler migration on a fresh base. Run a clean `npm ci` and `npm run check` on the supported builders and verify any editor integration that invokes `tsserver` before adopting the new lock.

**Changed files** `package-lock.json`, `package.json`.

### #36 · Playwright 1.62.1 → 1.65.1

Base `main` at `5990bb689b7f5908a35d8f29a6e250d34e60619f` → head `dependabot/npm_and_yarn/athena-backend-handoff/athena-codex-ui/qa/playwright-1.65.1` at `2a6e88748c3b83822b3c977a8856df44762a770c`. GitHub reported `UNKNOWN`.

Only the UI QA project upgrades `playwright` and `playwright-core`. The lock drops the optional Darwin `fsevents@2.3.2` package and its install script. The browser build selected by Playwright matters for screenshots and interaction tests. These QA dependencies stay outside the desktop payload and both SBOMs.

The saved browser and both desktop jobs passed. Take the QA update independently. In the QA directory run `npm ci`, install the matching Chromium with `npx playwright install chromium`, then run `npm test` and `npm run test:browser`. Review the resulting browser evidence.

**Changed files** `athena-backend-handoff/athena-codex-ui/qa/package-lock.json`, `athena-backend-handoff/athena-codex-ui/qa/package.json`.

### #46 · Tauri dialog plugin 2.7.3 → 2.8.4

Base `main` at `5990bb689b7f5908a35d8f29a6e250d34e60619f` → head `dependabot/cargo/src-tauri/tauri-stack-a12e67937e` at `c7464d34c7244c9dc8f3e1e2b21ca21c7d93c48a`. GitHub reported `UNKNOWN`.

The desktop manifest pins `tauri-plugin-dialog` exactly and keeps `tauri-plugin-fs` at 2.7.1 as a tested pair. The lock raises `rfd` from 0.16.1 to 0.17.2 and moves its Windows dependency from `windows-sys` 0.60.2 to 0.61.2, removing the old target family. Both desktop jobs failed. In the isolated SBOM test, both inventories still attributed `rfd@0.16.1` to the desktop lock.

Hold this change. Rebase it separately from the sandbox update, resolve the dialog/filesystem pair, and exercise picker selection, cancellation and file-access scope in the installed macOS and Windows apps. Regenerate and review both inventories using the Cargo procedure below before taking the update.

**Changed files** `src-tauri/Cargo.lock`, `src-tauri/Cargo.toml`.

### #47 · Desktop anyhow 1.0.104 → 1.0.105

Base `main` at `5990bb689b7f5908a35d8f29a6e250d34e60619f` → head `dependabot/cargo/src-tauri/anyhow-1.0.105` at `227063f59edc00c5268e44bbd06b54f0bc03903e`. GitHub reported `UNKNOWN`.

The desktop lock changes one crate version and its registry checksum. The upstream change qualifies `Err` in the `ensure!` macro. Both desktop jobs failed. Applying #47 alone leaves both SBOMs recording `anyhow@1.0.104` from the desktop lock. Both target SBOM tests failed.

Hold the lock-only diff. Update the desktop and sandbox resolutions together with #49, run locked checks for both manifests and regenerate both target inventories from the final locks. Review the resulting component versions, checksums and source attribution.

**Changed file** `src-tauri/Cargo.lock`.

### #49 · Sandbox anyhow 1.0.104 → 1.0.105

Base `main` at `d9129ece776d6bc2cfdaca6e73bc107c3a168481` → head `dependabot/cargo/sandbox/anyhow-1.0.105` at `bcb24c3c5d9e82175376825bebc2fcc2b6609ae4`. GitHub reported `UNKNOWN`.

This is the same upstream patch in the independent sandbox lock. Both desktop and both Native-only desktop jobs passed on this PR head. Applying #49 alone still failed `tests/release-sbom.test.mjs` for macOS ARM64 and Windows x64. Each inventory attributes the old crate to the bundled sandbox as well as the desktop.

Hold the green PR. Include its sandbox lock in the joint #47 update and check the regenerated inventories against both locks. Require the SBOM test on the proposed release tree before accepting the pair.

**Changed file** `sandbox/Cargo.lock`.

### #55 · Actions artifact uploader 4.6.2 → 7.0.2

Base `main` at `5990bb689b7f5908a35d8f29a6e250d34e60619f` → head `dependabot/github_actions/github-actions-dc5ed02c9f` at `e01487baba714e4b1cc0bffb6bca89383312bfd5`. GitHub reported `UNKNOWN`.

Eight workflow steps update `actions/upload-artifact` from commit `ea165f8d65b6e75b540449e92b4886f43607fa02` to `cf430e030ddbb5b0abf93d22962f4752f3646cd9`. They handle release candidates, diagnostics, browser evidence, scan output, research receipts and staging. The new action runs on Node 24 and requires a compatible runner (2.327.1 or later). This changes the tool that transports release evidence. The action runs in CI, outside the installer and its SBOM.

Both desktop jobs, browser and release-contract passed. Verify the action revision on the release runners and perform a staging-only upload and download. Match the artifact names, file layout, receipt commit and SHA-256 checksums used by the staging workflow before accepting the pin. [Staging workflow](../../.github/workflows/stage-desktop-release.yml)

**Changed files** `.github/workflows/stage-desktop-release.yml`, `.github/workflows/verify.yml`.

### #56 · Tauri CLI 2.12.6 → 2.13.0

Base `main` at `5990bb689b7f5908a35d8f29a6e250d34e60619f` → head `dependabot/npm_and_yarn/tauri-apps/cli-2.13.0` at `491a758f56c2ba407d5578593a5fd8ee988f60c0`. GitHub reported `UNKNOWN`.

The root npm devDependency `@tauri-apps/cli` and its optional platform-specific binaries advance together. The builder uses the existing Rust manifests and locks. It can change generated bundle contents and the Windows NSIS installer, so the existing component lists alone cannot qualify its output. The CLI itself is outside both shipped SBOMs.

The saved macOS ARM64, Windows x64, browser and native-engine checks passed. Take the CLI upgrade as its own packaging change. Build and install the native DMG and NSIS artifacts with the pinned Rust stack, compare payload inventories and signing state, and verify the receipts and checksums. Regenerate release evidence if the payload changes.

**Changed files** `package-lock.json`, `package.json`.

## FreeCAD GUI fallback and operator takeover for v0.4.0

PR #64 owns the Pi-free Native Rust controller. At its reviewed head the platform helpers support read-only observation. Ordinary launch is `DisabledByDefault`, and `NativeMode::HostAcceptance` enables a scoped probe. The following behaviors from #29 and #30 define acceptance for future input dispatch. [PR #64 platform acceptance](https://github.com/yanaire/athena/blob/b40be0eb9b271c53ebc811ce8a6b127e7bae11aa/docs/computer-use/platform-backends-acceptance.md) · [Physical-host release gates](phase3-real-device-acceptance.md)

| Decision point | Behavior to preserve and exercise |
| --- | --- |
| Choosing the route | For the selected document and operation, try official API or MCP, CLI or SDK, then fixed script automation before computer use. #29 creates or edits through FreeCAD’s API. #30’s GUI fallback covers creating a new block only. Admit the fallback only after a definite **unsupported** result before any write. A denial, cancellation or ambiguous write must stop the attempt. |
| Approving and observing | Obtain per-run approval for window control and image sharing. Check the selected model with a synthetic image and a tool call before transmitting real pixels. Capture only the owned FreeCAD window and its rendered viewport. Omit the screenshot from later model requests. Keep file paths, scripts and process arguments under host control. |
| Dispatching input | Bind each one-use observation to the application, PID, window, document and display state. Recheck identity, scale, freshness and approval immediately before dispatch. A move or DPI change requires a fresh observation. Reject closed or foreign windows. Exercise visible Part controls and save/export dialogs. A same-user lease coordinates input. A separate per-document writer lock excludes competing API and GUI writes. |
| Stopping and taking over | Revoke queued input before releasing the lease. Takeover records the handoff and leaves the owned window available to the operator. Pause automation, invalidate stale grants and reconsider higher-level routes after human edits. Resume requires fresh approval and observation. Emergency stop stays latched until operator reset. |
| Recovering after interruption | Persist the attempt, document and staging directory before the write. After restart, discard prior input and block another writer until the operator checks the existing FCStd and STEP read-only. Publish them if verified. A confirmed missing or invalid file permits a fresh attempt in a different directory. An uncertain result keeps the recovery marker. Preserve all prior bytes and never replay a write. |
| Accepting the outputs | Reopen the FCStd and STEP in an independent FreeCAD process. Check STEP units, dimensions, hole center and depth, one closed valid solid, and volume. Compare directory entries, file identities, timestamps and bytes before and after verification. Publish both files and the receipt against the same run in Artifacts and the workflow DAG. |

**Acceptance case.** On FreeCAD 1.0.0 under Linux, #29 and #30 recorded a 40 × 20 × 10 mm block with a centered Ø6 mm through-hole and volume 7717.256661 mm³. An API edit to 24 mm width preserved the original. #30 also stopped after a GUI write and handed over with input pending. A reinitialized host checked the existing files before any fresh attempt. These are historical Linux and loopback-provider results. For #64, repeat the interruption and restart on macOS with PID/CGWindowID, Accessibility and ScreenCaptureKit, and on Windows with PID/HWND, UI Automation and Windows Graphics Capture. Retain the scoped action and recovery receipts from both hosts. Native input dispatch and live-model acceptance remain pending. [#29 acceptance record](https://github.com/yanaire/athena/pull/29) · [#30 acceptance record](https://github.com/yanaire/athena/pull/30)

## Preserved #52 Photon and proxy redistribution record

**No reintroduction.** Never restore Pi, `@silvia-odwyer/photon-node`, `photon_rs_bg.wasm` or `proxy-agent-negotiate` to the desktop dependency graph, sidecars, build inputs or installers. Keep #52 as audit evidence only. Phase 5 removed the desktop Node sidecar and legacy production npm graph. Phase 6 records the Native-only CycloneDX inventories and source supplement. These removals closed the two legacy redistribution blockers for the native payload. [Cutover record](../native-engine/m7-cutover.md) · [Native security and license clearance](v0.2.0-security-license-clearance.md) · [Third-party notices](../../THIRD_PARTY_NOTICES.md)

| Legacy item | What #52 established | What remained open for that binary |
| --- | --- | --- |
| Published Photon WASM | The `@silvia-odwyer/photon-node@0.3.4` npm bytes of `photon_rs_bg.wasm` hashed to `10468181565c56004c867f3a4af96f89a0ef5a63a72f2b5fb12c1f1992a3615c`. The registry provided no attestation and the upstream compiled branch had different bytes. | The package metadata and root notices could not establish the exact linked inputs and applicable notices for those bytes. |
| Controlled Photon rebuild | Two Linux builds of released `photon-rs` 0.3.3 produced identical WASM and bindings. The rebuilt WASM hashed to `069702de282107f26683a653e0d0a9a1be5d303d059b558c8eac48839c8e02b7`. The review collected 125 notice files for 67 target-graph components plus three toolchain notices. Pi image tests passed against a controlled provider. | The different WASM hash limited the rebuild to audit use. The source lock contained `RUSTSEC-2026-0009` (`time` 0.3.28 in the normal target graph) and `RUSTSEC-2026-0204` (`crossbeam-epoch` 0.9.10 outside that graph). The rebuild could not clear the npm binary for redistribution. |
| Proxy authentication | `proxy-agent-negotiate` 1.1.0 declared MIT. Its package and release source lacked an authoritative package-specific notice. The review-only alternative pinned `http-proxy-agent` and `https-proxy-agent` at 9.0.0, each with its own upstream-matched MIT notice. Basic authentication passed for HTTP forwarding and HTTPS CONNECT. | Those agents predated Negotiate/SPNEGO support. Enterprise proxy compatibility and installed-platform credential behavior remained unverified. |
| Installed legacy payload | The Linux production-install fixture enumerated 124 npm packages, including 13 package directories without a root notice. The proposed installer gates tied per-target SPDX and notice evidence to each installer receipt. | The branch report still required installed macOS and Windows evidence and the full linked-code and source-delivery review. Its recorded status was `BLOCKED_EXTERNAL`. |

The repository retains the original package and notice evidence. The report at the #52 head adds the rebuild and proxy test results. [Photon provenance](../m42/notices/pi-wasm/README.md) · [Proxy notice review](../m42/notices/proxy-agent-negotiate.md) · [#52 binary clearance report](https://github.com/yanaire/athena/blob/a4ffdb03135f65daee8ee7024ec4e3c1a6142da3/docs/m42/notices/binary-clearance-2026-12-01.md)

## Cargo updates and release SBOMs

Each committed CycloneDX 1.5 inventory records the versions and SHA-256 digests from the desktop and sandbox locks for one target. All three cases in `tests/release-sbom.test.mjs` passed at `7308fd5`. Applying #46, #47 or #49 **separately** produced the results below. The production npm dependency check passed in every run. [macOS ARM64 SBOM](sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [Windows x64 SBOM](sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json) · [Lockfile evidence test](../../tests/release-sbom.test.mjs)

| Isolated patch | macOS ARM64 | Windows x64 | First SBOM coordinate missing from the indicated lock |
| --- | --- | --- | --- |
| #46 | Fail | Fail | `pkg:cargo/rfd@0.16.1` in `src-tauri/Cargo.lock` |
| #47 | Fail | Fail | `pkg:cargo/anyhow@1.0.104` in `src-tauri/Cargo.lock` |
| #49 | Fail | Fail | `pkg:cargo/anyhow@1.0.104` in `sandbox/Cargo.lock` |

For a replacement PR, resolve its final locked graph and run the following from the repository root with Node 24 or later. Review changes to package URLs, target-specific dependency edges, archive checksums, licenses and any applicable notice or source obligations. Check the regenerated inventories into the same PR as the lock updates. Run both installed-desktop jobs on that revision. [SBOM generator](../../scripts/generate-release-sbom.mjs) · [Release clearance procedure](v0.2.0-security-license-clearance.md)

```sh
node scripts/generate-release-sbom.mjs
node scripts/generate-release-sbom.mjs --check
node --test tests/release-sbom.test.mjs
```
