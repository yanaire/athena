# Native compute in the desktop workspace

`AthenaNativeCompute.mount` adds target registration and SSH key approval to Settings, target selection and discovery to Devices, and sampling jobs to the Execution Panel. Mount it with the active Workspace project, its abort signal, and the native invoke function. Switching projects aborts pending UI updates, removes the old controls and stops polling. The last job ID is saved under a project-specific key.

The native handlers and renderer are present on this branch. Packaged desktop activation still requires the command table, managed `ComputeService`, permissions, and UI bundle/mount wiring owned by Wave 8.

## IPC commands

Every request includes the selected `projectId`. The table lists the additional JavaScript arguments. Target, job and download responses carry the owning project. Native errors include a machine-readable `code` and a user-facing `message`.

| Command | Additional arguments | Result and behavior |
| --- | --- | --- |
| `native_compute_register_target` | `registration: { targetId, kind, fixture, endpoint }` | Persists a unique target within the project. Returns its registration, origin, connection state and optional fingerprint. |
| `native_compute_list_targets` | None | Returns the project's targets sorted by target ID. |
| `native_compute_approve_host_key` | `targetId, knownHosts, fingerprint` | Validates a single exact OpenSSH host record and compares the operator-confirmed `SHA256:…` fingerprint with `ssh-keygen` output. Success persists the record and returns a `Pinned` target. A fingerprint mismatch leaves the previous approval in effect. |
| `native_compute_discover_environment` | `targetId` | Returns the target, platform, architecture, GPU device names and scheduler-tool availability. Remote discovery requires approval and probes over SSH with agent authentication. The probe has a 20-second deadline. |
| `native_compute_submit_job` | `request: { targetId, jobId, samples, intervalMs }` | Reserves a unique job ID and returns a `Running` job. The host supplies the clock-sampling program. It accepts 1–100,000 samples, intervals of 0–1,000 ms and a product of at most 120,000 ms. At most eight jobs can be active per service. |
| `native_compute_job_status` | `jobId` | Returns the durable job record with its target, origin and state. A completed job includes `resultSha256` and `resultBytes`. |
| `native_compute_job_logs` | `jobId` | Returns the job and separate `stdout` and `stderr` strings, capped at 64 KiB each. Sample counts in stdout provide progress. |
| `native_compute_cancel_job` | `jobId` | Signals the active worker, waits up to five seconds for termination and returns the observed job. A timeout returns `compute_cancel_unconfirmed`. |
| `native_compute_reconnect` | `jobId` | Reads the existing reservation. If the record says `Running` and the service has lost its worker, recovery records `Interrupted`. Repeated submission of a reserved ID returns `compute_duplicate_job`. |
| `native_compute_download_result` | `jobId, sha256, approvedBytes` | Advances a durable checkpoint by up to 64 KiB. Returns `{ projectId, jobId, offset, receipt }`. The receipt is null until the completed CSV passes verification and is published. |

### Targets and execution evidence

| Registration | Execution Panel / Devices evidence |
| --- | --- |
| `LocalCpu` or `LocalGpu`, no endpoint | Direct local process. The GPU path requires an accessible NVIDIA device. |
| `SlurmCluster`, `fixture: true`, no endpoint | **Simulated Slurm fixture**. The host executes the rendered batch wrapper locally with a simulated allocation ID and produces a real CSV. |
| `RemoteSsh` or `SlurmCluster`, `fixture: false`, with an endpoint | **Real SSH · execution pending** or **Real Slurm cluster · execution pending**. The endpoint specifies `host`, `user`, `port` and an absolute POSIX `remoteRoot`. Registration starts at `ApprovalRequired`. Unapproved discovery and submission return `compute_pin_required`. Submission after approval returns `compute_pending`. |

For a nonstandard port, the reviewed host record must name `[host]:port`. Confirm the fingerprint with the cluster operator before approval. A successful discovery can establish that SSH works and scheduler tools are present. HPC acceptance still requires an authenticated live allocation, scheduler status and accounting, cancellation, and artifact retrieval on the cluster filesystem. The product's approval, discovery and execution adapters require Unix.

### Phase 7 P2 frozen SSH pin

`SshHostConfig::ssh_argv()` returns a `PinnedSshCommand` that owns both the argv and the private temporary known-hosts file containing the validated records. Its `UserKnownHostsFile` option points to that copy. Callers borrow `command.argv()` and retain the command until OpenSSH exits. Replacing or deleting the original file after argv construction leaves the reviewed bytes available for OpenSSH's later file open. Dropping the guard removes the temporary copy. The transport also checks its configured records against its frozen records before each attempt. [Broker and SSH details](remote-compute-broker.md)

### Download and open in Workspace

Pass the digest and byte count from a completed job. The approved limit must cover the result and fit within the 8 MiB publication cap. Each call validates the source and staging prefixes against the saved offset and SHA-256. The final call rehashes the staged bytes and publishes a project-owned CSV edition. Repeating that call after a lost reply returns the same edition.

The renderer checks the response project, job ID, advancing offset and final receipt, including its size and SHA-256. **Open result in Workspace** passes the receipt and its pinned project, name, version and digest to `onOpenSurfaceTab`. Workspace reads that exact edition.

## Verification

Verified on Ubuntu 24.04.5 LTS, x86-64, using `CARGO_TARGET_DIR=/tmp/athena-m2-d2`.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo fmt` and `cargo fmt --check` | Passed | Root workspace. The separately packaged desktop compute source also passed its rustfmt check. |
| `cargo test -p athena-tooling --test remote_compute_broker` | 23 passed | Includes frozen-pin lifetime, effective OpenSSH configuration, Slurm fixture lifecycle, disconnect handling and chunk integrity. |
| `cargo test --manifest-path src-tauri/Cargo.toml --bin athena-desktop native::compute -- --nocapture` | 4 passed | Exercises native target validation, SSH approval and rejection, local cancellation, fixture execution, durable reconnect, project isolation, corrupt staging rejection and publication readback. |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --bin athena-desktop --tests -- -D warnings` | Passed | Cargo separately reports two existing manifest warnings for pinned build dependencies `tauri-codegen` and `tauri-plugin`. |
| `NODE_PATH=/tmp/athena-workspace-qa.h8p43o/node_modules node athena-backend-handoff/athena-codex-ui/qa/remote-compute-product-test.cjs` | 4 passed | LinkeDOM runs the compute controls and Workspace renderer with scripted IPC responses. Cases cover both badges, operator approval, polling, cancellation and reconnect, a bad receipt, opening the pinned edition, and a late response during a project switch. |

macOS, Windows, packaged desktop routing and live HPC execution remain unverified in this pass.
