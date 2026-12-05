# Desktop distribution preview

Use the [installation guide](installation.md) for source builds and the [integration acceptance record](integration/unified-engineering-release-acceptance.md) for the candidate’s runtime scope. Keep existing releases and tags intact. Select matching desktop and launcher versions before staging an authorized Developer Preview as a GitHub prerelease.

## Stage binaries

Complete [desktop acceptance](release-checklist.md) on Apple Silicon and Windows x64. In the **Stage Athena desktop release** workflow, supply a successful **Verify Athena** push run for the selected `main` commit. The workflow requires both installer receipts from that run attempt, verifies the source revision and every installer’s size and SHA-256, and creates one staging artifact containing:

- `release/` with the Apple Silicon DMG, the Windows x64 NSIS EXE, `SHA256SUMS.txt` and `release-manifest.json`. The manifest records the commit, tree, CI run, runtime profile, target, size, digest and observed signing status.
- `homebrew/Casks/athena.rb` with the Apple Silicon DMG digest and the `Athena.app` installation target.
- `winget/manifests/y/Yanaire/Athena/`, with the same Windows installer, digest, user scope and NSIS switches.

Use a fresh full verification run after any failed jobs were retried separately. Every receipt must come from the same attempt. Enable `publish_preview` after completing the [M7 desktop acceptance and distribution gates](native-engine/m7-cutover.md). The publication job requires two Native-only receipts and uses the `desktop-release` environment. Use the files from that same staging run when updating `yanaire/homebrew-tap` and submitting to `microsoft/winget-pkgs`. Validate the Cask with Homebrew on macOS and validate/install the manifest with `winget validate` and `winget install --manifest` on Windows before submission. Record application launch from Launchpad or Spotlight and the Windows Start menu. Keep Gatekeeper, quarantine and Windows trust settings active.

## Launcher acceptance and publication

The package under `packages/launcher` targets Node.js 22 or later. npm and Bun consume the same tarball. Test installation from the packed file before publishing. The package contains the launcher and a license, and downloads the exact Desktop release only after the user confirms.

```sh
npm pack ./packages/launcher
```

Run the package from a clean test user on each desktop platform. Install it into an isolated global package directory, run `athena doctor`, and use `athena setup` or `athena` to install the matching published release. Exercise `athena update --version X.Y.Z` with two verified versions, launch again, then run `athena uninstall`. Use project data created for the test and reopen it with a separate install to verify preservation. The launcher leaves existing external installs to their installation channel. Removing the npm or Bun launcher package removes the command. Use `athena uninstall` before removing the command if you also intend to remove the launcher-managed desktop.

`athena plugins list --db PATH --project ID` delegates to `athena-native` on PATH. See the [Engineering SDK guide](engineering/README.md) for the native CLI and project scopes.

When the GitHub prerelease and all assets are public, configure npm Trusted Publishing for `yanaire/athena`, workflow `publish-launcher.yml`, environment `npm`. The npm package owner must establish the package and trusted publisher in npm. The workflow uses OIDC and publishes on npm’s `preview` distribution tag. Change the public README installation status only after each distribution channel has been exercised with its actual published package.

## v0.5.0 Developer Preview policy and readiness

The free Developer Preview keeps the macOS ad hoc signature and Windows unsigned installer. Apple Developer Program membership, Developer ID signing, Apple notarization and paid Windows code signing are not required for this preview. Their observed absence must be shown in the release manifest and release notes. Gatekeeper, quarantine, SmartScreen and organization security policy remain in effect. A verified hash establishes a match to the published manifest, so also verify that the manifest came from the official release.

The launcher package name is `@yanaire/athena` and the intended tap is `yanaire/homebrew-tap`. Both channels and the installer assets must be published before the commands in the English and Korean READMEs work. npm publication requires control of the `@yanaire` scope and trusted publisher configuration. The tap requires a repository controlled by the project and the Cask generated from that release's staged macOS installer hash. A public registry lookup alone cannot establish scope ownership or permission to publish.

On macOS, the launcher installs its managed app under `~/Library/Application Support/Athena Launcher/versions`; a Cask installs the app in the selected Applications directory. The launcher and Cask are separate installation channels. Run the launcher in an interactive terminal to approve installation or removal. `athena update` uses the version in the installed launcher, so update `@yanaire/athena@preview` first. The launcher does not automatically take over an app installed by another channel. It preserves research workspaces on uninstall. For Cask removal, omit `--zap` to preserve app data. Back up important workspaces before an update.

For the same selected release, use its `SHA256SUMS.txt` and `release-manifest.json` to check each installer before opening it. Homebrew checks the DMG against the Cask hash, and the launcher checks the download's length and SHA-256 against the manifest. On macOS, an ad hoc signature and valid hash do not establish Developer ID identity or notarization. If the verified app is blocked and you choose to trust it, Apple documents an app-specific exception after trying to open the app in System Settings → Privacy & Security → Open Anyway. On Windows, an unsigned installer with download-zone metadata can show an Open File security warning identifying an unknown publisher. After checking the exact file hash and source, approve that file only if you trust it and keep the always-ask checkbox enabled. SmartScreen can also show an unfamiliar-app warning, while Smart App Control or organization policy can prevent execution. Follow the local security policy and do not disable protections to install the preview. [Apple guidance](https://support.apple.com/en-us/102445) · [Microsoft guidance](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation)

The `glib 0.18.5` advisory GHSA-wrw7-89jp-8q8g remains unresolved in the Linux desktop dependency tree. Linux desktop packages are outside this preview. The Mac ARM64 and Windows x64 installer targets do not include glib in their target dependency trees. [Advisory](https://github.com/advisories/GHSA-wrw7-89jp-8q8g)

The current repository manifests and launcher are version `0.3.0`. A coordinated version decision, new exact-main verification and matching release staging are needed before a versioned v0.5.0 publication. This preparation does not change a package version or authorize a release. The existing staging workflow requires both platform receipts from the same successful `main` push verification attempt. A rerun containing receipts from different attempts does not satisfy that contract.

Launcher installation records retain the SHA-256 of each version successfully installed on that device. When switching back, the launcher rejects a release manifest that changes a recorded hash, re-downloads the installer, and checks its bytes. The first hash still depends on the official release manifest and the network channel. Removing the launcher-managed desktop also removes its local version history. On macOS, new installations additionally record the verified bundle's CDHash and check it after deep signature verification. Legacy records lack that historical pin and remain usable after deep signature verification.

An interrupted launcher can leave `operation.lock` in the launcher directory. On Windows, a timed-out installer or failed rollback also retains the lock because the installed files may be incomplete. Keep the lock while any installer or uninstaller is running. If the installation failed, repair it using a trusted installer and verify the installed state before clearing the lock. `athena doctor` reports that health is unverified while the lock is present. A real Windows recovery after a forced interruption is not yet validated.
