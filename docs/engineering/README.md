# Athena Engineering SDK

The opt-in Rust host exposes one execution path to the CLI and the native Tauri bridge. Projects enable a specific plugin release. The operator separately approves each executable request. SQLite preserves the approved inputs, numerical checks and publication receipts.

## Architecture

```mermaid
flowchart LR
  Bot[Native Bot or operator] --> Registry[Project plugin catalog]
  Registry --> Broker[Rust request validation and approval]
  Broker --> Adapter[Managed Python or local executable]
  Adapter --> Checks[Typed results and numerical checks]
  Checks --> Store[Native journal and SQLite publications]
  Store --> Surfaces[Artifact and Surface descriptors]
```

Athena Core owns the wire types. Tooling owns the first-party manifests, package locks, adapter and process policies. Runtime resolves the exact tool, checks project policy, stages immutable inputs, binds approval to the request and commits its result. Storage reuses the native run lease, publication limits and SHA-256 receipts. The native desktop and CLI share the same runtime authority.

## Manifest and lifecycle

Engineering manifest schema v1 carries a plugin ID and version, digest, publisher, license, platform and architecture constraints, dependencies, installation and discovery policy, supported tools, input and output schemas, permissions, resource limits, Surface descriptors and verification methods. Built-in manifest digests cover the manifest and included executable recipe or worker bytes. Python manifests also cover the bootstrap, common worker code and lockfile. Declarative skills continue to use the existing extension registry.

1. Discover the catalog with `athena-native plugin list --db DB --project PROJECT`.
2. Inspect the manifest for the plugin pin, supported platform, tool schema and installation inputs.
3. Run `plugin install` with `--approve-install` and an approved CPython 3.12 or local executable path. The workspace registers an observed runtime after a dependency import or version probe.
4. Enable the precise plugin digest for the project with `plugin configure --plugin ID --sha256 DIGEST --revision REV --enabled true`. Revision zero represents an untouched policy. The configure request compares and increments the policy revision in one transaction.
5. Submit an invocation using `plugin run --session SESSION --request FILE`. The unapproved call returns the executable, parameters, input editions, timeout and approval identity. Repeat with `--approve-local-process` to run the file as the operator reviewed it.
6. Inspect the outcome with `plugin status --session SESSION`. Its artifacts belong to the exact project, conversation and producing run. Use a new idempotency key for a new experiment.
7. Disable the project policy with the current revision. `plugin remove --confirm-remove` removes the current release's environment or executable registration at workspace scope. Both operations retain the execution and artifact receipts.

A release with a new integrity digest can be prepared in a new slot. Failed preparation leaves installed slots and project pins intact. The running Athena binary includes one active manifest per plugin. Earlier builds can retain their own prepared slots. Exact past results are available from the journal and publication store even when their tool can no longer run in the current build.

## Adapter and plugin development

Register a typed tool in `crates/athena-tooling/src/plugins/catalog.rs`. Declare fixed output names and media types, a closed input schema and a numerical reference or invariant. Add a reviewed worker to the appropriate pack. The coordinator accepts only its compiled tool ID and provides typed parameters and an optional staged publication. It supplies execution identity and the approved input scope independently of the model or renderer.

The adapter returns structured data, bounded artifact bytes, an observed process environment, redacted stdout and stderr hashes, an exit code and benchmark measurements. Rust validates the result contract and computes or checks the verdict using actual observations and stated tolerances. The execution status and all output editions commit atomically. A failed numerical check records the observations with a failed status and withholds successful publications.

An invocation JSON file uses this shape. Obtain the actual three pin values from the installed catalog.

```json
{
  "plugin": { "id": "scientific-python", "version": "1.0.0", "sha256": "<catalog SHA-256>" },
  "toolId": "benchmark",
  "parameters": {},
  "inputs": [],
  "timeoutMs": null,
  "idempotencyKey": "my-first-benchmark"
}
```

For a tool that consumes data, place the exact publication `name`, `version` and `sha256` in `inputs`. The input is project-relative. The host resolves its project from the current conversation. Complete output receipts include a Surface kind and point back to the publication with its SHA-256. The `*-result.json` artifact records the request, verification and associated file receipts for downstream evidence.

### Managed Python

The installation uses an approved native CPython 3.12 interpreter, a private environment specific to the plugin digest, and wheel-only hash-verified installation. Runtime executes the staged interpreter with an explicit package path. Python site startup files are excluded. Installed modules are probed before registration and the worker reports its actual Python and package versions on each run. Environments are prepared on request and reused. To regenerate the standard locks from the corresponding `.in` files, run the uv command in each lockfile header. The PyTorch lock pins the upstream Linux x86_64 CPU wheel URL and its SHA-256.

Linux uses the worker's seccomp policy for sockets, process creation and execution. Linux also applies CPU, file-size and address-space limits. Landlock is applied when the kernel provides the required ABI. macOS uses the system sandbox profile with network and write restrictions and applies CPU and file limits. Process and package permissions apply to trusted bundled code. The environment layout and isolated working directory provide dependency and staging boundaries. The separate WASI path remains the sandbox for admitted user scripts.

### Permission model

- Activation is project-scoped and requires the installed release pin. Activation grants discovery only.
- Approval binds the project, conversation, run, actor, pinned tool, parameters, input receipts, executable environment, project policy revision and timeout. The backend supplies authority for the scope.
- Bash, arbitrary Python source, user netlists and external executable manifests are outside the executable SDK entry points. Local tool arguments are constructed by Rust from fixed recipes. KiCad accepts a pinned single-file board or schematic through its named CLI actions.
- A new revision or a changed request invalidates a prior approval. Repeating an idempotency key in the same conversation returns the exact preserved result when the intended request matches. Conflicting inputs return an error.
- Workers receive cleared environment variables, a private directory and bounded inputs and streams. Only the approved installer receives network transport settings. Records persist digests of process streams instead of raw logs.
- Two filesystem leases bound concurrent engineering runs even across CLI and desktop processes sharing a workspace. Host cancellation terminates the process group. A stale native run lease is recovered as interrupted without automatically rerunning a tool.

The local executable adapter runs a registered binary under a cleared environment, fixed arguments and process-group management. Linux applies `prlimit` for those binaries. Its guarantees differ from the Python worker's seccomp policy. See the platform matrix for actual acceptance scope.

See the [native interface](interop.md), [support matrix](support.md) and [acceptance report](acceptance.md).
