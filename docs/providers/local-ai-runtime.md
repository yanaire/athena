# Local AI runtime diagnostics

`ConfiguredProvider::local_runtime(project_id, policy)` creates a project-scoped `LocalRuntimeManager` for the selected provider endpoint. It can inspect an already running server. Launching a server is a separate, permissioned operation.

| Provider selection | Discovery | Inference protocol |
| --- | --- | --- |
| Ollama | `GET /api/tags`, then `POST /api/show` per eligible model | `/api/chat` with NDJSON streaming and `/api/embed` |
| MLX-LM, llama.cpp, LM Studio, local OpenAI-compatible | `GET models` relative to the configured API base, typically `/v1/` | `chat/completions` with SSE streaming and `embeddings`, relative to that base |

Discovery returns model IDs sorted by name. Quantization, context length, parameter size, disk size and family come from server metadata and can be absent. Unrecognized or missing hardware metadata yields `Unknown`. Ollama discovery skips `:cloud` and `-cloud` tags and entries whose show response declares a remote host or model. Probes and benchmarks look up the selected ID in the current catalog before sending inference requests.

The manager begins `Unloaded`. Starting an owned child sets `Loading`. A health check inspects any owned child and reads the catalog. A valid catalog response sets `Ready`, even for an empty catalog. An exited child, connection failure or invalid catalog sets `Unavailable` and supplies an error. Health latency covers the check in fractional milliseconds. Model inference is exercised separately.

## Capability evidence

Never infer a capability from the model name, provider kind or advertised capability list. Each result records the observation time in Unix milliseconds and a note explaining the outcome.

| Capability | What the probe checks |
| --- | --- |
| Streaming | The response has the expected media type, and the protocol decoder receives assistant text and a valid stream ending. |
| Structured JSON | The decoded assistant content matches the complete requested object, `{"probe":17}`, including the absence of extra fields. |
| Tool calling | The assistant requests exactly one built-in `probe_echo` call with `{"n":7}`. The probe returns a fresh value correlated to the call and checks that the assistant repeats it without another call. |
| Embeddings | The embedding for a fixed input contains at least one element and every element is a finite number. |
| Vision | There is no image probe. The status is always `Unverified`. |

A passing probe records `Verified` for that model and endpoint. HTTP 405 and 501 record `Unsupported`. Other HTTP errors, timeouts and malformed responses record `Failed`. Cancellation ends the operation with a `cancelled` error, including while waiting for headers or a stalled body.

## Benchmark measurements

`run_local_benchmark` sends a warm-up chat, times one streamed counting request, attempts three tool round trips and tests cancellation on a separate stream. The caller labels the execution origin `LoopbackTestServer` or `RealLocalRuntime`. The fixture label requires a loopback endpoint. The real-runtime label is caller-supplied and carries no hardware attestation.

| Report field | Measurement and interpretation |
| --- | --- |
| `ttft_ms`, `total_duration_ms` | Monotonic elapsed time from sending the counting request to the first decoded text delta and to stream completion, respectively. Both exclude the warm-up and subsequent probes. |
| `output_tokens`, `tokens_per_second` | Server-reported output tokens and that count divided by total stream duration in seconds, including time to first text. Both are absent when the stream omits usage. |
| `load_time_ms` | Ollama's warm-up `load_duration`, converted from nanoseconds. Absent when the server omits it or the adapter uses Chat Completions. |
| `peak_rss_bytes` | The Athena client process's lifetime high-water RSS from Linux `/proc/self/status`, converted from KiB to bytes. Server memory and GPU memory are outside this measurement. Absent when unavailable. |
| `tool_call_attempts`, `tool_call_success_rate` | Number of attempts and fraction completing the full echo round trip, from 0 to 1. |
| `cancel_latency_ms` | Time from signalling cancellation to the local reader returning `cancelled`. A fully buffered response yields no sample. Server-side generation may stop later. |

The loopback benchmark fixture supplies two output tokens and an Ollama load duration of 3,500,000 ns (3.5 ms). These values exercise usage accounting and unit conversion. Timing a real model requires running the benchmark against the inference server hosting that model.

## Network and process boundaries

The diagnostics client defaults to offline-only loopback HTTP(S). It rewrites `localhost` to `127.0.0.1` and otherwise requires an IP literal. Private IPv4 and IPv6 unique-local addresses require both `allow_remote_lan = true` and `offline_only = false`. Public, link-local and unspecified destinations are rejected. The base URL rejects credentials, query strings, fragments and port zero. Fixed request routes must retain the validated origin. The client disables proxies and redirects, including same-origin redirects, uses a 120-second request timeout and limits ordinary JSON responses to 2 MiB.

These controls govern Athena's outbound requests. An independently operated server controls its own outbound connections. For managed launches the host supplies a trusted executable, and the manager constructs the arguments and binds the server to HTTP loopback. Supported commands are `ollama serve`, `mlx_lm.server` with an existing model directory, and `llama-server` with an existing model file. The latter two require the `/v1/` API base. The manager canonicalizes absolute paths, checks the executable basename and launches it directly. It clears the inherited environment, restores `HOME` when available, sets the Ollama bind address and sets Ollama cloud-disable and Hugging Face offline and telemetry-disable flags. Enforcement of those flags depends on the child runtime.

The trusted host authenticates the issuer and the user's approval before calling `register_grant`. Start and stop each require an exact registered `PermissionGrant` with the corresponding `local_runtime.start` or `local_runtime.stop` capability. Its scope binds the project, backend, normalized base URL, canonical executable and argument vector. The manager checks the issue time, optional expiry and optional scope digest, and consumes a single-use grant after success. Stop operates only on the child owned by this manager. Dropping the manager also attempts to reap that child.

## Hardware verification matrix

| Target | What the report recognizes | Hardware verification |
| --- | --- | --- |
| Apple Silicon MLX | Selection of the MLX server adapter, or server metadata identifying MLX or Metal | `PendingHardware` |
| NVIDIA CUDA | Server metadata reporting `cuda` | `PendingHardware` |
| AMD ROCm | Server metadata reporting `rocm` | `PendingHardware` |

The loopback tests exercise the protocol and report classification. Physical accelerator execution remains unverified for all three targets. Even a successful `RealLocalRuntime` benchmark preserves `PendingHardware` for these cases. Other configurations receive `Unverified`. To document a physical run, record the device, driver or OS version, runtime version, model and quantization alongside the benchmark report and runtime evidence that the device executed inference.
