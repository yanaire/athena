// A complete local Responses stream for the installed Codex application server.
// Neither the user's Codex profile nor a service credential is used.
import { createServer } from "node:http";
import { once } from "node:events";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

export async function offlineCodex(home) {
  const profile = join(home, "isolated-codex");
  await mkdir(profile);
  const received = [];
  const server = createServer(async (request, response) => {
    if (request.method !== "POST" || request.url !== "/v1/responses") {
      response.writeHead(404).end();
      return;
    }
    const data = [];
    for await (const buf of request) data.push(buf);
    const input = JSON.parse(Buffer.concat(data));
    if (input.model !== "fixture" || request.headers.authorization) {
      response.writeHead(403).end();
      return;
    }
    const index = received.push(input.input);
    const text = "오프라인 응답 " + index;
    const item = {
      id: "msg_" + index,
      type: "message",
      role: "assistant",
      status: "completed",
      content: [{ type: "output_text", text, annotations: [] }],
    };
    const record = {
      id: "resp_" + index,
      model: "fixture",
      created_at: 1,
      object: "response",
      status: "in_progress",
      output: [],
    };
    const events = [
      { type: "response.created", response: record },
      {
        type: "response.output_item.added",
        item: { ...item, content: [], status: "in_progress" },
        output_index: 0,
      },
      {
        type: "response.content_part.added",
        part: { type: "output_text", text: "", annotations: [] },
        item_id: item.id,
        content_index: 0,
        output_index: 0,
      },
      {
        type: "response.output_text.delta",
        delta: text,
        item_id: item.id,
        content_index: 0,
        output_index: 0,
      },
      {
        type: "response.output_text.done",
        text,
        item_id: item.id,
        content_index: 0,
        output_index: 0,
      },
      { type: "response.output_item.done", item, output_index: 0 },
      {
        type: "response.completed",
        response: {
          ...record,
          status: "completed",
          output: [item],
          usage: {
            input_tokens: 24,
            output_tokens: 4,
            total_tokens: 28,
            input_tokens_details: { cached_tokens: 0 },
            output_tokens_details: { reasoning_tokens: 0 },
          },
        },
      },
    ];
    response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
    for (const [sequence_number, event] of events.entries()) {
      response.write(
        "event: " +
          event.type +
          "\ndata: " +
          JSON.stringify({ ...event, sequence_number }) +
          "\n\n",
      );
    }
    response.end();
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const base = "http://127.0.0.1:" + server.address().port + "/v1";
  await writeFile(
    join(profile, "config.toml"),
    [
      'model = "fixture"',
      'model_provider = "fixture"',
      "check_for_update_on_startup = false",
      "[analytics]",
      "enabled = false",
      "[model_providers.fixture]",
      'name = "Offline"',
      'base_url = "' + base + '"',
      'wire_api = "responses"',
      "requires_openai_auth = false",
      "supports_websockets = false",
      "request_max_retries = 0",
      "stream_max_retries = 0",
    ].join("\n"),
  );
  return {
    received,
    env: {
      HOME: home,
      USER: "fixture",
      PATH: process.env.PATH,
      TMPDIR: home,
      CODEX_HOME: profile,
      OPENAI_BASE_URL: base,
      SHELL: "/bin/sh",
      LANG: "en_US.UTF-8",
      HTTPS_PROXY: "http://127.0.0.1:1",
      HTTP_PROXY: "http://127.0.0.1:1",
      NO_PROXY: "127.0.0.1,localhost",
    },
    close() {
      server.closeAllConnections();
      server.close();
    },
  };
}
