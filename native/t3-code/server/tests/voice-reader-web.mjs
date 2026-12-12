// Run after scripts/build-web: T3_SOURCE=/path/to/t3code node server/tests/voice-reader-web.mjs
// Isolated browser regression only. No Rust host, model downloads, user profile,
// microphone, or remote service. The paired-host test remains in voice-web.mjs.
import assert from "node:assert/strict";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { playMessage } from "./voice-web.mjs";
import { openPage } from "./web-fixture.mjs";

const origin = "http://127.0.0.1:18081";
const dist = resolve("target/web-dist");
const clip = resolve(
  process.env.T3_SOURCE || "../..",
  "apps/web/src/assets/notification-completion.mp3",
);
const files = new Map([
  ["/thread/demo", ["web/index.html", "text/html; charset=utf-8"]],
  ["/t3/ui.css", ["web/ui.css", "text/css"]],
  ["/t3/t3.js", [join(dist, "t3.js"), "text/javascript"]],
  ["/t3/t3_bg.wasm", [join(dist, "t3_bg.wasm"), "application/wasm"]],
]);

async function check(speaker, scenario = "slow") {
  const retry = scenario === "retry";
  const cancel = scenario === "cancel";
  const ui = await openPage(origin, { fakeMic: true });
  const { page } = ui;
  const prepare = Promise.withResolvers();
  const releaseA = Promise.withResolvers();
  const requests = [];
  let returnedA = false;
  const project = { id: "p", title: "Fixture", workspaceRoot: "/fixture" };
  const thread = { id: "demo", title: "Read aloud", projectId: project.id };
  let publish,
    synthesis,
    ready = false;
  try {
    const initialTime = Date.UTC(2026, 0, 1);
    await page.clock.setFixedTime(new Date(initialTime));
    await page.addInitScript((speaker) => {
      localStorage.setItem(
        "t3-voice-v1",
        JSON.stringify({ speaker, speech_model: "piper-lessac", language: "en" }),
      );
    }, speaker);
    await page.routeWebSocket("**/*", (socket) => {
      socket.onMessage((message) => {
        const { id, tag, _tag } = JSON.parse(message);
        if (_tag !== "Request") return;
        const send = (value) =>
          socket.send(JSON.stringify({ _tag: "Chunk", requestId: id, values: [value] }));
        if (tag === "orchestration.subscribeShell") {
          send({ kind: "snapshot", snapshot: { projects: [project], threads: [thread] } });
        } else if (tag === "subscribeServerConfig") {
          send({ config: { settings: { defaultRuntimeMode: "approval-required" } } });
        } else if (tag === "orchestration.subscribeThread") {
          publish = (length) => {
            const visibleTurnItems = Array.from({ length }, (_, index) => ({
              item: { id: "reply-" + index, type: "assistant_message", text: "Hello" },
            }));
            send({ kind: "snapshot", projection: { thread, visibleTurnItems } });
          };
          publish(5);
        } else {
          socket.send(
            JSON.stringify({ _tag: "Exit", requestId: id, exit: { _tag: "Success", value: {} } }),
          );
        }
      });
    });
    await page.route(origin + "/**", async (route) => {
      const request = route.request();
      const path = new URL(request.url()).pathname;
      const file = files.get(path);
      if (file) return route.fulfill({ path: file[0], contentType: file[1] });
      const reply = (json, status = 200) => route.fulfill({ json, status });
      if (path === "/api/auth/session")
        return reply({
          authenticated: true,
          sessionId: "fixture",
          permissions: ["orchestration:read", "orchestration:operate"],
        });
      if (path === "/api/auth/websocket-ticket/rpc") return reply({ ticket: "fixture" });
      if (path === "/api/voice/synthesis/local/prepare") {
        requests.push("prepare");
        assert.deepEqual(request.postDataJSON(), { model: "piper-lessac" });
        await prepare.promise;
        ready = true;
        if (retry && requests.length === 1) return reply({ reason: "speech_busy" }, 400);
        return route.fulfill({ status: 204 });
      }
      if (path === "/api/voice/synthesis/local/stream") {
        requests.push("stream");
        if (!ready) return reply({ reason: "speech_busy" }, 400);
        if (cancel && requests.length === 2) {
          await releaseA.promise;
          await reply({ token: "cancelled" });
          returnedA = true;
          return;
        }
        // Keep the same browser/media deadline but exceed it in synthesis.
        synthesis = delay(cancel ? 250 : retry ? 10 : 7150);
        return reply({ token: "fixture" });
      }
      if (path === "/api/voice/synthesis/timings") {
        if (request.postDataJSON().token !== "fixture") requests.push("stale timings");
        await synthesis;
        return reply({ words: [], done: true, durationSeconds: 1 });
      }
      if (path === "/api/voice/synthesis/audio") {
        if (new URL(request.url()).searchParams.get("token") !== "fixture")
          requests.push("stale audio");
        await synthesis;
        return route.fulfill({ path: clip, contentType: "audio/mpeg" });
      }
      return route.abort();
    });
    await page.goto(origin + "/thread/demo");
    await page.locator(".assistant.message").nth(4).waitFor();
    if (speaker !== "local") {
      assert.deepEqual(requests, []);
    } else if (cancel) {
      // A returns its ticket only after B has requested its own audio. A must
      // neither consume that ticket nor re-create a player after being stopped.
      const row = page.locator(".assistant.message");
      const button = (index, name) => row.nth(index).getByRole("button", { name, exact: true });
      prepare.resolve();
      const first = page.waitForRequest(origin + "/api/voice/synthesis/local/stream");
      await button(0, "읽기").click();
      await first;
      await button(0, "중지").click();
      const second = page.waitForRequest(
        (req) => new URL(req.url()).pathname === "/api/voice/synthesis/audio",
      );
      await Promise.all([
        playMessage(page, button(1, "읽기"), origin),
        second.then(() => releaseA.resolve()),
      ]);
      await button(1, "읽기").waitFor();
      assert.equal(returnedA, true);
      assert.equal(await button(0, "읽기").count(), 1);
      assert.equal(await row.locator("audio").count(), 0);
      assert.deepEqual(requests, ["prepare", "stream", "stream"]);
    } else {
      const read = page.getByRole("button", { name: "읽기", exact: true }).first();
      await Promise.all([
        playMessage(page, read, origin),
        (async () => {
          await page.getByRole("button", { name: "중지", exact: true }).waitFor();
          assert.deepEqual(requests, ["prepare"]);
          prepare.resolve();
        })(),
      ]);
      assert.deepEqual(requests, ["prepare", "stream"]);
      if (!retry) {
        // Same model at 239,999 ms is still warm. At exactly four minutes,
        // the next reply should prepare it again, like the upstream reader.
        await page.clock.setFixedTime(new Date(initialTime + 239_999));
        publish(6);
        await page.locator(".assistant.message").nth(5).waitFor();
        assert.deepEqual(requests, ["prepare", "stream"]);
        await page.clock.setFixedTime(new Date(initialTime + 240_000));
      }
      const response = page.waitForResponse(origin + "/api/voice/synthesis/local/prepare");
      publish(retry ? 6 : 7);
      assert.equal((await response).status(), 204);
      assert.deepEqual(requests, ["prepare", "stream", "prepare"]);
    }
    ui.check();
  } finally {
    prepare.resolve();
    releaseA.resolve();
    await ui.browser.close();
  }
}

await check("off");
await check("system");
await check("openrouter");
await check("local", "retry");
await check("local", "cancel");
await check("local");
console.log(
  "OK  Wasm reader: local-only warmup, deduplication, 4 min expiry, retry, pending click, cancellation and slow synthesis",
);
