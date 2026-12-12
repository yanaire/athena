#!/usr/bin/env node
// In-memory SDK substitutes. Only used in a temporary test HOME.
import assert from "node:assert/strict";
import {
  appendFileSync,
  readFileSync,
  writeFileSync,
  mkdirSync,
  existsSync,
  rmSync,
} from "node:fs";
import { join, basename } from "node:path";
import { deflateSync, crc32 } from "node:zlib";
import { execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { once } from "node:events";
const name = basename(process.argv[1]);
const args = process.argv.slice(2);
const dir = process.env.T3_TEST_DEVICES;
if (!dir || !existsSync(join(dir, "fixture-device")))
  throw Error("Use the isolated device fixture");
const file = (key) => join(dir, "fixture-" + key);
const value = (key) => args[args.indexOf(key) + 1];
const responds = (key, s) => {
  if (s) writeFileSync(file(key), s);
  return existsSync(file(key)) ? readFileSync(file(key), "utf8") : "";
};
const emit = (v) => console.log(typeof v === "string" ? v : JSON.stringify(v));
const style = () => responds("style") || "light";
function png() {
  const w = 290,
    h = 600;
  const be = (n) => {
    const bytes = Buffer.alloc(4);
    bytes.writeUInt32BE(n);
    return bytes;
  };
  const chunk = (tag, body = Buffer.alloc(0)) => {
    const data = Buffer.concat([Buffer.from(tag), body]);
    return Buffer.concat([be(body.length), data, be(crc32(data))]);
  };
  const raw = Buffer.alloc((w * 3 + 1) * h);
  const colors = [
    [132, 162, 240],
    [49, 184, 165],
    [243, 172, 93],
    [230, 94, 123],
    [169, 132, 248],
    [60, 122, 200],
  ];
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const xx = x % 70,
        yy = y % 76;
      const color =
        y < 35 || y > 565
          ? [14, 18, 30]
          : y < 261
            ? colors[Math.floor(x / 49)]
            : yy > 14 && yy < 62 && xx > 12 && xx < 60
              ? colors[(Math.floor(x / 70) + Math.floor(y / 76)) % 6]
              : [40, 45, 60];
      raw.set(color, (w * 3 + 1) * y + 3 * x + 1);
    }
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", Buffer.concat([be(w), be(h), Buffer.from([8, 2, 0, 0, 0])])),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND"),
  ]);
}
appendFileSync(file("requests"), JSON.stringify([name, ...args]) + "\n");
if (name === "xcrun") {
  if (args[0] === "--find") emit("/test/simctl");
  else if (args[1] === "list")
    emit({
      devices: {
        "com.apple.CoreSimulator.SimRuntime.iOS-26-0": [
          {
            udid: "SIM-11",
            name: "iPhone 17",
            isAvailable: true,
            state: responds("boot") || "Booted",
          },
          {
            udid: "SIM-22",
            name: "iPad Pro",
            isAvailable: true,
            state: responds("pad") || "Shutdown",
          },
          { udid: "bad", name: "Unavailable", isAvailable: false, state: "Shutdown" },
        ],
      },
    });
  else if (args[1] === "io" && args[3] === "screenshot") writeFileSync(args.at(-1), png());
  else if (args[1] === "boot" || args[1] === "shutdown")
    responds(args[2] === "SIM-11" ? "boot" : "pad", args[1] === "boot" ? "Booted" : "Shutdown");
  else if (args[1] === "ui") {
    if (args[3] === "appearance") {
      if (args[4]) responds("style", args[4]);
      emit(style());
    }
    if (args[3] === "content_size") emit(responds("text", args[4]) || "large");
    if (args[3] === "increase_contrast") emit(responds("contrast", args[4]) || "disabled");
  }
} else if (name === "adb") {
  if (args[0] === "devices")
    emit(
      "List of devices attached\nUSB-SAMPLE device model:Pixel_9 transport_id:3\n" +
        (existsSync(file("avd")) ? "emulator-5554 device model:Pixel_8\n" : "") +
        "ignored offline",
    );
  else if (args[0] === "version") emit("Android Debug Bridge version 1.0.41");
  else if (args[2] === "exec-out") process.stdout.write(png());
  else if (args[2] === "emu") {
    if (args[3] === "kill") rmSync(file("avd"), { force: true });
    else emit("Pixel_API_36\nOK");
  } else if (args[3] === "getprop")
    emit(
      args.length === 4 ? "[ro.build.version.release]: [16]\n[ro.product.model]: [Pixel 9]" : "1",
    );
  else if (args.includes("night"))
    emit(
      "Night mode: " + (responds("night", args.at(-1) === "night" ? null : args.at(-1)) || "no"),
    );
  else if (args.includes("font_scale"))
    emit(responds("font", args.includes("put") ? args.at(-1) : null) || "1.0");
  else if (args.includes("dumpsys")) emit("mCurrentFocus=Window{f111 u0 dev.fixture/.Main}");
} else if (name === "emulator") {
  if (args.includes("-list-avds")) emit("Pixel_API_36");
  else if (args.includes("-avd")) responds("avd", value("-avd"));
} else if (name === "ssh") {
  assert.equal(args.at(-2), "fixture@local.test");
  assert.ok(args.includes("StrictHostKeyChecking=yes"));
  assert.ok(!/[;&\x60\$]/.test(args.at(-1)));
  if (args.at(-1) !== "true") process.stdout.write(execFileSync("/bin/sh", ["-c", args.at(-1)]));
} else if (name === "agent-device") {
  if (args[0] === "--version") emit("0.21.41");
  else if (args[0] === "open" && args.includes("--config")) {
    const config = JSON.parse(readFileSync(value("--config"), "utf8"));
    assert.equal(config.daemonAuthToken, "mock-gateway-secret");
    const d = join(config.stateDir, "remote-connections");
    mkdirSync(d, { recursive: true });
    writeFileSync(
      join(d, value("--session") + ".json"),
      JSON.stringify({ leaseId: "remote-lease-a" }),
    );
    emit({ ok: true });
  } else if (args[0] === "screenshot") writeFileSync(args[1], png());
  else emit({ ok: true, target: value("--udid"), session: value("--session") });
} else if (name === "expo-device-hub") {
  if (args[0] === "--version") {
    emit("0.26.1");
    process.exit(0);
  }
  assert.equal(value("--host"), "127.0.0.1");
  const hub = createServer((req, res) => {
    if (
      req.headers.authorization !== "Bearer fixture-hub" ||
      req.headers.cookie ||
      /token|hostId|wsTicket/.test(req.url)
    ) {
      res.writeHead(401);
      return res.end();
    }
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify({ path: req.url }));
  });
  hub.listen(Number(value("--port")), "127.0.0.1");
  await once(hub, "listening");
  emit("http://127.0.0.1:" + hub.address().port + "/?token=fixture-hub");
} else if (name === "npm") {
  assert.ok(args.includes("install"));
  const pkg = args.at(-1);
  assert.match(pkg, /^(agent-device@0\.21\.41|expo-device-hub@0\.26\.1)$/);
  const [tool, version] = pkg.split("@"),
    base = join(value("--prefix"), "node_modules", tool);
  const entry = tool === "agent-device" ? "bin/agent-device.mjs" : "dist/server/cli.mjs";
  mkdirSync(join(base, "bin"), { recursive: true });
  mkdirSync(join(base, "dist/server"), { recursive: true });
  writeFileSync(join(base, "package.json"), JSON.stringify({ name: tool, version }));
  writeFileSync(join(base, entry), "#!/usr/bin/env node\nprocess.exit(0);\n");
} else throw Error("Unknown SDK fixture");
