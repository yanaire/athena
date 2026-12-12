// The locally installed browser receives only loopback requests. No saved
// user browser context, cloud account or public DNS record is involved.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { once } from "node:events";
import { existsSync, readFileSync } from "node:fs";
import { createServer } from "node:https";
import { request } from "node:http";
const require = createRequire(resolve(process.env.T3_SOURCE || "../..", "apps/web/package.json"));
const { chromium } = require("playwright");
const chrome =
  process.env.T3_TEST_CHROME ||
  [
    chromium.executablePath(),
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
  ].find((v) => existsSync(v));

export async function openPage(origin, opts = {}) {
  const { fakeMic, ...settings } = opts;
  const audio = fakeMic ? ["--use-fake-device-for-media-stream", "--mute-audio"] : [];
  const browser = await chromium.launch({
    headless: true,
    executablePath: chrome,
    args: [
      ...audio,
      "--disable-background-networking",
      "--disable-component-update",
      "--no-first-run",
      "--disable-sync",
    ],
  });
  try {
    const context = await browser.newContext({
      ignoreHTTPSErrors: origin.startsWith("https://127.0.0.1:"),
      locale: "ko-KR",
      serviceWorkers: "block",
      viewport: { width: 1200, height: 850 },
      ...settings,
    });
    const errors = [];
    await context.route("**/*", async (route) => {
      const address = new URL(route.request().url());
      if (address.origin === origin || ["blob:", "data:"].includes(address.protocol))
        await route.continue();
      else {
        errors.push("Unexpected request outside fixture");
        await route.abort();
      }
    });
    const page = await context.newPage();
    page.setDefaultTimeout(3800);
    page.on("pageerror", (error) => {
      errors.push(error.message);
      console.error("Rust UI error", error.message.slice(0, 200));
    });
    page.on("console", (msg) => {
      if (msg.type() === "error" && !msg.text().includes("Failed to load resource")) {
        errors.push(msg.text());
        console.error("Rust UI console", msg.text().slice(0, 180));
      }
    });
    return { browser, page, check: () => assert.deepEqual(errors, []) };
  } catch (e) {
    await browser.close();
    throw e;
  }
}
export async function testGuest({ origin, invite, root }) {
  const key = join(root, "web-key.pem");
  const cert = join(root, "web-cert.pem");
  execFileSync(
    "openssl",
    [
      "req",
      "-newkey",
      "rsa:2048",
      "-x509",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=127.0.0.1",
      "-keyout",
      key,
      "-out",
      cert,
    ],
    { stdio: "ignore" },
  );
  const proxy = createServer({ key: readFileSync(key), cert: readFileSync(cert) }, (req, res) => {
    if (!req.url.startsWith("/") || req.url.startsWith("//")) {
      res.writeHead(400);
      res.end();
      return;
    }
    const headers = { ...req.headers, host: "session.invalid" };
    if (headers.origin) headers.origin = "https://session.invalid";
    const upstream = request(origin + req.url, { method: req.method, headers }, (reply) => {
      res.writeHead(reply.statusCode, reply.headers);
      reply.pipe(res);
      res.on("close", () => reply.destroy());
    });
    upstream.on("error", () => res.destroy());
    req.pipe(upstream);
  });
  proxy.listen(0, "127.0.0.1");
  await once(proxy, "listening");
  let browser;
  try {
    const base = "https://127.0.0.1:" + proxy.address().port;
    const test = await openPage(base);
    browser = test.browser;
    const { page } = test;
    await page.goto(base + "/guest" + new URL(invite.url).hash);
    await page.getByLabel("표시할 이름").fill("가람");
    await page.screenshot({ path: "target/guest-join.png" });
    await page.getByRole("button", { name: "참여하기" }).click();
    await page.getByText("guest demo", { exact: true }).first().waitFor();
    await page.locator(".assistant").first().waitFor();
    assert.equal(page.url(), base + "/guest?share=" + invite.share.id);
    await page.reload();
    await page.getByText("가람", { exact: false }).first().waitFor();
    const text = page.getByLabel("메시지 제안");
    await text.fill("작업 요약과 변경 파일을 함께 정리해 주세요.");
    await page
      .locator("#files")
      .setInputFiles({
        name: "meeting.txt",
        mimeType: "text/plain",
        buffer: Buffer.from("fixture"),
      });
    await page.getByRole("button", { name: "제안 보내기" }).click();
    await page.getByText("검토 대기", { exact: true }).waitFor();
    assert.equal(await text.inputValue(), "");
    await page.screenshot({ path: "target/guest-ui.png" });
    await page.setViewportSize({ width: 390, height: 780 });
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: "target/guest-proposals.png" });
    await page.getByRole("button", { name: "대화 보기" }).first().click();
    await page.locator(".conversation").waitFor();
    await page.screenshot({ path: "target/guest-phone.png" });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    test.check();
    return {
      async verifyClosed() {
        await page.getByText("공유가 종료되었습니다").waitFor();
        test.check();
      },
      async close() {
        await browser.close();
        proxy.closeAllConnections();
        proxy.close();
      },
    };
  } catch (e) {
    if (browser) await browser.close();
    proxy.closeAllConnections();
    proxy.close();
    throw e;
  }
}
