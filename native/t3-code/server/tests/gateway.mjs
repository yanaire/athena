// Local OAuth issuer + MCP resource server. No account, browser or network service.
import { createServer } from "node:http";
import { createHash, randomUUID } from "node:crypto";
import { once } from "node:events";
import assert from "node:assert/strict";
export async function gatewayTest({ session, launch, Effect, stop }) {
  let origin,
    redirect,
    challenge,
    refresh = 0,
    denied = 0,
    requests = 0;
  const upstream = createServer(async (req, res) => {
    const reply = (status, data, headers = {}) => {
      res.writeHead(status, { "content-type": "application/json", ...headers });
      res.end(JSON.stringify(data));
    };
    if (req.url === "/.well-known/oauth-protected-resource/mcp") {
      return reply(200, {
        resource: origin + "/mcp",
        authorization_servers: [origin + "/issuer"],
        scopes_supported: ["read"],
      });
    }
    if (req.url === "/.well-known/oauth-authorization-server/issuer") {
      return reply(200, {
        issuer: origin + "/issuer",
        authorization_endpoint: origin + "/authorize",
        token_endpoint: origin + "/token",
        registration_endpoint: origin + "/register",
        code_challenge_methods_supported: ["S256"],
      });
    }
    if (req.url === "/favicon.ico") {
      res.writeHead(200);
      return res.end(Buffer.from([0, 0, 1, 0, 0, 0]));
    }
    let body = "";
    for await (const part of req) body += part;
    if (req.url === "/register") {
      redirect = JSON.parse(body).redirect_uris[0];
      return reply(201, { client_id: "client", client_secret: "issued-private" });
    }
    if (req.url === "/token") {
      const form = new URLSearchParams(body);
      assert.equal(
        req.headers.authorization,
        "Basic " + Buffer.from("client:issued-private").toString("base64"),
      );
      assert.equal(form.get("resource"), origin + "/mcp");
      if (form.get("grant_type") === "refresh_token") {
        assert.equal(form.get("refresh_token"), "refresh-private");
        refresh++;
        return reply(200, {
          access_token: "local-private",
          expires_in: 3500,
          token_type: "bearer",
        });
      }
      assert.equal(form.get("code"), "one-time-code");
      assert.equal(form.get("redirect_uri"), redirect);
      assert.equal(
        createHash("sha256").update(form.get("code_verifier")).digest("base64url"),
        challenge,
      );
      return reply(200, {
        access_token: "stale-private",
        refresh_token: "refresh-private",
        expires_in: 3000,
      });
    }
    if (req.url === "/mcp") {
      if (req.headers.authorization === "Bearer stale-private") {
        denied++;
        return reply(401, {});
      }
      assert.equal(req.headers.authorization, "Bearer local-private");
      assert.equal(req.headers["x-project"], "project");
      assert.equal(req.headers["x-local"], undefined);
      const q = JSON.parse(body);
      requests++;
      if (q.method !== "initialize") assert.equal(req.headers["mcp-session-id"], "id-1");
      return reply(
        200,
        { jsonrpc: "2.0", id: q.id, result: { ok: true } },
        { "mcp-session-id": "id-1", "set-cookie": "do-not-forward" },
      );
    }
    reply(404, {});
  });
  upstream.listen(0, "127.0.0.1");
  await once(upstream, "listening");
  origin = "http://127.0.0.1:" + upstream.address().port;
  try {
    const server = "upstream";
    const entry = {
      enabled: true,
      transport: {
        type: "http",
        url: origin + "/mcp",
        headers: [{ name: "X-Project", value: "project", sensitive: false }],
      },
    };
    await session(function* ({ client }) {
      yield* client["server.updateSettings"]({
        patch: { mcpGatewayEnabled: true, mcpServers: { [server]: entry } },
      });
      const list = yield* client["mcpGateway.servers"]({});
      assert.equal(list.enabled, true);
      assert.equal(list.servers[0].signIn, "signed-out");
      assert.match((yield* client["mcpGateway.serverIcons"]({})).icons.upstream, /^data:image/);
      const start = yield* client["mcpGateway.signIn.start"]({ server });
      const url = new URL(start.authorizationUrl);
      assert.equal(url.origin, origin);
      assert.equal(url.searchParams.get("scope"), "read");
      assert.equal(url.searchParams.get("redirect_uri"), redirect);
      challenge = url.searchParams.get("code_challenge");
      const callbackUrl = redirect + "?code=one-time-code&state=" + url.searchParams.get("state");
      const attempt = (cb) => client["mcpGateway.signIn.complete"]({ server, callbackUrl: cb });
      assert.ok(yield* Effect.isFailure(attempt(callbackUrl + "wrong")));
      assert.ok(yield* Effect.isFailure(attempt(callbackUrl.replace("/callback", "/wrong"))));
      assert.ok((yield* attempt(callbackUrl)).signedInAt);
      assert.ok(yield* Effect.isFailure(attempt(callbackUrl)));
    });
    await stop();
    await session(function* ({ client, projectId, wait, send }) {
      const list = yield* client["mcpGateway.servers"]({});
      assert.equal(list.servers[0].signIn, "signed-in");
      assert.ok(!JSON.stringify(list).includes("private"));
      const threadId = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, threadId, "test-gateway"));
      const p = yield* wait(
        threadId,
        (p) => p.runtimeRequests.length || p.runs[0].completedAt !== null,
      );
      assert.equal(
        p.runtimeRequests[0]?.status,
        "pending",
        JSON.stringify(p.turnItems.at(-1)?.failure),
      );
      assert.equal(refresh, 1);
      assert.equal(denied, 1);
      assert.equal(requests, 2);
      const providerThreadId = p.runs[0].providerThreadId;
      const login = yield* client["provider.mcpSignIn.start"]({
        server,
        threadId,
        providerThreadId,
      });
      assert.equal(login.authorizationUrl, null);
      assert.ok(login.signedInAt);
      yield* client["mcpGateway.signOut"]({ server });
      yield* send(threadId, {
        type: "runtime-request.respond",
        requestId: p.runtimeRequests[0].id,
        decision: "accept",
      });
      const done = yield* wait(threadId, (p) => p.runs[0].completedAt !== null);
      assert.equal(done.runs[0].status, "completed");
      assert.equal(requests, 2);
      yield* client["server.updateSettings"]({
        patch: { mcpGatewayEnabled: false, mcpServers: { [server]: null } },
      });
    });
    await stop();
    console.log(
      "OK  MCP stdio bridge, issuer metadata, PKCE, single-use callback, restart, session binding, refresh and sign-out",
    );
  } finally {
    upstream.closeAllConnections();
    upstream.close();
  }
}
