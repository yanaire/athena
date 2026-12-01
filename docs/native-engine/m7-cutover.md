# Athena M7 cutover and v0.2.0 release status

**Decision.** Keep the Native Rust cutover and public binaries on hold. The M7 branch adds an independent desktop build for validation. Remaining gates include provider and data migration parity, both installed platforms, and the final security and redistribution review.

## Repository baseline

| Ref | Observed state |
| --- | --- |
| `main` | `de1b59050d3a8501672412e8e049f131a0d9e04e` |
| Integration and PR #48 | `dc3c7bd0d06a98ad857ceb60b44e8e424bb1dac2`, including the work from #42–#45. All seven existing review threads were resolved when checked. [Integration PR](https://github.com/yanaire/athena/pull/48) |
| PR #50 | Already merged into the integration branch as `259cf406ad2970ef0f51ce10dbd2fae350d06c8c`. [Distribution PR](https://github.com/yanaire/athena/pull/50) |
| Release tags | `v0.0.1` is source-only. `v0.2.0` and the associated binaries are pending. [GitHub Releases](https://github.com/yanaire/athena/releases) |
| Branch protection | The active ruleset requires `history-secrets`, `browser-chat`, `desktop-mac-arm64`, `desktop-windows-x64` and resolved conversations. The Mac check uses the Apple Silicon job name. |

The exact #48 run passed Gitleaks, browser chat, macOS ARM64 desktop including DMG acceptance, the three native backend jobs, the release contract, and JavaScript/TypeScript CodeQL. The Windows host suite failed its version assertion on the CRLF checkout of `src-tauri/Cargo.toml`. The assertion now handles LF and CRLF. Rust CodeQL produced results and the findings gate failed on High severity `rust/insecure-cookie` in the legacy loopback session setup. The new profile compiles out that setup. The finding remains a release blocker while the vulnerable path remains in the repository and the required scan fails. [Verify Athena run](https://github.com/yanaire/athena/actions/runs/46557074988) · [Legacy cookie evidence](../integration/acceptance-report.md#codeql-review)

## Pi and Node dependency audit

| Dependency or surface | Dual-engine scope | Native-only candidate |
| --- | --- | --- |
| `@earendil-works/pi-coding-agent` and `@earendil-works/pi-ai` 1.6.0 | Direct npm dependencies. `pi-agent-core`, `pi-codemode`, `pi-mcp`, `pi-schema`, `pi-telemetry` and `pi-tui` are transitive. | The Tauri resource map drops the npm host bundle. Node and the Pi graph remain available for the dual-engine build, browser development, baseline comparison and migration fixtures. |
| Desktop sidecar, auth cookie and legacy keychain import | Node 24.22.3 is copied to `athena-node`. It serves the legacy WebView and local IPC over HTTP loopback. | The Cargo feature excludes the Sidecar, cookie startup, legacy window and keychain import modules. The app opens the local Tauri asset window directly. |
| Photon 0.3.4 | The Pi SDK pulls `@silvia-odwyer/photon-node` and its `photon_rs_bg.wasm` for image processing. The exact linked-code notice remains open. | The staging plan excludes the npm graph. Rust input processing and provider-specific vision parity remain open. |
| Proxy agents | `pi-ai` resolves `http-proxy-agent` and `https-proxy-agent` 9.1.0, which resolve `proxy-agent-negotiate` 1.1.0. The lock also includes a separate nested `https-proxy-agent` 7.0.6. | None of these npm packages are staged. Native provider and MCP clients use `reqwest`, with implicit proxies and redirects disabled. Enterprise proxy, CONNECT/auth, trust-store and custom CA acceptance remains open. Kerberos/SPNEGO and NTLM are unverified. |
| Node MCP workers and Code Mode | Legacy CSV and other tools use Node workers. Pi supplies MCP integration, plugins and its Code Mode. | Rust CSV, typed tool grants, stdio and HTTP MCP, and built-in Rust skill catalog are present. The bundled Wasmtime helper executes pinned WASI Python and QuickJS. Legacy plugin import, full MCP/App compatibility and project permission migration remain open. |
| Pi JSONL and model catalog | Session storage, model metadata, usage, OAuth and legacy configuration. | Read-only JSONL parser and historical catalog stay as source or migration tooling. They do not need Pi to parse existing records. Native model and authorization parity remain open. |

See the [locked dependency graph](../../package-lock.json), [legacy feature inventory](legacy-feature-inventory.md), [native provider matrix](provider-matrix.md), [Photon notices](../m42/notices/pi-wasm/README.md) and [proxy notice status](../m42/notices/proxy-agent-negotiate.md).

The legacy Photon audit used the published `photon-rs` 0.3.3 crate lock for a reference build from the source revision reported by `@silvia-odwyer/photon-node` 0.3.4. The audit found `time` 0.3.28 (`RUSTSEC-2026-0009`) in the rebuild's normal WASM target graph and `crossbeam-epoch` 0.9.10 (`RUSTSEC-2026-0204`) in the lock outside that graph. The rebuild produced different bytes from the npm WASM, so the exact linked inputs and notices for the published binary remain unresolved. Native-only staging removes the Pi/Node host bundle from the candidate payload, including Photon. Release acceptance requires verifying each installed payload and separately reviewing the Native-only Rust and WASI inputs for security and notices. [Legacy binary clearance audit](https://github.com/yanaire/athena/blob/a4ffdb03135f65daee8ee7024ec4e3c1a6142da3/docs/m42/notices/binary-clearance-2026-12-01.md#photon-wasm) · [time advisory](https://rustsec.org/advisories/RUSTSEC-2026-0009.html) · [crossbeam advisory](https://rustsec.org/advisories/RUSTSEC-2026-0204.html)

## Candidate build and installed checks

On macOS Apple Silicon or Windows x64, install the [source build prerequisites](../installation.md), then run `npm ci --ignore-scripts` and `npm run desktop:build:native`. The separate build directory is `src-tauri/target/native-only`. The staging plan includes the native Tauri frontend, Rust engine, SQLite, the WASI helper and its Python/QuickJS guests. Windows also includes the first-party .NET 4.8 storage ACL helper. The early audit checks the payload allowlist, regular files, WASI hashes and executable identities.

The candidate jobs have an installation check for each target. They inspect the copied app from a mounted DMG or the directory written by NSIS, launch without the engine selector, query a controlled model catalog, reopen SQLite, and inspect the process subtree. The Windows check also opens the WebView interface and runs the app's uninstaller. Installed hashes and any captured window are retained as CI evidence. The file inventory does not identify all Rust crates or linked WASM components. The candidate jobs are separate from the existing release receipts. The publish job requires both installers to have a native-only runtime profile.

The existing README GIF records a live Linux browser host with a controlled model. Native-only desktop recording is pending installation and verification.

## Runtime and migration coverage

| Area | Evidence and gaps |
| --- | --- |
| Provider and credential handling | Earlier live Linux runs used Ollama and its Chat Completions endpoint. OpenAI Chat Completions and Responses, Azure, Anthropic, Gemini, OpenRouter and the other named compatible adapters have controlled protocol fixtures as detailed in the provider matrix. This revision has no new cloud account acceptance. Startup supports a pinned provider and an environment API-key reference. Native sign-in, refresh/revocation, in-app multi-provider configuration and provider-specific vision/tool attestations remain open. [Provider matrix](provider-matrix.md) |
| Research Bot and Surfaces | Rust workspace, bot, scheduler and publication tests cover scoped actors, persisted run state, approvals and local results. Earlier engineering and Surface proofs remain baseline evidence. End-to-end parity for persistent multi-bot research, outside MCP Apps and re-execution from installed Native-only apps remains open. [Integration record](../integration/unified-engineering-release-acceptance.md) |
| Engineering SDK | Linux has previous live CLI evidence. Apple Silicon still requires live installed-app acceptance with compatible local engines and its isolation path. Windows managed tools that require the unfinished isolation path continue to report `unsupported`. [Engineering support matrix](../engineering/support.md) |
| MCP and Code Mode | Local stdio and Streamable HTTP fixtures, permission and schema checks, and offline WASI Python/QuickJS tests cover existing native paths. Selected read-only Code Mode execution passed using the pinned staged WASI runtime on Linux. Production MCP auth, migration and installed parity remain open. |
| Data and recovery | Rust tests cover WAL-consistent SQLite snapshots, hash validation, selected artifact import with guarded undo, Pi v3 tree archive and extraction, and eligible text-only branch continuation. The limited CLI plan returns aggregate counts from a verified snapshot without opening a destination. A complete workspace and account migration with approval and rollback is pending. Retain the legacy workspace, session trees, credential store and any separately configured artifact directories and make private, consistent copies before trying the limited CLI import. The candidate launches in the separate native workspace and leaves migration to the user. [Migration and recovery commands](migration-plan.md#storage-transition-and-rollback) |

## Release evidence and availability

| Gate | Status |
| --- | --- |
| macOS ARM64 and Windows x64 | The previous Mac DMG run is Dual-engine evidence. The Windows baseline failed before installation. New Native-only acceptance requires both platforms, including live providers, migration, workflows and distribution lifecycle. |
| Linux development verification | With the prepared WASI payload, 375 Node tests passed and four were skipped. The baseline Rust workspace reported 147 passes and five optional skips. WASI/QuickJS tests passed when explicitly enabled, as did the seven storage migration tests with the new dry run. The legacy artifact acceptance script verified an original result can be imported, checked, undone when unused and recovered from its retained source. |
| Actual payload and processes | Source staging and exclusion rules have local tests. Candidate CI is configured to collect installed file hashes and process-snapshot logs. Installer digests and installed evidence for public release are pending. |
| SBOM and third-party notices | Candidate staging copies the original WASI license texts and checks retained Python/QuickJS notices. A target-specific SBOM, linked code notices, payload-level Photon/proxy absence and a recipient-accessible MPL source supplement remain required. [Third-party notices](../../THIRD_PARTY_NOTICES.md) |
| Performance | Matched Dual-engine versus Native-only samples have not been recorded. Cold start, idle RSS, installer size, first token, tool round trip, long-session memory and restart timings remain unverified on both targets. |
| Version and assets | Product manifests, both locks, launcher and About agree on `0.2.0`. The support contract targets Apple Silicon and Windows x64, including launcher Rosetta detection. Final DMG, EXE, SHA-256, Release Manifest, SBOM and source supplement are pending. |
| Public release and trust | No public v0.2.0 installer or installer hash is available. The validation recipe uses ad-hoc macOS sealing without notarization and unsigned Windows setup. Keep Gatekeeper and SmartScreen active. |
| Package managers | npm and Bun installed and removed the locally packed launcher in isolated Linux prefixes and returned `0.2.0` from `athena --version`. The public npm lookup returned 404. The Homebrew Cask and WinGet 0.2.0 manifest have no public entry at their expected paths. Actual desktop install, data retention, update and rollback through the public channels are pending. After verified binaries exist, the npm package owner must configure Trusted Publishing for `yanaire/athena`, workflow `publish-launcher.yml`, environment `npm`. The tap maintainer and WinGet submitter must submit and validate the staged metadata against those exact binaries. [Distribution workflow and account setup](../desktop-distribution.md) |

**Release readiness.** Pi retirement and public binary distribution remain blocked. Neither a compiled candidate nor an individual installer smoke test satisfies the full cutover criteria.
