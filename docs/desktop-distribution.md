# Desktop distribution preview

Use the [installation guide](installation.md) for source builds and the [integration acceptance record](integration/unified-engineering-release-acceptance.md) for the candidate’s runtime scope. The existing v0.0.1 release is source-only. Its tag is reserved. Stage the desktop and launcher at v0.2.0 and use the GitHub prerelease flag for the Developer Preview.

## Stage binaries

Complete [desktop acceptance](release-checklist.md) on Apple Silicon and Windows x64. In the **Stage Athena desktop release** workflow, supply a successful **Verify Athena** push run for the selected `main` commit. The workflow requires both installer receipts from that run attempt, verifies the source revision and every installer’s size and SHA-256, and creates one staging artifact containing:

- `release/` with the Apple Silicon DMG, the Windows x64 NSIS EXE, `SHA256SUMS.txt` and `release-manifest.json`. The Native-only release also includes `SBOM.spdx.json`, `THIRD_PARTY_NOTICES.md`, `SOURCE_OFFER.md` and any bundled MPL source archive. The manifest records the commit, tree, CI run, runtime profile, target, sizes, digests and observed signing status.
- `homebrew/Casks/athena.rb` with the Apple Silicon DMG digest and the `Athena.app` installation target.
- `winget/manifests/y/Yanaire/Athena/`, with the same Windows installer, digest, user scope and NSIS switches.

Use a fresh full verification run after any failed jobs were retried separately. Every receipt must come from the same attempt. Enable `publish_preview` after completing the [M7 desktop acceptance and distribution gates](native-engine/final-release-validation.md). The publication job requires two Native-only receipts and reviewed distribution evidence bound to both installer hashes and that attempt. It uses the `desktop-release` environment. Use the files from that same staging run when updating `yanaire/homebrew-tap` and submitting to `microsoft/winget-pkgs`. Validate the Cask with Homebrew on macOS and validate/install the manifest with `winget validate` and `winget install --manifest` on Windows before submission. Record application launch from Launchpad or Spotlight and the Windows Start menu. Keep Gatekeeper, quarantine and Windows trust settings active.

## Launcher acceptance and publication

The package under `packages/launcher` targets Node.js 22 or later. npm and Bun consume the same tarball. Test installation from the packed file before publishing. The package contains the launcher and a license, and downloads the exact Desktop release only after the user confirms.

```sh
npm pack ./packages/launcher
```

Run the package from a clean test user on each desktop platform. Install it into an isolated global package directory, run `athena doctor`, and use `athena setup` or `athena` to install the matching published release. Exercise `athena update --version X.Y.Z` with two verified versions, launch again, then run `athena uninstall`. Use project data created for the test and reopen it with a separate install to verify preservation. The launcher leaves existing external installs to their installation channel. Removing the npm or Bun launcher package removes the command. Use `athena uninstall` before removing the command if you also intend to remove the launcher-managed desktop.

`athena plugins list --db PATH --project ID` delegates to `athena-native` on PATH. See the [Engineering SDK guide](engineering/README.md) for the native CLI and project scopes.

When the GitHub prerelease and all assets are public, configure npm Trusted Publishing for `yanaire/athena`, workflow `publish-launcher.yml`, environment `npm`. The npm package owner must establish the package and trusted publisher in npm. The workflow uses OIDC and publishes on npm’s `preview` distribution tag. Change the public README installation status only after each distribution channel has been exercised with its actual published package.
