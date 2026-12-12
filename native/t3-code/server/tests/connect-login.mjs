// Complete the actual CLI flows without a hosted login, system browser,
// external identity provider, real account, tunnel or persistent profile.
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, verify } from "node:crypto";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const delay = (ms) => new Promise((done) => setTimeout(done, ms));
export async function test({ env, root, workspace, binary }) {
  const path = join(root, "oauth-profile");
  const mint = generateKeyPairSync("ed25519");
  const access = randomUUID(),
    secret = randomUUID(),
    device = randomUUID(),
    browserCode = randomUUID(),
    envToken = randomUUID();
  let origin, challenge, redirect, failure, environment, hostPublic;
  let browserCalls = 0,
    polls = 0,
    refreshes = 0,
    links = 0,
    removals = 0;
  const provider = createServer(async (req, res) => {
    const reply = (fields, status = 200) => {
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(fields));
    };
    try {
      let raw = "";
      for await (const c of req) raw += c;
      if (req.url.startsWith("/oauth/")) {
        const form = new URLSearchParams(raw);
        assert.equal(form.get("client_id"), "fixture-desktop");
        assert.equal(req.method, "POST");
        if (req.url === "/oauth/device_authorization") {
          assert.equal(form.get("scope"), "openid profile email offline_access");
          return reply({
            verification_uri: origin + "/device",
            device_code: device,
            user_code: "fixture-approval",
            expires_in: 25,
            interval: 1,
          });
        }
        assert.equal(req.url, "/oauth/token");
        switch (form.get("grant_type")) {
          case "authorization_code": {
            assert.equal(form.get("redirect_uri"), redirect);
            assert.equal(form.get("code"), browserCode);
            assert.equal(
              createHash("sha256").update(form.get("code_verifier")).digest("base64url"),
              challenge,
            );
            browserCalls++;
            return reply({
              token_type: "Bearer",
              access_token: access,
              refresh_token: secret,
              expires_in: 60,
            });
          }
          case "refresh_token":
            assert.equal(form.get("refresh_token"), secret);
            refreshes++;
            return reply({ token_type: "Bearer", access_token: access, expires_in: 3600 });
          case "urn:ietf:params:oauth:grant-type:device_code":
            assert.equal(form.get("device_code"), device);
            if (++polls === 1) return reply({ error: "authorization_pending" }, 400);
            return reply({
              token_type: "Bearer",
              access_token: access,
              refresh_token: secret,
              expires_in: 3600,
            });
          default:
            throw Error("Unexpected grant");
        }
      }
      assert.equal(req.headers.authorization, "Bearer " + access);
      if (req.method === "DELETE") {
        assert.equal(req.url, "/v1/client/environment-links/" + environment);
        removals++;
        return reply({ ok: true });
      }
      const data = JSON.parse(raw);
      assert.equal(data.managedTunnelsEnabled, false);
      assert.ok(data.notificationsEnabled && data.liveActivitiesEnabled);
      if (req.url === "/v1/client/environment-link-challenges")
        return reply({ challenge: "mock-challenge" });
      assert.equal(req.url, "/v1/client/environment-links");
      const [header, payload, signature] = data.proof.split(".");
      const body = JSON.parse(Buffer.from(payload, "base64url"));
      assert.equal(body.challenge, "mock-challenge");
      assert.equal(body.aud, origin);
      assert.deepEqual(body.scopes, ["agent_activity_notifications"]);
      assert.equal(body.endpoint.providerKind, "manual");
      hostPublic ??= body.environmentPublicKey;
      assert.ok(
        verify(
          null,
          Buffer.from(header + "." + payload),
          hostPublic,
          Buffer.from(signature, "base64url"),
        ),
      );
      environment = body.environmentId;
      links++;
      return reply({
        ok: true,
        environmentId: environment,
        relayIssuer: origin,
        cloudUserId: "local-user",
        cloudMintPublicKey: mint.publicKey.export({ format: "pem", type: "spki" }),
        environmentCredential: envToken,
        endpointRuntime: null,
      });
    } catch (err) {
      failure = err;
      reply({}, 500);
    }
  });
  provider.listen(0, "127.0.0.1");
  await once(provider, "listening");
  origin = "http://127.0.0.1:" + provider.address().port;
  const config = {
    ...env,
    T3_TEST_RELAY: join(root, "fake"),
    T3CODE_RELAY_URL: origin,
    T3CODE_HOSTED_APP_URL: origin,
    T3CODE_CLERK_CLI_OAUTH_CLIENT_ID: "fixture-desktop",
  };
  const executable = resolve(binary, "../t3");
  const call = async (args, callback) => {
    const proc = spawn(executable, ["--base-dir", path, "--json", "connect", ...args], {
      env: config,
      timeout: 15000,
    });
    let output = "",
      err = "",
      callbackTask;
    proc.stdout.on("data", (b) => (output += b));
    proc.stderr.on("data", (b) => {
      err += b;
      const link = err.split("\n").find((line) => line.startsWith(origin + "/connect#"));
      if (link && callback && !callbackTask)
        callbackTask = callback(new URL(link)).catch((e) => {
          failure = e;
          proc.kill();
        });
    });
    const [exit] = await once(proc, "exit");
    await callbackTask;
    if (failure) throw failure;
    for (const value of [access, secret, envToken, browserCode, device])
      assert.ok(!output.includes(value) && !err.includes(value));
    assert.equal(
      exit,
      0,
      err
        .split("\n")
        .filter((s) => !s.includes("http"))
        .join(" ")
        .slice(0, 170),
    );
    return JSON.parse(output);
  };
  let server;
  try {
    const initial = await call(["login", "--no-open"], async (link) => {
      const q = new URLSearchParams(link.hash.slice(1));
      challenge = q.get("challenge");
      assert.equal(challenge.length, 43);
      redirect = "http://127.0.0.1:" + q.get("port") + "/callback";
      assert.equal((await fetch(redirect + "?state=invalid&code=bad")).status, 400);
      assert.equal(
        (await fetch(redirect + "?state=" + q.get("state") + "&code=" + browserCode)).status,
        200,
      );
    });
    assert.equal(initial.status, "authorized");
    assert.equal(browserCalls, 1);
    const status = await call(["status"]);
    assert.equal(status.linked, false);
    assert.equal(status.authorized, true);
    const wanted = await call(["link", "--publish-only"]);
    assert.equal(refreshes, 1);
    assert.equal(wanted.desiredLinkMode, "publish_only");
    const off = await call(["publish", "--disable"]);
    assert.equal(off.desiredLinkMode, null);
    assert.equal((await call(["publish"])).desiredLinkMode, "publish_only");
    server = spawn(binary, ["--base-dir", path, workspace], {
      env: config,
      stdio: ["ignore", "pipe", "ignore"],
    });
    await Promise.race([
      once(server.stdout, "data"),
      once(server, "exit").then(() => {
        throw Error("Local profile failed to start");
      }),
    ]);
    let linked;
    for (let i = 0; i < 45; i++) {
      linked = await call(["status"]);
      if (linked.linked) break;
      await delay(100);
    }
    assert.equal(linked.linked, true);
    assert.equal(linked.managedTunnelActive, false);
    assert.equal(links, 1);
    assert.equal((await call(["unlink"])).relay, "revoked");
    assert.equal(removals, 1);
    assert.equal((await call(["status"])).authorized, true);
    assert.equal((await call(["logout"])).authorized, false);
    assert.equal((await call(["login", "--headless"])).status, "authorized");
    assert.equal(polls, 2);
    assert.equal((await call(["logout"])).authorized, false);
    const exited = once(server, "exit");
    server.kill("SIGINT");
    await exited;
    server = undefined;
    const bytes = await readFile(join(path, "t3-code.sqlite"));
    for (const value of [access, secret, device, browserCode, envToken])
      assert.ok(!bytes.includes(Buffer.from(value)));
    console.log(
      "OK  Offline browser PKCE, server restart, refresh, publish-only, revoke, headless polling and logout",
    );
  } finally {
    if (server && server.exitCode === null && server.signalCode === null) {
      const exit = once(server, "exit");
      server.kill("SIGINT");
      await exit;
    }
    provider.closeAllConnections();
    provider.close();
  }
}
