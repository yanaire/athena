# Native provider compatibility

| Provider selection | Native support | Verification boundary |
| --- | --- | --- |
| `ollama` | Loopback native Ollama API. Lists installed local models, reads advertised capabilities, streams text and tools, and reports usage when present. | Local HTTP contract fixtures and a real Ollama inference run. [M1 verification](m1-validation.md) |
| `openai-compatible` | Explicit Chat Completions API base. Lists IDs through `GET models` and streams text and function calls through `POST chat/completions`. Sends messages, tool definitions and correlated tool results. Reports token counts when the stream supplies them. | Local HTTP contract fixtures cover protocol behavior. Each service and model has its own feature support and availability. [M1 verification](m1-validation.md) |
| `anthropic` | Official Claude Messages origin. Lists model IDs, streams text and fragmented client tool calls, correlates tool results and reads usage. | Local HTTP fixtures cover stream lifecycle, credentials, private thinking blocks, tools and terminal receipts. Account and model availability need an authorized live check. [Claude Messages streaming](https://platform.claude.com/docs/en/build-with-claude/streaming) |
| `gemini` | Official Gemini Developer API origin. Lists generation model IDs and streams `streamGenerateContent` text and complete function parts. Correlates function responses and reads usage. | Local HTTP fixtures cover model discovery, private thought suppression, signed tool continuation and terminal receipts. Account and model availability need an authorized live check. [Gemini API reference](https://ai.google.dev/api/generate-content) |

The compatible adapter supports SSE `data:` events and requires a finish reason and a complete `[DONE]` event before it returns tool calls or commits a completed turn. It requests `stream_options.include_usage`. Use an endpoint that accepts that option. If the stream omits usage, a run with a token budget stops when it receives the unmetered turn. The `capabilities` command reports adapter support and sets `model_capabilities_verified` to `false`. Use `--no-tools` for a model that serves text only. Image input, structured output, adjustable reasoning, provider-specific retry and price tracking are outside this adapter. A `models` response establishes which IDs the server lists.

The operator supplies the exact compatible API base, including any gateway prefix and `/v1` where applicable. HTTP works on loopback without credentials. For bearer authorization, specify both `--api-key-env VAR` and `--api-key-origin HTTPS_ORIGIN`. Athena compares the explicit credential origin against the endpoint's scheme, host and port before sending a request. Anthropic and Gemini use `--api-key-env VAR` and fixed official HTTPS origins. Each adapter bypasses system proxies and declines redirects. Provider errors use normalized codes and omit provider response bodies. Hosted transports retry once on an explicit HTTP 429 with a decimal Retry-After of at most two seconds. Remaining throttles surface to the caller. Transport errors and partially delivered streams end the attempt.

Anthropic and Gemini retain bounded continuation metadata in process memory when the next tool exchange requires it. They keep provider reasoning and opaque signatures out of the public journal. Gemini accepts complete function call objects in a stream. Partial-argument Gemini call extensions, provider-hosted tools, subscription sign-ins, OAuth, managed cloud credentials and regional discovery require separate support. [Claude thinking behavior](https://platform.claude.com/docs/en/build-with-claude/thinking) · [Gemini tool signatures](https://ai.google.dev/gemini-api/docs/generate-content/thought-signatures)

## Legacy Pi provider coverage

The M0 catalog contains 1,698 entries across 43 registered provider IDs. The list below preserves provider identities and the API families used by pinned catalog entries. `Pending` means the legacy selection, credentials, model mappings and model-specific behavior still require native parity evidence. An explicitly configured endpoint can use the generic adapter when that particular endpoint accepts the documented Chat Completions contract. [Pinned catalog](legacy-model-catalog.tsv) · [Inventory](legacy-feature-inventory.md)

| Legacy provider ID | Static models | Pinned API families | Native parity |
| --- | ---: | --- | --- |
| `amazon-bedrock` | 208 | `bedrock-converse-stream` | Pending |
| `ant-ling` | 3 | `openai-completions` | Pending |
| `anthropic` | 18 | `anthropic-messages` | Direct Messages adapter with fixtures. Legacy account and catalog parity pending. |
| `azure` | 48 | `azure-openai-responses`, `openai-completions` | Pending |
| `baseten` | 15 | `openai-completions` | Pending |
| `cerebras` | 2 | `openai-completions` | Pending |
| `cloudflare-ai-gateway` | 63 | `anthropic-messages`, `openai-completions`, `openai-responses` | Pending |
| `cloudflare-workers-ai` | 20 | `openai-completions` | Pending |
| `deepseek` | 2 | `openai-completions` | Pending |
| `fireworks` | 27 | `anthropic-messages`, `openai-completions` | Pending |
| `github-copilot` | 35 | `anthropic-messages`, `openai-completions`, `openai-responses` | Pending |
| `google` | 26 | `google-generative-ai` | Direct Gemini Developer API adapter with fixtures. Legacy account and catalog parity pending. |
| `google-vertex` | 17 | `google-vertex` | Pending |
| `groq` | 7 | `openai-completions` | Pending |
| `huggingface` | 87 | `openai-completions` | Pending |
| `kimi-coding` | 6 | `openai-completions` | Pending |
| `meta` | 7 | `openai-responses` | Pending |
| `minimax` | 4 | `anthropic-messages` | Pending |
| `minimax-cn` | 4 | `anthropic-messages` | Pending |
| `mistral` | 34 | `mistral-conversations` | Pending |
| `moonshotai` | 6 | `openai-completions` | Pending |
| `moonshotai-cn` | 6 | `openai-completions` | Pending |
| `nvidia` | 12 | `openai-completions` | Pending |
| `openai` | 47 | `openai-responses` | Pending |
| `openai-codex` | 10 | `openai-codex-responses` | Pending |
| `opencode` | 84 | `anthropic-messages`, `google-generative-ai`, `openai-completions`, `openai-responses` | Pending |
| `opencode-go` | 33 | `anthropic-messages`, `google-generative-ai`, `openai-completions`, `openai-responses` | Pending |
| `openrouter` | 417 | `anthropic-messages`, `openai-completions` | Pending |
| `qwen-token-plan` | 20 | `openai-completions` | Pending |
| `qwen-token-plan-cn` | 20 | `openai-completions` | Pending |
| `qwen-token-plan-individual` | 13 | `openai-completions` | Pending |
| `qwen-token-plan-individual-cn` | 13 | `openai-completions` | Pending |
| `radius` | 39 | `pi-messages` | Pending |
| `together` | 16 | `openai-completions` | Pending |
| `typesafe` | 0 | Dynamic catalog | Pending |
| `vercel-ai-gateway` | 305 | `anthropic-messages` | Pending |
| `xai` | 4 | `openai-responses` | Pending |
| `xiaomi` | 3 | `openai-completions` | Pending |
| `xiaomi-token-plan-ams` | 2 | `openai-completions` | Pending |
| `xiaomi-token-plan-cn` | 2 | `openai-completions` | Pending |
| `xiaomi-token-plan-sgp` | 2 | `openai-completions` | Pending |
| `zai` | 7 | `openai-completions` | Pending |
| `zai-coding-cn` | 4 | `openai-completions` | Pending |
