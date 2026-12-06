# Remote compute broker

`ComputeBroker` runs project-scoped commands on local and SSH targets. `SlurmClient` manages batch allocations, and `ChunkedTransferEngine` moves artifacts over the same transport. Each execution receipt records its origin so a caller can distinguish a local process, a fixture, an SSH command, and a scheduler observation.

## Targets and job identity

| `ComputeTarget` kind | Entry point | Execution |
| --- | --- | --- |
| `LocalCpu`, `LocalGpu` | `ComputeBroker::local` | Starts a local process. GPU jobs require a successful `nvidia-smi` probe reporting at least one device. |
| `SshHost`, `RemoteGpuServer` | `ComputeBroker::connect` | Invokes OpenSSH against the configured host. The remote GPU target applies the same device probe. |
| `SlurmCluster` | `ComputeBroker::connect` followed by `SlurmClient::new` | Runs scheduler commands on the SSH endpoint. Login and compute nodes must share the same absolute workspace root and have `/usr/bin/python3`. |

A `JobRef` carries the job ID, project ID, target ID, observed state and optional scheduler job ID. Direct jobs stream stdout and stderr separately, with a 1 MiB limit per stream. Their receipts include the two output digests when the process exits. Slurm job handles bind the scheduler ID and optional cluster name to the broker scope and project. Constructing a Slurm client selects its `ExecutionOrigin`. Evidence of live scheduler activity requires a successful operation on that endpoint. `ComputeBroker::fixture` labels even a successfully executed batch script as fixture evidence.

## Submission and recovery

`sbatch_script` renders a single allocation with a job name, partition, CPUs, memory, wall time and optional GPUs. `SlurmClient::submit` sends the script on stdin to `sbatch --parsable`. The batch wrapper opens the configured project work directory, writes `slurm-<id>.out` and `slurm-<id>.err` there, and executes the workload argv.

Poll the returned handle with `poll_status`. An empty queue result means the job has left view. Use `accounting`, or call `lifecycle` to consult `sacct` automatically when the queue has no row. `cancel` sends `scancel`. A subsequent observation establishes the job's state. Use `fetch_logs` for the two output streams and `retrieve_artifacts` for work-directory-relative files with caller-supplied SHA-256 pins.

The broker dispatches direct jobs, submissions and cancellation requests once. A disconnect during direct execution yields `Interrupted`. An ambiguous submission returns an error and may already have created an allocation. Check scheduler records before submitting again. Discovery, status reads and replay-safe transfer operations permit up to three attempts on a recognized disconnect. Explicit `checkpoint_resume` starts a new allocation after checking for a recoverable terminal state and a regular checkpoint file. The workload interprets `ATHENA_RESUME` and its own checkpoint contents.

## SSH and workspace security

- **Credentials.** Authentication uses an SSH agent or a reference to an external identity file. The broker does not read private key material into receipts or logs. The identity reference is redacted in formatted and serialized configuration, and the SSH argv wrapper redacts its display. Raw OpenSSH arguments can contain the identity path. Workload stdout and stderr go to the caller and can contain whatever the workload prints.
- **Server identity.** Supply a known-hosts file with exact host entries, including the port for a nonstandard port. The broker validates the records with `ssh-keygen`, freezes a private copy, and checks the configured records again before each attempt. OpenSSH uses this copy with `StrictHostKeyChecking=yes`, disables DNS trust and key updates, and ignores global known-hosts and SSH config files. Agent forwarding is disabled.
- **Command boundaries.** Host and user validation rejects option-like values and shell metacharacters. A `--` ends SSH option parsing. Each remote argv element is shell-quoted individually, including embedded single quotes. Validated directive fields and numeric resource values keep Slurm options separate from workload arguments.
- **File boundaries.** Workspace helpers walk directory components from an open descriptor with `O_NOFOLLOW`. Artifact paths must be project-relative and reject `..`, absolute paths and reserved staging names. File operations require singly linked regular files and reject symlinks at the leaf or in parent directories. These checks govern broker file operations. A launched workload executes with the OS permissions of its account.

## Resumable artifact transfer

Start a transfer with its direction, project-relative path and expected whole-file SHA-256. The engine accepts chunk sizes from 1 byte to 256 KiB. Persist the `TransferCheckpoint` supplied to the progress callback after each acknowledged chunk. It records the broker scope, project, path, direction, chunk size, pin, byte offset and prefix digest.

On resume, the engine verifies the local and remote prefixes at the saved offset. Uploads check each chunk digest on the endpoint, then rehash the staged file and atomically replace the destination after the full digest matches. Downloads verify each frame before writing it and rehash the completed local file before returning an integrity-verified receipt. Supply a private read/write staging file for downloads and publish it only after receiving the receipt.

## Verification matrix

The Linux integration suite ran on Ubuntu 24.04.5 LTS (x86-64). Its scheduler executables run on a per-fixture PATH. The test executes the actual submitted script with a simulated allocation ID.

| Area | Verified locally on Ubuntu 24.04.5 | Pending on real infrastructure |
| --- | --- | --- |
| SSH | Host pin validation, rejection after pin removal, option and argument handling, identity-reference redaction, and effective configuration from the system `ssh -G`. | **Pending** — authenticated connection to an HPC login node, live host-key handshake and network interruption during execution. |
| Direct execution | Local process output, receipt digests, output limits, cancellation and reaping. Simulated disconnects exercise bounded discovery retries and single-attempt dispatch. | **Pending** — direct execution and cancellation behavior on a remote lab host. |
| Slurm | Fixture `sbatch`, `squeue`, `sacct` and `scancel` exercise submission, queue transitions, cancellation, accounting, logs and artifact retrieval. Tests distinguish fixture evidence from SSH-backed client configuration. | **Pending** — real Slurm admission, allocation, accounting, cancellation, checkpoint resubmission and shared-filesystem behavior across nodes. |
| Artifact transfer | Binary upload and download resume from serialized checkpoints. Tests reject modified prefixes, corrupt chunks, incorrect file pins, traversal and symlinks into another project. | **Pending** — interrupted SSH transfers, filesystem durability and large artifacts on the cluster filesystem. |
| GPUs | Fixture `nvidia-smi` covers probe success and failure. Generated batch directives include the requested GPU count. | **Pending** — real device discovery, multi-GPU allocation and workload execution on lab nodes. |
