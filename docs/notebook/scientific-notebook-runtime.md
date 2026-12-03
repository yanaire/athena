# Scientific notebook runtime

## Execution and trust

Choose the execution path according to who supplied the code and what it may access.

| Path | Execution authority | Lifetime and data access |
| --- | --- | --- |
| WASI analysis | `run_analysis` in `crates/athena-tooling/src/analysis.rs` verifies the pinned helper and guest runtime against the installation manifest. | Each job receives a staged script and declared inputs in a read-only workspace. The Wasmtime guest writes to a separate output directory. The host accepts one declared output and hashes its bytes. |
| Local Python | `PythonKernelSession::start` accepts a `KernelRef` with `KernelRuntimeKind::LocalPython`, language `python`, and an absolute interpreter path. Use this path for trusted code. | A persistent POSIX process starts in the project directory. Cells can import native packages, open files, start processes and use the network with the host account's permissions. |
| Jupyter | `KernelRuntimeKind::Jupyter` identifies a kernel whose operator controls its execution environment. A local Jupyter kernel shares the host-code trust boundary. | This module provides Jupyter file interchange. Its live execution transport implements `LocalPython` only. |

The local worker starts with a cleared environment, a temporary home and Matplotlib cache, the Agg backend, and one BLAS/OpenMP thread. Rust bounds source to 256 KiB, protocol output to 2 MiB per execution and the caller's deadline to one hour. On Linux the worker caps its virtual address space at 1 GiB or the inherited hard limit, whichever is lower. These controls bound resource use. Filesystem and network access still follow host permissions.

## From cell to saved notebook

1. **Open a document.** `NotebookDocument` holds schema version 1, project and notebook IDs, the current version and prior snapshots. Each Markdown or Code cell has a stable ID and source revision. Code cells also carry their execution count, typed outputs and project-scoped artifact references.
2. **Run a cell.** The blocking `PythonKernelSession` sends source to `python_worker.py` over newline-delimited JSON. The worker keeps variables between cells, captures stdout and stderr, evaluates the final expression, and returns text, errors, DataFrame split tables or Agg PNGs. `inspect_variables` reads names, types, shapes and summaries from the live namespace. Restart replaces the worker. An in-flight cancellation or deadline interrupts the process group, then kills the group and reaps the worker. The next execution starts a fresh namespace.
3. **Record a version.** Recording a completed execution snapshots the previous version, increments the document version and replaces the executed cell's output references. Applying a code patch checks the expected cell revision, snapshots the document, increments the cell revision and clears its previous results. The document's `NotebookRef` pins its project, ID, current version and the SHA-256 of the serialized document including history.
4. **Render and interact.** The host mounts `surface-notebook.js` with a document, a notebook reference and a kernel bridge. The surface streams text, renders PNGs and tables, and runs code cells in document order for Run All. It lets users preview and apply patches or select cells in read-only history. Selection identifies the notebook version, cell ID and cell revision. Closing the tab or switching projects aborts the tab's signal and discards late results.

### Jupyter file interchange

`to_ipynb` writes nbformat 4.5 Markdown and Code cells with standard stream, execute-result, error and display-data outputs. Tables use `application/json` and figures use `image/png`. Notebook-level `metadata.athena` carries identity, version, dataset references, reproducibility and history. Per-cell Athena metadata carries the source revision and artifact references.

`from_ipynb` reads this supported subset of v4, accepts multiline fields as strings or line arrays, and assigns IDs of the form `cell-0` when absent. Ordinary notebooks take their project and notebook IDs from the caller. Athena exports must match the requested identity and schema. Import populates the document without starting a kernel. A round-trip preserves Athena's saved state, while live variables require re-execution.

## Reproducibility contract

| Field in `reproducibility` | What the runtime records |
| --- | --- |
| `python_version`, `package_versions` | Interpreter version and installed distribution versions discovered for NumPy, SciPy, Matplotlib, pandas, scikit-learn and SymPy. Package keys use distribution names. |
| `seed` | Unsigned 32-bit session seed used for `PYTHONHASHSEED`, Python's `random` and NumPy's legacy global generator at worker startup. Cells using independent generators must seed them explicitly for replay. |
| `dataset_digest` | For one declared dataset, its pinned SHA-256. For zero or multiple datasets, SHA-256 of the compact UTF-8 JSON array of their digest strings in reference order, including `[]` for zero. This identifies the declared inputs. Host file reads are outside this record. |
| `cell_execution_order` | An ordered entry per recorded execution with cell ID, cell revision, kernel execution count, dataset digest and ordered output digests. Recording count 1 starts a new sequence. Older sequences remain in document history. |
| `output_artifact_digests` | Output SHA-256 values in emission order, accumulated across the recorded sequence. Each executed cell also carries artifact references with project, output ID, document version, byte length, digest, media type and integrity verification level. |

Text hashes cover UTF-8 bytes. Table hashes cover compact UTF-8 JSON with fields `columns`, `index`, `data` in that order. Error hashes cover the JSON array `[name,message,traceback]`. PNG hashes cover decoded image bytes. To replay, use the recorded interpreter, packages, dataset versions and seed, then execute the recorded cell revisions in order and compare the output digests.

## Live verification

On 2026-12-03 UTC, all seven Rust integration tests executed on Ubuntu 24.04.5 LTS (x86_64) using `/usr/bin/python3` 3.12.3 and seed 1729. The worker reported NumPy 1.26.4, SciPy 1.11.4, Matplotlib 3.6.3, pandas 2.1.4+dfsg, scikit-learn 1.4.1.post1 and SymPy 1.12.

| Scenario | Observed result |
| --- | --- |
| NumPy linear algebra | Eigenvalues `[2.0, 4.0]`. Linear solve returned `[1.0, 2.0000000000000004]`. |
| SciPy filtering | A fourth-order 45 Hz Butterworth filter applied with `filtfilt` raised signal-to-noise ratio from 2.933024 to 26.585130 dB. |
| Matplotlib artifact | Decoded 640 × 480 PNG, 24,823 bytes. SHA-256 `abb78fc74a63db1d70664fce9aef5d2aa5f52f57002cbc1224e2c1e43eb8ec3b`. The plotted document survived export and import. |
| pandas table | Grouped mean and sum preserved the two-level column labels. Rows were `A → [3.0, 6]` and `B → [7.0, 7]`. |
| Restart | After two executions, restart reaped the old process. The first cell in the new process returned `False` for membership of `x` in globals and had execution count 1. |
| Cancellation and timeout | UI-style interrupt and token cancellation returned `cancelled`. A 100 ms deadline returned `tool_timeout`. Oversized output returned `tool_output_limit`, a 2 GiB allocation raised `MemoryError`, and the worker PID disappeared on drop. |
| Replay, inspection and interchange | Inspection returned `x` as an `ndarray` of shape `[16]`. After restart, the seeded FFT produced identical output. SHA-256 of the textual hex result was `7ff698b0cc9558736a4ea7c0b2a43bccda5e179735a7f9ce7c5dc91bfdead2ef`. The single CSV pin had digest `34531b8c471cebac298a6a83bf23ee465330369872847e02a3c8702524fc809a`. Athena v4 export/import retained two prior snapshots and rejected a foreign project ID. A plain v4.2 notebook also imported. |

All four notebook UI QA tests passed with Node.js 22.23.5. The first used the real Python worker for streamed output, PNG and table rendering, and Run All. A bridge callback verified the UI's restart request. The other three exercised patch preview/apply and history selection, interrupt during Run All, and project switching with a pending execution.

From the workspace root, install the locked QA dependencies and run the checks with both Rust toolchains available.

```sh
npm ci --prefix athena-backend-handoff/athena-codex-ui/qa --ignore-scripts
export CARGO_TARGET_DIR=/tmp/athena-v040-e
cargo fmt
cargo fmt --check
cargo test -p athena-tooling --test scientific_notebook -- --nocapture
cargo clippy -p athena-tooling --all-targets -- -D warnings
rustup run 1.99.1 cargo clippy -p athena-tooling --all-targets -- -D warnings
node athena-backend-handoff/athena-codex-ui/qa/scientific-notebook-test.cjs
```
