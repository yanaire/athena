// Regression test with the production T3 web bundle and an offline app-server.
// The temporary project is the only directory the fixture edits.
import assert from "node:assert/strict";
import { once } from "node:events";
import { spawn, execFileSync } from "node:child_process";
import {
  mkdtemp,
  realpath,
  mkdir,
  copyFile,
  chmod,
  writeFile,
  readFile,
  rm,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve, delimiter } from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

const web = resolve(process.env.T3_SOURCE || "../..", "apps/web");
const { chromium } = await import(pathToFileURL(join(web, "node_modules/playwright/index.mjs")));
const temp = await realpath(await mkdtemp(join(tmpdir(), "t3code-chat-")));
const project = join(temp, "test-project");
let server, browser, page;
const errors = [],
  failed = [];
try {
  await mkdir(project);
  await writeFile(join(temp, "package.json"), '{"type":"module"}');
  await copyFile(new URL("provider.mjs", import.meta.url), join(temp, "codex"));
  await chmod(join(temp, "codex"), 0o700);
  const git = (...args) =>
    execFileSync(
      "git",
      [
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "commit.gpgSign=false",
        ...args,
      ],
      { cwd: project, stdio: "ignore" },
    );
  git("init", "-b", "main");
  await writeFile(join(project, "README.md"), "# Sample\n");
  git("add", ".");
  git("commit", "-m", "initial");
  server = spawn(
    resolve(process.env.T3_SERVER_BINARY || "target/debug/t3-server"),
    [project, "--base-dir", join(temp, "state"), "--web-dir", join(web, "dist")],
    {
      env: {
        HOME: temp,
        SHELL: "/bin/sh",
        LANG: "en_US.UTF-8",
        PATH: temp + delimiter + process.env.PATH,
        T3_TRACE_RPC: "1",
        FIXTURE_LOG: join(temp, "provider.log"),
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  server.stderr.on("data", (data) => failed.push(...String(data).trim().split("\n")));
  const line = await createInterface({ input: server.stdout })[Symbol.asyncIterator]().next();
  assert.ok(line.value?.startsWith("pairingUrl: "));
  browser = await chromium.launch({ channel: "chrome", headless: true });
  page = await browser.newPage({ locale: "en-US", viewport: { width: 1380, height: 920 } });
  page.setDefaultTimeout(12500);
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(line.value.slice("pairingUrl: ".length));
  const start = page.getByRole("button", { name: "Start", exact: true }).first();
  const editor = page.locator('[contenteditable="true"]:visible').first();
  await start.or(editor).first().waitFor();
  if (await start.isVisible()) await start.click();
  const send = async (text) => {
    await editor.click();
    await page.keyboard.insertText(text);
    await page.keyboard.press("Enter");
  };
  await send("approval");
  await page.getByRole("button", { name: "Allow once", exact: true }).first().click();
  await page.getByText("안녕하세요 🌎", { exact: true }).first().waitFor();
  assert.equal(await readFile(join(project, "approved.txt"), "utf8"), "승인\n");
  await page.reload();
  await page.getByText("안녕하세요 🌎", { exact: true }).first().waitFor();
  await send("resume");
  await page.getByText("안녕하세요 🌎", { exact: true }).nth(1).waitFor();
  const trace = await readFile(join(temp, "provider.log"), "utf8");
  assert.ok(trace.includes("thread/resume"));
  assert.deepEqual(errors, []);
  console.log("OK  Web chat, native approval, checkpoint, page reload and resumed turn");
} catch (error) {
  if (page) {
    console.error(
      (
        await page
          .locator("body")
          .innerText({ timeout: 2000 })
          .catch(() => "")
      ).slice(-1000),
    );
  }
  console.error(errors.slice(0, 3));
  process.exitCode = 1;
  console.error(
    String(error)
      .split("\n")
      .slice(0, 4)
      .join("\n")
      .replace(/token=\S+/g, "redacted"),
  );
} finally {
  if (failed.length)
    console.log([...new Set(failed.filter((s) => s.startsWith("RPC failed ")))].join(", "));
  if (browser) await browser.close();
  if (server && server.exitCode === null && !server.signalCode) {
    const stopped = once(server, "exit");
    server.kill("SIGINT");
    const timeout = setTimeout(() => server.kill("SIGKILL"), 8000);
    await stopped;
    clearTimeout(timeout);
  }
  await rm(temp, { recursive: true, force: true });
}
