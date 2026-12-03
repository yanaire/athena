# Local AI Product Integration (v0.4.0 M2)

This document describes how Athena's Local AI Runtime (`athena-providers::local_runtime`) is connected to Athena Desktop's Native IPC (`src-tauri/src/native/local_ai.rs`) and Settings > Models UI (`athena-backend-handoff/athena-codex-ui/ui/native-local-ai.js`).

## Architecture & Security Boundaries

- **Project-Scoped Native IPC**: Every `native_local_ai_*` command verifies the caller's active project via `require_selected_project(&store, &project_id)` before probing, selecting models, benchmarking, or reading persisted records.
- **Provider Profile Pinning**: Models and diagnostics are bound to the resolved provider profile (`Scope { project_id, profile_id }`) and a hashed `binding` token (`ModelPin { binding, model }`) so stale requests after profile or project changes fail closed with `provider_profile_changed`.
- **Private Storage Layout**: Persisted capability probes and benchmark records are stored atomically (temp-file + `sync_all` + persist) under `DesktopStore::v040_project_dir(&project_id, "local_ai")` with hashed filenames (preventing path traversal for `org/model` names), bounded reads (`MAX_RECORD = 16 MiB`), and symlink rejection. Zero changes are made to `PRAGMA user_version = 1`.
- **Honest Verification & Hardware Reporting**:
  - Capability badges default to `Unverified` and only become `Verified` or `Unsupported` after live probe evidence (`streaming`, `structured_json`, `tool_calling`, `embeddings`, `vision`).
  - Benchmark reports explicitly tag their `ExecutionOrigin` (e.g., `LoopbackTestServer` in automated tests vs live local endpoints).
  - Host hardware status (`native_local_ai_hardware_status`) honestly reports unverified accelerators (`AppleSiliconMlx`, `Cuda`, `Rocm`) as `PendingHardware` when not actually executed on that hardware.

## Native IPC Commands (`src-tauri/src/native/local_ai.rs`)

| Command | Purpose |
| --- | --- |
| `native_local_ai_discover` | Lists installed models from the configured local adapter (`ollama`, `openai-compatible`, `mlx-lm`, `llama-cpp`, `lm-studio`) merged with persisted probe/benchmark records. |
| `native_local_ai_test_connection` | Checks runtime health, latency, and adapter reachability for the active project/profile. |
| `native_local_ai_probe_capabilities` | Runs cancellable live capability probes (`streaming`, `structured_json`, `tool_calling`, `embeddings`, `vision`) and persists the verified report. |
| `native_local_ai_select_model` | Pins a discovered model to the selected project through `DesktopStore` and returns the updated `Snapshot`. |
| `native_local_ai_benchmark` | Runs a cancellable local benchmark (`ttft_ms`, `total_duration_ms`, `output_tokens`, `tokens_per_second`, `peak_rss_bytes`, `load_time_ms`, `cancel_latency_ms`, `tool_call_success_rate`) and persists the report. |
| `native_local_ai_cancel` | Cancels either an active diagnostic operation (`CancelTarget::Diagnostic`) or an active project stream (`CancelTarget::Stream`). |
| `native_local_ai_hardware_status` | Reports honest host accelerator status (`Cpu`, `AppleSiliconMlx`, `Cuda`, `Rocm`), keeping unverified GPU/Apple Silicon backends `PendingHardware`. |

## UI Controller & Verification

- **UI Controller**: `athena-backend-handoff/athena-codex-ui/ui/native-local-ai.js` (`window.AthenaNativeLocalAi.mount`) mounts into Settings > Models with server selector, connection test, model discovery, capability badges, project model selection, benchmark table, diagnostic/stream cancellation, and honest hardware status display.
- **Rust Loopback Tests**: `src-tauri/src/native/local_ai.rs` (`native::local_ai::tests`, 7 tests) verifies live loopback discovery, health check, capability probing, benchmark execution, cancellation, restart persistence, profile mismatch rejection, cross-project rejection, and `PendingHardware` honesty.
- **DOM / Contract QA**: `athena-backend-handoff/athena-codex-ui/qa/local-ai-product-test.cjs` (9 tests) verifies discovery, badges, selection, benchmarks, cancellation, error recovery, project switching, and hardware honesty.
- **Pending Real Hardware**: Apple Silicon MLX/Metal, NVIDIA CUDA, AMD ROCm, and real local Ollama/llama.cpp/vLLM model inference on macOS/Windows installed apps remain honestly `PendingHardware` / `Pending`.
