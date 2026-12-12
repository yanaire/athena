// Exercise browser metadata, a real Chromium subprocess and the original
// client transport entirely against a loopback fixture. No personal profile.
import { createServer } from "node:http";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { randomUUID } from "node:crypto";
import assert from "node:assert/strict";

async function view(origin, cookie, ref, extra = {}) {
  const res = await fetch(origin + "/api/auth/websocket-ticket/media", {
    method: "POST",
    headers: { cookie },
  });
  assert.equal(res.status, 200);
  const query = new URLSearchParams({ ...ref, ...extra, wsTicket: (await res.json()).ticket });
  const ws = new WebSocket(origin.replace("http", "ws") + "/api/preview-stream/ws?" + query);
  const events = [];
  ws.binaryType = "arraybuffer";
  ws.addEventListener("message", (msg) => {
    if (typeof msg.data === "string") events.push(JSON.parse(msg.data));
    else {
      events.push({ type: "jpeg", bytes: new Uint8Array(msg.data) });
      if (ws.readyState === 1) ws.send(JSON.stringify({ type: "ack" }));
    }
  });
  const next = async (check) => {
    for (let i = 0; i < 240; i++) {
      const index = events.findIndex(check);
      if (index >= 0) return events.splice(index, 1)[0];
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    throw Error(
      "Timed out waiting for " +
        check +
        " (" +
        ws.readyState +
        "). Received " +
        events.map((v) => v.type + ":" + (v.controller || v.message || "")).slice(0, 16),
    );
  };
  return { send: (v) => ws.send(JSON.stringify(v)), close: () => ws.close(), next };
}
export async function browserTest({ session, launch, Effect, stop, env }) {
  const ready = Promise.withResolvers();
  const fixture = createServer((req, res) => {
    if (req.url === "/report") {
      res.setHeader("content-type", "text/csv");
      res.setHeader("content-disposition", 'attachment; filename="Q3 report.csv"');
      res.end("report contents");
      return;
    }
    if (req.url === "/ready") {
      ready.resolve();
      res.end("ok");
      return;
    }
    res.setHeader("content-type", "text/html");
    res.end(
      '<title>Fixture</title><button style="width:250px;height:80px" onclick="location.href=\'/selected#done\'">Select</button><p id="status">Test page</p><input value="original" aria-label="Name"><input type="file" id="file" accept=".json" style="position:fixed;top:129px;left:8px"><a href="/report" style="position:fixed;top:170px;left:8px">Download report</a><a target="_blank" rel="opener" href="/new" style="position:fixed;left:8px;top:252px">New window</a><select id="options" style="position:fixed;top:212px;left:8px" onchange="document.title=this.value"><option>First</option><option value="two">Second</option></select>',
    );
  });
  fixture.listen(0, "127.0.0.1");
  await once(fixture, "listening");
  const url = "http://127.0.0.1:" + fixture.address().port;
  env.T3_TEST_PAGE = url;
  try {
    await session(function* ({ client, config, origin, cookie, projectId, first, wait }) {
      const threadId = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, threadId, "browser owner"));
      yield* wait(threadId, (p) => p.runs[0]?.completedAt);
      const base = { threadId };
      const list = () => client["preview.list"](base);
      const open = (payload) => client["preview.open"]({ ...base, ...payload });
      assert.ok(yield* Effect.isFailure(open({ url: "file:///private/sample.txt" })));
      const desktop = yield* open({ runtime: "desktop", url: "localhost:5173" });
      const reference = { threadId, tabId: desktop.tabId };
      assert.equal(desktop.navStatus.url, "http://localhost:5173/");
      yield* client["preview.reportStatus"]({
        ...reference,
        navStatus: { _tag: "Success", url, title: "Ready" },
        canGoForward: false,
        canGoBack: true,
      });
      const resized = yield* client["preview.resize"]({
        ...reference,
        viewport: { _tag: "freeform", width: 520, height: 340 },
      });
      assert.equal(resized.viewport.height, 340);
      assert.ok(resized.canGoBack);
      const scaled = yield* client["preview.adjust"]({
        ...reference,
        colorScheme: "dark",
        zoomFactor: 1.5,
      });
      assert.equal(scaled.colorScheme, "dark");
      assert.equal((yield* list()).sessions.length, 1);
      yield* client["preview.close"](base);
      assert.equal((yield* list()).sessions.length, 0);
      assert.ok(yield* Effect.isFailure(client["preview.adjust"](reference)));
      const profileId = randomUUID();
      yield* client["preview.reportProfiles"]({
        defaultProfileId: "default",
        profiles: [
          { id: "default", name: "Main", kind: "persistent" },
          { id: profileId, name: "Guest", kind: "incognito" },
        ],
      });
      assert.equal(
        yield* first("subscribeHtmlPreviewTheme", {
          threadId,
          theme: { appearance: "light", colors: { "--accent": "#f90" } },
        }),
        true,
      );
      const discovered = yield* first("subscribeDiscoveredLocalServers", { configuredUrls: [url] });
      assert.ok(discovered.servers.some((v) => v.port === fixture.address().port));
      console.log("OK  Preview metadata, navigation, profile, theme, local URL and close");
      if (!config.environment.capabilities.serverBrowser) return;
      const current = yield* open({
        runtime: "server",
        profileId,
        url,
        viewport: { _tag: "freeform", width: 700, height: 450 },
      });
      assert.ok(current.headless);
      const ref = { threadId, tabId: current.tabId };
      assert.ok(yield* Effect.isFailure(client["preview.clearProfile"]({ profileId })));
      const waitFor = (predicate) =>
        Effect.gen(function* () {
          for (let i = 0; i < 70; i++) {
            const result = (yield* list()).sessions[0];
            if (predicate(result)) return result;
            yield* Effect.sleep("60 millis");
          }
          assert.fail("Navigation timed out");
        });
      yield* waitFor((v) => v.navStatus._tag === "Success");
      const socket = yield* Effect.promise(() => view(origin, cookie, ref));
      const spectator = yield* Effect.promise(() =>
        view(origin, cookie, ref, { interactive: false }),
      );
      try {
        const next = (test) => Effect.promise(() => socket.next(test));
        const ctrl = yield* next((v) => v.type === "control");
        assert.equal(ctrl.canOperate, true);
        const readonly = yield* Effect.promise(() => spectator.next((v) => v.type === "control"));
        assert.equal(readonly.canOperate, false);
        spectator.send({ type: "takeControl" });
        socket.send({ type: "takeControl" });
        const { generation } = yield* next((v) => v.controller === "you");
        const jpeg = yield* next((v) => v.type === "jpeg");
        assert.deepEqual([...jpeg.bytes.slice(0, 3)], [255, 216, 255]);
        assert.ok(
          yield* Effect.isFailure(client["preview.resize"]({ ...ref, viewport: { _tag: "fill" } })),
        );
        for (const action of ["down", "up"])
          socket.send({ type: "mouse", button: "left", x: 50, y: 30, action, generation });
        yield* waitFor((v) => v.navStatus.url?.includes("/selected") && v.canGoBack);
        socket.send({ type: "history", delta: -1, generation });
        yield* waitFor((v) => v.canGoForward && v.navStatus.url === url + "/");
        const clickAt = (x, y) => {
          for (const action of ["down", "up"])
            socket.send({ type: "mouse", button: "left", x, y, action, generation });
        };
        clickAt(20, 222);
        const options = yield* next((v) => v.type === "selectMenu");
        assert.equal(options.options[1].label, "Second");
        socket.send({ type: "selectMenu", id: options.id, index: 1 });
        yield* next((v) => v.type === "selectMenuClosed");
        clickAt(40, 140);
        const chooser = yield* next((v) => v.type === "fileChooser");
        assert.equal(chooser.accept, ".json");
        const upload = (credential, key = chooser.id) =>
          Effect.promise(async () => {
            const form = new FormData();
            form.append(
              "file",
              new File(['{"ok":true}'], "demo.json", { type: "application/json" }),
            );
            const body = new Request(origin, { method: "POST", body: form });
            return (
              await fetch(
                origin +
                  "/api/preview-stream/upload?" +
                  new URLSearchParams({ ...ref, chooser: key }),
                {
                  method: "POST",
                  headers: { cookie: credential, "content-type": body.headers.get("content-type") },
                  body: await body.arrayBuffer(),
                },
              )
            ).status;
          });
        const other = yield* Effect.promise(async () => {
          const pair = await fetch(origin + "/api/auth/pairing-token", {
            method: "POST",
            headers: { cookie, "content-type": "application/json" },
            body: "{}",
          });
          const login = await fetch(origin + "/api/auth/browser-session", {
            method: "POST",
            headers: { origin, "content-type": "application/json" },
            body: JSON.stringify({ credential: (await pair.json()).credential }),
          });
          return login.headers.get("set-cookie").split(";")[0];
        });
        assert.equal(yield* upload(""), 401);
        assert.equal(yield* upload(other), 409);
        assert.equal(yield* upload(cookie, "stale"), 409);
        assert.equal(yield* upload(cookie), 204);
        assert.equal((yield* next((v) => v.type === "fileChooserClosed")).id, chooser.id);
        assert.equal(yield* upload(cookie), 409);
        socket.send({ type: "nativeFiles", paths: [], id: "expired" });
        yield* next((v) => v.type === "error" && v.message === "Native viewer required");
        clickAt(35, 181);
        const dl = yield* next((v) => v.type === "download");
        assert.equal(dl.fileName, "Q3 report.csv");
        const getFile = (id, secret) =>
          Effect.promise(() =>
            fetch(origin + "/api/preview-stream/download?" + new URLSearchParams({ ...ref, id }), {
              headers: { cookie: secret },
            }),
          );
        assert.equal((yield* getFile(dl.id, "")).status, 401);
        assert.equal((yield* getFile("unknown", cookie)).status, 404);
        const response = yield* getFile(dl.id, cookie);
        assert.equal(
          response.headers.get("content-disposition"),
          'attachment; filename="Q3 report.csv"',
        );
        assert.equal(yield* Effect.promise(() => response.text()), "report contents");
        console.log(
          "OK  Authenticated file transfers, cross-session and stale chooser rejection, native path isolation",
        );
        clickAt(37, 261);
        const child = yield* next((v) => v.type === "popup");
        const row = (yield* list()).sessions.find((v) => v.tabId === child.tabId);
        assert.equal(row.openerTabId, current.tabId);
        yield* client["preview.close"]({ ...base, tabId: child.tabId });
        console.log("OK  Native select and browser popup adoption");
        socket.send({ type: "releaseControl" });
        yield* next((v) => v.controller === "unclaimed");
        console.log(
          "OK  Isolated Chromium, authenticated JPEG stream, read-only viewer, control and history",
        );
      } finally {
        socket.close();
        spectator.close();
      }
      yield* client["preview.close"](ref);
      yield* client["preview.clearProfile"]({ profileId });
      const checkTurn = (tid) =>
        Effect.gen(function* () {
          const done = yield* wait(tid, (p) => p.runs[0]?.completedAt);
          const reason =
            done.runs[0].status === "completed"
              ? null
              : readFileSync(env.FIXTURE_LOG, "utf8")
                  .split("Tool fixture failure: ")
                  .slice(1)
                  .at(-1);
          assert.equal(
            done.runs[0].status,
            "completed",
            reason || JSON.stringify(done.turnItems.at(-1)?.failure),
          );
        });
      const html = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, html, "mcp-html"));
      yield* checkTurn(html);
      const rendered = yield* wait(html, (p) =>
        p.turnItems.some((i) => i.output?.structuredContent?.htmlRender),
      );
      const { attachmentId } = rendered.turnItems.find(
        (i) => i.output?.structuredContent?.htmlRender,
      ).output.structuredContent.htmlRender;
      yield* client["attachments.delete"]({ attachmentId });
      const asset = yield* client["assets.createUrl"]({
        resource: { _tag: "attachment", attachmentId },
      });
      const page = yield* Effect.promise(() => fetch(origin + asset.relativeUrl));
      assert.equal(page.status, 200);
      assert.ok(page.headers.get("content-security-policy").includes("sandbox allow-scripts"));
      assert.ok((yield* Effect.promise(() => page.text())).includes("inline-ok"));
      console.log(
        "OK  Sandboxed HTML preview, console, responsive heights and persisted render attachment",
      );
      const agent = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, agent, "mcp-preview"));
      yield* checkTurn(agent);
      const tabs = (yield* client["preview.list"]({ threadId: agent })).sessions;
      assert.equal(tabs.length, 2);
      const after = yield* Effect.promise(() =>
        view(origin, cookie, { threadId: agent, tabId: tabs[0].tabId }),
      );
      try {
        assert.equal(
          (yield* Effect.promise(() => after.next((v) => v.type === "control"))).controller,
          "unclaimed",
        );
      } finally {
        after.close();
      }
      console.log(
        "OK  MCP actions, screenshot, stale element references, MP4 recording and turn cleanup",
      );
      const take = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, take, "mcp-preview-take"));
      yield* Effect.promise(() => ready.promise);
      const tab = (yield* client["preview.list"]({ threadId: take })).sessions[0];
      const live = yield* Effect.promise(() =>
        view(origin, cookie, { threadId: take, tabId: tab.tabId }),
      );
      try {
        yield* Effect.promise(() => live.next((v) => v.controller === "agent"));
        live.send({ type: "takeControl" });
        yield* Effect.promise(() => live.next((v) => v.controller === "you"));
        yield* checkTurn(take);
      } finally {
        live.close();
      }
      yield* client["preview.close"]({ threadId: take });
      yield* client["preview.close"]({ threadId: agent });
      yield* client["server.updateSettings"]({ patch: { enableAgentBrowserAccess: false } });
      const off = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, off, "mcp-preview-off"));
      yield* checkTurn(off);
      yield* client["server.updateSettings"]({ patch: { enableAgentBrowserAccess: true } });
      console.log(
        "OK  Human takeover interrupts the agent, allows snapshots and honors access settings",
      );
    });
  } finally {
    delete env.T3_TEST_PAGE;
    fixture.close();
    fixture.closeAllConnections();
    await stop();
  }
}
