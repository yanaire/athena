# Operator-approved Streamable HTTP MCP

Athena's native CLI supports project-scoped manual MCP calls. Registration connects to an explicit endpoint, negotiates MCP 2025-06-18, and discovers the exact tool names the operator selected. It saves the normalized endpoint, transport, server name and version, schemas, and digests. It sends no tool call during registration.

```sh
athena-native tool mcp register --db "$native_db" --project "$project_id" \
  --id fixture --url http://127.0.0.1:8000/mcp --tool double --approve
athena-native tool mcp list --db "$native_db" --project "$project_id"
printf '%s\n' '{"value":7}' | athena-native tool mcp call \
  --db "$native_db" --project "$project_id" --id fixture \
  --pin "$registration_sha256" --tool double --approve
athena-native tool mcp audit --db "$native_db" --project "$project_id" --call "$call_id"
```

A call needs the exact current registration digest and fresh operator approval. Athena validates the arguments, starts a new session, and rechecks the identity and approved schemas before it can send one call. To reapprove a changed registration, repeat `register` with `--replace-pin` and the previous digest. The CLI never exposes these registrations as model tools.

Loopback HTTP uses unauthenticated connections. For non-loopback HTTPS bearer authentication, supply `--token-env NAME --token-origin https://host[:port]` on each approved operation. Athena verifies the configured origin before reading that one variable. It stores the origin and discards the token with the request. The endpoint may not contain credentials, query parameters, or a fragment. The transport disables proxies, redirects, and retries. Acceptance used loopback HTTP and offline credential-origin checks.

The client reads a bounded JSON arguments object from standard input and accepts bounded JSON or SSE responses. Its schema validator covers object and array structure, primitive types, required fields, boolean additional properties, enum, and number, string, and array bounds. Schemas with references or other unsupported validation keywords are rejected. Results support text and structured JSON, with the approved output schema checked where provided. Client capabilities are empty. A tool response cannot start a process or trigger sampling or resource access. [MCP lifecycle](https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle) · [MCP tools](https://modelcontextprotocol.io/specification/2025-06-18/server/tools).

The call audit commits `dispatch_possible` before any tool request. It records the server ID, registration digest, tool and arguments digest. The terminal audit and immutable result or failure edition commit together. A cancellation or timeout attempts an MCP cancellation notification and session DELETE within a short cleanup budget. `outcome_unknown` means the remote side may have received the call. An interrupted process can leave the earlier `dispatch_possible` entry. [MCP Streamable HTTP transport](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports).

The native loopback integration test covers approval, project scope, pagination, pinned input and output validation, a streamed response, schema changes, redirect rejection, deadline cancellation, session deletion, and immutable success and failure audits. A second fixture run evaluated the emitted schemas, input and result with the existing legacy validator and reopened the exact stored audit. [Recorded loopback result](evidence/streamable-http-mcp.json).
