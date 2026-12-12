// Validate the full native restart on isolated copies. The fixture signer,
// feed, profile and activated executable disappear after this test.
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import assert from "node:assert/strict";
import { mkdir, writeFile, readFile, copyFile } from "node:fs/promises";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { join } from "node:path";
export async function updateTest({ Effect, Stream, binary, connect, workspace, root, env }) {
  if (process.platform === "win32") return;
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  const key = publicKey.export({ type: "spki", format: "der" }).subarray(-32).toString("base64");
  const os = process.platform === "darwin" ? "macos" : process.platform;
  const arch = { arm64: "aarch64", x64: "x86_64" }[process.arch];
  const target = "t3-server-" + os + "-" + arch;
  const feed = join(root, "releases");
  const profile = join(root, "updatable");
  const version = "0.1.0";
  const branch = join(feed, "latest", version);
  await mkdir(branch, { recursive: true });
  const file = join(branch, target);
  const bytes = await readFile(binary);
  const sha256 = createHash("sha256").update(bytes).digest("hex");
  const manifest = Buffer.from(
    JSON.stringify({
      target,
      sha256,
      version,
      channel: "latest",
      schema: 1,
      size: bytes.length,
      databaseMigration: 3,
    }),
  );
  const signature = sign(null, manifest, privateKey);
  const write = (valid) =>
    writeFile(
      file + ".json",
      JSON.stringify({
        manifest: manifest.toString("base64"),
        signature: (valid ? signature : Buffer.alloc(64)).toString("base64"),
      }),
    );
  const child = spawn(binary, ["--base-dir", profile, workspace], {
    env: { ...env, T3_RUST_UPDATE_FEED: feed, T3_RUST_UPDATE_KEY: key },
    stdio: ["ignore", "pipe", "inherit"],
  });
  try {
    const session = await connect(child);
    let environment;
    await session.run(function* ({ client, config }) {
      environment = config.environment.environmentId;
      assert.equal(config.environment.capabilities.serverSelfUpdate, "respawn");
      const input = { targetVersion: version, stageOnly: true };
      const stage = () => client["server.updateServer"](input);
      yield* Effect.promise(() => write(false));
      assert.ok(yield* Effect.isFailure(stage()));
      yield* Effect.promise(() => write(true));
      yield* Effect.promise(() => writeFile(file, "broken"));
      assert.ok(yield* Effect.isFailure(stage()));
      yield* Effect.promise(() => copyFile(binary, file));
      assert.ok(
        yield* Effect.isFailure(
          client["server.updateServer"]({ ...input, targetDatabaseMigration: 4 }),
        ),
      );
      const events = yield* Stream.runCollect(client["server.updateServerWithProgress"](input));
      assert.deepEqual(
        [...events].map((v) => (v.type === "progress" ? v.stage : v.type)),
        ["downloading", "complete"],
      );
      const { desktopUpdateToken } = events.at(-1).result;
      assert.ok(
        yield* Effect.isFailure(client["server.commitDesktopUpdate"]({ requestId: "stale" })),
      );
      const result = yield* client["server.commitDesktopUpdate"]({ requestId: desktopUpdateToken });
      assert.equal(result.targetVersion, version);
    });
    let timer;
    const fail = new Promise((_, reject) => {
      timer = setTimeout(() => reject(Error("Native host did not restart")), 18000);
    });
    const restarted = await Promise.race([connect(child), fail]).finally(() => clearTimeout(timer));
    await restarted.run(function* ({ config }) {
      assert.equal(config.environment.environmentId, environment);
    });
    console.log(
      "OK  Signed update, rejected invalid digest and token, streamed stage and native restart",
    );
  } finally {
    if (child.exitCode === null && child.signalCode === null) {
      const exited = once(child, "exit");
      child.kill("SIGINT");
      await exited;
    }
  }
}
