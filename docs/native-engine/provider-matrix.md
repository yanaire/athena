# Native provider compatibility

The native CLI and desktop use the same Rust adapters. In the native desktop, open **Settings → Models & connections** to create a provider profile, save or rotate its API key, test the connection, and discover models. Activate a profile to route new runs through it. Connection testing reads the provider's model catalog. It does not start inference. The desktop checks that a selected model exists in the chosen catalog and binds it to the project's provider profile, adapter, destination and authentication configuration. Each project keeps its own model and reasoning level. The profile records its most recently used model and level.

SQLite holds profile settings, revisions and redacted credential metadata. API keys are written to private files under the Athena data directory using Unix file permission 0600 or the bundled Windows ACL helper. API key replies return a status and a boolean. For a generic compatible bearer or Azure key, authorize the exact HTTPS origin, including the port for a non-default port. Athena checks the binding before attaching the key. Editing the destination or authentication mode clears the saved credential. Revoking a key in Athena removes its local authorization and cancels active runs for that profile. If an old key file cannot be deleted, Athena shows a cleanup error and retries when the workspace reopens. The API provider manages the key's validity for other clients.

Native OpenAI adapters accept an OpenAI Platform API key. OpenAI's official Sign in with ChatGPT integration for participating apps is separate from these adapters. Native Athena currently lacks the account sign-in flow for ChatGPT or Codex. The Anthropic adapter uses a Claude Console API key, the Gemini adapter uses a Gemini Developer API key, and the Azure adapter uses a resource API key. Native Claude, Google and Microsoft Entra account sign-in are unavailable in this setup. [OpenAI API authentication](https://developers.openai.com/api/reference/overview#authentication) · [Sign in with ChatGPT integration](https://developers.openai.com/cookbook/articles/sign-in-with-chatgpt) · [Claude API setup](https://docs.anthropic.com/en/api/getting-started) · [Gemini API keys](https://ai.google.dev/gemini-api/docs/api-key) · [Azure OpenAI authentication](https://learn.microsoft.com/azure/cognitive-services/openai/quickstart)

The launcher settings below remain the fallback when no saved profile is active. A profile can use its fixed vendor's listed key variable, or a variable explicitly designated by a launcher with a matching provider binding. Generic and Azure environment credentials require the trusted launcher's destination and approved origin to match the profile.

| Desktop launcher setting | Purpose |
| --- | --- |
| `ATHENA_DESKTOP_ENGINE=native` | Launch the native workspace. Quit other running instances before switching configuration. |
| `ATHENA_NATIVE_PROVIDER` | Adapter ID from the table below. Defaults to `ollama`. |
| `ATHENA_NATIVE_PROVIDER_ENDPOINT` | API base for Ollama, a local server, a custom compatible server or an Azure resource. Official provider presets use their fixed origins. `ATHENA_OLLAMA_ENDPOINT` remains the fallback for Ollama. |
| `ATHENA_NATIVE_API_KEY_ENV` | Name of the host environment variable holding the chosen API key. Supply it only for a provider that accepts credentials. |
| `ATHENA_NATIVE_API_KEY_ORIGIN` | Separately authorized HTTPS origin for a generic compatible bearer or Azure key. The adapter verifies it against the target before sending requests. |

For example, a desktop using a local OpenAI-compatible server can launch with `ATHENA_NATIVE_PROVIDER=openai-compatible` and `ATHENA_NATIVE_PROVIDER_ENDPOINT=http://127.0.0.1:11434/v1`. For an official OpenAI Responses account, choose `ATHENA_NATIVE_PROVIDER=openai-responses` and `ATHENA_NATIVE_API_KEY_ENV=OPENAI_API_KEY` in a launcher that already holds that API credential. The resolver does not import legacy subscriptions or login tokens.

Native desktop chat streams text through the selected adapter. Tool-enabled turns require model-specific tool support established through provider metadata or a documented official model. The adapter catalog describes available wire support. The model picker uses verified model capabilities, exposes confirmed reasoning levels, and reports a context window when one is established. The native chat transport currently handles text and client-side tools. Image and structured-output capabilities are unavailable. Numeric missions and model-driven manuscript writing currently require native Ollama. Bot model overrides outside launcher Ollama require an explicitly matching project model. Verified project data, local analysis, existing results and exports retain their own access controls.

The desktop launcher resolver discovered and streamed a response from `athena-qwen-toolcheck:latest` through both Ollama 0.12.3 at `/api/chat` and its `/v1/chat/completions` endpoint on Linux. Repeat the opt-in `live_desktop_model_discovery_and_stream` test with `ATHENA_NATIVE_LIVE_MODEL` and the relevant launcher settings. CI also exercises an in-process desktop host against a local scripted HTTP server. Hosted account access remains unverified.

| Provider selection | Native support | Verification boundary |
| --- | --- | --- |
| `ollama` | Loopback native Ollama API. Lists installed local models, reads advertised capabilities, streams text and tools, and reports usage when present. | Local HTTP contract fixtures and a real Ollama inference run. [M1 verification](m1-validation.md) |
| `openai-compatible` | Explicit Chat Completions API base. Lists IDs through `GET models` and streams text and function calls through `POST chat/completions`. Sends messages, tool definitions and correlated tool results. Reports token counts when the stream supplies them. | Live Ollama 0.12.3 via its OpenAI-compatible route returned the local catalog, selected the Rust statistics tool and completed two model requests. Replaying all 71 events reproduced the original bytes. Additional protocol cases use HTTP fixtures. [Live CLI receipt](evidence/ollama-openai-compatible.json). [M1 verification](m1-validation.md) |
| `openai-chat-completions` | Chat Completions at `https://api.openai.com/v1/`. Alias `openai`. | Loopback fixtures. Codex and ChatGPT sign-in require separate implementations. [OpenAI Chat Completions](https://developers.openai.com/api/reference/resources/chat) |
| `openai-responses` | Official OpenAI Responses at `https://api.openai.com/v1/`. Streams public text and client functions, correlates tool outputs, and reads usage from the completed response. | Scripted local HTTP fixtures and offline CLI credential/origin tests. Live accounts and model capabilities remain unverified. [Responses streaming events](https://developers.openai.com/api/reference/resources/responses/streaming-events) |
| `azure` | Azure OpenAI v1 Chat Completions at an explicitly bound public Azure resource. Uses the `api-key` header and sends the deployment name in the JSON `model` field. | Local wire fixtures and offline origin-binding tests. Live Azure resources, deployments, and accounts remain unverified. [Microsoft v1 Chat Completions](https://learn.microsoft.com/en-us/rest/api/microsoft-foundry/azureopenai/chat) · [Azure deployment routing](https://learn.microsoft.com/en-us/azure/foundry/openai/api-version-lifecycle) |
| `openrouter` | Chat Completions at `https://openrouter.ai/api/v1/`. | Loopback fixtures. Model-specific parameters and reasoning replay vary by upstream. [OpenRouter Chat Completions](https://openrouter.ai/docs/api/api-reference/chat/create-a-chat-completion) |
| `deepseek` | Chat Completions at `https://api.deepseek.com/`. Disables thinking mode to allow client tool continuations using standard messages. | Loopback fixtures. [DeepSeek Chat Completions](https://api-docs.deepseek.com/api/create-chat-completion) · [Thinking mode](https://api-docs.deepseek.com/guides/thinking_mode) |
| `xai` | Chat Completions at `https://api.x.ai/v1/`. `models` lists all IDs reported by the endpoint. | Loopback fixtures. Responses API parity is pending. [xAI Chat Completions](https://docs.x.ai/developers/rest-api-reference/inference/chat-completions.md) · [Model list](https://docs.x.ai/developers/rest-api-reference/inference/models) |
| `mistral` | Chat Completions at `https://api.mistral.ai/v1/`. The live `GET /v1/models` catalog selects IDs marked `capabilities.completion_chat`. Accepts string or structured text deltas, fragmented calls, terminal usage and nine-character tool-result IDs. Private thinking blocks stay out of public history. | Loopback protocol fixtures. Hosted account acceptance and reasoning replay remain pending. [Mistral Chat API](https://docs.mistral.ai/api/endpoint/chat) · [Mistral model catalog](https://docs.mistral.ai/api/endpoint/models) |
| `groq` | Chat Completions at `https://api.groq.com/openai/v1/`. Omits `stream_options` and reads usage from the terminal `x_groq.usage` object. | Loopback fixtures. [Groq API](https://console.groq.com/docs/api-reference) · [Official streaming example](https://github.com/groq/groq-python/blob/main/examples/chat_completion_streaming.py) |
| `llama-cpp` | Unauthenticated loopback `llama-server` Chat Completions base. Client tools require a suitable model and chat template. | Loopback fixtures. [llama.cpp server](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md) · [Request schema](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/server-schema.cpp) |
| `lm-studio` | Unauthenticated loopback OpenAI-compatible LM Studio base. Targets LM Studio 0.3.19 or later for streamed usage with tools. | Loopback fixtures. [LM Studio tool streaming](https://lmstudio.ai/docs/developer/openai-compat/tools) · [API changelog](https://lmstudio.ai/docs/developer/api-changelog) |
| `mlx-lm` | Unauthenticated loopback MLX LM Chat Completions base. Alias `mlx`. Client tools require a model with a tool parser. | Loopback fixtures. Other MLX-backed servers can use this selection when they implement the same contract. [MLX LM server source](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/server.py) |
| `anthropic` | Official Claude Messages origin. Lists model IDs, streams text and fragmented client tool calls, correlates tool results and reads usage. | Local HTTP fixtures cover stream lifecycle, credentials, private thinking blocks, tools and terminal receipts. Account and model availability need an authorized live check. [Claude Messages streaming](https://platform.claude.com/docs/en/build-with-claude/streaming) |
| `gemini` | Official Gemini Developer API origin. Lists generation model IDs and streams `streamGenerateContent` text and complete function parts. Correlates function responses and reads usage. | Local HTTP fixtures cover model discovery, private thought suppression, signed tool continuation and terminal receipts. Account and model availability need an authorized live check. [Gemini API reference](https://ai.google.dev/api/generate-content) |

Each Chat Completions selection supports SSE `data:` events and requires a finish reason and a complete `[DONE]` event before it returns tool calls or commits a completed turn. The adapter requests `stream_options.include_usage` except where noted in the table. If the stream omits usage, a run with a token budget stops when it receives the unmetered turn. The `capabilities` command reports adapter support and sets `model_capabilities_verified` to `false`. Use `--no-tools` for a model that serves text only. Image input, structured output, adjustable reasoning and price tracking require separate support. A `models` response establishes which IDs the server lists. Hosted accounts and local inference server binaries for the new Chat Completions selections were outside the fixture verification.

For `openai-compatible`, supply the exact API base, including any gateway prefix and `/v1` where applicable. HTTP works on loopback without credentials. For a generic compatible bearer, specify both `--api-key-env VAR` and `--api-key-origin HTTPS_ORIGIN`. Athena checks that the credential origin matches the endpoint's scheme, host and port before sending a request. Named hosted selections use `--api-key-env VAR` and the official HTTPS origins documented here. Named local Chat Completions selections require `--endpoint` with an explicit unauthenticated loopback HTTP base. Each adapter bypasses system proxies and declines redirects. Provider errors use normalized codes and omit provider response bodies. Hosted transports retry once on an explicit HTTP 429 with a decimal Retry-After of at most two seconds. Remaining throttles surface to the caller. Transport errors and partially delivered streams end the attempt.

### OpenAI Responses

Select this protocol explicitly and name the environment variable holding your API key. The adapter uses the fixed official HTTPS origin. `capabilities` is a local adapter query. `models` reports the service catalog and does not verify which listed models support Responses, function calls or your account. Inference may incur charges.

```sh
athena-native --provider openai-responses --api-key-env OPENAI_API_KEY \
  capabilities --model YOUR-MODEL-ID
```

The adapter streams text and requires a matching `response.completed` event before returning tool calls or reporting a completed turn. It uses terminal input and output token totals, which already include cached input and reasoning output counts. Athena runs client-side functions through its existing local tool policy. Each request uses `store: false`, and the adapter keeps encrypted reasoning and message phase in memory bounded to the admitted native run for the matching tool continuation. Persisted history contains public messages and native tool receipts. Cross-process replay reconstructs public input and function history from the journal. Hosted tools, Codex OAuth, and account-specific retention guarantees are outside this adapter's scope. [Function calling](https://developers.openai.com/api/docs/guides/function-calling) · [Reasoning continuations](https://developers.openai.com/api/docs/guides/reasoning)

### Mistral Chat Completions

Use `athena-native --provider mistral --api-key-env MISTRAL_API_KEY models` to request the account's current chat catalog, or start the desktop with `ATHENA_NATIVE_PROVIDER=mistral` and `ATHENA_NATIVE_API_KEY_ENV=MISTRAL_API_KEY`. The bearer is bound to `https://api.mistral.ai`. The CLI can send tool definitions and continue with tool receipts. Hosted desktop chat uses its text profile. The protocol fixture exercises structured text, reasoning suppression and tool history. Authenticated provider calls, hosted agents, files and private-reasoning replay require separate acceptance. [Mistral function calling](https://docs.mistral.ai/capabilities/function_calling)

### Azure OpenAI v1

Supply the Azure resource's HTTPS origin or `/openai/v1/` base as `--endpoint`. Supply the same root origin separately with `--api-key-origin`, and use `--api-key-env` to name the variable containing that resource's API key. The supported public Azure host forms are `<resource>.openai.azure.com` and `<resource>.services.ai.azure.com`. The resource is a single 2–63 character DNS label, with ASCII letters, digits and interior hyphens. Athena uses the default HTTPS port and the fixed `/openai/v1/` route. Regional gateways, sovereign cloud domains, custom hosts, project-scoped routes and version overrides require separate support. [Microsoft resource naming rules](https://learn.microsoft.com/en-us/azure/azure-resource-manager/management/resource-name-rules) · [Microsoft v1 endpoints](https://learn.microsoft.com/en-us/azure/foundry/openai/api-version-lifecycle)

```sh
athena-native --provider azure \
  --endpoint https://YOUR-RESOURCE.openai.azure.com/openai/v1/ \
  --api-key-origin https://YOUR-RESOURCE.openai.azure.com \
  --api-key-env AZURE_OPENAI_API_KEY capabilities --model YOUR-DEPLOYMENT
```

`capabilities` validates the configuration locally. For `run`, pass the exact deployment name from Azure using `--model`, with up to 64 ASCII letters, digits, hyphens, underscores or periods. `models` reads the service catalog and does not establish which deployment names are configured or support tools. Use a deployment with default content filtering. Azure inference can incur charges. [Microsoft v1 models](https://learn.microsoft.com/en-us/rest/api/microsoft-foundry/azureopenai/models) · [Microsoft content streaming](https://learn.microsoft.com/en-us/azure/foundry/openai/concepts/content-streaming)

Anthropic and Gemini retain bounded continuation metadata in the admitted run when the next tool exchange requires it. They match the model, public context, assistant text, and tool calls before replaying private continuation data. A new run reconstructs public history from the journal. Provider reasoning and opaque signatures stay in memory. Gemini accepts complete function call objects in a stream. Partial-argument Gemini call extensions, provider-hosted tools, subscription sign-ins, OAuth, managed cloud credentials and regional discovery require separate support. [Claude thinking behavior](https://platform.claude.com/docs/en/build-with-claude/thinking) · [Gemini tool signatures](https://ai.google.dev/gemini-api/docs/generate-content/thought-signatures)

## Legacy Pi provider coverage

The M0 catalog contains 1,698 entries across 43 registered provider IDs. The list below preserves provider identities and the API families used by pinned catalog entries. `Pending` means the legacy selection, credentials, model mappings and model-specific behavior still require native parity evidence. An explicitly configured endpoint can use the generic adapter when that particular endpoint accepts the documented Chat Completions contract. [Pinned catalog](legacy-model-catalog.tsv) · [Inventory](legacy-feature-inventory.md)

| Legacy provider ID | Static models | Pinned API families | Native parity |
| --- | ---: | --- | --- |
| `amazon-bedrock` | 208 | `bedrock-converse-stream` | Pending |
| `ant-ling` | 3 | `openai-completions` | Pending |
| `anthropic` | 18 | `anthropic-messages` | Direct Messages adapter with fixtures. Legacy account and catalog parity pending. |
| `azure` | 48 | `azure-openai-responses`, `openai-completions` | Native v1 Chat Completions with resource API-key fixtures. Responses, other Azure authorization and endpoint modes, and live account and catalog parity pending. |
| `baseten` | 15 | `openai-completions` | Pending |
| `cerebras` | 2 | `openai-completions` | Pending |
| `cloudflare-ai-gateway` | 63 | `anthropic-messages`, `openai-completions`, `openai-responses` | Pending |
| `cloudflare-workers-ai` | 20 | `openai-completions` | Pending |
| `deepseek` | 2 | `openai-completions` | Named Chat Completions selection with fixtures. Thinking-mode, account and catalog parity pending. |
| `fireworks` | 27 | `anthropic-messages`, `openai-completions` | Pending |
| `github-copilot` | 35 | `anthropic-messages`, `openai-completions`, `openai-responses` | Pending |
| `google` | 26 | `google-generative-ai` | Direct Gemini Developer API adapter with fixtures. Legacy account and catalog parity pending. |
| `google-vertex` | 17 | `google-vertex` | Pending |
| `groq` | 7 | `openai-completions` | Named Chat Completions selection with fixtures. Account and catalog parity pending. |
| `huggingface` | 87 | `openai-completions` | Pending |
| `kimi-coding` | 6 | `openai-completions` | Pending |
| `meta` | 7 | `openai-responses` | Pending |
| `minimax` | 4 | `anthropic-messages` | Pending |
| `minimax-cn` | 4 | `anthropic-messages` | Pending |
| `mistral` | 34 | `mistral-conversations` | Native named Chat Completions has protocol fixtures. Pinned Pi 1.6.0 uses this protocol label for its own `v1/chat/completions` client. Legacy reasoning, multimodal, account and full catalog parity remain pending. |
| `moonshotai` | 6 | `openai-completions` | Pending |
| `moonshotai-cn` | 6 | `openai-completions` | Pending |
| `nvidia` | 12 | `openai-completions` | Pending |
| `openai` | 47 | `openai-responses` | Native `openai-responses` text and client functions verified with fixtures. Legacy account and model catalog parity pending. |
| `openai-codex` | 10 | `openai-codex-responses` | Pending |
| `opencode` | 84 | `anthropic-messages`, `google-generative-ai`, `openai-completions`, `openai-responses` | Pending |
| `opencode-go` | 33 | `anthropic-messages`, `google-generative-ai`, `openai-completions`, `openai-responses` | Pending |
| `openrouter` | 417 | `anthropic-messages`, `openai-completions` | Named Chat Completions selection with fixtures. Messages, account and catalog parity pending. |
| `qwen-token-plan` | 20 | `openai-completions` | Pending |
| `qwen-token-plan-cn` | 20 | `openai-completions` | Pending |
| `qwen-token-plan-individual` | 13 | `openai-completions` | Pending |
| `qwen-token-plan-individual-cn` | 13 | `openai-completions` | Pending |
| `radius` | 39 | `pi-messages` | Pending |
| `together` | 16 | `openai-completions` | Pending |
| `typesafe` | 0 | Dynamic catalog | Pending |
| `vercel-ai-gateway` | 305 | `anthropic-messages` | Pending |
| `xai` | 4 | `openai-responses` | Pinned Responses family pending. Native `xai` selection has Chat Completions fixtures. |
| `xiaomi` | 3 | `openai-completions` | Pending |
| `xiaomi-token-plan-ams` | 2 | `openai-completions` | Pending |
| `xiaomi-token-plan-cn` | 2 | `openai-completions` | Pending |
| `xiaomi-token-plan-sgp` | 2 | `openai-completions` | Pending |
| `zai` | 7 | `openai-completions` | Pending |
| `zai-coding-cn` | 4 | `openai-completions` | Pending |
