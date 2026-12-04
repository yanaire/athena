# Desktop plugin lifecycle

The desktop plugin service installs an offline Python tool and its HTML surfaces for the selected project. Its embedded catalog contains `rc-circuit-analyzer`, `biosignal-stats`, and `csv-experiment-compare`. Each ships a `results` surface in Workspace. A package can declare Inline or Inspector in its manifest. The host checks that placement when opening the surface.

The Rust module defines the nine commands below. The trusted renderer adapter exposes them through `AthenaNativePluginSdk.create({ invoke, getProjectId, onSelection })`. The desktop command table and local-window permissions register the adapter. The Workspace exposes these controls on hosts advertising pluginExecution. The QA transport calls the same Rust operations in a desktop test executable. [Native service](../../src-tauri/src/native/plugin_sdk.rs) · [Renderer adapter](../../athena-backend-handoff/athena-codex-ui/ui/native-plugin-sdk.js)

## Native IPC contract

Every command takes the outer argument `projectId`. Pass the payload in `request` for every command except discovery. A `pin` is `{ pluginId, packageSha256 }`. The digest covers the original manifest, Python entry and declared HTML entries. Changing a placement or a permission changes the pin. The catalog supplies the package bytes and paths. [Package validation and digest format](sdk-guide.md#package-layout-and-identity)

| Command | Request | Result and effect |
| --- | --- | --- |
| `native_plugin_sdk_discover` | Omit | Returns an array of validated `{ manifest, packageSha256, installed }` listings. An available package has `installed: null` until installation. |
| `native_plugin_sdk_validate` | The pin | Checks package bytes, manifest, platform, offline policy and any installed copy and grants. Returns the listing. |
| `native_plugin_sdk_install` | The pin | Copies declared entries into private staging, verifies the copy and renames it into place. Returns `{ pin, enabled: false, grants: [], latestInvocation: null }`. Duplicate installation fails. |
| `native_plugin_sdk_set_enabled` | `{ pin, enabled }` | Returns the updated installation. Disabling clears grants. Enabling requires fresh approval before the next tool run. |
| `native_plugin_sdk_request_permission` | `{ pin, capabilities }` | Requires the enabled package and its exact manifest permission list in declaration order. The operator reviews project, digest and scopes in a native dialog. Approval revalidates the request and replaces the saved grants. Cancellation returns `approval_declined`. |
| `native_plugin_sdk_invoke` | `{ invocationId, projectId, pluginId, toolName, arguments, grant, selection }` | Requires a current `tool.run` grant for that tool. An optional `SelectionContext` must validate for the project. Returns `{ receipt, publishedArtifacts }`. Check `receipt.status` for the execution outcome. Successful output is a versioned JSON publication. |
| `native_plugin_sdk_surface_html` | `{ pin, surfaceId, placement, invocationId }` | Checks the installed package and declared placement. Returns `{ manifest, packageSha256, html, grants, artifact, data }`. A null invocation yields package HTML and null artifact/data. The renderer mounts an approved output with an artifact pin. Initial data includes JSON editions up to 63 KiB. |
| `native_plugin_sdk_read_artifact` | `{ surface, grant, artifactId, version, sha256, offset, length }` | Takes the preceding surface request as `surface`. Requires a current read-only `artifact.read` grant scoped to that surface and its pinned output edition. Returns an array of bytes for an in-bounds range of 1–8192 bytes. |
| `native_plugin_sdk_uninstall` | The pin | Returns null after removing the matching installation, grants and local run records. Published project editions remain available through project storage. |

## Sandboxed Surface Host bridge

The trusted renderer passes verified HTML, initial data, the artifact pin and scoped callbacks to `AthenaSurfaceSdk.mount`. It places the iframe in the declared container and sets `sandbox="allow-scripts"` and `referrerpolicy="no-referrer"`. The iframe has an opaque origin. The host puts the offline content security policy before package bytes. The bootstrap aborts before executing package HTML if it sees a Tauri global or a supported native webview IPC object. [Surface SDK](../../athena-backend-handoff/athena-codex-ui/ui/surface-sdk.js)

The host binds one transferred message port after checking the frame window, null origin, protocol version, project and random nonce. Messages carry bounded JSON of at most 64 KiB. Guest code receives updates and can call two methods on `window.athenaSurface`:

- `select(fields)` accepts a range, channels, slice or passage under a `selection.send` grant. The host constructs the `SelectionContext` with the project, artifact name, version, SHA-256 and surface provenance. The native adapter rechecks the grant and edition before calling the trusted `onSelection` callback.
- `readArtifact(requestId, offset, length)` asks the host for part of the bound edition. The trusted adapter supplies the command name, surface, grant and artifact identity. Bytes return to the guest on an `athena:artifact` event. The three shipped examples can render their own initial tool output using their declared grants. Range reads require a separate manifest permission and operator approval.

Disposal closes the port and removes the iframe. A second iframe load also disposes the binding. The adapter closes its local mounts on disable, permission replacement and uninstall. Another host using a stale mount must pass current native approval checks to forward a selection or read bytes.

## Restart, replay and removal

A project-level file lock serializes operations under `<database stem>.v040/<projectId>/plugin_sdk/`. The service reopens the installed package from `packages/<pluginId>/`, verifies its digest, and checks saved grants against the project, package and declared capabilities. `state.json` records the enable flag, grants and latest invocation. The host can reopen a surface using that invocation after restarting.

A pending record holds the execution receipt and output during publication. Reload completes interrupted publication and reuses an existing first edition with matching bytes. Completed runs retain a request digest in the installation. Replaying the same authenticated request returns the original receipt and edition. Reusing the invocation ID with a different request fails. Uninstall moves the installation to private staging for deletion. Immutable editions live separately in the project database.

## Platform policy

All desktop plugin operations require Linux. macOS, Windows and other hosts return `plugin_platform` before preparing plugin storage. A package must also declare the current platform and satisfy the offline policy. Tool execution uses the Linux seccomp worker and system Python. A failed worker produces a failure receipt without publishing output. The production commands take the operating system from Rust and obtain operator approval from the native window. Fixture catalogs, simulated platforms and scripted dialog answers exist only in the ignored Rust QA transport. [Python executor](sdk-guide.md#python-entry-cancellation-and-receipts)

## Verification

Run from the repository root with the native desktop assets prepared and the QA dependencies on Node's module path.

```sh
export CARGO_TARGET_DIR=/tmp/athena-m2-c2
cargo fmt
cargo fmt --check
rustfmt --edition 2021 --check src-tauri/src/native/plugin_sdk.rs
cargo test --manifest-path src-tauri/Cargo.toml --bin athena-desktop native::plugin_sdk -- --nocapture
cargo clippy --manifest-path src-tauri/Cargo.toml --bin athena-desktop --tests -- -D warnings
NODE_PATH=/tmp/athena-workspace-qa.h8p43o/node_modules node athena-backend-handoff/athena-codex-ui/qa/plugin-product-lifecycle-test.cjs
```

The lifecycle suite runs the production renderer SDKs, example HTML and a real message channel in separate Node VM realms. Each IPC request starts a fresh Rust test process against the same temporary SQLite database. Workspace uses the embedded packages verbatim. Inline and Inspector use temporary copies with a different declared placement and an approved range-read capability. The Python and HTML entries are identical across placements. The suite reads the SQLite edition independently after uninstall to verify the bytes and digest. The guest tests cover bridge visibility, bootstrap refusal and iframe policy configuration. Browser enforcement and a packaged Tauri window require separate integration coverage. [Lifecycle suite](../../athena-backend-handoff/athena-codex-ui/qa/plugin-product-lifecycle-test.cjs)
