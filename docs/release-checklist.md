# Athena v0.2.0 Developer Preview release checklist

The v0.3.0 candidate has six pending release holds. Its checklist records the automated gates, platform support, upgrade procedure and SBOM digests. [v0.3.0 release candidate](release/v0.3.0-release-candidate.md)

For v0.2.1, v0.3.0 and v0.4.0, use the [Phase 3 real-device acceptance and release gates](release/phase3-real-device-acceptance.md).

Review the [open PR and Dependabot audit](release/open-pr-dependabot-audit.md) when selecting release changes.

## Completed candidate work

- [x] **Phase 5.** Make Native Rust the default and sole desktop runtime. Remove the Pi SDK, legacy `runtime/`, `athena-node`, Photon WASM and `proxy-agent-negotiate`. Verify zero production npm dependencies and close CodeQL `rust/insecure-cookie` Alert #3 by deleting the legacy cookie path. [Cutover record](native-engine/m7-cutover.md)
- [x] **Phase 6.** Record both CycloneDX 1.5 SBOMs, the MPL-2.0 §3.2 source supplement and OSV, CodeQL and Gitleaks results. Remediate `RUSTSEC-2026-0459` with `rusqlite` 0.43.0 and `libsqlite3-sys` 0.40.0. [Security and license clearance](release/v0.2.0-security-license-clearance.md) · [Third-party notices](../THIRD_PARTY_NOTICES.md)
- [x] **Phase 7.** Record Native-only installed-app acceptance for macOS Apple Silicon and Windows x64 and the Dual-Engine vs Native-Only comparison. The recorded receipts identify the earlier accepted revision. [Installed acceptance and benchmarks](release/v0.2.0-acceptance-and-benchmarks.md)
- [x] **Phase 8.** Verify `0.2.0` in the product manifests, lockfiles, launcher and generated About shells. Refresh the English README and eight localized editions. [Version contract](../tests/release-distribution.test.mjs) · [README](../README.md)

## Final staging and public prerelease

- [ ] After merge, obtain a successful full Verify Athena push run for the exact `main` release commit. Use both Native-only desktop receipts from the same run attempt and retain the checkout, tree and platform evidence.
- [ ] Run `stage-desktop-release.yml` on that `main` commit with the successful verification run ID. Verify the staged Apple Silicon DMG and Windows x64 NSIS `-setup.exe` against `SHA256SUMS.txt` and `release-manifest.json`. Review the manifest's observed signing state, `ad hoc` without notarization for macOS and `NotSigned` for Windows. Keep Gatekeeper and SmartScreen active. [Staging workflow](../.github/workflows/stage-desktop-release.yml) · [Distribution setup](desktop-distribution.md)
- [ ] Confirm attribution, full applicable notices including the icon notices, MPL corresponding-source access, and any linked-code delivery requirements for recipients of the final staging output. For any separately authorized source export, use approved public commit metadata and retain applicable notices while keeping protected development history private. [Security and license clearance](release/v0.2.0-security-license-clearance.md)
- [ ] Confirm the private vulnerability-reporting route in the security policy works. If the GitHub route is unavailable, verify a monitored private maintainer channel before publication. [Security policy](../SECURITY.md)
- [ ] Once authorized, dispatch the workflow with `publish_preview` enabled. This stages the installers again from the selected verification run. Review the new staging artifact before approving publication through the `desktop-release` environment. The public `v0.2.0` prerelease uses both installers, the checksum file and the release manifest from that same staging run.
- [ ] Validate and publish the external channels after the public prerelease. npm/Bun uses the prepared `@yanaire/athena` launcher and requires npm owner setup for Trusted Publishing. The prepared Homebrew cask and WinGet manifest require an authorized tap update and upstream WinGet submission. Exercise each channel before documenting availability. [Distribution setup](desktop-distribution.md)

## Deferred beyond preview acceptance

- [ ] Separately evaluate Developer ID signing, notarization and Authenticode signing for a future signed distribution. These are not requirements for the free ad hoc macOS and unsigned Windows Developer Preview. Test and document quarantine and trust decisions for the preview itself.
- [ ] Live commercial cloud account acceptance with authorized credentials. Accept the real sign-in and usage path separately for each account type, including any enabled personal ChatGPT build. [Acceptance scope](release/v0.2.0-acceptance-and-benchmarks.md#honest-scope--unverified-gates)
