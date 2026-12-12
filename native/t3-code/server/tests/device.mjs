// Test only against local SDK and account fixtures, never a real lease.
import { createServer } from "node:http";
import { once } from "node:events";
import { chmod, copyFile, writeFile, rm } from "node:fs/promises";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { randomUUID } from "node:crypto";
import assert from "node:assert/strict";

export async function deviceTest({ session, root, launch, Effect, stop, env }) {
  const commands = ["xcrun", "emulator", "adb", "agent-device", "expo-device-hub", "ssh", "npm"];
  const fixture = new URL("./device-peer.mjs", import.meta.url);
  env.T3_TEST_DEVICES = root;
  await writeFile(join(root, "fixture-device"), "1");
  for (const name of commands) {
    await copyFile(fixture, join(root, name));
    await chmod(join(root, name), 0o700);
  }
  let active = false,
    stops = 0,
    acquired = 0,
    simlock = 0,
    serviceUrl,
    failOnce = false,
    invalid = null;
  const gateway = createServer(async (req, res) => {
    const reply = (value, status = 200) => {
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(value));
    };
    try {
      if (req.url === "/graphql") {
        assert.equal(req.headers.authorization, "Bearer mock-expo-token");
        let body = "";
        for await (const data of req) body += data;
        const { operationName: op, query, variables } = JSON.parse(body);
        assert.ok(query.includes(op));
        if (op === "T3ExpoViewer")
          return reply({
            data: {
              meActor: {
                __typename: "UserActor",
                username: "sample",
                accounts: [
                  {
                    appsPaginated: { edges: [{ node: { id: "app-1", fullName: "@sample/demo" } }] },
                  },
                ],
              },
            },
          });
        if (op === "T3CreateEasSimulatorSession") {
          assert.equal(variables.input.appId, "app-1");
          assert.equal(variables.input.maxRunTimeMinutes, 30);
          assert.equal(variables.input.maxIdleTimeMinutes, 10);
          acquired++;
          active = true;
          return reply({
            data: { deviceRunSession: { createDeviceRunSession: { id: "expo-1" } } },
          });
        }
        if (op === "T3EasSimulatorSession") {
          assert.equal(variables.id, "expo-1");
          return reply({
            data: {
              deviceRunSessions: {
                byId: {
                  id: "expo-1",
                  status: active ? "IN_PROGRESS" : "STOPPED",
                  remoteConfig: {
                    agentDeviceRemoteSessionUrl: serviceUrl + "/device",
                    agentDeviceRemoteSessionToken: "mock-agent",
                    webPreviewToken: "mock-preview",
                    previewApiUrl: serviceUrl + "/api",
                  },
                },
              },
            },
          });
        }
        if (op === "T3StopEasSimulatorSession") {
          assert.equal(variables.id, "expo-1");
          if (failOnce) {
            failOnce = false;
            return reply({}, 503);
          }
          active = false;
          stops++;
          return reply({
            data: {
              deviceRunSession: {
                ensureDeviceRunSessionStopped: { id: "expo-1", status: "STOPPED" },
              },
            },
          });
        }
      }
      if (req.url === "/api" || req.url === "/vendor/serve-emu/api") {
        assert.equal(req.headers.authorization, "Bearer mock-preview");
        return reply({ device: "ios-proxy", serial: "android-proxy" });
      }
      assert.equal(req.headers.authorization, "Bearer mock-gateway-secret");
      if (req.url === "/v1/identity") return reply({ name: "agent-one", role: "agent" });
      if (req.url === "/v1/catalog")
        return reply({
          platforms: [{ platform: "android", modelRuntimes: { Pixel: ["15", "16"] } }],
        });
      if (req.url === "/v1/status")
        return reply({
          devices: [
            {
              physical: true,
              state: "ready",
              spec: { model: "iPhone", platform: "ios", osVersion: "26.1" },
            },
          ],
        });
      if (req.url === "/v1/leases/remote-lease-a" && req.method === "DELETE") {
        simlock++;
        return reply({ ok: true });
      }
      throw Error("Unexpected device fixture request " + req.url);
    } catch (e) {
      invalid = e;
      reply({}, 500);
    }
  });
  gateway.listen(0, "127.0.0.1");
  await once(gateway, "listening");
  serviceUrl = "http://127.0.0.1:" + gateway.address().port;
  env.T3_RUST_EXPO_TEST_URL = serviceUrl + "/graphql";
  const tid = randomUUID();
  try {
    await session(function* ({ client, first, wait, projectId, origin, cookie }) {
      const initial = yield* client["device.configure"]({
        enabled: false,
        agentAccessEnabled: false,
      });
      assert.equal(initial.hostStatus, "disabled");
      const turn = function* (threadId, prompt) {
        yield* client["orchestration.launchThread"](launch(projectId, threadId, prompt));
        const done = yield* wait(threadId, (p) => p.runs[0]?.completedAt);
        const reason =
          done.runs[0].status === "completed"
            ? null
            : readFileSync(env.FIXTURE_LOG, "utf8").split("Tool fixture failure: ").slice(1).at(-1);
        assert.equal(
          done.runs[0].status,
          "completed",
          reason || JSON.stringify(done.turnItems.at(-1)?.failure),
        );
      };
      yield* turn(tid, "mcp-device-disabled");
      const on = yield* client["device.configure"]({
        enabled: true,
        agentAccessEnabled: true,
        onboardingCompleted: true,
      });
      assert.equal(on.agentAccessEnabled, true);
      const state = yield* client["device.list"]({});
      assert.equal(state.hostStatus, "ready", JSON.stringify(state.hostStatuses));
      assert.ok(state.devices.some((v) => v.physical && v.id === "USB-SAMPLE"));
      assert.ok(state.devices.some((v) => v.platform === "ios" && v.id === "SIM-11" && v.booted));
      assert.equal(state.devices.length, 4);
      const ssh = yield* client["device.testHost"]({
        kind: "ssh",
        label: "Test SSH",
        id: "ssh-dev",
        target: "fixture@local.test",
        port: 2222,
      });
      assert.ok(ssh.platforms.every((p) => p.available));
      const base = { hostId: "local", deviceId: "SIM-22", platform: "ios" };
      const opened = yield* client["device.open"]({ ...base, threadId: tid });
      assert.equal(opened.deviceId, "SIM-22");
      const applied = yield* client["device.action"]({
        ...base,
        type: "setAppearance",
        value: "dark",
      });
      assert.equal(applied.settings.appearance, "dark");
      const detail = yield* client["device.detail"](base);
      assert.equal(detail.settings.appearance, "dark");
      const live = yield* first("subscribeDeviceState", {}, (v) =>
        v.sessions.some((s) => s.threadId === tid),
      );
      assert.ok(live.sessions.length);
      const route = origin + "/api/device-hub/vendor/serve-sim/api";
      yield* Effect.promise(async () => {
        assert.equal((await fetch(route)).status, 401);
        const url = route + "/screenshot?device=SIM-22&hostId=local";
        const image = await fetch(url, { headers: { cookie } });
        assert.equal(image.status, 200);
        assert.equal(image.headers.get("content-type"), "image/png");
        assert.ok((await image.arrayBuffer()).byteLength > 256);
        assert.equal((await fetch(route + "/start", { headers: { cookie } })).status, 405);
        const ticket = (
          await (
            await fetch(origin + "/api/auth/websocket-ticket/media", {
              method: "POST",
              headers: { cookie },
            })
          ).json()
        ).ticket;
        const proxied = route + "?hostId=local&token=x&device=SIM-22&wsTicket=" + ticket;
        const hub = await fetch(proxied);
        assert.equal(hub.status, 200);
        assert.equal((await hub.json()).path, "/vendor/serve-sim/api?device=SIM-22");
        assert.equal((await fetch(proxied)).status, 401);
      });
      yield* client["device.close"]({ threadId: tid, deviceId: "SIM-22", shutdown: true });
      const android = yield* client["device.open"]({
        threadId: tid,
        deviceId: "Pixel_API_36",
        platform: "android",
      });
      assert.equal(android.deviceId, "emulator-5554");
      yield* client["device.action"]({
        deviceId: android.deviceId,
        type: "launchApp",
        appId: "dev.test",
      });
      yield* client["device.shutdown"]({ deviceId: android.deviceId, platform: "android" });
      console.log(
        "OK  Device discovery, SSH, Android boot id, simulator settings and one-use media access",
      );
      yield* turn(randomUUID(), "mcp-device");
      console.log("OK  Per-thread device MCP, revocable Rust launcher and PNG tool content");
    });
    await stop();
    const sim = {
      kind: "simlock",
      id: "pool",
      label: "Team",
      gatewayUrl: serviceUrl,
      agentToken: "mock-gateway-secret",
      maxLeases: 1,
      maxLeaseMinutes: 5,
    };
    const expo = {
      kind: "eas",
      id: "cloud",
      label: "Cloud",
      appId: "app-1",
      accessToken: "mock-expo-token",
      maxConcurrentSessions: 1,
      maxSessionMinutes: 30,
      idleMinutes: 10,
    };
    await session(function* ({ client, first, origin, cookie }) {
      const patch = {
        simlockDeviceHostsEnabled: true,
        simlockDeviceHosts: [sim],
        easDeviceHosts: [expo],
      };
      const changed = yield* client["server.updateSettings"]({ patch });
      assert.ok(!JSON.stringify(changed).includes("mock-gateway-secret"));
      const saved = (yield* first(
        "subscribeServerConfig",
        {},
        (v) => v.config?.settings?.simlockDeviceHosts?.length === 1,
      )).config.settings;
      assert.ok(!JSON.stringify(saved).includes("mock-expo-token"));
      const leaked = yield* Effect.result(
        client["device.simlockIdentity"]({ hostId: sim.id, gatewayUrl: "http://127.0.0.1:1" }),
      );
      assert.equal(leaked._tag, "Failure");
      const swapped = yield* Effect.result(
        client["server.updateSettings"]({
          patch: {
            simlockDeviceHosts: [
              { ...saved.simlockDeviceHosts[0], gatewayUrl: "http://127.0.0.1:1" },
            ],
          },
        }),
      );
      assert.equal(swapped._tag, "Failure");
      const identity = yield* client["device.simlockIdentity"]({ hostId: sim.id });
      assert.equal(identity.signedInAs, "agent-one");
      const user = yield* client["device.easAccount"]({ hostId: expo.id });
      assert.equal(user.apps[0].fullName, "@sample/demo");
      const list = yield* client["device.list"]({});
      assert.ok(list.hosts.some((v) => v.kind === "eas"));
      assert.ok(list.devices.some((v) => v.id === "simlock:ios@26.1:iPhone"));
      assert.equal(acquired, 0);
      const simSession = yield* client["device.open"]({
        threadId: tid,
        hostId: "pool",
        deviceId: "simlock:ios@26.1:iPhone",
        platform: "ios",
      });
      assert.equal(simSession.deviceId, "remote-lease-a");
      const capture = yield* Effect.promise(() =>
        fetch(
          origin +
            "/api/device-hub/vendor/serve-sim/api/screenshot?hostId=pool&device=remote-lease-a",
          { headers: { cookie } },
        ),
      );
      assert.equal(capture.status, 200);
      yield* client["device.close"]({ threadId: tid, hostId: "pool" });
      assert.equal(simlock, 1);
      const session = yield* client["device.open"]({
        threadId: tid,
        hostId: "cloud",
        deviceId: "eas-ios",
        platform: "ios",
      });
      assert.equal(session.deviceId, "expo-1");
      assert.equal(acquired, 1);
      const failed = yield* Effect.result(
        client["device.open"]({
          threadId: tid,
          hostId: "cloud",
          deviceId: "eas-android",
          platform: "android",
        }),
      );
      assert.equal(failed._tag, "Failure");
      assert.equal(acquired, 1);
      failOnce = true;
      const closing = yield* Effect.result(
        client["device.close"]({ threadId: tid, hostId: "cloud" }),
      );
      assert.equal(closing._tag, "Failure");
      assert.ok(active);
      console.log(
        "OK  Secret-backed Expo and Simlock fixtures, concurrency cap, lease release and failed-stop tracking",
      );
    });
    await stop("SIGKILL");
    await session(function* ({ client }) {
      yield* Effect.promise(async () => {
        for (let n = 0; n < 100 && !stops; n++)
          await new Promise((resolve) => setTimeout(resolve, 50));
        assert.equal(stops, 1);
      });
      const check = yield* client["device.list"]({ inspectOnly: true });
      assert.ok(!JSON.stringify(check).includes("mock-"));
      const installed = yield* client["device.list"]({ updateTool: "agent", retryHostId: "local" });
      assert.ok(
        installed.hosts
          .find((h) => h.id === "local")
          .tools.agent.installedVersions.includes("0.21.41"),
      );
      yield* client["server.updateSettings"]({ patch: { enableDeviceSupport: false } });
      const hidden = yield* client["device.list"]({});
      assert.deepEqual(hidden.sessions, []);
      assert.deepEqual(hidden.devices, []);
      yield* client["device.configure"]({ enabled: false, agentAccessEnabled: false });
      yield* client["server.updateSettings"]({
        patch: { easDeviceHosts: [], simlockDeviceHosts: [], simlockDeviceHostsEnabled: false },
      });
      console.log("OK  Restart reclaims an unconfirmed Expo session without re-opening it");
    });
    if (invalid) throw invalid;
  } finally {
    await stop();
    delete env.T3_TEST_DEVICES;
    delete env.T3_RUST_EXPO_TEST_URL;
    for (const name of commands) await rm(join(root, name), { force: true });
    gateway.closeAllConnections();
    gateway.close();
  }
}
