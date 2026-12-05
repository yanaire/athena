# Native notebook IPC

The native notebook service stores versioned notebooks in the selected desktop project. The renderer sends notebook identities and edition pins. Rust reads the saved source for each execution, writes the resulting edition, and publishes selected outputs through the desktop publication store.

## Command contract

Tauri argument names use camelCase. Every command takes `projectId`. The table lists the remaining arguments. An edition is `{ notebookRef, document }`. Pass the returned `notebookRef` unchanged wherever a command requires a `pin`. It includes `projectId`, `notebookId`, `version`, `sha256`, and nullable `kernelId`. The digest covers the serialized document including its history.

| Command | Additional arguments | Result and behavior |
| --- | --- | --- |
| `native_notebook_create` | Optional `notebookId`, `cells: [{ cellId, kind, source }]` | Creates version 1. Cell kinds are `markdown` and `code`. The host generates a UUID when the ID is omitted. An existing ID returns `notebook_exists`. |
| `native_notebook_open` | `notebookId` | Loads and validates the current edition, including output digests. |
| `native_notebook_list` | — | Returns current notebook pins sorted by notebook ID. |
| `native_notebook_import_ipynb` | Optional `notebookId`, `ipynb` as JSON text | Imports supported nbformat 4 Markdown, code and outputs into an edition. Athena metadata preserves identity and history. Reimporting the identical edition succeeds. A conflicting edition or foreign identity fails. |
| `native_notebook_export_ipynb` | `notebookId` | Returns a nbformat 4.5 JSON object. The bridge downloads it as `<notebookId>.ipynb`. |
| `native_notebook_kernels` | — | Returns discovered interpreter references with `trustBoundary`, `kernelId`, `runtimeKind`, executable path, language and version. Returns an empty list on Windows. |
| `native_notebook_kernel_start` | `notebookId`, `grant: { kernelId, trustBoundary, approveLocalHost, seed }` | Checks the grant, prompts in the native window, resolves a discovered interpreter and starts a worker. Returns the Python version and package versions. The seed is an unsigned 32-bit integer. |
| `native_notebook_execute_cell` | `notebookId`, `cell: { pin, cellId, cellVersion, requestId, timeoutMs? }` | Streams text while executing the pinned code cell. Returns the next edition with execution count, typed outputs, reproducibility data and prior snapshot. The default deadline is 30 seconds. |
| `native_notebook_interrupt` | `notebookId` | Signals the in-flight execution without waiting for the session mutex. A cancelled execution returns `cancelled` and keeps the prior saved edition. |
| `native_notebook_restart` | `notebookId` | Replaces the session worker, resets variables and execution count, and returns its environment. |
| `native_notebook_shutdown` | `notebookId` | Interrupts active work, reaps the worker and removes the session grant. Repeated shutdown succeeds for an existing notebook. |
| `native_notebook_variables` | `notebookId` | Returns live entries with `name`, `type_name`, `shape`, and `summary`. A notebook without a started session returns `kernel_not_started`. |
| `native_notebook_history` | `notebookId`, optional `restore: { pin, version }` | Reads the edition and its history. A restore copies the selected snapshot into a new current version, preserves the previous head and drops the kernel. |
| `native_notebook_publish_artifact` | `notebookId`, `artifact: { pin, cellId, outputIndex, sha256 }` | Reads the zero-based output from the pinned edition, publishes its bytes, then reads them back and verifies their digest. Returns a publication receipt with `project`, `name`, `version`, `media_type`, `size`, `sha256`, `session`, and `run`. |

The `athena-notebook-stream` event targets the `native` webview window. Its payload contains `projectId`, `notebookId`, `cellId`, `requestId`, `stream` and `text`. Stream values are `stdout`, `stderr` and `result`. The bridge subscribes before invoking execution and matches all four identities. It disposes the listener on completion, failure or tab abort. PNGs and split-orientation tables arrive in the returned edition. A stale pin returns `stale_notebook`. Reopening gives the caller the current pin.

## Renderer integration

Load `ui/surface-notebook.js` and `ui/native-notebook.js` in the native window. Connect one adapter per project. Supply the Workspace shell, and optionally the project lifetime's abort signal. By default the adapter reads the active project from the shell and uses the full command names with `window.__TAURI__.core.invoke` and `window.__TAURI__.event.listen`.

```js
const notebooks = window.AthenaNativeNotebook.connect({ projectId, workspace, signal });
const edition = await notebooks.create([{ cellId: 'measure', kind: 'code', source: '6 * 7' }]);
notebooks.openTab(edition);
```

Route `plugin_surface` resources carrying a `notebookRef` to `notebooks.mount(host, context)` and their published `engineering_artifact` resources to `notebooks.mountArtifact(host, context)` in the shell's surface registry. A notebook tab reopens its saved edition on mount. Publication opens a separate Workspace tab identified by the receipt's name, publication version and digest. The registered surface renders the verified edition's text, traceback, PNG, or table.

The adapter also exposes `list()`, `open(notebookId)`, `importIpynb(fileOrText, notebookId?)` and `exportIpynb(notebookId)` for a project explorer. Opening and importing leave kernel startup to the user. The notebook toolbar discovers interpreters, requests a local session, lists variables, shuts down the worker, and imports or exports files. The cell controls run, interrupt, restart, publish outputs, and restore a selected historical version.

On this branch, packaged desktop use still requires command registration, native window permissions, bridge bundling and a desktop entry point. The headless renderer test exercises the real Rust service through its test transport. The production Tauri dispatcher and native approval dialog require separate desktop verification.

## Trust and persistence

**LocalHostPython** uses the wire value `local_host_python`. A start requires `approveLocalHost: true`, an available interpreter ID and native user confirmation. The POSIX worker runs trusted code with the user's filesystem, process and network permissions. It starts with a cleared environment, a temporary home and Matplotlib cache, and the Agg backend. The worker caps cell source at 256 KiB and protocol output at 2 MiB. Linux additionally limits virtual address space to at most 1 GiB. macOS uses the POSIX transport without the Linux address-space limit. Windows supports notebook storage and interchange and advertises zero local interpreters.

**WASI** analysis runs separately through the manifest-verified Wasmtime guest, with staged read-only inputs and a declared output directory. A `wasi_sandbox` grant cannot authorize a host Python worker. Importing a notebook only parses its contents. The notebook's metadata conveys no execution approval. [Scientific notebook runtime](scientific-notebook-runtime.md)

The desktop data root is the absolute `ATHENA_NATIVE_DATA_DIR` override or the application's local data directory for its native identifier.

```text
<data>/athena-core.sqlite
<data>/athena-core.v040/<projectId>/notebooks/book-<notebookId>.json
<data>/athena-core.v040/<projectId>/notebooks/work-<notebookId>/
```

Each JSON file includes the current cells, prior snapshots and output data. The service bounds the file, including history, to 32 MiB. It writes a temporary file in the same directory, flushes and syncs it, then installs it atomically. New notebooks use a no-clobber write. On Unix the service also syncs the parent directory. Kernel-created working files persist in the notebook's working directory. Live namespaces and session approvals reside in memory. Closing the native window shuts down the service's workers.

Published bytes and receipts reside in SQLite's `native_publications` table. Each publication increments the version for its project and name. PNG digests cover decoded bytes, text digests cover UTF-8, and table and error digests cover the runtime's JSON serialization. Project switching retires mounted tabs and suppresses late output. The service checks the selected project when accessing notebooks, emitting stream events, and saving results.

## Live Ubuntu verification

On 2026-12-03 UTC, the native tests ran on Ubuntu 24.04.5 LTS x86_64 with `/usr/bin/python3` 3.12.3 and seed 1729. The worker reported NumPy 1.26.4, SciPy 1.11.4, Matplotlib 3.6.3 and pandas 2.1.4+dfsg.

| Exercise | Observed result |
| --- | --- |
| Native science cell | A fourth-order 40 Hz Butterworth filter processed 1,000 samples. The mean squared error against the clean signal was below 0.01. Rust verified four publication receipts covering stdout, stderr, table JSON and a 24,310-byte Agg PNG. PNG SHA-256 was `31ba1f3bff7990a0517cdf54bcc6058b651af40ddb819f9f0ebee71b232402d1`. |
| Kernel lifecycle and storage | Rust checked crash recovery, interrupt and timeout reaping, bounded output, environment scrubbing, independent concurrent kernels, reopening persisted history and refusal of foreign pins and unapproved grants. |
| Renderer and Workspace | Node.js 22.23.5 received live stream events. The table displayed row `trial A` with mean `2.5`. The notebook and published tab both displayed the same 17,244-byte PNG, SHA-256 `eb41aa6bad9419215fa5042f0e813107b7d7003ed16d2f9f8c0a83ef42bfd3a7`. |

With desktop native resources prepared and the QA dependencies installed, run from the repository root. Set `CARGO_TARGET_DIR` to reuse a prepared desktop target directory.

```sh
cargo fmt --check
rustfmt --edition 2021 --check src-tauri/src/native/notebook.rs
ATHENA_REQUIRE_LIVE_SCIENCE=1 cargo test --manifest-path src-tauri/Cargo.toml --bin athena-desktop native::notebook -- --nocapture
cargo clippy --manifest-path src-tauri/Cargo.toml --bin athena-desktop --tests -- -D warnings
node athena-backend-handoff/athena-codex-ui/qa/notebook-native-ipc-test.cjs
```
