#!/usr/bin/env node
// Isolated service manager. No job is registered with the operating system.
import { basename, join } from "node:path";
import { appendFileSync, existsSync, unlinkSync, writeFileSync } from "node:fs";
const [exe, ...args] = process.argv.slice(1);
const bin = process.env.T3_TEST_SERVICE_BIN;
if (!bin || !exe.startsWith(bin + "/")) process.exit(96);
const os = process.env.T3_TEST_SERVICE_OS;
const name = basename(exe);
const path = join(bin, os + ".active");
const started = () => writeFileSync(path, "loaded");
const stopped = () => {
  if (existsSync(path)) unlinkSync(path);
};
const active = () => process.exit(existsSync(path) ? 0 : 3);
appendFileSync(join(bin, "actions"), JSON.stringify([name, ...args]) + "\n");
if (process.env.T3_TEST_FAIL && args.includes(process.env.T3_TEST_FAIL)) process.exit(33);
switch (name) {
  case "launchctl":
    if (os !== "macos") process.exit(98);
    switch (args[0]) {
      case "print":
        active();
        break;
      case "bootout":
        stopped();
        break;
      case "bootstrap":
        if (!existsSync(args.at(-1))) process.exit(99);
        started();
        break;
      case "enable":
      case "disable":
        break;
      default:
        process.exit(97);
    }
    break;
  case "systemctl":
    if (os !== "linux" || args[0] !== "--user") process.exit(98);
    switch (args[1]) {
      case "is-active":
        active();
        break;
      case "disable":
        stopped();
        break;
      case "start":
      case "restart":
        started();
        break;
      case "enable":
      case "daemon-reload":
        break;
      default:
        process.exit(97);
    }
    break;
  case "schtasks.exe":
    if (os !== "windows") process.exit(98);
    switch (args[0]) {
      case "/Query":
        active();
        break;
      case "/Create":
        if (!existsSync(args.at(-2))) process.exit(99);
        started();
        break;
      case "/Delete":
        stopped();
        break;
      case "/Run":
      case "/Change":
      case "/End":
        break;
      default:
        process.exit(97);
    }
    break;
  default:
    process.exit(95);
}
