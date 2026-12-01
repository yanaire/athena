# Athena M7 cutover and v0.2.0 release status

Phase 5 makes the Native Rust Engine the desktop runtime. Phase 5A owns the Rust and Tauri defaults. Phase 5B removes the legacy Node host and Pi SDK from the build, QA, packaging, and CI. Public distribution still requires installed acceptance on both platforms and the security and redistribution review.

## Repository baseline

| Ref | Observed state |
| --- | --- |
| `main` | `de1b59050d3a8501672412e8e049f131a0d9e04e` |
| Integration and PR #48 | `dc3c7bd0d06a98ad857ceb60b44e8e424bb1dac2`, including the work from #42–#45. All seven existing review threads were resolved when checked. [Integration PR](https://github.com/yanaire/athena/pull/48) |
| PR #50 | Already merged into the integration branch as `259cf406ad2970ef0f51ce10dbd2fae350d06c8c`. [Distribution PR](https://github.com/yanaire/athena/pull/50) |
| Release tags | `v0.0.1` is source-only. `v0.2.0` and the associated binaries are pending. [GitHub Releases](https://github.com/yanaire/athena/releases) |
| Branch protection | The active ruleset requires `history-secrets`, `browser-chat`, `desktop-mac-arm64`, `desktop-windows-x64` and resolved conversations. The Mac check uses the Apple Silicon job name. |

The historical #48 run passed Gitleaks, browser chat, macOS ARM64 desktop including DMG acceptance, the three native backend jobs, the release contract, and JavaScript/TypeScript CodeQL. The Windows host suite failed on a CRLF version assertion. Rust CodeQL reported `rust/insecure-cookie` in the legacy loopback session setup. The merged Phase 5 revision needs its own platform and CodeQL results. [Verify Athena run](https://github.com/yanaire/athena/actions/runs/46557074988) · [Legacy cookie evidence](../integration/acceptance-report.md#codeql-review)

## Pi and Node dependency audit

| Dependency or surface | Phase 5 disposition |
| --- | --- |
| Pi SDK and npm dependencies | The root package retains the Tauri CLI, TypeScript, and Node types as development dependencies. The regenerated lockfile drops the Pi graph, Photon WASM, `proxy-agent-negotiate`, and the `cross-spawn` override. Node runs development and verification tools and the separately packaged launcher. |
| Desktop sidecar and browser development | Phase 5B deletes `runtime/`, the `npm start` entry point, and the sidecar preparation scripts. The desktop launches its local Tauri asset window. Browser QA uses bundled native assets and controlled fixtures for the Tauri bridge. |
| Provider networking and images | Native provider and MCP clients use `reqwest`, with implicit proxies and redirects disabled. Enterprise proxy, CONNECT/auth, trust-store, custom CA, and provider-specific vision acceptance remain open. |
| MCP and Code Mode | Rust supplies CSV tools, typed tool grants, stdio and HTTP MCP, and the built-in skill catalog. The bundled Wasmtime helper executes pinned WASI Python and QuickJS. |
| Historical sessions | The read-only JSONL parser and historical catalog support migration from saved sessions. |

See the [locked dependency graph](../../package-lock.json), [legacy feature inventory](legacy-feature-inventory.md), [native provider matrix](provider-matrix.md), [Photon notices](../m42/notices/pi-wasm/README.md) and [proxy notice status](../m42/notices/proxy-agent-negotiate.md).

The legacy Photon audit found `time` 0.3.28 (`RUSTSEC-2026-0009`) in the reference rebuild's normal WASM target graph and `crossbeam-epoch` 0.9.10 (`RUSTSEC-2026-0204`) in the lock outside that graph. The rebuild differed from the npm WASM, leaving the old binary's exact linked inputs unresolved. Phase 5 release acceptance checks each installed payload and reviews the Native Rust and WASI inputs for security and notices. [Legacy binary clearance audit](https://github.com/yanaire/athena/blob/a4ffdb03135f65daee8ee7024ec4e3c1a6142da3/docs/m42/notices/binary-clearance-2026-12-01.md#photon-wasm) · [time advisory](https://rustsec.org/advisories/RUSTSEC-2026-0009.html) · [crossbeam advisory](https://rustsec.org/advisories/RUSTSEC-2026-0204.html)

## Candidate build and installed checks

On the merged Phase 5 revision, install the source build prerequisites, then run `npm ci --ignore-scripts` and `npm run desktop:build` from macOS Apple Silicon or Windows x64. Both `desktop:build` and `desktop:build:native` invoke the same locked Tauri build. Build artifacts go to `src-tauri/target/<target>/release`. The packaged payload contains the native Tauri frontend, Rust engine, SQLite, the WASI helper and its Python/QuickJS guests. The Windows tooling builds the first-party .NET 4.8 storage ACL helper under `native/bin/` for tests and stages a copy for packaging. [Source build prerequisites](../installation.md)

The `desktop-mac-arm64` and `desktop-windows-x64` jobs verify the build, inspect the app copied from the mounted DMG or installed by NSIS, and smoke-test it before recording the release receipt. Smoke testing queries a controlled model catalog, reopens SQLite, and inspects the process subtree. Windows also checks WebView2 and runs the uninstaller. CI retains installed hashes and available screenshots. Release staging requires both receipts to declare `native-only` and match the candidate revision and installer digests.

`browser-chat` runs browser coverage for native chat, migration, PDF previews, MCP Apps, engineering surfaces, and workspace layouts. Packaging and release contract tests also run independently of local Tauri builds. The isolated 5B worktree can run the QA and contract tests before 5A merges. Desktop build and installed acceptance use the merged Tauri configuration.

For a transported macOS ZIP, run `scripts/verify-guest-zip.sh` from a source checkout on a Mac with Node.js available. The script checks the ZIP digest, bundle signature, native payload layout, and WASI provenance.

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
| Linux development verification | Historical evidence includes 147 passing Rust workspace tests and five optional skips. WASI/QuickJS tests passed when explicitly enabled, as did the seven storage migration tests. Phase 5 CI exercises the Rust workspace and native browser QA. |
| Actual payload and processes | Source staging and exclusion rules have local tests. Candidate CI is configured to collect installed file hashes and process-snapshot logs. Installer digests and installed evidence for public release are pending. |
| SBOM and third-party notices | Candidate staging copies the original WASI license texts and checks retained Python/QuickJS notices. A target-specific SBOM, linked code notices, payload-level Photon/proxy absence and a recipient-accessible MPL source supplement remain required. [Third-party notices](../../THIRD_PARTY_NOTICES.md) |
| Performance | Matched Dual-engine versus Native-only samples have not been recorded. Cold start, idle RSS, installer size, first token, tool round trip, long-session memory and restart timings remain unverified on both targets. |
| Version and assets | Product manifests, both locks, launcher and About agree on `0.2.0`. The support contract targets Apple Silicon and Windows x64, including launcher Rosetta detection. Final DMG, EXE, SHA-256, Release Manifest, SBOM and source supplement are pending. |
| Public release and trust | No public v0.2.0 installer or installer hash is available. The validation recipe uses ad-hoc macOS sealing without notarization and unsigned Windows setup. Keep Gatekeeper and SmartScreen active. |
| Package managers | npm and Bun installed and removed the locally packed launcher in isolated Linux prefixes and returned `0.2.0` from `athena --version`. The public npm lookup returned 404. The Homebrew Cask and WinGet 0.2.0 manifest have no public entry at their expected paths. Actual desktop install, data retention, update and rollback through the public channels are pending. After verified binaries exist, the npm package owner must configure Trusted Publishing for `yanaire/athena`, workflow `publish-launcher.yml`, environment `npm`. The tap maintainer and WinGet submitter must submit and validate the staged metadata against those exact binaries. [Distribution workflow and account setup](../desktop-distribution.md) |

**Release readiness.** Public binary distribution remains pending acceptance on both platforms, security review, and redistribution clearance.
