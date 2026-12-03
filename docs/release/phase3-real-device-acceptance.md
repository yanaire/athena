# Phase 3 real-device platform acceptance and release gates

**Release decision, 2026-12-02.** Physical installed-app acceptance is **pending** on both desktop targets for all three tracks. npm/Bun, Homebrew and WinGet publication and clean-machine acceptance are **pending**. PR #63 reports 14/14 CI checks green at `616c0c0`. Verification was queued for `81fa20d`, which adds R5-1 and Moonshot 4. A green full CI run on the exact release commit is still required. Record a pass only against the version, source tree and installer bytes actually exercised. The v0.2.0 receipts identify an earlier revision. [Preview acceptance and benchmarks](v0.2.0-acceptance-and-benchmarks.md) · [Known limitations](../known-limitations.md)

## Evidence matrix

| Tier | Evidence available | What closes this gate |
| --- | --- | --- |
| 1 · Local Linux Remote, Ubuntu 24.04 x86_64 | Rust unit and integration tests, including the storage migration regressions, engineering isolation (6/6) and cross-platform contracts (8/8 on Linux). Linux benchmarks exercise the RC optimizer, signal tiles and the 10,000-paper FTS5 index, plus NIfTI 3D brick slices, slab maximum-intensity projections (MIP) and a 4× volume overview. Roslyn compiled the Windows helper as C# 5 with warnings as errors against .NET 8 references. At `81fa20d` the five UI QA suites passed 26/26, and the `src-tauri` IPC unit tests passed 3/3 for `local_evidence` and 2/2 for `blobs::tests`. | Retain the checkout, commands, counts and skipped tests for each component. DOM fixtures exercise the renderer. The Roslyn result covers compilation. [Engineering test record](../engineering/platform-ci-acceptance.md) · [FTS5 benchmark](../../crates/athena-research/tests/moonshot_fts5_bench.rs) · [Signal tile benchmark](../../crates/athena-storage/tests/moonshot_tile_bench.rs) · [NIfTI 3D brick benchmark](../../crates/athena-storage/tests/moonshot_nifti_brick_bench.rs) · [NIfTI slab MIP and 4× overview benchmark](../../crates/athena-storage/tests/moonshot_nifti_mip_bench.rs) |
| 2 · GitHub Actions, three operating systems | **Verify Athena** runs the Rust matrix on `ubuntu-24.04`, `macos-15` and `windows-2022`. `desktop-mac-arm64` and `desktop-windows-x64` build, install and smoke-test the DMG and NSIS package on hosted runners. See the job results below. The Verify workflow runs CodeQL (JavaScript/TypeScript and Rust) conditionally. | Require a successful full push run on the exact release commit on `main`, including CodeQL, and both Native-only installer receipts from the same run attempt. Stage that commit and tree. [Verify workflow](../../.github/workflows/verify.yml) · [Staging rules](../desktop-distribution.md) |
| 3 · Physical installed desktop app GUI | **Pending** on physical macOS Apple Silicon and Windows 11 x64. | Run Host A and Host B below with the same track’s installers. Retain trust decisions, GUI observations, runtime receipts and persistence results per host. |
| 4 · External distribution channels | **Pending** for npm/Bun, Homebrew and WinGet. None of these candidate channels has been published. The v0.2.0 GitHub prerelease is a separate distribution record. | Require a live registry, tap or catalog entry and a successful clean-machine install and launch through that channel. Record npm and Bun separately against the same npm package. [Distribution audit](https://github.com/yanaire/athena/blob/40e3a15e8e78f86a74d0bea600994c5bc74f00f4/docs/release/v0.2.1-distribution-audit.md) |

| Track and PR head | Observed Tier 2 result |
| --- | --- |
| v0.2.1 · PR #60 · `40e3a15` | Ready for Review with 14/14 CI checks reported green. All three native-engine jobs and both desktop jobs passed. [Verify run 46851393156](https://github.com/yanaire/athena/actions/runs/46851393156) |
| v0.3.0 · PR #63 · `616c0c0` → `81fa20d` | PR #63 reports 14/14 green at `616c0c0`, including CodeQL. Verify run 46896513129 passed all three native-engine jobs, `desktop-mac-arm64` and `desktop-windows-x64`. Its conditional CodeQL job was skipped. At `81fa20d`, R5-1 adds Signal pyramid and NIfTI slice IPC and viewers, and Moonshot 4 adds NIfTI slab MIP and a 4× overview in storage. The final release head still requires a green full run. [PR #63 verification summary](https://github.com/yanaire/athena/pull/63) · [Verify at `616c0c0`](https://github.com/yanaire/athena/actions/runs/46896513129) · [Verify at `81fa20d`](https://github.com/yanaire/athena/actions/runs/46901752999) |
| v0.4.0 · `b40be0e` | Three native-engine jobs and both desktop jobs passed. Hardware observation and input acceptance remain pending. [Verify run 46862492321](https://github.com/yanaire/athena/actions/runs/46862492321) |

To reproduce the Tier 1 UI count from the repository root, run the five files individually. Expected passes in order are 3, 3, 8, 4 and 8, with zero skipped.

```sh
cd athena-backend-handoff/athena-codex-ui/qa
npm ci
for suite in native-optimize native-engineering-platform scientific-surfaces native-literature-evidence surfaces-contract
do
  node "$suite-test.cjs" || exit 1
done
```

## Release gates by track

**v0.2.1 stabilization · PR #60 · `fix/v0.2.1-product-stability`.** Ship zero v0.3.0 features. On each host install the released v0.2.0, create a project with a conversation and a versioned manuscript, record the edition numbers and SHA-256 values, then quit. Upgrade in place with a version-aligned v0.2.1 installer. Reopen the same project and verify the data, order and digests. On a disposable legacy import exercise the P1 case with reversed timestamps and a corrupt or missing middle revision in `paper.versions`. Edition 1 must contain the original text and edition 2 the final text. Repeat import after relaunch and check for duplicate editions. The Linux record reports 8/8 targeted regressions and 59/59 storage tests. The branch still declared 0.2.0 in the recorded audit. [Stability QA and fixture](https://github.com/yanaire/athena/blob/40e3a15e8e78f86a74d0bea600994c5bc74f00f4/docs/qa/v0.2.1-stability-qa-report.md)

**v0.3.0 native product integration · PR #63 · `integration/athena-v0.3.0`.** Require all four rows on **each** installed host.

| Capability | Operator action and pass condition |
| --- | --- |
| Autonomous Research | In **Optimize**, select a loaded model on a live configured provider and start an RC cutoff mission. Record the provider/model, target and bounds. Pause, wait for the paused checkpoint, quit and resume the same mission after reopening. Verify the winning measurement against its sweep receipt. Replay the saved result and compare its digest. Determinism applies to the recorded inputs and receipts. Start a second mission, press **Stop** during a call and verify cancellation persists without another round. [Mission IPC](../../src-tauri/src/native/autonomous.rs) · [Routing, resume and receipt tests](../../crates/athena-research/tests/autonomous_live_runtime.rs) |
| Cross-platform engineering | Enable a registered tool in the test project, review the per-run approval and execute it. Open **Engineering workspace → Engineering SDK · Registered plugins & tools**. Compare the live diagnostic and stored receipt with the nine Tools UI states: Installed, Verified, Not installed, Unsupported, Permission required, Running, Completed, Failed and Cancelled. Exercise missing/unsupported, approved, failed and cancelled cases. Capture the applicable states across cases, with isolation, policy hash, exit status and stream digests. Require the platform boundary specified under Host A or B. [Platform status and receipts](../engineering/platform-ci-acceptance.md) |
| Scientific Blob Store and Surfaces | Import a million-row CSV and an eight-channel interleaved little-endian Float32 signal with known extrema. Record input hashes, channel names, sampling rate and the spike’s sample index. In **Large CSV** seek near the end and check an absolute row selection against the input. In **Signal Viewer** show eight traces, pan and zoom across the spike and pass a channel/time selection to the bot. Verify the dataset version, selection and digest. Require a trace of a viewport request served from the min/max pyramid and matching extrema at full and clipped zoom. At `81fa20d` the desktop registers two commands from `blobs.rs`. Signal Viewer calls `native_blob_signal_viewport` in pyramid viewport mode. The NIfTI viewer calls `native_blob_nifti_slice` for axial, coronal and sagittal slices. `scientific-surfaces-test.cjs` passed 8/8 and `blobs::tests` passed 2/2. On Host A and Host B, verify installed-app rendering for the signal viewport and compare a known NIfTI slice in each plane with the source volume. [Binary blob IPC](../../src-tauri/src/native/blobs.rs) · [Signal tiles](../../crates/athena-storage/src/signal_tile.rs) · [Signal Viewer](../../athena-backend-handoff/athena-codex-ui/ui/surface-signal-viewer.js) · [NIfTI viewer](../../athena-backend-handoff/athena-codex-ui/ui/surface-nifti-viewer.js) |
| Live Literature, PDF Passage Evidence and project-scoped FTS5 local search | In **Results → Literature**, use a fresh project and uncached queries for Crossref, OpenAlex, PubMed, Europe PMC, Semantic Scholar, Unpaywall (use DOI `10.1038/nature12373`) and arXiv. Supply the host credentials from the provider matrix. Record a fresh HTTPS result and response digest per provider, then reopen a cached result. Render page 2 of a known text PDF, pin the edition and page, select a passage and verify the UTF-8 span and source digest on reopen. Search a distinctive indexed claim locally while offline. Match its citation, locator and source digest in project A and require zero hits in project B. At `81fa20d` the Evidence UI calls `IndexEvidence` and `SearchEvidence` through `research_api.rs`, which opens the project index with Windows ACL helper support. The `local_evidence` Rust IPC tests passed 3/3 and `native-literature-evidence-test.cjs` passed 4/4. Live HTTPS provider checks and offline two-project GUI search remain pending on Host A and Host B. The recorded loopback run stopped at socket bind and the live HTTPS smoke was skipped. [Literature API matrix and smoke command](../research/literature-api-matrix.md) · [Research IPC](../../src-tauri/src/native/research_api.rs) · [Evidence UI](../../athena-backend-handoff/athena-codex-ui/ui/native-literature-evidence.js) · [Evidence UI tests](../../athena-backend-handoff/athena-codex-ui/qa/native-literature-evidence-test.cjs) · [Local index](../../crates/athena-storage/src/fts_index.rs) |

**v0.4.0 native computer use · PR #64 · `feat/native-computer-use-platform-backends`.** Treat this as an independent release decision. On both hosts verify ordinary launch is `DisabledByDefault`. Select `NativeMode::HostAcceptance` explicitly and scope the probe to one target application, process and window. The branch helpers support read-only observation. Keep input acceptance pending until a dispatch implementation revalidates the target and approval immediately before input. [Platform backend acceptance](https://github.com/yanaire/athena/blob/b40be0eb9b271c53ebc811ce8a6b127e7bae11aa/docs/computer-use/platform-backends-acceptance.md)

- **Host A:** Grant Accessibility and Screen Recording for the test. Bind PID and CGWindowID. Compare the AX tree with the ScreenCaptureKit (SCK) frame after occlusion and a Retina window move. Deny permission or close the target and verify capture fails closed.
- **Host B:** Bind PID and HWND. Compare the UI Automation (UIA) tree with the Windows Graphics Capture (WGC) frame at non-100% DPI and after moving displays. Reject a foreign HWND, a closed target and stale observations.
- **FreeCAD and operator takeover:** Record which tier is available for the specific operation and document, in order: official API or MCP, CLI or SDK, script automation, then computer use. Exercise operator takeover with input pending. Verify automation pauses, higher-level routes are reconsidered after human edits, prior grants expire on resume and emergency stop stays latched until operator reset. Capture an actual scoped action before signing off dispatch.

## Physical host procedure

Use a clean test account on each physical host, a matching checkout and the staging output for the selected release. For a fresh install first confirm Athena is absent. Use a separate profile for the v0.2.0 upgrade. Compare the staged manifest’s version, source commit, tree, run and attempt with the candidate record, then check the installer’s byte count and SHA-256. Stop on a mismatch. Keep Gatekeeper, quarantine and SmartScreen enabled throughout. Record a blocked first launch if host policy refuses the candidate. [Release checklist](../release-checklist.md)

### Host A · macOS 14 or 15, Apple Silicon, ARM64 DMG

From the staged `release/` directory, with the downloaded DMG carrying its normal quarantine attribute, run:

```sh
sw_vers
uname -m                         # arm64
dmg=Athena-aarch64-apple-darwin.dmg
stat -f '%z bytes' "$dmg"
shasum -a 256 -c SHA256SUMS.txt  # both staged installers present
xattr -p com.apple.quarantine "$dmg"
spctl --status
hdiutil verify "$dmg"
hdiutil attach -readonly "$dmg"
```

1. In Finder copy **Athena.app** from the mounted image to Applications. Inspect the installed bytes and capture the results, including any rejection. Record signature identity, stapling and Gatekeeper’s decision separately. Launch from Spotlight or Launchpad and capture the first usable workspace or exact trust prompt.

   ```sh
   app=/Applications/Athena.app
   file "$app/Contents/MacOS/athena-desktop"
   codesign --verify --deep --strict --verbose=2 "$app"
   codesign -dv --verbose=4 "$app"
   xcrun stapler validate "$dmg"
   spctl --assess --type execute --verbose=4 "$app"
   ```

2. For v0.3.0 check `test -x /usr/bin/sandbox-exec`. Run an approved engineering operation from the installed app. Require a verified Seatbelt receipt and a workspace output with the expected digest. Witness the actual profile allowing writes in the job directory and denying a write through a symlink to a sibling. Capture descendant cleanup after cancellation. The matching-checkout companion test is `cargo test --locked -p athena-tooling --test engineering_cross_platform seatbelt_allows_writes_only_beneath_the_physical_workdir -- --exact`. [Seatbelt launcher and probe](../../crates/athena-tooling/src/plugins/process.rs)
3. Complete the selected track above, including the PDF, CSV, Signal Viewer, live Literature and two-project offline search for v0.3.0. Quit with **Athena → Quit Athena**, verify the process exits, then relaunch from Spotlight. Reopen the same project and compare saved editions, hashes, selected passage and execution history with the first launch. Save the Host A evidence described below.

### Host B · Windows 11 x64, NSIS EXE

In PowerShell from the staged `release\` directory, run:

```powershell
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, BuildNumber, OSArchitecture
[System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
$m = Get-Content .\release-manifest.json -Raw | ConvertFrom-Json
$i = $m.installers.'windows-x64'
$exe = Get-Item -LiteralPath $i.filename
$hash = (Get-FileHash -LiteralPath $exe.FullName -Algorithm SHA256).Hash
if ($hash -ne $i.sha256 -or $exe.Length -ne $i.bytes) { throw 'Installer mismatch' }
Get-AuthenticodeSignature -LiteralPath $exe.FullName | Select-Object Status, SignerCertificate
```

1. Open the downloaded EXE from Explorer. Capture SmartScreen and NSIS results, install for the test user, and launch **Athena** from Start. Capture a usable native workspace and WebView2 runtime version. Record the installed directory. In PowerShell, with Athena open, run the following for v0.3.0.

   ```powershell
   $desktop = Get-Process athena-desktop -ErrorAction Stop | Select-Object -First 1
   $dir = Split-Path -Parent $desktop.Path
   $helper = Join-Path $dir 'windows-engineering-sandbox.exe'
   if (!(Test-Path -LiteralPath $helper -PathType Leaf)) { throw 'Engineering helper missing' }
   Get-FileHash -LiteralPath $helper -Algorithm SHA256
   & $helper --version
   ```

2. Require `athena-windows-engineering-sandbox/1 .NETFramework/4.8` beside the running executable. The existing NSIS inventory checks the separate `host/runtime/windows-private-storage.exe`. A missing engineering helper blocks this feature on the installed candidate. Run an approved engineering operation, verify restricted-token/AppContainer execution and the kill-on-close Job Object, then cancel a second operation after its worker starts. Retain the Cancelled receipt, bounded stream evidence and a process-tree observation showing the worker and descendants exit. [Launcher lookup](../../crates/athena-tooling/src/plugins/windows.rs) · [Engineering helper](../../native/windows-engineering-sandbox.cs) · [Installer smoke inventory](../../scripts/check-windows-installer.ps1)
3. Complete the selected track, including the Large CSV, eight-channel Signal Viewer, PDF passage, seven live providers and two-project local search for v0.3.0. Quit and relaunch from Start. Match project and receipt digests. Quit, uninstall through **Settings → Apps → Installed apps**, verify installed binaries, helpers and shortcut are removed, then reinstall the same EXE. Require the saved test project and edition hashes to survive. Save the Host B evidence described below.

### Evidence to retain on each host

Use one directory per track, commit and host, e.g. `v0.3.0/<full-commit>/windows-x64/`. Keep `release-manifest.json`, `SHA256SUMS.txt`, redacted command output, screenshots of trust decisions and GUI results, and native receipts. In `acceptance.json` record the operator, UTC timestamp, OS build, hardware architecture, release version, commit, tree, verification run/attempt, installer filename/size/SHA-256 and observed signing state. For each step record expected result, observation, status (`pass`, `fail`, `blocked` or `pending`) and relative evidence filenames. Include project ID, edition, source and result digests where applicable. Use synthetic data and omit credential values. Any missing required host receipt leaves that track’s physical gate open.

## External channel gate · pending

Use the generated metadata and installers from one staging run. Before channel submission, verify the matching public GitHub release, including its tag, manifest and both installer digests. For each post-publish check use a fresh test account or machine with no previous Athena installation or local test tap/manifest. Record the registry version, resolved installer digest, OS, first launch and uninstall outcome. [Distribution setup](../desktop-distribution.md) · [Staging script](../../scripts/stage-desktop-release.mjs)

### npm and Bun · `@yanaire/athena`

Use Node.js 22+ for the launcher. Run from the release checkout in a POSIX shell (Git Bash on Windows). Set `version` from the matching launcher manifest. Use separate clean test profiles with their user-global bin directory on PATH for npm and Bun. In each profile, preflight the actual tarball with the corresponding install line.

```sh
version=$(node -p 'require("./packages/launcher/package.json").version')
npm pack --dry-run ./packages/launcher
tarball=$(npm pack --silent ./packages/launcher)
npm install --global "./$tarball"       # npm profile
# In the Bun profile, with the same packed file:
bun add --global "./$tarball"
```

After owner setup of npm Trusted Publishing and publication from `main` through the `npm` environment with the `preview` tag, verify the registry and install in new profiles:

```sh
npm view "@yanaire/athena@$version" version dist.integrity
npm view @yanaire/athena dist-tags.preview   # must equal the candidate version
npm install --global "@yanaire/athena@$version"   # npm profile
bun add --global "@yanaire/athena@$version"       # Bun profile
```

For each install above, run the following interactively, confirm the installer and the launched app version, and create a test project. When a second verified public version exists, set `next_version` to it, exercise the update and reopen the project. Record a pending update if only one version is available. After uninstall, reinstall and confirm the test project survives.

```sh
athena --version
athena doctor
athena setup
athena
# Quit Athena before updating or removing the desktop.
athena update --version "$next_version"   # two-version check
athena uninstall
npm uninstall --global @yanaire/athena    # npm profile
bun remove --global @yanaire/athena       # Bun profile
```

The publish workflow checks that the GitHub tag resolves to its source commit and the public release contains both installers, checksums and manifest before publishing the npm tarball. [Launcher workflow](../../.github/workflows/publish-launcher.yml)

### Homebrew · `yanaire/tap/athena`

From the staging root on Apple Silicon, put the generated cask in a disposable local tap. Exercise its public DMG URL, checksum and installation. Launch from Spotlight, record the version and trust result, then quit before uninstalling.

```sh
brew tap-new athena-qa/local
tapdir=$(brew --repository athena-qa/local)
mkdir -p "$tapdir/Casks"
cp homebrew/Casks/athena.rb "$tapdir/Casks/athena.rb"
brew audit --cask --strict athena-qa/local/athena
brew fetch --cask athena-qa/local/athena
brew install --cask athena-qa/local/athena
open -a Athena
# After quitting:
brew uninstall --cask athena-qa/local/athena
```

After the authorized cask update reaches `yanaire/homebrew-tap`, verify the live tap on a clean Mac:

```sh
brew tap yanaire/tap
brew info --cask yanaire/tap/athena
brew install --cask yanaire/tap/athena
open -a Athena
# After verifying the installed version and quitting:
brew uninstall --cask yanaire/tap/athena
```

### WinGet · `Yanaire.Athena`

From the staging root in PowerShell on Windows x64, use a test host configured for local manifests. Validate and install from the generated version directory. Verify Start-menu launch, version and project creation. Quit before removal.

```powershell
$version = (Get-Content .\release\release-manifest.json -Raw | ConvertFrom-Json).version
$manifest = ".\winget\manifests\y\Yanaire\Athena\$version"
winget validate --manifest $manifest
winget install --manifest $manifest
winget list --id Yanaire.Athena --exact
winget uninstall --manifest $manifest
```

After upstream acceptance in `microsoft/winget-pkgs` and catalog propagation, set `$version` from the same release manifest on a fresh Windows machine and use only the live source. Record the catalog version and installer SHA-256 shown by `winget show`, launch from Start and quit before uninstalling.

```powershell
winget source update --name winget
winget show --id Yanaire.Athena --exact --source winget --version $version
winget install --id Yanaire.Athena --exact --source winget --version $version
winget list --id Yanaire.Athena --exact
winget uninstall --id Yanaire.Athena --exact
```

## Security and invariant sign-off

Sign each applicable row against the release commit and host evidence. All physical sign-offs are pending.

| Invariant | Required sign-off evidence |
| --- | --- |
| Rust safety | Preserve `#![forbid(unsafe_code)]` at the crate roots that declare it (core, storage, runtime, research, tooling and CLI). Verify the declarations and locked builds. Review the Windows C# helper separately under its shipping framework. [Tooling crate](../../crates/athena-tooling/src/lib.rs) · [Workspace](../../Cargo.toml) |
| Pi-free sole Native Rust desktop runtime | Require `runtimeProfile = native-only` in both receipts, an installed payload inventory with zero forbidden Pi/Node runtime files and a running native desktop process tree. [Cutover record](../native-engine/m7-cutover.md) · [Installed bundle verifier](../../scripts/check-native-desktop-bundle.mjs) |
| SQLite schema | On the closed test workspace database, open read-only and run `PRAGMA user_version;` and `PRAGMA quick_check;` before and after upgrade/relaunch. Expect `1` and `ok`. Blob and per-project FTS5 stores have their own databases. [Desktop schema](../../crates/athena-storage/src/schema.sql) · [Blob store tests](../../crates/athena-storage/tests/blob_store.rs) |
| 8 MiB publication contract | Preserve `MAX_PUBLICATION_BYTES = 8 * 1024 * 1024` in `publication.rs`. Check the boundary and rejection of an oversized publication. Import larger scientific data through blob streaming and verify its digest on readback. [Publication contract](../../crates/athena-storage/src/publication.rs) · [Publication tests](../../crates/athena-storage/tests/publication.rs) |
| TLS and credential state | Require strict HTTPS with normal certificate validation for production literature endpoints. Make an uncached request to a credential-required provider with its key absent and observe `PendingCredentials`. Record successful HTTPS calls separately. Public providers and project cache hits have different credential requirements. [Live client](../../crates/athena-research/src/intelligence/live.rs) · [Credential matrix](../research/literature-api-matrix.md) |
| Zero credentials leaked to sandboxed subprocesses | Put synthetic credential canaries in the parent environment. Exercise the packaged engineering worker and require all canaries absent in the child and its output. Retain presence/absence assertions and the isolation receipt, never a real environment dump. On Windows verify the helper’s child environment as well. [Environment scrub test](../../crates/athena-tooling/tests/engineering_isolation_negative.rs) · [Windows child environment](../../native/windows-engineering-sandbox.cs) |
