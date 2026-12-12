import assert from "node:assert/strict";
import { once } from "node:events";
import { execFileSync, spawn } from "node:child_process";
import { join, resolve, delimiter } from "node:path";
import { writeFile, readFile, mkdir } from "node:fs/promises";
import { request } from "node:http";

function via(origin, method, path, authority, body) {
  return new Promise((ok, fail) => {
    const req = request(
      origin + path,
      {
        method,
        headers: {
          host: authority,
          origin: "https://" + authority,
          "content-type": "application/json",
        },
      },
      (res) => {
        res.resume();
        res.on("end", () => ok(res));
      },
    );
    req.on("error", fail);
    req.end(body && JSON.stringify(body));
  });
}
export async function test({ env, workspace, root, binary, connect }) {
  const path = join(root, "pair-profile"),
    bin = join(root, "tailscale-bin");
  await mkdir(bin);
  const fixture = join(bin, "fixture");
  const host = "host.sandbox.ts.net",
    key = host + ":9443";
  await writeFile(
    join(bin, "tailscale"),
    "#!/usr/bin/env node\n" +
      'import * as fs from "node:fs"; const file=process.env.PAIR_FIXTURE,args=process.argv.slice(2);\n' +
      'if(args.join(" ")==="status --json")console.log(JSON.stringify({BackendState:"Running",Self:{DNSName:"host.sandbox.ts.net.",CapMap:{https:[]}}}));\n' +
      'else if(args.join(" ")==="serve status --json")console.log(fs.readFileSync(file,"utf8"));\n' +
      'else if(args.slice(0,3).join(" ")==="serve --bg --https=9443")fs.writeFileSync(file,JSON.stringify({TCP:{9443:{HTTPS:true}},Web:{"host.sandbox.ts.net:9443":{Handlers:{"/":{Proxy:args[3]}}}}}));\n' +
      "else process.exit(1);\n",
    { mode: 0o700 },
  );
  const config = { ...env, PATH: bin + delimiter + env.PATH, PAIR_FIXTURE: fixture };
  const server = spawn(binary, ["--base-dir", path, workspace], {
    env: config,
    stdio: ["ignore", "pipe", "inherit"],
  });
  try {
    const { origin, cookie } = await connect(server);
    const cli = (args, json = true) => {
      const output = execFileSync(
        resolve(binary, "../t3"),
        ["--base-dir", path, ...(json ? ["--json"] : []), "pair", ...args],
        { env: config, timeout: 10000, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
      );
      return json ? JSON.parse(output) : output;
    };
    const issue = cli([
      "--ttl",
      "15 minutes",
      "--scope",
      "orchestration:read",
      "--scope",
      "orchestration:read",
      "--label",
      "tablet",
    ]);
    assert.ok(
      issue.network === "local" && issue.pairingUrl === origin + "/pair#token=" + issue.credential,
    );
    assert.equal(issue.label, "tablet");
    assert.ok(Math.abs(Date.parse(issue.expiresAt) - Date.now() - 900000) < 4000);
    const redeem = (credential) =>
      fetch(origin + "/api/auth/browser-session", {
        method: "POST",
        headers: { "content-type": "application/json", origin },
        body: JSON.stringify({ credential }),
      });
    const session = await (await redeem(issue.credential)).json();
    assert.deepEqual(session.permissions, ["orchestration:read"]);
    assert.equal((await redeem(issue.credential)).status, 401);
    assert.ok(cli(["--local"], false).includes("█"));
    for (const args of [
      ["--scope", "unknown"],
      ["--ttl", "0s"],
      ["--ttl", "-1h"],
    ])
      assert.throws(() => cli(args));
    const expired = cli(["--ttl", "5ms"]);
    await new Promise((r) => setTimeout(r, 25));
    assert.equal((await redeem(expired.credential)).status, 401);
    const http = await (
      await fetch(origin + "/api/auth/pairing-token", {
        method: "POST",
        headers: { cookie, "content-type": "application/json", origin },
        body: JSON.stringify({ ttlMs: 10000000 }),
      })
    ).json();
    assert.ok(Math.abs(Date.parse(http.expiresAt) - Date.now() - 300000) < 4000);
    assert.equal((await via(origin, "GET", "/.well-known/t3/environment", key)).statusCode, 403);
    const ts = ["--tailscale", "--tailscale-serve-port", "9443"];
    for (const occupied of [
      { TCP: { 9443: { TCPForward: "127.0.0.1:8765" } } },
      { AllowFunnel: { [key]: true } },
      { Web: { [key]: { Handlers: { "/": { Proxy: "http://127.0.0.1:4000" } } } } },
    ]) {
      await writeFile(fixture, JSON.stringify(occupied));
      assert.throws(() => cli(ts));
      assert.deepEqual(JSON.parse(await readFile(fixture)), occupied);
    }
    await writeFile(fixture, "{}");
    const authorized = cli(ts);
    assert.equal(authorized.origin, "https://" + key);
    assert.equal(JSON.parse(await readFile(fixture)).Web[key].Handlers["/"].Proxy, origin);
    assert.equal(cli(ts).network, "tailscale");
    const login = await via(origin, "POST", "/api/auth/browser-session", key, {
      credential: authorized.credential,
    });
    assert.equal(login.statusCode, 200);
    assert.ok(login.headers["set-cookie"][0].includes("; Secure"));
    assert.equal((await via(origin, "GET", "/.well-known/t3/environment", host)).statusCode, 403);
    console.log(
      "OK  Scoped CLI pairing, expiry, QR, single-use, refusal to replace Serve routes and exact private HTTPS origin",
    );
  } finally {
    if (server.exitCode === null && server.signalCode === null) {
      const done = once(server, "exit");
      server.kill("SIGINT");
      await done;
    }
  }
}
