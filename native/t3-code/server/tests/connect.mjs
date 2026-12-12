import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { resolve } from "node:path";
import { createServer, request } from "node:http";
import { chmod, copyFile, writeFile, rm } from "node:fs/promises";
import { readFileSync } from "node:fs";
import { createHash, generateKeyPairSync, randomUUID, sign, verify } from "node:crypto";
import { once } from "node:events";
import { join } from "node:path";
import assert from "node:assert/strict";

const source = resolve(process.env.T3_SOURCE || "../..", "packages/contracts");
const require = createRequire(join(source, "package.json"));
const schema = await import(pathToFileURL(require.resolve("effect/Schema")));
const relaySchemas = await import(pathToFileURL(join(source, "src/relay.ts")));
const decodeActivity = schema.decodeUnknownSync(
  schema.toCodecJson(relaySchemas.RelayAgentActivityPublishProofPayload),
);
const enc = (obj) => Buffer.from(JSON.stringify(obj)).toString("base64url");
const decode = (s) => JSON.parse(Buffer.from(s, "base64url"));
const hash = (text) => createHash("sha256").update(text).digest("base64url");
const time = () => Math.floor(Date.now() / 1000);
function jwt(pair, type, payload) {
  const raw = enc({ typ: type, alg: "EdDSA" }) + "." + enc(payload);
  return raw + "." + sign(null, Buffer.from(raw), pair.privateKey).toString("base64url");
}
function validate(token, type, key) {
  const [h, p, sig] = token.split(".");
  assert.deepEqual(decode(h), { alg: "EdDSA", typ: type });
  const data = decode(p);
  assert.ok(
    verify(
      null,
      Buffer.from(h + "." + p),
      key || data.environmentPublicKey,
      Buffer.from(sig, "base64url"),
    ),
  );
  return data;
}
function device() {
  const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const { x, y } = publicKey.export({ format: "jwk" });
  const jwk = { crv: "P-256", kty: "EC", x, y };
  return {
    thumb: hash(JSON.stringify(jwk)),
    proof: (url, method = "POST", access) => {
      const msg =
        enc({ typ: "dpop+jwt", alg: "ES256", jwk }) +
        "." +
        enc({
          htm: method,
          htu: url,
          jti: randomUUID(),
          iat: time(),
          ...(access ? { ath: hash(access) } : {}),
        });
      return (
        msg +
        "." +
        sign("sha256", Buffer.from(msg), { key: privateKey, dsaEncoding: "ieee-p1363" }).toString(
          "base64url",
        )
      );
    },
  };
}
function awaitCode({ requestId, hostKeyThumbprint }) {
  const bytes = createHash("sha256")
    .update("t3-host-request-code-v1:" + requestId + ":" + hostKeyThumbprint)
    .digest();
  let bits = bytes.readUIntBE(0, 5),
    out = "";
  for (let shift = 35; shift >= 0; shift -= 5)
    out += "0123456789ABCDEFGHJKMNPQRSTVWXYZ"[Math.floor(bits / 2 ** shift) % 32];
  return out.slice(0, 4) + "-" + out.slice(4);
}
async function exchange(origin, token, device) {
  const url = origin + "/oauth/token";
  const body = new URLSearchParams({
    grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
    subject_token_type: "urn:t3:params:oauth:token-type:environment-bootstrap",
    subject_token: token,
    requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
    client_label: "Test phone",
  });
  const response = await fetch(url, {
    method: "POST",
    body,
    headers: device ? { dpop: device.proof(url) } : {},
  });
  return { code: response.status, data: await response.json() };
}
function external(origin, path, headers = {}, body) {
  const url = new URL(path, origin);
  return new Promise((ok, fail) => {
    const req = request(
      url,
      {
        method: body === undefined ? "GET" : "POST",
        headers: { host: "session.invalid", ...headers },
      },
      (res) => {
        const chunks = [];
        res.on("data", (d) => chunks.push(d));
        res.on("end", () =>
          ok({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }),
        );
      },
    );
    req.on("error", fail);
    req.end(body);
  });
}

export async function test({ session, root, env, stop, Effect, Stream, launch, dispatch }) {
  const awaitGuest = await import("./guest.mjs");
  const executable = join(root, "test-relay");
  const file = join(root, "test-relay-config");
  const previous = env.T3CODE_CLOUDFLARED_PATH;
  env.T3CODE_CLOUDFLARED_PATH = executable;
  env.T3_TEST_RELAY = file;
  const { version } = JSON.parse(
    readFileSync(new URL("../contracts/relay.json", import.meta.url), "utf8"),
  );
  await writeFile(file, JSON.stringify({ version: "2020.1.1" }));
  await copyFile(new URL("./relay-peer.mjs", import.meta.url), executable);
  await chmod(executable, 0o700);
  const pair = generateKeyPairSync("ed25519");
  let stateKey,
    envId,
    unexpected,
    registered = 0,
    wakes = 0,
    relayUrl,
    observed;
  const cli = async (...args) =>
    JSON.parse(
      (
        await promisify(execFile)(
          resolve(process.env.T3_SERVER_BINARY || "target/debug/t3-server", "../t3"),
          ["--base-dir", join(root, "state"), "--json", "connect", ...args],
          { env },
        )
      ).stdout,
    );
  let active,
    approved = false,
    cancelled = false;
  const cards = [],
    stamps = new Set();
  let throttle = true;
  const peer = createServer(async (req, res) => {
    const reply = (obj, status = 200) => {
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(obj));
    };
    try {
      assert.equal(req.method, "POST");
      const base = "/v1/environments/" + envId + "/";
      let raw = "";
      for await (const chunk of req) raw += chunk;
      if (req.url === base + "hooks/wake") {
        assert.equal(req.headers.authorization, "Bearer fake-login");
        assert.equal(raw, "");
        wakes++;
        return reply({ pending: true });
      }
      const body = JSON.parse(raw);
      if (req.url.startsWith("/v1/host-requests")) {
        assert.equal(req.headers.authorization, undefined);
        const op = req.url.split("/").at(-1);
        const link = op === "link";
        const data = validate(
          body.proof,
          link ? "t3-env-link+jwt" : "t3-env-host-request+jwt",
          stateKey,
        );
        assert.equal(data.aud, relayUrl);
        assert.equal(data.environmentId, envId);
        assert.equal(data.sub, envId);
        assert.equal(data.exp - data.iat, 300);
        if (link) {
          assert.equal(data.challenge, "approved-challenge");
          assert.equal(data.endpoint.httpBaseUrl, observed);
          assert.equal(approved, true);
          return reply({
            ok: true,
            relayIssuer: relayUrl,
            environmentId: envId,
            cloudUserId: "u1",
            environmentCredential: "fake-login",
            cloudMintPublicKey: pair.publicKey.export({ format: "pem", type: "spki" }),
            endpointRuntime: {
              providerKind: "cloudflare_tunnel",
              connectorToken: "fake-tunnel",
              tunnelId: "tunnel-id",
            },
          });
        }
        if (op === "host-requests") {
          assert.equal(data.action, "create");
          assert.equal(data.address, "sample@example.invalid");
          assert.equal(data.managedTunnelsEnabled, true);
          assert.ok(data.reported.hostName);
          active = {
            requestId: randomUUID(),
            status: "pending",
            challenge: null,
            expiresAt: new Date(Date.now() + 120000).toISOString(),
          };
          return reply(active);
        }
        assert.equal(data.requestId, active.requestId);
        assert.equal(data.action, op);
        if (op === "cancel") {
          cancelled = true;
          active.status = "cancelled";
          return reply(active);
        }
        if (op === "poll")
          return reply(
            approved ? { ...active, status: "approved", challenge: "approved-challenge" } : active,
          );
      }
      assert.equal(req.headers.authorization, "Bearer fake-login");
      if (req.url.startsWith(base + "threads/") && req.url.endsWith("/agent-activity")) {
        const data = validate(body.proof, "t3-env-activity+jwt", stateKey);
        decodeActivity(data);
        assert.equal(data.environmentId, envId);
        assert.equal(data.sub, envId);
        assert.equal(data.iss, "t3-env:" + envId);
        assert.equal(data.aud, relayUrl);
        assert.equal(req.url, base + "threads/" + data.threadId + "/agent-activity");
        assert.ok(!stamps.has(data.jti));
        stamps.add(data.jti);
        assert.equal(data.exp - data.iat, 300);
        assert.deepEqual(data.state, body.state);
        if (body.state) {
          assert.equal(body.state.deepLink, "/threads/" + envId + "/" + data.threadId);
          assert.ok(!JSON.stringify(body).includes("안녕하세요"));
          assert.deepEqual(
            Object.keys(body.state).filter(
              (s) =>
                ![
                  "environmentId",
                  "threadId",
                  "phase",
                  "headline",
                  "projectTitle",
                  "threadTitle",
                  "modelTitle",
                  "updatedAt",
                  "deepLink",
                  "detail",
                ].includes(s),
            ),
            [],
          );
        }
        if (throttle && body.state?.phase === "waiting_for_approval") {
          throttle = false;
          return reply({ retryAfterSeconds: 1 }, 429);
        }
        cards.push({ id: data.threadId, phase: body.state?.phase, at: Date.now() });
        return reply({ ok: true, deliveries: [] });
      }
      if (req.url === base + "tunnel/recovery") {
        const proof = validate(body.proof, "t3-env-managed-tunnel-recovery+jwt", stateKey);
        assert.equal(proof.cloudUserId, "u1");
        assert.equal(proof.tunnelId, "tunnel-id");
        assert.equal(proof.action, "register");
        assert.equal(proof.origin.localHttpPort, Number(new URL(observed).port));
        registered++;
        return reply({ status: "ready" });
      }
      if (req.url === base + "link-preferences") return reply(body);
      if (req.url === base + "live-activity-preference") return reply({ ok: true });
      throw Error("Unexpected relay request " + req.url);
    } catch (e) {
      unexpected = e;
      reply({}, 500);
    }
  });
  peer.listen(0, "127.0.0.1");
  await once(peer, "listening");
  relayUrl = "http://127.0.0.1:" + peer.address().port;
  try {
    await session(function* ({ client, first, origin, cookie, wait, projectId, send }) {
      observed = origin;
      const state = () =>
        fetch(origin + "/api/connect/link-state", { headers: { cookie } }).then((r) => r.json());
      const post = async (path, body = {}, auth = cookie) => {
        const res = await fetch(origin + "/api/" + path, {
          method: "POST",
          headers: {
            origin,
            "content-type": "application/json",
            ...(auth ? { cookie: auth } : {}),
          },
          body: JSON.stringify(body),
        });
        return { status: res.status, body: await res.json().catch(() => null) };
      };
      const status = yield* client["cloud.getRelayClientStatus"]({});
      assert.equal(status.status, "missing");
      const rejected = yield* Effect.result(
        Stream.runCollect(client["cloud.installRelayClient"]({})),
      );
      assert.equal(rejected._tag, "Failure");
      yield* Effect.promise(() => writeFile(file, JSON.stringify({ version, origin })));
      const stages = yield* Stream.runCollect(client["cloud.installRelayClient"]({}));
      assert.equal(stages[0].stage, "checking");
      assert.equal(stages.at(-1).status.source, "override");
      assert.equal(stages.at(-1).status.version, version);
      const env = yield* Effect.promise(() =>
        fetch(origin + "/.well-known/t3/environment").then((r) => r.json()),
      );
      envId = env.environmentId;
      const cfg = {
        relayUrl,
        cloudUserId: "u1",
        environmentCredential: "fake-login",
        cloudMintPublicKey: pair.publicKey.export({ format: "pem", type: "spki" }),
        endpointRuntime: {
          providerKind: "cloudflare_tunnel",
          tunnelId: "tunnel-id",
          connectorToken: "fake-tunnel",
        },
      };
      const signed = yield* Effect.promise(() =>
        post("connect/link-proof", {
          challenge: "fixture-nonce",
          relayIssuer: relayUrl + "/",
          endpoint: {
            providerKind: "cloudflare_tunnel",
            httpBaseUrl: "https://session.invalid",
            wsBaseUrl: "wss://session.invalid",
          },
          origin: { localHttpHost: "other.invalid", localHttpPort: 1 },
        }),
      );
      assert.equal(signed.status, 200);
      const link = validate(signed.body, "t3-env-link+jwt");
      assert.equal(link.origin.localHttpPort, Number(new URL(origin).port));
      assert.equal(link.origin.localHttpHost, "127.0.0.1");
      assert.equal(link.aud, relayUrl);
      stateKey = link.environmentPublicKey;
      assert.equal(
        (yield* Effect.promise(() => post("connect/relay-config", cfg, null))).status,
        401,
      );
      assert.equal(
        (yield* Effect.promise(() => external(origin, "/.well-known/t3/environment"))).status,
        403,
      );
      const stored = yield* Effect.promise(() => post("connect/relay-config", cfg));
      assert.equal(stored.status, 200, unexpected?.message || JSON.stringify(stored.body));
      assert.equal(registered, 1);
      assert.equal(stored.body.endpointRuntimeStatus.status, "running");
      const ready = yield* Effect.promise(async () => {
        for (let n = 0; n < 100; n++) {
          const result = await state();
          if (result.tunnelHostname) return result;
          await new Promise((resolve) => setTimeout(resolve, 40));
        }
        throw Error("No registered tunnel");
      });
      assert.equal(ready.tunnelHostname, "session.invalid");
      assert.equal(ready.linkableHere, true);
      assert.ok(!JSON.stringify(ready).includes("fake-"));
      const desc = yield* Effect.promise(() => external(origin, "/.well-known/t3/environment"));
      assert.equal(desc.status, 200);
      assert.equal(JSON.parse(desc.body).environmentId, envId);
      assert.equal(
        (yield* Effect.promise(() =>
          external(origin, "/.well-known/t3/environment", { origin: "https://other.invalid" }),
        )).status,
        403,
      );
      const prefs = yield* Effect.promise(() =>
        post("connect/preferences", {
          publishAgentActivity: false,
          holdWebhooksWhileOffline: true,
        }),
      );
      assert.equal(prefs.body.holdWebhooksWhileOffline, true);
      assert.equal(
        (yield* Effect.promise(() =>
          post("connect/live-activity-preference", { liveActivitiesEnabled: true }),
        )).status,
        200,
      );
      console.log(
        "OK  Relay version, installer progress, Ed25519 link, loopback proof, tunnel registration and same origin",
      );
      const phone = device();
      const claim = (mint) => ({
        environmentId: envId,
        sub: "u1",
        aud: "t3-env:" + envId,
        iss: relayUrl,
        iat: time(),
        exp: time() + 90,
        jti: randomUUID(),
        nonce: randomUUID(),
        ...(mint
          ? {
              scope: ["environment:connect"],
              cnf: { jkt: phone.thumb },
              clientProofKeyThumbprint: phone.thumb,
            }
          : { scope: ["environment:status"] }),
      });
      const { task: hook } = yield* client["scheduledTasks.upsert"]({
        projectId,
        title: "Only when code matches",
        prompt: "Test",
        enabled: true,
        schedule: {
          type: "webhook",
          signature: null,
          maxDeliveryAgeMinutes: 5,
          filters: [{ path: "body.id", op: "exists" }],
        },
        interactionMode: "default",
        runtimeMode: "approval-required",
        workspaceStrategy: { type: "root" },
        modelSelection: { instanceId: "codex", model: "fixture" },
      });
      const submitHook = async (facts, signer = pair, change = {}) => {
        const proof = jwt(signer, "t3-relay-hook-delivery+jwt", facts);
        const res = await fetch(origin + hook.webhook.path, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            "x-t3-relay-delivery": proof,
            "x-t3-relay-delivery-id": facts.deliveryId,
            "x-t3-relay-received-at": facts.receivedAt,
            ...change,
          },
          body: "{}",
        });
        return {
          status: res.status,
          body: await res.json(),
          outcome: res.headers.get("x-t3-hook-outcome"),
        };
      };
      const held = {
        ...claim(false),
        hookId: hook.id,
        receivedAt: new Date(Date.now() - 12 * 60000).toISOString(),
        deliveryId: randomUUID(),
      };
      const expired = yield* Effect.promise(() => submitHook(held));
      assert.equal(expired.status, 410);
      assert.equal(expired.outcome, "expired");
      const duplicate = yield* Effect.promise(() => submitHook(held));
      assert.equal(duplicate.outcome, "duplicate");
      assert.equal(duplicate.body.deliveryId, "delivery:relay:" + held.deliveryId);
      const future = {
        ...held,
        deliveryId: randomUUID(),
        receivedAt: new Date(Date.now() + 500000).toISOString(),
      };
      const clamped = yield* Effect.promise(() => submitHook(future));
      assert.equal(clamped.outcome, "filtered");
      assert.equal(clamped.body.deliveryId, "delivery:relay:" + future.deliveryId);
      for (const test of [
        () => submitHook({ ...held, hookId: "another" }),
        () => submitHook(held, generateKeyPairSync("ed25519")),
        () => submitHook({ ...held, exp: time() - 1 }),
        () => submitHook({ ...held, iat: time() - 26 * 3600 }),
        () => submitHook(held, pair, { "x-t3-relay-delivery-id": "tampered" }),
      ]) {
        const direct = yield* Effect.promise(test);
        assert.equal(direct.outcome, "filtered");
        assert.ok(!direct.body.deliveryId.includes("relay:"));
      }
      const deliveries = (yield* client["scheduledTasks.listWebhookDeliveries"]({
        id: hook.id,
        acceptAnyOutcome: true,
      })).deliveries;
      assert.equal(deliveries.length, 7);
      assert.ok(deliveries.every((row) => new Date(row.receivedAt) <= new Date()));
      assert.equal(deliveries.at(-1).receivedAt, held.receivedAt);
      yield* client["scheduledTasks.delete"]({ id: hook.id });
      console.log(
        "OK  Signed held hooks, expiry, future receipt clamp, delivery replay and untrusted headers",
      );
      const signedPost = (data, mint = false, signer = pair) =>
        post(
          "t3-connect/" + (mint ? "mint-credential" : "health"),
          { proof: jwt(signer, mint ? "t3-cloud-mint+jwt" : "t3-cloud-health+jwt", data) },
          null,
        );
      const health = claim(false);
      const online = yield* Effect.promise(() => signedPost(health));
      assert.equal(online.status, 200);
      assert.equal(
        validate(online.body.proof, "t3-env-health+jwt", stateKey).requestNonce,
        health.nonce,
      );
      for (const req of [
        health,
        { ...claim(false), nonce: health.nonce },
        { ...claim(false), jti: health.jti },
      ]) {
        assert.equal((yield* Effect.promise(() => signedPost(req))).status, 409);
      }
      for (const req of [
        { scope: ["environment:connect"] },
        { sub: "wrong" },
        { iat: time() - 50, exp: time() - 2 },
        { exp: time() + 900 },
      ]) {
        assert.equal(
          (yield* Effect.promise(() => signedPost({ ...claim(false), ...req }))).status,
          401,
        );
      }
      assert.equal(
        (yield* Effect.promise(() =>
          signedPost(claim(false), false, generateKeyPairSync("ed25519")),
        )).status,
        401,
      );
      yield* client["server.updateSettings"]({ patch: { requireConnectDeviceApproval: true } });
      const mint = claim(true);
      const issue = yield* Effect.promise(() => signedPost(mint, true));
      assert.equal(issue.status, 200);
      const credential = issue.body.credential;
      const decoded = validate(issue.body.proof, "t3-env-mint+jwt", stateKey);
      assert.equal(decoded.clientProofKeyThumbprint, phone.thumb);
      assert.equal(decoded.requestNonce, mint.nonce);
      assert.equal(decoded.credential, credential);
      assert.equal(
        (yield* Effect.promise(() => signedPost(claim(true), true))).body.credential,
        credential,
      );
      assert.equal((yield* Effect.promise(() => exchange(origin, credential, device()))).code, 401);
      const pending = yield* Effect.promise(() => exchange(origin, credential, phone));
      assert.equal(pending.code, 403);
      assert.equal(pending.data.code, "connect_approval_pending");
      const access = yield* first("subscribeAuthAccess", {});
      const candidates = access.payload.pairingLinks.filter((v) => v.subject === "cloud-connect");
      assert.equal(candidates.length, 1);
      const grant = candidates[0];
      assert.ok(grant.connectDeviceRequest?.verificationCode);
      assert.equal(
        (yield* Effect.promise(() =>
          post("auth/connect-devices/approve", { pairingLinkId: grant.id }),
        )).body.approved,
        true,
      );
      const result = yield* Effect.promise(() => exchange(origin, credential, phone));
      assert.equal(result.code, 200);
      assert.equal(result.data.token_type, "DPoP");
      const sessionUrl = origin + "/api/auth/session";
      const check = () =>
        fetch(sessionUrl, {
          headers: {
            authorization: "DPoP " + result.data.access_token,
            dpop: phone.proof(sessionUrl, "GET", result.data.access_token),
          },
        }).then((r) => r.json());
      assert.equal((yield* Effect.promise(check)).authenticated, true);
      assert.equal(
        (yield* Effect.promise(() =>
          post("auth/connect-devices/revoke", { proofKeyThumbprint: phone.thumb }),
        )).body.revoked,
        true,
      );
      assert.equal((yield* Effect.promise(check)).authenticated, false);
      console.log(
        "OK  Signed health, replay and wrong-key rejection, device approval, DPoP mint and revocation",
      );
      yield* client["server.updateSettings"]({ patch: { requireConnectDeviceApproval: false } });
      assert.equal(cards.length, 0);
      const activityId = randomUUID();
      const run = launch(projectId, activityId, "approval");
      run.title = "Notification test";
      yield* client["orchestration.launchThread"](run);
      const waiting = yield* wait(activityId, (p) =>
        p.runtimeRequests.some((r) => r.status === "pending"),
      );
      const awaitCard = async (phase) => {
        for (let i = 0; i < 310 && !unexpected; i++) {
          const card = cards.find((item) => item.id === activityId && item.phase === phase);
          if (card) return card;
          await new Promise((done) => setTimeout(done, 25));
        }
        if (unexpected) throw unexpected;
        throw new Error("Missing signed card " + phase + " saw " + cards.map((v) => v.phase));
      };
      assert.equal(cards.length, 0);
      const on = yield* Effect.promise(() =>
        post("connect/preferences", { publishAgentActivity: true }),
      );
      assert.equal(on.body.publishAgentActivity, true);
      yield* Effect.promise(() => awaitCard("waiting_for_approval"));
      assert.equal(throttle, false);
      const answered = Date.now();
      yield* send(activityId, {
        type: "runtime-request.respond",
        requestId: waiting.runtimeRequests.at(-1).id,
        decision: "accept",
      });
      yield* wait(activityId, (p) => p.runs.at(-1).status === "completed");
      const completed = yield* Effect.promise(() => awaitCard("completed"));
      assert.ok(completed.at >= answered + 4800);
      assert.equal(
        cards.filter((c) => c.phase === "waiting_for_approval" && c.id === activityId).length,
        1,
      );
      const off = yield* Effect.promise(() =>
        post("connect/preferences", { publishAgentActivity: false }),
      );
      assert.equal(off.body.publishAgentActivity, false);
      const before = cards.length;
      console.log(
        "OK  Opt-in activity, signed contract fields, rate limit retry and confirmed completion",
      );
      yield* awaitGuest.test({
        client,
        launch,
        dispatch,
        send,
        wait,
        Effect,
        projectId,
        external,
        origin,
        root,
      });
      yield* Effect.promise(async () => {
        for (let i = 0; i < 200 && !wakes && !unexpected; i++)
          await new Promise((done) => setTimeout(done, 25));
        if (unexpected) throw unexpected;
        assert.equal(wakes, 1);
      });
      assert.equal(cards.length, before);
      console.log("OK  Reconnected tunnel coalesces offline webhook wake requests");
      const removed = yield* Effect.promise(() => post("connect/unlink"));
      assert.equal(removed.body.ok, true);
      assert.equal((yield* Effect.promise(state)).linked, false);
      assert.equal(
        (yield* Effect.promise(() => external(origin, "/.well-known/t3/environment"))).status,
        403,
      );
      assert.equal((yield* Effect.promise(() => signedPost(claim(false)))).status, 401);
      const enroll = () => cli("--for", "sample@example.invalid", "--relay-url", relayUrl);
      const firstRequest = yield* Effect.promise(enroll);
      assert.equal(firstRequest.for, "s***@example.invalid");
      assert.equal(firstRequest.status, "pending");
      const code = awaitCode(firstRequest);
      assert.equal(firstRequest.code, code);
      assert.equal((yield* Effect.promise(() => cli("poll"))).status, "pending");
      assert.equal((yield* Effect.promise(() => cli("cancel"))).status, "cancelled");
      assert.equal(cancelled, true);
      const r = yield* Effect.promise(enroll);
      assert.notEqual(r.requestId, firstRequest.requestId);
      approved = true;
      const approvedRequest = yield* Effect.promise(() => cli("poll"));
      assert.equal(
        approvedRequest.status,
        "linked",
        unexpected?.message || approvedRequest.lastError,
      );
      const info = yield* Effect.promise(() => cli("status"));
      assert.equal(info.linked, true);
      assert.ok(
        !JSON.stringify(info).includes("sample@") && !JSON.stringify(info).includes("fake-"),
      );
      assert.equal((yield* Effect.promise(() => cli("unlink"))).ok, true);
      assert.equal((yield* Effect.promise(() => cli("status"))).hostRequest, null);
      console.log(
        "OK  Signed account requests, independent verification code, cancel and authorized CLI enrollment",
      );
      if (unexpected) throw unexpected;
    });
  } finally {
    await stop();
    peer.closeAllConnections();
    peer.close();
    if (previous !== undefined) env.T3CODE_CLOUDFLARED_PATH = previous;
    else delete env.T3CODE_CLOUDFLARED_PATH;
    delete env.T3_TEST_RELAY;
    await rm(executable, { force: true });
  }
}
