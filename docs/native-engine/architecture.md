# Athena Core architecture

The desktop currently launches the Node/Pi sidecar. Introduce Athena Core as a library behind a separately selected native CLI. A user can exercise the new engine in a dedicated directory while the desktop continues to open existing projects. The first acceptance case requires a provider to request a tool, receive its result in a subsequent turn and produce a final response that survives process exit.

## Dependency and execution boundaries

| Component | Responsibility | Boundary |
| --- | --- | --- |
| `athena-core` | One definition of roles, messages, tool calls, provider input, streamed deltas, terminal usage, errors and event envelope | Depends on serialization and the async trait interface. No host, database or vendor types in its API. |
| `athena-providers` | Implement the provider trait, inspect model capabilities, translate role and tool messages, validate streamed frames and normalize upstream errors | Does not dispatch tools, choose credentials from URLs, or write session state. First adapter is local Ollama. |
| `athena-storage` | Own the native database format, per-session exclusive run ownership, ordered journal, history and atomic state transitions | A session serializes writers across processes. Different sessions may progress concurrently. No Pi imports during normal opens. |
| `athena-runtime` | Compose provider and store, admit a bounded run, check tool grants, pass structured results to the provider, commit and publish events | No Tauri dependency. The initial built-in computes descriptive statistics over supplied numbers entirely in memory. |
| `athena-cli` | Select a trusted endpoint and database, read user input, translate Ctrl-C into cancellation, emit JSON | Same runtime used by integration tests and available to a future Tauri host. |

The first native binary has one address space. A separately installed Ollama service performs inference. The existing Rust Wasmtime runner and Tauri application keep their existing Cargo manifests and locks. The root workspace excludes those two deliverables so their package versions and independent release processes can be exercised with their existing commands.

### Admission and persistence

A host supplies a session ID and fresh run ID. The store acquires the session lease and atomically records the user message and start event. The runtime requests a model turn using complete message exchanges and the admitted tool schemas. Text is journaled before the host receives it. A successful tool turn binds each call ID to its result. The next model request sees the assistant call and the structured tool response. The final assistant message and completion marker commit together. On a failed turn, replay retains partial output with the failure status. Future model contexts omit incomplete exchanges.

A process interruption can release its OS lease without writing a terminal event. At the next admission for that session, the new owner marks the previous run interrupted and starts a new run in a transaction. Process restart can replay the prior journal and continue a conversation. Re-execution of an interrupted external operation requires idempotency and an explicit reconciliation policy in M2.

### Provider compatibility

Model IDs and profiles belong to the provider that issued them. The baseline inventory preserves 43 Pi provider IDs, 1,698 static entries and dynamic endpoints. Model discovery, advertised features, features exposed by Athena and successful live calls are separate observations. A registry entry must carry its wire protocol, model ID, credential reference if applicable and the capability intersection. Per-model limitations or unavailable features stay visible to the host. [Legacy catalog and provider policy](legacy-feature-inventory.md)

| Provider family | Native migration path | Acceptance |
| --- | --- | --- |
| Ollama | M1 local HTTP tags/show/chat with NDJSON and terminal usage | Execute a model-selected tool, send the result back, record the final text, cancel a stalled request, replay after restart. |
| OpenAI/Azure/OpenRouter/DeepSeek/xAI/Groq and other compatible providers | Port by actual API family, endpoint ownership, deployment identity and model. Cover Completions, Responses and gateway-specific controls independently. | Per-family stream, tool argument assembly, usage, structured output, restrictions and error fixtures, then authorized account smoke tests. |
| Anthropic, Gemini, Vertex AI, Bedrock, Mistral and other native families | Implement the negotiated vendor protocol, including service/region and official credential flows. | Separate streaming and tool-result fixtures, limits, error recovery, usage and live credentialed smoke tests. |
| llama.cpp, LM Studio, MLX and custom compatible endpoints | Preserve configured endpoint IDs and account bindings. Query and verify each deployment. | Local and remote-origin tests with explicit egress grants. Current Ollama validation does not cover these servers. |
| Account-specific and remaining Pi factories | Preserve all entries and role profiles through the transition. A provider adapter may advertise only implemented authorized features. | Verify registration, expiry and permitted refresh with the official client/issuer, typed secret references and credential-redaction tests. |

## Security, other operating systems and later modules

Only trusted host parameters can set the endpoint, database path and budgets. The first adapter accepts loopback origins and locally served models. Network redirects and inherited proxy settings cannot widen this scope. A model can request the published statistic over bounded numeric data. An unknown tool cannot dispatch a process or acquire file, network, browser, credential or plugin permissions. Research content and tool results remain data. Restricting operations provides the enforcement boundary even if a model follows an instruction embedded in research material.

Tool grants in M2 bind project, allowed operation, resource/version, approval identity and expiry. In M3 delegation intersects parent and bot grants and reserves a portion of the parent's remaining run budget. A request cannot confer power by naming a tool or editing a skill. Resolve files relative to a project capability, reject traversal/reparse points, and publish output only after validating its actual bytes and provenance. MCP calls cancel through their transport. Runtime cancellation propagates to child jobs and waits for reaping before releasing their leases.

Reuse Wasmtime for offline code, enforcing preopens, output limits, memory, deadlines and disabled network. Host-driven Python/JavaScript plugins, TeX and CAD applications need separate execution policies. macOS requires TCC permissions and user approval for control, Windows requires private ACLs and a supported interactive desktop, and Linux capture/input depends on compositor or portal grants. Expose availability at runtime. A missing sandbox, denied OS grant or headless session leaves the corresponding action unavailable. Credentials belong to a host-side broker. Normal UI responses, model traffic, events, database records and diagnostic output must never include credentials obtained from that broker.

M3–M6 add bots, workflow DAGs, literature, research verification, Books, artifacts and in-process scheduling behind library interfaces. Durable identity belongs to a bot or a project. A worker attempt is scoped to a particular task. Only an addressed or delegated bot is admitted. An interrupted desktop cannot run timers while it is closed. A headless scheduler service would need separate ownership and deployment. [Milestones and parity gates](migration-plan.md) · [Workflow porting tables](research-workflows.md) · [Host contract](frontend-contract.md)
