import assert from "node:assert/strict";
import { once } from "node:events";
import { spawn, execFileSync } from "node:child_process";
import { join, resolve } from "node:path";
import { readFile, writeFile, mkdir, copyFile, chmod, stat, symlink } from "node:fs/promises";

const pause = (ms) => new Promise((done) => setTimeout(done, ms));
export async function test({ env, root, workspace, binary }) {
  const dir = join(root, "service-manager");
  await mkdir(dir);
  for (const bin of ["launchctl", "systemctl", "schtasks.exe"]) {
    const file = join(dir, bin);
    await copyFile(new URL("service-peer.mjs", import.meta.url), file + ".mjs");
    await symlink(bin + ".mjs", file);
    await chmod(file, 0o700);
  }
  const t3 = resolve(binary, "../t3");
  for (const os of ["macos", "linux", "windows"]) {
    const profile = join(root, os + " & home");
    const config = {
      ...env,
      T3_TEST_SERVICE_BIN: dir,
      T3_TEST_SERVICE_OS: os,
      XDG_CONFIG_HOME: join(root, "xdg"),
      LOCALAPPDATA: join(root, "AppData"),
    };
    const call = (args, extra = {}, state = profile) => {
      const output = execFileSync(t3, ["--base-dir", state, "--json", ...args], {
        env: { ...config, ...extra },
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
        timeout: 10000,
      });
      return JSON.parse(output);
    };
    const service = (...args) => call(["service", ...args]);
    const initial = service("status");
    assert.equal(initial.installed, false);
    assert.ok(initial.unitPath.startsWith(root + "/"));
    assert.throws(() => service("update"));
    await mkdir(profile, { recursive: true });
    const file = join(profile, "service.env");
    const old = '# previous config\nOTHER="line one\nT3CODE_LAN=true\nend"\n';
    await writeFile(file, old, { mode: 0o600 });
    const failed = { macos: "bootstrap", linux: "restart", windows: "/Run" }[os];
    assert.throws(() => call(["service", "install"], { T3_TEST_FAIL: failed }));
    assert.equal(await readFile(file, "utf8"), old);
    assert.equal(service("status").installed, false);
    const installed = service("install", "--project", workspace);
    assert.ok(installed.current && installed.changed && installed.loaded && !installed.lan);
    assert.ok((await readFile(file, "utf8")).startsWith(old));
    assert.equal((await stat(file)).mode & 0o077, 0);
    assert.equal(service("install").changed, false);
    const other = join(root, os + "-other");
    assert.equal(call(["service", "status"], {}, other).otherBaseDir, profile);
    assert.throws(() => call(["service", "uninstall"], {}, other));
    const unit = installed.unitPath;
    const definition = await readFile(unit, "utf8");
    if (os === "macos" && process.platform === "darwin") execFileSync("plutil", ["-lint", unit]);
    if (os === "linux")
      assert.ok(definition.includes("--base-dir") && definition.includes("Restart=always"));
    if (os === "windows")
      assert.ok(definition.includes("LogonTrigger") && definition.includes("LeastPrivilege"));
    await writeFile(unit, definition + "external changes");
    assert.throws(() => service("install"));
    assert.equal(await readFile(unit, "utf8"), definition + "external changes");
    await writeFile(unit, definition);
    assert.equal(service("restart").changed, true);
    assert.equal(service("stop").changed, true);
    assert.equal(service("start").loaded, true);
    assert.equal(call(["up", "--lan"]).lan, true);
    assert.equal(call(["up", "--no-lan", "--no-connect"]).lan, false);
    if (os === "macos") {
      let port;
      for (let round = 0; round < 2; round++) {
        const child = spawn(t3, ["--base-dir", profile, "service", "run"], {
          env: config,
          stdio: ["ignore", "pipe", "inherit"],
        });
        const exit = once(child, "exit");
        let raw = "";
        child.stdout.on("data", (chunk) => (raw += chunk));
        try {
          let status;
          for (let i = 0; i < 60; i++) {
            if (child.exitCode !== null) throw Error("Service exited before registration");
            try {
              status = call(["status"]);
            } catch {}
            if (status?.running) break;
            await pause(70);
          }
          assert.ok(status.running && status.environment.alwaysOn && status.service.running);
          assert.equal(status.project, workspace);
          assert.deepEqual(status.lanOrigins, []);
          port ??= new URL(status.origin).port;
          assert.equal(port, new URL(status.origin).port);
          const pair = call(["pair", "--local"]);
          assert.equal(pair.origin, status.origin);
          assert.equal(
            (await fetch(status.origin + "/.well-known/t3/environment").then((r) => r.json()))
              .alwaysOn,
            true,
          );
        } finally {
          if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
          const [code] = await exit;
          assert.equal(code, 0);
        }
        const log = await readFile(installed.logPath, "utf8");
        assert.ok(
          !raw.includes("#token=") && !log.includes("#token=") && log.includes("service listening"),
        );
        assert.equal(service("status").running, false);
      }
    }
    assert.equal(service("uninstall").installed, false);
    assert.equal(service("uninstall").changed, false);
    assert.ok((await readFile(file, "utf8")).includes("OTHER="));
  }
  console.log(
    "OK  Per-user service lifecycle on three mock managers, rollback, profile isolation, real host twice, port reuse and clean SIGTERM",
  );
}
