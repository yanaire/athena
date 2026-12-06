# Athena plugin SDK guide

An Athena SDK package pairs a Python tool with zero or more HTML surfaces. The Rust host loads a snapshot of the package, obtains project approval, and runs the tool. The browser host mounts a surface against a specific artifact version and passes it display data. The link between the two is explicit. For example, the host can pass a successful `ToolResult.output` as the surface's `data`.

## Package layout and identity

Distribute an unpacked directory immediately below a host-selected package root. The RC example has this layout.

```text
examples/plugins/
└── rc-circuit-analyzer/
    ├── plugin.json
    ├── tool.py
    └── surface.html
```

`PluginPackage::from_dir(parent, name)` reads `plugin.json`, the one Python entry, and each declared surface entry. Entry names are flat filenames. The directory name and `plugin_id` each follow the ID rule below. The manifest supplies the catalog ID. Bundle the tool logic in its Python entry and each surface's local scripts and styles in its HTML. Only declared entries become part of the snapshot.

| Package input | Loader contract |
| --- | --- |
| `plugin.json` | Nonempty JSON file, at most 64 KiB |
| Python entry | Nonempty `.py` file, at most 256 KiB |
| Each surface entry | Nonempty UTF-8 `.html` file, at most 256 KiB |
| Total | At most 1 MiB, counting the manifest, Python entry, and one entry per surface in declaration order |
| Paths | The package must resolve to the named child directory. Entries must be regular files. Symlinks are rejected, and Unix requires a link count of one for each file read. |

The package exposes `manifest()`, `surface_html(surface_id)` (`Option<&str>`), and `digest()`. To reproduce the digest, let `H` return the 64 lowercase hex characters of SHA-256. Compute `H` over each file's **original bytes**, concatenate the resulting hex strings in order (manifest, Python, then HTML in `surfaces` order), and hash the ASCII bytes of that concatenation. Even reformatting the manifest changes the pin. The runtime executes the loaded bytes. To use edited files, load and register a fresh snapshot.

## Plugin Manifest v1

Use the following JSON field names exactly. All fields are required except `network_requirements`. The manifest and its descriptor objects reject unknown fields. The capability object uses camelCase inside the otherwise snake_case manifest. A complete working manifest with both tool schemas is in the [RC package](../../examples/plugins/rc-circuit-analyzer/plugin.json).

| Field | Accepted value |
| --- | --- |
| `schema_version` | Integer `1` |
| `plugin_id` | ID. Use 1–128 ASCII bytes, start with a letter or digit, then use letters, digits, `.`, `_`, or `-`. Consecutive dots and a final dot are forbidden. The same rule applies to tool names, surface IDs, entry filenames and package directory names. |
| `version` | Plugin SemVer, at most 128 bytes. Supply three numeric components without leading zeros except `0`. Optional `-prerelease` and `+build` consist of nonempty dot-separated ASCII alphanumeric or hyphen identifiers. Numeric prerelease identifiers also reject leading zeros. |
| `author`, `license` | Strings containing at least one non-whitespace character each |
| `runtime_compatibility` | Exactly `"0.4.0"` (`RUNTIME_VERSION`). Ranges and wildcards fail validation. |
| `supported_platforms` | Nonempty array of distinct values from `"linux"`, `"macos"`, `"windows"`. `enable` checks the running host OS. The supplied `PythonExecutor` requires Linux, `/usr/bin/python3` and `libseccomp.so.2`. Grant and receipt IDs use `/dev/urandom`. All three examples declare Linux. |
| `tools` | 1–32 descriptors with unique `name` values. Each has `name`, nonblank `description`, `input_schema`, and `output_schema`. Declare a `tool.run` permission for every name. |
| `required_permissions` | Array of scoped capability objects, as specified below |
| `network_requirements` | Omitted, `null`, or an array of up to 16 distinct canonical HTTPS origins. An empty list also declares offline operation. |
| `surfaces` | 0–16 descriptors with unique `id` values. Each has `id`, `placement` (`inline`, `workspace`, or `inspector`), `media_type` (`"text/html"`), `entry` ending in `.html`, and `csp`. Both `csp.connect_domains` and `csp.resource_domains` are required arrays. Every listed origin must occur in `network_requirements`. |
| `artifact_types` | Array of concrete media-type strings, such as `"application/json"`. The portion before `/` follows the ID rule. The nonempty subtype accepts ASCII letters, digits, `.`, `+`, and `-`. An empty array is valid. |
| `installation_requirements` | Object with `runtime` exactly `"python3"` and `entry` ending in `.py`. One entry implements all declared tools. |

### Tool schemas

`input_schema` and `output_schema` each use Athena's shared MCP schema parser. The root must declare `"type":"object"`. Supported types are `object`, `array`, `string`, `number`, `integer`, `boolean`, and `null`. Use `properties`, `required`, boolean `additionalProperties`, `items`, `enum`, `minimum`, `maximum`, `minLength`, `maxLength`, `minItems`, and `maxItems` for constraints. `description`, `title`, `$schema`, `default`, and `examples` are accepted annotations. Unknown keywords, including `$ref` and `oneOf`, fail validation. Express conditions such as “exactly one of these two inputs” in `execute`.

Each serialized schema is limited to 32 KiB. Schema nodes may nest to depth 16 (root at 0). A node can have at most 256 properties, 256 distinct `required` entries, and, when present, 1–256 `enum` entries. Schema keyword values must be non-null except for `default`. See the [schema parser](../../crates/athena-tooling/src/http_mcp/schema.rs).

### Capabilities and HTTPS origins

Each capability has exactly `capabilityId`, `scope`, `version` (the string `"1"`), and `readOnly` (a boolean). The pair `(capabilityId, scope)` must be unique. The validator accepts these four combinations.

| `capabilityId` | Exact `scope` | `readOnly` | Use |
| --- | --- | --- | --- |
| `tool.run` | Declared tool name | `false` | Invoke this tool |
| `selection.send` | Declared surface ID | `true` | Send a structured selection from this surface |
| `artifact.read` | Declared surface ID | `true` | Read bounded ranges of this surface's pinned artifact |
| `network.connect` | Declared HTTPS origin | `false` | Admit this origin to a surface CSP where requested |

Every `network_requirements` origin needs its own matching `network.connect` permission. Use the URL parser's exact ASCII origin serialization, for example `https://data.example.org` or `https://data.example.org:8443`. Host labels must be nonempty ASCII letters, digits, or hyphens without leading or trailing hyphens. Wildcards, credentials, paths (even a trailing `/`), query strings, fragments, port zero, and explicitly written default port `:443` fail the canonical-origin check. This permission affects surface CSP. The Python worker remains compute-only.

## Runtime lifecycle

The external package API lives in `athena_tooling::plugins::sdk`. Installations and approvals belong to a `PluginRuntime` instance for the session. [Runtime implementation](../../crates/athena-tooling/src/plugins/sdk.rs)

1. **Discover or register.** `PluginRuntime::discover_from_dir(dir)` creates a runtime by loading and registering each immediate child directory. It skips ordinary files, rejects symlink entries, and returns an error if any package fails. To add one package, call `PluginPackage::from_dir(parent, name)` then `runtime.register(package)`. Registration starts disabled with no grants. The limit is 64 external installations. An ID collision with either a built-in or an installed package fails. `runtime.list()` yields `CatalogEntry::BuiltIn` entries followed by `CatalogEntry::Package` entries, including disabled packages. Both variants expose `id()`.
2. **Enable.** `runtime.enable(plugin_id)` checks `supported_platforms` against the host and marks the installation enabled. Approval is a separate host action.
3. **Negotiate permissions.** After host approval, call `runtime.negotiate_permissions(project_id, plugin_id, &approved_capabilities)`. The plugin must be enabled and the project ID must pass the manifest ID rule. Supply the full set of exact `CapabilityRef` values in any order. On success the runtime atomically replaces this project's previous grants for this plugin and returns a `Vec<PermissionGrant>` in manifest order. A rejected negotiation leaves existing grants in place.
4. **Invoke.** Await `runtime.invoke_tool(invocation, &executor, &cancel)`, using `athena_core::v040::ToolInvocation`, `PythonExecutor` and `tokio_util::sync::CancellationToken`. Set `invocation_id`, `project_id`, `plugin_id: Some(...)`, `tool_name`, JSON `arguments`, `grant: Some(...)`, and `selection` (usually `None`). Pass the complete issued `tool.run` grant for this tool and project. A supplied selection must validate for the same project. The worker receives the tool name and arguments only.
5. **Disable or uninstall.** `runtime.disable(plugin_id)` clears the installation's grants for **all** projects. Re-enabling requires fresh approval before invocation. `runtime.uninstall(plugin_id)` removes the installation and its grants from memory. The package directory stays on disk for future discovery. These methods address external installations.

On the wire a grant carries `grantId`, `projectId`, `capability`, `singleUse: false`, `issuedAt`, `expiresAt: null`, and `scopeDigest`. IDs are SHA-256 hex digests of 32 random bytes. Timestamps are decimal strings of microseconds since the Unix epoch. `scopeDigest` is SHA-256 over the UTF-8 bytes of the compact `serde_json` representation of `[project_id, plugin_id, package_digest, capability]`. Invocation checks membership of the **entire grant** in the host's current grant set. A copied scope digest alone cannot authorize a call.

### Python entry, cancellation and receipts

Implement `execute(tool, args)` and return a JSON-serializable object matching the selected tool's output schema. The host stages the snapshot and serialized arguments in a fresh temporary directory, starts `/usr/bin/python3 -I -S -B` with a host worker, and executes the entry with `__name__` set to `athena_plugin`. The worker serializes the return value with `allow_nan=False`. Extra text printed to stdout can invalidate the JSON result. The examples' `__main__` blocks support direct local testing.

The worker preloads standard modules including `csv`, `io`, `json`, `math`, and `statistics`. It reads the staged files before installing a seccomp allowlist that denies guest file opens, sockets, and process creation. It caps address space at 128 MiB, CPU time at 10 seconds, and file and core output at zero (subject to tighter host limits). `PythonExecutor::default()` allows 5 seconds of wall time and 256 KiB **per stream**, stdout and stderr. `PythonExecutor::new(ResourceLimits { timeout, max_stream_bytes })` accepts a positive timeout up to 10 seconds and 1–262144 bytes per stream.

The runtime validates the invocation, enabled installation, runtime pin, and current grant before execution. Serialized arguments must fit in 256 KiB and match `input_schema`. Preflight failures return `Err(EngineError)` without a receipt. For example, missing or stale authorization yields `plugin_permission`, a foreign selection or grant can yield `cross_project_reference`, and invalid arguments yield `plugin_input`.

After preflight, inspect **`ToolResult.receipt.status`**, even when `invoke_tool` returns `Ok`. Each call has its own process and temporary directory. A worker exception affects that invocation and leaves concurrent calls and authorized retries independent.

| Receipt `status` (JSON) | Result |
| --- | --- |
| `completed` | `output` contains the parsed, schema-checked object. `summary` is `completed`, `exitCode` is `0`, and `outputDigests` contains one SHA-256 digest. |
| `cancelled` | Call `cancel.cancel()` before execution or while the worker runs. The launcher stops a running worker. `summary` is `cancelled`. |
| `timed_out` | Wall-time deadline expired. `summary` is `tool_timeout`. |
| `failed` | `summary` is the executor error code. Examples include `plugin_output` for worker failure, malformed stdout or an output-schema mismatch, and `tool_output_limit` for excess stdout or stderr. |

All three unsuccessful statuses have `output: null` and `outputDigests: []`. `exitCode` is nullable. An output validation failure can retain exit code `0`. Cancellation and timeout report a null exit code.

The v0.4.0 `ExecutionReceipt` carries `receiptId` (a fresh random-derived SHA-256 ID), `invocationId`, `projectId`, `status`, `startedAt`, `finishedAt`, `summary`, `exitCode`, `outputDigests`, and `provenance`. The successful output digest hashes the UTF-8 bytes of `serde_json::Value::to_string()` on the parsed output. For reproducibility, compare `provenance.digest` with the package pin and `outputDigests[0]` with the reserialized output. Provenance also records `sourceKind: "plugin_tool"`, `sourceId: "<plugin_id>/<tool_name>"`, the project ID, `toolVersion` from the manifest, `seed: null`, and `recordedAt` equal to `finishedAt`. [Wire contracts](../../crates/athena-core/src/v040.rs)

## Surface SDK

The host loads `surfaces-contract.js` before `surface-sdk.js`. Packaged HTML also needs the host's `mcp-app-host.js`. `window.AthenaSurfaceSdk` exposes `version` (`1`), `placements`, `scientificSurfaces`, and `mount(container, options)`. The three placements map to the existing Scientific Surfaces views as follows. [Surface SDK implementation](../../athena-backend-handoff/athena-codex-ui/ui/surface-sdk.js)

| SDK placement | Scientific view |
| --- | --- |
| `inline` | `inline_chat` |
| `workspace` | `expanded_workspace` |
| `inspector` | `research_inspector` |

### Mount and manage a surface

Supply `placement`, `surfaceId`, `getProjectId()` and `artifactRef`. The SDK clones the artifact pin at mount. `artifactRef.projectId` must match the active project, `artifactId` must be a valid SDK ID, `version` a positive safe integer, `sha256` 64 lowercase hex digits, and `sizeBytes` (or `bytes` as fallback) a nonnegative safe integer. JavaScript IDs use 1–128 ASCII letters, digits, `.`, `_`, or `-`, start with a letter or digit, and exclude `..`.

For a package, also supply `plugin: { manifest, html }` from the validated snapshot and a trusted `getGrants(projectId, pluginId)` callback that returns the current grants for that installation. Mount requires schema v1, a matching surface ID and placement, `text/html`, at most 256 KiB of HTML, and an active project grant. `data` defaults to `{}`. `store` defaults to `AthenaSurfaceContract.createSurfaceStore()`. `onSelection` receives a structured selection. If the surface uses `artifact.read`, provide `readArtifact(request)` as described below.

`mount` replaces the container's children and returns a frozen handle. Its `ready` property comes from the built-in renderer and is `undefined` for packaged HTML.

| Handle method | Behavior |
| --- | --- |
| `update(data)` | JSON-copies and replaces the last data value. Sends `athena:update` to a connected guest, or dispatches it on the built-in shell. On handshake the guest receives the latest state. |
| `resize(width, height)` | Accepts integer pixel dimensions from 1 to 16384 inclusive. Sets shell width and height, retains them, and sends `athena:resize` with `{ width, height }` to the guest. |
| `selection(fields)` | Validates the fields, attaches the host's artifact and project pin, calls `onSelection` if supplied, and returns a cloned selection. A package needs `selection.send` scoped to this surface. |
| `dispatchEvent(name, data = {})` | Requires an SDK ID as the event name. Dispatches `athena:event` on the shell and sends it to a connected guest with detail `{ name, data }`. |
| `dispose()` | Idempotently removes the handshake listener, closes the port, destroys a built-in renderer if present, and removes the shell. |
| `restore(target = container)` | Requires the original active project. Disposes the old instance and returns a **new handle** with the same artifact pin, store, latest data, and dimensions. A package gets a new iframe and handshake. |

`selection(fields)` accepts only `range` (two ordered finite numbers or `null`), `channels` (up to 128 nonblank strings of at most 128 JS code units each), `slice` (nonnegative safe integer or `null`), and `passage` (nonblank string of at most 8192 code units or `null`). Omitted fields default to `null`, except `channels`, which defaults to `[]`. The host adds `projectId`, `artifactId`, `artifactVersion`, `sha256`, and `sourceKind` (the surface ID). `provenance` carries `projectId`, `sourceKind: "surface"`, `sourceId` (`plugin_id/surfaceId` for a package, just `surfaceId` for a built-in), `digest` (artifact SHA-256), and `toolVersion` (package version or `null`).

### Built-in Scientific Surfaces bridge

Omit `plugin` and supply a scientific `artifactRef` with `viewer` equal to `surfaceId`. The host can construct it with `AthenaSurfaceContract.createArtifactRef(entry, projectId, viewer, signal)` and load the corresponding viewer script. The SDK validates the project, view and embedded blob reference, then mounts the existing renderer with the shared store, pinned artifact, and mapped view. Trusted viewer options such as `invoke` stay in the host.

| `surfaceId` | Host renderer | Ask Bot / rerun selection |
| --- | --- | --- |
| `large_csv` | `AthenaCsvViewer` | Selected rows and columns serialized in `passage` |
| `biomedical_signal` | `AthenaSignalViewer` | Time range in seconds and selected channels |
| `nifti_2d` | `AthenaNiftiViewer` | Slice index and serialized plane context in `passage` |

The adapter routes both `onAskBot` and `onRerun` through `buildStructuredSelectionContext` into the handle's `selection` method. The host receives the same artifact-pinned callback shape for all three viewers. [Scientific Surfaces contract](../../athena-backend-handoff/athena-codex-ui/ui/surfaces-contract.js)

### Untrusted HTML and the v1 message protocol

Each packaged surface runs in an opaque-origin `srcdoc` iframe with `sandbox="allow-scripts"` and `referrerpolicy="no-referrer"`. The host sets the iframe's `csp` attribute and places the matching CSP meta tag before any guest HTML. An offline surface gets the following policy.

```text
default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; navigate-to 'none'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'
```

At mount, the host intersects each surface CSP list with declared origins carrying a matching `network.connect` grant. Admitted `connect_domains` populate `connect-src`. Admitted `resource_domains` extend `style-src` and `img-src` only. External scripts remain blocked. This CSP is fixed for that document's lifetime. The host can dispose and remount to apply a changed network policy. [CSP builder](../../athena-backend-handoff/athena-codex-ui/ui/mcp-app-host.js)

The guest has **zero unrestricted Tauri IPC**. Before writing plugin HTML, the bootstrap stops if it sees `window.__TAURI__`, `window.__TAURI_INTERNALS__`, `window.ipc`, `window.chrome?.webview`, or `window.webkit?.messageHandlers?.ipc`. In a clean guest it exposes only the frozen `window.athenaSurface` API below.

1. The child creates a `MessageChannel` and calls `window.parent.postMessage` with JSON text `{ version: 1, projectId, type: "connect", nonce }`, target `"*"`, and one transferred port. The host accepts a single handshake from that iframe's `contentWindow` with origin `"null"`, one port, the active project, and the per-mount 128-bit nonce. It removes the window listener after binding the port.
2. Subsequent messages travel through the port as JSON **strings** with `{ version: 1, projectId, type, payload }`. The host bounds encoded messages to 64 KiB of UTF-8, including the envelope, checks the envelope keys, and verifies the project and approval. Invalid or stale requests are discarded. The host sends `update` and any retained `resize` on connection. The guest receives host messages as `athena:<type>` window events with `event.detail` set to the payload.
3. `window.athenaSurface.select(fields)` sends `selection`. The host requires the manifest declaration and a current project grant matching `selection.send`, the surface ID, `readOnly: true`, and version `"1"`. The host supplies all identity and provenance fields.
4. `window.athenaSurface.readArtifact(requestId, offset, length)` sends `artifact.read`. The same declaration-and-grant check applies to `artifact.read`. Use a valid SDK ID and safe integers with `offset >= 0`, `1 <= length <= 8192`, and `offset + length <= artifact size`. The host calls its `readArtifact({ projectId, artifactId, version, sha256, offset, length })` with the pinned identity, then rechecks permission before returning bytes. The callback must supply a `Uint8Array` of exactly `length` bytes. Listen for `athena:artifact` with `{ requestId, offset, bytes }` (a number array). For an accepted request that fails during reading, the host can send `athena:error` with `{ requestId, code: "read_failed" }`. The guest API is event-based. Neither method returns the host result directly.

## Local development and preview

**Validate the package.** In a Rust host or test, the directory loader checks the manifest and every referenced file without enabling the plugin. To check a deserialized manifest alone, call `PluginManifest::validate()` after JSON deserialization. The following Rust snippet assumes the working directory is the repository root.

```rust
use athena_tooling::plugins::sdk::PluginPackage;
use std::path::Path;

let package = PluginPackage::from_dir(Path::new("examples/plugins"), "rc-circuit-analyzer")?;
assert_eq!(package.manifest().plugin_id, "rc-circuit-analyzer");
assert!(package.surface_html("results").is_some());
```

**Exercise an example.** Run these from the repository root. The first command runs the repository-owned RC calculation directly on JSON stdin. The Rust suite exercises package validation, grant enforcement, sandboxed execution on Linux, cancellation, and receipts. To run just the distributable-manifest check, append `discovers_and_validates_the_three_distributable_packages` to the Cargo command. [Runtime integration tests](../../crates/athena-tooling/tests/plugin_sdk.rs)

```sh
printf '%s\n' '{"resistance_ohm":1000,"capacitance_f":1e-6}' | python3 -I -B examples/plugins/rc-circuit-analyzer/tool.py
cargo test -p athena-tooling --test plugin_sdk
```

**Preview a surface.** The QA harness mounts all three packaged surfaces with real example output, runs their `athena:update` listeners, selects a row, and checks the selection's artifact pin. The optional Chromium run also exercises browser-enforced CSP and origin isolation. Run the harness from the repository root with Python 3 and a Node version supporting `Promise.withResolvers` (such as Node 22).

```sh
cd athena-backend-handoff/athena-codex-ui/qa
npm ci
node --test plugin-surface-sdk-test.cjs
# Optional browser preview test with Playwright Chromium installed
node plugin-surface-sdk-test.cjs --browser
```

Set `ATHENA_TEST_CHROMIUM` to a Chromium executable path to use an existing browser. For an interactive host preview, load the two host dependencies and the SDK, mount a package with its HTML and example output, and wire `onSelection` to the preview UI. The following host-side snippet assumes `manifest` and `html` come from the loaded RC package, `output` is its successful `analyze` result, `artifactRef` pins that result, and the host has an active project and its issued grants. The iframe receives the initial data automatically after connecting. [Runnable preview harness](../../athena-backend-handoff/athena-codex-ui/qa/plugin-surface-sdk-test.cjs)

```js
const handle = window.AthenaSurfaceSdk.mount(document.querySelector('main'), {
  placement: 'workspace',
  surfaceId: 'results',
  plugin: { manifest, html },
  artifactRef,
  data: output,
  getProjectId: () => activeProjectId,
  getGrants: (projectId, pluginId) => grantsFor(projectId, pluginId),
  onSelection: selected => console.log(selected.range, selected.provenance)
});
handle.resize(800, 400);
```

**Package the reviewed bytes.** Deliver the directory described above. The host can load it individually or discover it under a package root. After editing an installed package, uninstall the old snapshot, load and register the edited directory, enable it, and negotiate fresh grants against its new digest.

## Reference packages

Each example is version `1.0.0` and ships `plugin.json`, `tool.py`, and `surface.html`. Each declares `application/json`, one workspace surface named `results`, `tool.run` for its tool, and `selection.send` for `results`. All three operate offline. Their HTML listens for `athena:update` and calls `window.athenaSurface.select(...)` when the user chooses **Send selection to Agent**.

| Package / tool | Try it | Result and selection |
| --- | --- | --- |
| [`rc-circuit-analyzer`](../../examples/plugins/rc-circuit-analyzer) / `analyze` | `{"resistance_ohm":1000,"capacitance_f":1e-6}`. Optional `frequencies_hz` overrides the default points at 0.1×, 1× and 10× cutoff. | `time_constant_s` is 0.001 and `cutoff_hz` is about 159.155. `points` includes gain, dB, and phase. `verification` gives half-power and cutoff-phase errors. Selecting a point sends `[frequency_hz, frequency_hz]` in `range` and a passage. |
| [`biosignal-stats`](../../examples/plugins/biosignal-stats) / `summarize` | `{"csv":"ECG\n-3\n3\n","noise_rms":1}`. Supply exactly one of `csv` or `channels` (objects with `name` and `samples`). The tool requires at least two finite samples per channel. | Returns `channels` with count, mean, population `std`, RMS, peak-to-peak, noise RMS, and SNR status. The example yields RMS 3 and SNR about 9.542 dB. Without `noise_rms`, the tool estimates noise from first differences. `snr_db` is omitted for zero signal or noise. Selecting a channel sends its name and a sample-count passage. |
| [`csv-experiment-compare`](../../examples/plugins/csv-experiment-compare) / `compare` | `{"baseline_csv":"latency\n10\n","candidate_csv":"latency\n12\n","lower_is_better":["latency"]}`. Both tables must have the same set of unique metric names and contain finite numeric observations. Optional `tolerance_percent` defaults to 0. | Compares column means. Here the delta is 2, `percent_change` is 20, and `regressions` is 1. A metric regresses when its adverse change exceeds `abs(baseline) * tolerance_percent / 100`. A zero baseline omits `percent_change`. Selecting a metric sends its name and a passage containing the delta and classification. |
