# Native and Pi engine benchmarks

Run this benchmark from the repository root with Python 3, Node 24 and the release native binary.

```sh
npm ci
cargo build --release -p athena-cli
python3 scripts/bench-native-engine.py --runs 5 > /tmp/athena-benchmark.json
```

Use `--legacy-root /path/to/legacy-checkout` to compare a selected revision that has its locked npm dependencies installed. Use `--native /path/to/athena-native` when Cargo builds outside the default directory. `--engine legacy` and `--engine native` support independent smoke runs. For a comparison, retain the output from a single both-engine invocation along with the Git SHAs, build profile and hardware. Build and installation are outside the measurement.

Each sample launches a fresh process and opens a new private session directory. Both clients send the same user text, execute zero tools, receive the same streamed answer from a loopback fixture with a 25 ms delay, and must reproduce the answer from disk in a second process. A restore issuing a model request fails the benchmark. The harness alternates order across trials and returns each individual sample. The OS file cache may be warm.

The Pi client calls the existing `runtime/pi.ts` session adapter with the same subscription and session reopening methods used by the legacy engine. It uses OpenAI-compatible SSE and Pi JSONL. The native client uses Ollama NDJSON, capability negotiation and the SQLite event store. Pi's default read tool is advertised and the native CLI disables tools for this text-only workload. The report counts the advertised tools. Default system instructions also differ. These results measure process and protocol behavior for one simple turn. They cannot establish relative model quality, complete desktop startup time or a production speedup.

| JSON measurement | Boundaries |
| --- | --- |
| `process_to_model_request_ms` | Before process creation through receipt and parsing of the model request in the fixture. Includes process startup, session initialization, provider negotiation and serialization. |
| `fixture_service_ms` | Request at the fixture through response preparation immediately before sending. Includes the synthetic delay. |
| `fixture_send_to_first_text_ms` | Start of fixture response delivery through the first content event observed on subprocess stdout. Includes local transport, parsing, any persistence and stdout. |
| `process_to_first_text_ms`, `turn_process_ms` | Before process creation through first content and process exit respectively. The timing uses the same monotonic clock. |
| `turn_process_peak_rss_bytes` | Operating-system high-water RSS returned by wait4 for the launched process, converted to bytes on Linux and macOS. Unavailable platforms return null. |
| `restore_process_ms` | Cold process launch through reconstruction and validation of the stored answer and process exit. Pi reopens its session and reads messages. The native CLI replays the persisted events including the terminal record. |

`unmeasured` lists fields without comparable observations. A steady-state idle RSS comparison needs a resident native host with an explicit readiness barrier. Tool overhead needs an identical tool and input on both paths. Concurrent-agent throughput needs a shared scheduler and workload. Installer size needs matched release packages for the same OS and architecture. Real provider latency needs a separate controlled run using the same live endpoint, model and account conditions.

## Linux baseline run

Three alternating samples per engine completed on Linux x86_64 with Node 24.22.3, Athena main `de1b590` for Pi and the release-profile native CLI. Each result includes one successful turn and a validated restart under the loopback fixture. The table shows per-metric medians on this shared development host.

| Metric | Native CLI | Pi session adapter |
| --- | ---: | ---: |
| Launch to model request | 9.5 ms | 1,192.3 ms |
| Fixture service | 25.1 ms | 25.2 ms |
| Fixture send to first text | 1.8 ms | 11.3 ms |
| Launch to first text | 36.6 ms | 1,229.1 ms |
| Launch to turn process exit | 38.7 ms | 1,249.5 ms |
| Cold restore through exit | 2.0 ms | 918.3 ms |
| Process lifetime peak RSS | 15.0 MiB | 168.1 MiB |

The kernel's process-lifetime RSS can include the Python launcher's footprint before exec. In particular, the identical native high-water value in all three runs limits the resolution of that measurement for the smaller executable. Sample counts here support a smoke baseline. Re-run on the target platform and timing conditions for release comparisons.

## Concurrent cold sessions

Pass `--parallel 4` to run four independent CLI sessions together with a separate loopback listener and private store per session. A barrier releases all four fresh processes. Makespan runs from the earliest launch to the last turn exit. Every session verifies its replay after all turn processes finish. The reported throughput measures independent single-turn sessions and excludes replay. The Team coordinator, shared model hardware and a long-running server have different contention patterns.
