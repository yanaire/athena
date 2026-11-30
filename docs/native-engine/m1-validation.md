# Running and verifying the M1 native engine

Build the headless executable with Rust 1.99.1 or newer. On Windows x64, prepare the existing ACL helper with `node scripts/prepare-windows-storage.mjs` and place `runtime/windows-private-storage.exe` and its matching `.config` alongside the built binary. The helper is a build/packaging dependency. The CLI runs without Pi or a Node process.

```sh
cargo build --workspace --release --locked
target/release/athena-native models
target/release/athena-native capabilities --model qwen3:0.6b
printf '%s\n' 'Use descriptive_stats for [2, 3, 10] and report the mean.' |
  target/release/athena-native run --db ./native-data/session.db \
    --session example --model qwen3:0.6b --timeout-seconds 240
target/release/athena-native replay --db ./native-data/session.db --session example --after 0
target/release/athena-native schema
```

Select a locally installed model from `models`. Tool runs require the model to advertise both completion and tools. For text-only sessions use `--no-tools`. The default base URL is the local Ollama HTTP origin at port 11434. Use the global `--endpoint` option for another loopback port. Trusted local database paths may use an existing private directory or one new child directory. Model output and user text are part of the local journal; for sensitive prompts prefer stdin to shell arguments.

## Explicit Chat Completions provider

```sh
target/release/athena-native --provider openai-compatible \
  --endpoint http://127.0.0.1:1234/v1 models
target/release/athena-native --provider openai-compatible \
  --endpoint http://127.0.0.1:1234/v1 run --db ./native-data/session.db \
  --session compatible --model MODEL_ID --no-tools
```

Use the exact API base and an ID from the server or service configuration. Use both `--api-key-env VAR` and `--api-key-origin HTTPS_ORIGIN` for bearer authorization. A loopback fixture verifies model discovery, text emitted before the terminal event, fragmented function calls, the correlated result sent back in a second request, usage, cancellation, timeout, and replay of the projected public text.

The named hosted selections `openai-chat-completions`, `openrouter`, `deepseek`, `xai` and `groq` bind credentials to official HTTPS origins. For example, `--provider openrouter --api-key-env OPENROUTER_API_KEY models` lists live service IDs when the named key is available. To discover a locally running LM Studio server, use `--provider lm-studio --endpoint http://127.0.0.1:1234/v1 models`. The `llama-cpp` and `mlx-lm` selections take their own explicit loopback API bases. Loopback fixtures verify the hosted request shapes and a full generic and named-local CLI tool exchange through journal replay. [Provider compatibility](provider-matrix.md)

The native CLI also supports direct Claude Messages and Gemini Developer API connections. Keys go to each adapter's fixed official HTTPS endpoint. The CLI selects a provider key only when named.

```sh
target/release/athena-native --provider anthropic --api-key-env ANTHROPIC_API_KEY models
target/release/athena-native --provider gemini --api-key-env GEMINI_API_KEY models
```

Loopback fixtures exercise both hosted wire formats and tool-result continuations. The 43 legacy provider IDs and the extent of account and model verification are tracked in the compatibility matrix. [Provider compatibility](provider-matrix.md)

## Live vertical slice

Linux x86-64, CPU inference, Ollama 0.12.3 and Qwen3-0.6B Q4_K_M. The locally imported model was named `athena-qwen-toolcheck:latest`. Its 396,705,472-byte GGUF had SHA-256 `ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a`. The per-model configuration used the Ollama Qwen3 tool template, temperature 0 and an active context of 2,048 tokens. The model's architectural maximum reported by `show` was 40,960. [GGUF distribution](https://github.com/wuliao00/PriceLens/releases/tag/model-qwen3-0.6b-q4km-v1) · [Ollama Qwen3 template reference](https://github.com/ollama/ollama/blob/v0.12.3/thinking/template_test.go)

The release binary received the prompt “Use the descriptive_stats tool for the values [2, 3, 10]. Once you receive its result, answer with the mean from the result. /no_think”. It connected to the local model, completed two inference requests, committed a final answer and exited successfully.

| Observed stage | Receipt |
| --- | --- |
| First model turn | Model selected `descriptive_stats`, 229 input tokens and 33 output tokens. |
| Rust tool | Count 3, minimum 2.0, maximum 10.0, mean 5.0. |
| Second turn | The model received the assistant call and tool result. It ended with “The mean is 5.0.” Ollama reported 270 input and 121 output tokens. |
| Restart | A separate CLI invocation replayed all 131 committed events in sequence. Live and replay NDJSON were byte-identical, SHA-256 `d5d08c50105b6041d0cd8b2a6e177e152b55caef59466b2bdfbccafce873aa4d` for this run. Fresh runs allocate new IDs and can yield different text and digests. |

The historical Ollama run above predates public-text projection. New native runs discard inline thinking markup across arbitrary provider text boundaries before persisting either deltas or assistant messages. Separate provider reasoning fields are ignored. The native projection recognizes case-insensitive `think`, `thinking`, `reasoning`, and `analysis` tags, including incomplete tag prefixes at turn end. Existing CLI journals preserve their original recorded payloads.

The native Ollama path covers model discovery, per-model capabilities, streamed text, calls, result correlation, usage, cancellation, timeout and limited pre-stream retry. Context and cumulative model output have byte limits. The optional token cutoff uses actual counts at the end of a model turn and can be exceeded within an in-flight request. The Ollama adapter requests disabled automatic truncation and context shifting. Older Ollama versions can ignore these options. Provider-specific OAuth, multimodal input, structured output, adjustable reasoning, semantic context compression, per-project tool grants, steering and cost reservation remain open.

## Reproduced checks

| Check | Result in the development environment |
| --- | --- |
| `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `cargo build --workspace --release --locked` | Passed with Rust 1.99.1 on Linux x86-64. 26 tests passed. The full native suite requires no inference server. |
| Provider contract tests | 3 stream parser tests and 5 local HTTP tests, including split UTF-8, incomplete/error frames, rate limit/retry, tool capability negotiation, returned tool IDs, loopback restriction and sanitized failures. |
| Runtime, storage and CLI | 18 tests, including checkpoint rollback on write failure, concurrent session ownership, abrupt child process exit, replay during another writer, unknown or disabled tools, finite-number bounds, cancellation under stdout backpressure, and multiprocess CLI history. |
| Windows cross-build on Linux | All workspace libraries, CLI and 10 test executables linked for x86_64-pc-windows-gnullvm. Cross-target Clippy passed. Windows execution and ACL checks were subsequently exercised on the Windows Server 2022 runner listed below. |
| macOS/Windows/Linux native CI | All three native jobs passed for implementation commit `c9a0786`, including strict Clippy, provider, security/storage and CLI tests, and release builds. The Windows job also staged the ACL helper for test and release executables. [Ubuntu](https://github.com/yanaire/athena/actions/runs/46364333499/job/141666406975) · [macOS](https://github.com/yanaire/athena/actions/runs/46364333499/job/141666407137) · [Windows](https://github.com/yanaire/athena/actions/runs/46364333499/job/141666406993) |
| Existing desktop and WASI | Main Linux host 343 passed, four Windows-specific skips. WASI guest preparation and execution succeeded. M0 CI also built and exercised the installed macOS arm64 DMG and Windows x64 package. Browser E2E used a controlled provider. [M0 CI](https://github.com/yanaire/athena/actions/runs/46362730121) · [Baseline details](legacy-feature-inventory.md) |

## Outstanding acceptance

The recorded M1 live run used Ollama. The 43 registered Pi providers, credential migration and the 1,698-entry static catalog are tracked for parity. The CLI reads an API bearer credential for the explicitly selected endpoint only when instructed. Native tool ecosystem, persistent bots, researcher/reviewer independence, paper discovery, scheduling and legacy-data import have separate release gates. The supplied study brief contained no EMG samples.

The fixture benchmark and measurement boundaries are documented separately. [Benchmark results](benchmarks.md) · [Architecture](architecture.md) · [Frontend contract](frontend-contract.md) · [Implementation milestones](migration-plan.md)
