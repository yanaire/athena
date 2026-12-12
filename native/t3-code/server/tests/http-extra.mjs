import assert from "node:assert/strict";

export async function test({ session, stop, git, Effect }) {
  git("remote", "add", "origin", "https://github.com/sample/test.git");
  try {
    await session(function* ({ projectId, origin, cookie, client }) {
      yield* Effect.promise(async () => {
        const request = (data, headers = { cookie }) =>
          fetch(origin + "/api/pull-requests/diff", {
            method: "POST",
            headers: { origin, "content-type": "application/json", ...headers },
            body: JSON.stringify({
              projectId,
              host: "github.com",
              repository: "sample/test",
              number: 7,
              ...data,
            }),
          });
        const read = async (data) => {
          const response = await request(data);
          assert.equal(response.status, 200);
          return response.json();
        };
        assert.equal((await request({}, {})).status, 401);
        const full = await read({});
        assert.equal(full.truncated, false);
        assert.equal(full.nextCursor, null);
        assert.ok(full.patch.startsWith("diff --git a/src/test.rs b/src/test.rs"));
        const one = await read({ path: '경로 파일".md', cursor: "invalid" });
        assert.ok(one.patch.includes("+저장") && !one.patch.includes("src/test.rs"));
        const page = await read({ cursor: "2" });
        assert.equal(page.truncated, true);
        assert.deepEqual(page.omittedFileStats, [
          { path: "large.bin", additions: 35, deletions: 14 },
        ]);
        assert.ok(page.patch.includes("rename from docs/old.md\nrename to docs/renamed.md\n"));
        for (const bad of [
          { cursor: "text" },
          { path: "../hidden" },
          { commit: "--help" },
          { repository: "other/repo" },
        ]) {
          const response = await request(bad);
          assert.equal(response.status, 503);
          assert.equal((await response.json())._tag, "PullRequestOperationError");
        }
        console.log(
          "OK  Authenticated PR diff, cursor, rename, omitted binary stats, and exact non-ASCII paths",
        );
      });
    });
  } finally {
    await stop();
    git("remote", "remove", "origin");
  }
}

import { createServer } from "node:net";
import { once } from "node:events";
import { request } from "node:http";
import { randomBytes } from "node:crypto";

function handshake(origin, port, cookie) {
  return new Promise((ok, fail) => {
    const req = request(origin + "/api/preview/tunnel?port=" + port, {
      headers: {
        origin,
        cookie,
        connection: "Upgrade",
        upgrade: "websocket",
        "sec-websocket-version": "13",
        "sec-websocket-key": randomBytes(16).toString("base64"),
      },
    });
    req.on("error", fail);
    req.on("upgrade", (_, socket) => {
      socket.destroy();
      fail(new Error("Unexpected tunnel upgrade"));
    });
    req.on("response", (response) => {
      response.resume();
      ok(response);
    });
    req.end();
  });
}
async function linked(origin, owner, scopes) {
  const post = async (path, data) =>
    fetch(origin + "/api/auth/" + path, {
      method: "POST",
      headers: { origin, cookie: owner, "content-type": "application/json" },
      body: JSON.stringify(data),
    });
  const code = await (await post("pairing-token", { scopes })).json();
  const response = await post("browser-session", { credential: code.credential });
  assert.equal(response.status, 200);
  const { sessionId } = await response.json();
  return {
    cookie: response.headers.get("set-cookie").split(";")[0],
    revoke: () => post("clients/revoke", { sessionId }),
  };
}
async function tunnel(origin, port, cookie) {
  const { ticket } = await (
    await fetch(origin + "/api/auth/websocket-ticket/media", {
      method: "POST",
      headers: { cookie },
    })
  ).json();
  const ws = new WebSocket(
    origin.replace("http", "ws") + "/api/preview/tunnel?port=" + port + "&wsTicket=" + ticket,
  );
  ws.binaryType = "arraybuffer";
  const closed = once(ws, "close");
  await once(ws, "open", { signal: AbortSignal.timeout(3000) });
  const data = randomBytes(96 * 1024);
  const chunks = [];
  const echoed = new Promise(
    (ok) =>
      (ws.onmessage = (e) => {
        chunks.push(Buffer.from(e.data));
        if (chunks.reduce((sum, c) => sum + c.length, 0) >= data.length) ok(Buffer.concat(chunks));
      }),
  );
  ws.send(data);
  assert.deepEqual(await echoed, data);
  return { closed, ws };
}
export async function preview({ session, stop, Effect }) {
  const clients = new Set();
  const echo = createServer((socket) => {
    clients.add(socket);
    socket.on("error", () => {});
    socket.on("close", () => clients.delete(socket));
    socket.pipe(socket);
  });
  echo.listen(0, "127.0.0.1");
  await once(echo, "listening");
  const port = echo.address().port;
  try {
    await session(function* ({ origin, cookie, client, config }) {
      const enable = (value) =>
        client["server.updateSettings"]({ patch: { enablePreviewTunnel: value } });
      yield* enable(true);
      const first = yield* Effect.promise(async () => {
        assert.equal(config.environment.capabilities.previewTunnelSetting, true);
        const limited = await linked(origin, cookie, ["orchestration:read"]);
        const forbidden = await handshake(origin, port, limited.cookie);
        assert.equal(forbidden.statusCode, 403);
        const self = await handshake(origin, new URL(origin).port, cookie);
        assert.equal(self.statusCode, 403);
        assert.equal(self.headers["x-t3-tunnel-port-refused"], "1");
        assert.equal((await handshake(origin, 0, cookie)).statusCode, 400);
        return tunnel(origin, port, cookie);
      });
      yield* enable(false);
      yield* Effect.promise(async () => {
        await first.closed;
        const denied = await handshake(origin, port, cookie);
        assert.equal(denied.statusCode, 403);
        assert.equal(denied.headers["x-t3-tunnel-disabled"], "1");
      });
      yield* enable(true);
      yield* Effect.promise(async () => {
        const operator = await linked(origin, cookie, ["terminal:operate"]);
        const second = await tunnel(origin, port, operator.cookie);
        assert.equal((await operator.revoke()).status, 200);
        await second.closed;
        for (const socket of clients) socket.destroy();
        await new Promise((done) => echo.close(done));
        const dead = await handshake(origin, port, cookie);
        assert.equal(dead.statusCode, 404);
        assert.equal(dead.headers["x-t3-tunnel-port-refused"], "1");
        console.log(
          "OK  Loopback preview streaming, session revocation, live disable, terminal permissions and refusal markers",
        );
      });
      yield* enable(config.settings.enablePreviewTunnel !== false);
    });
  } finally {
    for (const socket of clients) socket.destroy();
    if (echo.listening) echo.close();
    await stop();
  }
}
