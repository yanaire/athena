# Native engineering platform acceptance

The Astra B2 checks passed on Linux x86_64. The isolation suite passed 6/6 on the combined run and on five consecutive reruns. The cross-platform suite passed 8/8 on this host. All three UI contract tests passed, as did formatting, strict Clippy and the C# 5 compile.

| Target | Evidence from this run | Native acceptance still needed |
| --- | --- | --- |
| Linux x86_64 | Real launcher, workspace write boundary, environment scrubbing, descendant termination, bounded streams, policy pins and SDK discovery | Other architectures need their own runs. |
| macOS | The matrix reports the Seatbelt and process-group requirements. | Run both Rust targets on macOS, including the Seatbelt workspace check. |
| Windows | Roslyn compiled the helper with C# 5 and warnings as errors using the .NET 8 reference pack. | Compile with the shipping framework references and exercise the packaged helper on Windows. Verify restricted-token and AppContainer launch, workspace access and Job Object cleanup. |

## Reproduce the Linux run

Run from the repository root with the locked Rust dependencies, Bubblewrap with usable user and PID namespaces, and `/usr/bin/python3` for the grandchild fixture. The Node test uses the UI QA package’s `linkedom` dependency. The commands below use the original runner’s SDK, compiler reference list and shared QA dependency directory.

```sh
dotnet /usr/lib/dotnet/sdk/8.0.134/Roslyn/bincore/csc.dll -nologo -unsafe -langversion:5 -warnaserror+ -out:/tmp/b2-helper.exe @/tmp/athena-b2-csharp.rsp native/windows-engineering-sandbox.cs

cargo fmt -p athena-tooling -- --check
export CARGO_TARGET_DIR=/tmp/athena-b2-target CARGO_BUILD_JOBS=1
cargo clippy --locked -p athena-tooling --all-targets --no-deps -- -D warnings
cargo test --locked -p athena-tooling --test engineering_isolation_negative --test engineering_cross_platform

NODE_PATH=/home/antigravity/worktrees/athena-integration-v030/athena-backend-handoff/athena-codex-ui/qa/node_modules \
  node athena-backend-handoff/athena-codex-ui/qa/native-engineering-platform-test.cjs
python3 athena-backend-handoff/athena-codex-ui/build.py --check-native
```

On a fresh runner, generate the response file with one `-reference:<absolute DLL path>` line per assembly in the installed `Microsoft.NETCore.App.Ref/8.0.34/ref/net8.0` directory. Installing the locked dependencies in the UI’s `qa` directory with `npm ci` lets Node resolve them locally.

The previous grandchild test log recorded an OS permission error during setup, before the launch deadline. The current witness uses a workspace file. The grandchild takes an exclusive lock, prints a marker, closes its output descriptors and sleeps for 60 seconds. The test requires the marker, a timed-out receipt with complete streams, prompt launcher return and successful reacquisition of the lock within one second of return. This also checks descendants that release their pipes while still alive.

## Desktop status and receipts

Open **Engineering workspace** and select **Engineering SDK · Registered plugins & tools**. The dialog requests `native_engineering_status` with `platformDetails: true` for the selected project and session. Each tool row shows the host probe’s diagnostic. Each execution row preserves the exact stored status and error code.

| Badges | Source |
| --- | --- |
| Installed, Verified | The host’s live discovery probe succeeded for that tool. |
| Not installed, Unsupported | The host reported a missing installation or an unsupported tool, launcher or dependency. A failed probe can mark a catalog entry Unsupported even when the project has enabled it. |
| Permission required | The host reported a per-run approval requirement. |
| Running, Completed, Failed, Cancelled | The persisted execution state. Failed includes interrupted and timed-out executions, whose specific status remains visible. |

Expand **Execution receipt** to inspect the recorded program, tool ID, platform, isolation level and verification, policy hash, exit code, timing, cancellation, stream byte counts, digests and completeness. Older executions can lack a receipt. A history-only host can still show those executions. A failed status request displays its diagnostic. The DOM tests use IPC fixtures to check these presentations. Runtime isolation evidence comes from the native tests on each host.
