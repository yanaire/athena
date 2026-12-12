import { createServer } from "node:http";
import assert from "node:assert/strict";
import { once } from "node:events";
import { randomUUID } from "node:crypto";
export async function generatorTest({ session, launch, Effect, stop }) {
  let requested = 0,
    generated = 0,
    release,
    called;
  const pending = new Promise((resolve) => {
    called = resolve;
  });
  const service = createServer(async (req, res) => {
    res.setHeader("content-type", "application/json");
    const id = "fixture-small";
    if (req.url.startsWith("/anthropic/")) {
      assert.equal(req.headers["x-api-key"], "sample-key");
      assert.ok(req.headers["anthropic-version"]);
    } else {
      assert.equal(req.headers.authorization, "Bearer sample-key");
    }
    if (req.url.includes("/models")) {
      requested++;
      return res.end(JSON.stringify({ data: [{ id, display_name: "Demo model" }] }));
    }
    let body = "";
    for await (const chunk of req) body += chunk;
    const data = JSON.parse(body);
    assert.equal(data.model, id);
    const prompt = data.messages[0].content;
    if (req.url === "/anthropic/messages") {
      assert.ok(data.max_tokens > 0);
      return res.end(JSON.stringify({ content: [{ type: "text", text: "OK" }] }));
    }
    assert.equal(req.url, "/v1/chat/completions");
    if (prompt !== "Reply with OK.") {
      assert.match(prompt, /한국어/);
      generated++;
      if (generated === 3) {
        called();
        await new Promise((resolve) => {
          release = resolve;
        });
      }
    }
    res.end(
      JSON.stringify({
        choices: [{ message: { content: generated > 1 ? "다른 제목" : "테스트 제목" } }],
      }),
    );
  });
  service.listen(0, "127.0.0.1");
  await once(service, "listening");
  const origin = "http://127.0.0.1:" + service.address().port;
  const id = "text-api";
  const config = {
    kind: "openaiCompatible",
    baseUrl: origin + "/v1",
    enabled: true,
    apiKey: "sample-key",
    label: "Fixture",
  };
  try {
    await session(function* ({ client, projectId, wait, send, config: prior }) {
      const list = client["server.listTextGeneratorModels"];
      const anthropic = yield* list({
        id,
        config: { ...config, kind: "anthropic", baseUrl: origin + "/anthropic" },
        test: true,
      });
      assert.equal(anthropic.testedModel, "fixture-small");
      yield* client["server.updateSettings"]({
        patch: {
          textGenerators: { [id]: config },
          threadTitleInstructions: "한국어",
          textGenerationModelSelection: { instanceId: id, model: "fixture-small" },
        },
      });
      const saved = yield* client["server.getSettings"]({});
      assert.equal(saved.textGenerators[id].apiKey, "••••••");
      assert.ok(
        yield* Effect.isFailure(
          list({ id, config: { ...saved.textGenerators[id], baseUrl: origin + "/other" } }),
        ),
      );
      const catalog = yield* list({ id });
      assert.equal(catalog.models[0].id, "fixture-small");
      yield* list({ id });
      assert.equal(requested, 2);
      const threadId = randomUUID();
      yield* client["orchestration.launchThread"]({
        ...launch(projectId, threadId, "hello"),
        generateTitle: true,
      });
      const initial = yield* wait(
        threadId,
        (p) => p.runs[0].completedAt !== null && p.thread.titleRegeneration == null,
      );
      assert.equal(initial.thread.title, "테스트 제목");
      const regenerate = { type: "thread.metadata.update", regenerateTitle: true };
      yield* send(threadId, regenerate);
      const again = yield* wait(threadId, (p) => p.thread.lastTitleRegeneration != null);
      assert.equal(again.thread.title, "다른 제목");
      assert.equal(again.thread.lastTitleRegeneration.status, "renamed");
      yield* send(threadId, regenerate);
      yield* Effect.promise(() => pending);
      yield* send(threadId, { type: "thread.metadata.update", title: "직접 정한 제목" });
      release();
      yield* Effect.sleep("100 millis");
      const done = yield* client["orchestration.getThreadProjection"]({ threadId });
      assert.equal(done.thread.title, "직접 정한 제목");
      const old = prior.settings.textGenerationModelSelection;
      yield* client["server.updateSettings"]({
        patch: {
          textGenerators: { [id]: null },
          threadTitleInstructions: "",
          textGenerationModelSelection: old ?? { instanceId: "codex", model: "fixture" },
        },
      });
    });
    await stop();
    console.log(
      "OK  Text generator model catalogs, alternate APIs, key redaction, initial and racing title requests",
    );
  } finally {
    release?.();
    service.closeAllConnections();
    service.close();
  }
}
