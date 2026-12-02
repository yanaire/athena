# OSS Preview status

Athena v0.2.0 — Native Rust Developer Preview has completed Phase 5–8 work in the candidate tree. The recorded installed-app and security receipts apply to the revisions named in their reports. Public release and external registry publication are pending. [M7 cutover record](native-engine/m7-cutover.md)

## Completed in the candidate

- **Phase 5 · Native-only desktop.** Native Rust is the default and sole desktop runtime. The Pi SDK, legacy `runtime/`, Node sidecar (`athena-node`), Photon WASM and `proxy-agent-negotiate` were removed. The npm production dependency count is zero. Removing the legacy cookie path fixed CodeQL `rust/insecure-cookie` Alert #3. This also closes the historical Photon exact-build and proxy notice blockers for the Native-only distribution. [Dependency audit](native-engine/m7-cutover.md#pi-and-node-dependency-audit)
- **Phase 6 · Security and license evidence.** The CycloneDX 1.5 target SBOMs, MPL-2.0 §3.2 source supplement and OSV, CodeQL and Gitleaks results are recorded. The upgrade to `rusqlite` 0.43.0 and `libsqlite3-sys` 0.40.0 remediates `RUSTSEC-2026-0459`. The checked-in inventory and earlier CI receipts still require final notice and source delivery verification for the exact release. [Security and license clearance](release/v0.2.0-security-license-clearance.md) · [Third-party notices](../THIRD_PARTY_NOTICES.md)
- **Phase 7 · Installed acceptance and benchmarks.** macOS Apple Silicon and Windows x64 acceptance and the Dual-Engine vs Native-Only comparison are recorded for the earlier accepted candidate. [Installed acceptance and benchmarks](release/v0.2.0-acceptance-and-benchmarks.md)
- **Phase 8 · Version and documentation.** Product and launcher release metadata and generated About shells report `0.2.0`. All nine README editions describe the Native Rust preview, actual platform support and remaining distribution gates. [README](../README.md)

## Open release gates

| Gate | Status |
| --- | --- |
| Final staging on `main` | Pending. Use a successful post-merge Verify Athena push run for the exact release commit. Stage the two matching Native-only receipts, confirm checksums and verify recipient access to applicable notices and corresponding MPL sources. [Staging and release checklist](release-checklist.md) |
| Public GitHub prerelease | Pending. The authorized release publishes the Apple Silicon DMG and Windows x64 NSIS installer with `SHA256SUMS.txt` and `release-manifest.json`. The legacy `v0.0.1` release is source-only. [Staging workflow](../.github/workflows/stage-desktop-release.yml) |
| Developer ID and Authenticode | Deferred for this Developer Preview. The Mac app is sealed ad hoc without notarization. The Windows installer is unsigned (`NotSigned`). Keep Gatekeeper and SmartScreen active. |
| npm/Bun, Homebrew and WinGet | Metadata is prepared in-repo. Public release, owner credentials or upstream submissions, and acceptance of the published channels are still required. [Distribution setup](desktop-distribution.md) |
| Live commercial cloud accounts | Deferred pending authorized credentials and account-specific testing. The acceptance record distinguishes controlled provider tests and local inference from live commercial authorization and usage. [Acceptance scope](release/v0.2.0-acceptance-and-benchmarks.md#honest-scope--unverified-gates) |

Retain required attribution and notices in any authorized source export, use approved public commit metadata, and keep protected development history and the superseded handoff snapshot private. The Athena artwork and synthetic sample PDF are documented in the artwork record. The security policy identifies GitHub private vulnerability reporting as the repository's reporting route. [UI motion audit](ui-motion-provenance.md) · [Artwork record](../athena-backend-handoff/athena-codex-ui/assets/README.md) · [Security policy](../SECURITY.md)
