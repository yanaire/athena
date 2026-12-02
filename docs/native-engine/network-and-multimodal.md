# Native network and image input

## Network configuration

Native provider chat, model metadata, Streamable HTTP MCP, literature discovery, and public PDF acquisition use the same Rust `NetworkPolicy` HTTP client configuration. A new client connects directly by default. Set these variables in the environment that launches the native host.

| Variable | Effect |
| --- | --- |
| `ATHENA_HTTP_PROXY` | Selects an HTTP or HTTPS proxy for HTTP destinations. |
| `ATHENA_HTTPS_PROXY` | Selects an HTTP or HTTPS proxy for HTTPS destinations. HTTPS destinations use CONNECT. |
| `ATHENA_NO_PROXY` | Comma-separated bypass domains, IP addresses, CIDRs, or `*` for all destinations. Domain rules include subdomains. |
| `ATHENA_USE_ENV_PROXY=1` | Enables inheritance of `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, and `NO_PROXY`, including lowercase variants. `ALL_PROXY` supplies the fallback route. Each explicitly set `ATHENA_*` proxy variable takes precedence, including an empty value. |
| `ATHENA_EXTRA_CA_CERTS` | Platform path-list of PEM bundles or DER certificates. Each file must be readable and at most 4 MiB. The certificates extend the normal TLS trust roots. |

Loopback addresses and localhost names always bypass proxies. Proxy URLs may contain percent-encoded Basic credentials. The client sends these as `Proxy-Authorization` to the proxy, while provider credentials use origin `Authorization`. TLS certificate and hostname verification remain enabled. Clients continue to reject redirects.

Unsupported proxy schemes and visible HTTP 407 Negotiate, Kerberos, SPNEGO, or NTLM challenges return `proxy_auth_unsupported`. The HTTP connector discards CONNECT 407 headers, so a rejected CONNECT authentication attempt returns `proxy_auth_required` with the scheme unknown. Public PDF downloads validate the fixed allowlisted origin and its locally resolved public addresses. Direct connections pin those addresses. An opted-in proxy resolves the fixed origin on its side of the tunnel.

## Image editions and provider requests

`native_send` accepts an optional `imageEditions` list. Supply up to two project publication pins, each with `name`, `version`, and the source edition's `sha256`. Omitted and empty lists use the text-only path. The host checks the selected model's image capability before reserving a run and reads the exact editions through the store's digest-verified publication API.

The decoder recognizes PNG, JPEG, and still WebP by signature. It caps each input at 10 MiB, 8,192 pixels per side, and 16 million pixels before decoding the pixel buffer. JPEG orientation is applied, then the image is resized proportionally to a maximum long side of 2,048 pixels. Re-encoding removes source metadata. PNG input and images with alpha try PNG first. If PNG exceeds 4 MiB, alpha is composited over white and JPEG is tried at quality 90, 80, then 70. Other images go directly to those JPEG settings. The encoded output must fit within 4 MiB.

The provider boundary receives the normalized image parts in memory alongside the current user message. This preserves the runtime's text message and journal formats. OpenAI Chat Completions, OpenAI Responses, Anthropic, Gemini, Ollama, and verified Mistral vision models each use their native image representation. Hosted providers use a curated vision model catalog. Ollama requires local `/api/show` to advertise completion and vision. The adapters validate the count and check capability before sending an image-bearing request. Response handling rejects reflected canonical base64 spans of at least 63 contiguous characters, including across streamed deltas.

`run.images_attached` records only each image's publication name and version, normalized SHA-256, MIME type, width, and height. The original edition supplies the source bytes. Chat history contains the normal text and tool records. Images are available to provider requests within the original run. Following runs recover text and the metadata event through normal history and replay.

The native-only path needs neither the legacy image WASM nor the JavaScript proxy agent. The legacy sidecar dependency graph and renderer file picker are outside this phase. The IPC accepts existing image editions. The current publication store supports PNG editions up to 8 MiB, while the core normalizer supports JPEG and WebP for in-memory callers as well.
