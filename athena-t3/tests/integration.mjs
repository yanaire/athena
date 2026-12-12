import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  readFileSync,
  renameSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
} from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "../../target/athena-t3/apps/web/node_modules/playwright/index.mjs";
import { setupCodex } from "./codex.mjs";

const root = resolve(import.meta.dirname, "../..");
const shots = process.env.ATHENA_TEST_SCREENSHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const capture = async (name, tab = page) => {
  if (shots && tab)
    await tab.screenshot({ path: join(shots, name + ".png"), animations: "disabled" });
};
const temp = mkdtempSync(join(tmpdir(), "athena-t3-"));
const project = join(temp, "project");
mkdirSync(project);
for (const fixture of [
  "research-tool-execution/cad/AthenaModel.step",
  "synthetic-emg/manuscript.pdf",
]) {
  copyFileSync(
    join(root, "docs/native-engine/evidence", fixture),
    join(project, fixture.split("/").at(-1)),
  );
}
const address = createServer().listen(0, "127.0.0.1");
await once(address, "listening");
const port = address.address().port;
address.close();
const isolated = setupCodex(join(temp, "home"), temp);
const server = spawn(
  process.execPath,
  [
    join(root, "target/athena-t3/apps/server/dist/bin.mjs"),
    "--host",
    "127.0.0.1",
    "--port",
    String(port),
    "--no-browser",
    "--base-dir",
    join(temp, "home"),
    "--auto-bootstrap-project-from-cwd",
  ],
  {
    cwd: project,
    stdio: ["ignore", "pipe", "pipe"],
    env: {
      ...process.env,
      T3CODE_TELEMETRY_ENABLED: "false",
      ...isolated,
    },
  },
);
let log = "";
for (const stream of [server.stdout, server.stderr])
  stream.on("data", (chunk) => {
    log = (log + chunk).slice(-32000);
  });
let browser, page;
let verified = false;
let excludedResearch;
try {
  let pair;
  for (let i = 0; i < 240 && server.exitCode === null; i++) {
    pair = log.match(/pairingUrl: ['"]?(https?:[^\s'"]+)/)?.[1];
    if (pair) break;
    await delay(125);
  }
  assert.ok(pair, "Local T3 did not issue a pairing link");
  const api = new URL("/api/athena/research", pair);
  const selection = new URL("/api/athena/selection", pair);
  const unauthorized = await fetch(selection, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: "{}",
  });
  assert.ok([401, 403].includes(unauthorized.status));
  const anonymous = await fetch(api, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ thread: "x", action: "outputs" }),
  });
  assert.ok([401, 403].includes(anonymous.status), "Research endpoint must authenticate");
  browser = await chromium.launch({
    channel: "chrome",
    headless: true,
    args: ["--enable-unsafe-swiftshader"],
  });
  page = await browser.newPage({ locale: "en-US", viewport: { width: 1430, height: 908 } });
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const btn = (name) => page.getByRole("button", { name, exact: true });
  const click = async (name) => btn(name).first().click();
  const lab = page.locator('section[aria-label="Athena"]');
  const openLab = async () => {
    await btn("Outputs").waitFor();
    await lab.waitFor({ timeout: 1400 }).catch(() => click("Outputs"));
    await lab.waitFor();
  };
  const fileAction = async (name, action) => {
    await click("Add panel surface");
    await page.getByRole("menuitem", { name: /Files/ }).first().click();
    await page.getByRole("treeitem").filter({ hasText: name }).first().click();
    await click(action);
  };
  await page.goto(pair);
  await btn("Start").first().or(btn("Outputs").first()).first().waitFor();
  if (await btn("Start").first().isVisible()) await click("Start");
  await capture("01-entry");
  await openLab();
  const call = async (body) => {
    const response = await page.request.post(api.toString(), {
      data: { thread: "other-thread", ...body },
    });
    assert.equal(response.status(), 200);
    return response.json();
  };
  assert.deepEqual(await call({ action: "outputs" }), {
    contractVersion: 1,
    outputs: [],
    draft: true,
  });
  assert.ok((await call({ action: "output", name: "private.json", version: 1 })).error);
  const bypass = await page.request.post(api.toString(), {
    data: { thread: "other-thread", action: "compare", seed: 42, minimum: 0.1, dataset: "signal" },
  });
  assert.equal(bypass.status(), 403);
  const noThread = await page.request.post(selection.toString(), {
    data: { thread: "other-thread", data: "eA==", sha256: "0".repeat(64) },
  });
  assert.equal(noThread.status(), 404);
  const noTool = await page.request.post(selection.toString(), {
    data: { thread: "other-thread", action: "begin" },
  });
  assert.equal(noTool.status(), 403);
  await lab.getByText("No outputs yet").waitFor();
  assert.equal(await btn("Start study").count(), 0);
  await click("Outputs");
  await lab.waitFor({ state: "hidden" });
  let failCopy = true;
  let copyReads = 0;
  let currentThread;
  await page.route("**/api/athena/research", async (route) => {
    const body = route.request().postDataJSON();
    if (body.thread !== "other-thread") currentThread = body.thread;
    if (body.action === "output" && body.name === "comparison.md") {
      copyReads++;
      if (failCopy) return route.fulfill({ status: 503, body: "temporarily unavailable" });
    }
    return route.continue();
  });
  const editor = page.locator('[contenteditable="true"]:visible').first();
  await editor.click();
  await page.keyboard.insertText("Hello from the offline chat test");
  await page.keyboard.press("Enter");
  await page.getByText("Offline fixture ready", { exact: true }).first().waitFor();
  assert.equal(await lab.isVisible(), false);
  assert.doesNotMatch(readFileSync(join(temp, "codex.log"), "utf8"), /tools\/call/);
  await editor.click();
  await page.keyboard.insertText("Synthetic signal study. Check before running the experiment.");
  await page.keyboard.press("Enter");
  await page
    .getByText(/로컬 Python에서 합성 데이터/)
    .first()
    .waitFor({ timeout: 25000 });
  await capture("02-consent");
  await page
    .getByRole("button", { name: /^(Decline|Deny|Reject)$/i })
    .first()
    .click();
  await page.getByText("Research stopped", { exact: true }).first().waitFor();
  assert.match(readFileSync(join(temp, "codex.log"), "utf8"), /UI did not accept/);
  await openLab();
  await lab.getByText("No outputs yet").waitFor();
  await click("Outputs");
  await lab.waitFor({ state: "hidden" });
  console.log("Ordinary chat stays idle, and declining the in-chat approval leaves no results");
  await editor.click();
  await page.keyboard.insertText(
    "Synthetic signal study. Compare the classifiers and write a research paper.",
  );
  await page.keyboard.press("Enter");
  await page
    .getByText(/로컬 Python에서 합성 데이터/)
    .first()
    .waitFor({ timeout: 25000 });
  await page
    .getByRole("button", { name: /^(Approve|Allow|Allow once|Accept)$/i })
    .first()
    .click();
  await page.getByText("Research complete", { exact: true }).first().waitFor({ timeout: 30000 });
  await lab.waitFor();
  await lab.getByText("Research archive", { exact: true }).waitFor();
  assert.deepEqual(await call({ action: "outputs" }), {
    contractVersion: 1,
    outputs: [],
    draft: true,
  });
  await lab.getByText(/Some copies could not be saved/).waitFor();
  assert.ok(copyReads >= 1);
  const failedReads = copyReads;
  failCopy = false;
  await lab.getByRole("button", { name: "Retry", exact: true }).click();
  await lab.getByText(/Some copies could not be saved/).waitFor({ state: "hidden" });
  assert.ok(copyReads > failedReads);
  const index = await call({ action: "outputs", thread: currentThread });
  assert.equal(index.study.status, "completed");
  assert.equal(index.study.trials[0].reproduced, true);
  assert.equal(index.contractVersion, 1);
  assert.ok(index.study.goal.includes("Synthetic signal"));
  assert.ok(index.outputs.some((r) => r.name === "manuscript-draft.md"));
  assert.ok(index.outputs.some((r) => r.name === "manuscript.md"));
  console.log(
    "Draft retention, explicit retry after a failed download and verified study index passed",
  );
  await capture("03-outputs");
  await click("View chart");
  await lab.getByText("+12.50 pp", { exact: true }).first().waitFor();
  await lab.getByText("Matched", { exact: true }).waitFor();
  await capture("04-replay");
  await click("Bookshelf");
  await lab
    .getByRole("button", { name: /Synthetic Signal Study/ })
    .first()
    .click();
  await lab
    .getByText(/We compared classifiers/)
    .first()
    .waitFor();
  const stored = async (thread, name) =>
    page.evaluate(
      async ({ thread, name }) => {
        const db = await new Promise((resolve, reject) => {
          const open = indexedDB.open("athena.research");
          open.onsuccess = () => resolve(open.result);
          open.onerror = () => reject(open.error);
        });
        try {
          const items = await new Promise((resolve, reject) => {
            const request = db.transaction("items").objectStore("items").getAll();
            request.onsuccess = () => resolve(request.result);
            request.onerror = () => reject(request.error);
          });
          return items.some((i) => i.origin?.thread === thread && i.name === name);
        } finally {
          db.close();
        }
      },
      { thread, name },
    );
  assert.equal(await stored(currentThread, "manuscript.md"), true);
  await click("Remove from library");
  await lab.getByText(/The server original will remain/).waitFor();
  await lab.getByRole("button", { name: "Remove", exact: true }).click();
  await lab.getByText(/The server original will remain/).waitFor({ state: "hidden" });
  await page.reload();
  await openLab();
  await click("This conversation");
  await lab.getByText("Research archive", { exact: true }).waitFor();
  assert.equal(await stored(currentThread, "manuscript.md"), false);
  await lab.getByText("Manuscript", { exact: true }).click();
  await lab
    .getByText(/We compared classifiers/)
    .first()
    .waitFor();
  assert.equal(await stored(currentThread, "manuscript.md"), true);
  console.log(
    "Removed device copy stays deleted across reload. Explicit reopening restores the server edition.",
  );
  console.log(
    "Ordinary T3 chat, native tool approval, actual synthetic comparison, verified chart, manuscript and archive passed",
  );
  await fileAction("AthenaModel", "View in 3D");
  await lab
    .getByText(/30 × 50 × 23 mm/)
    .first()
    .waitFor();
  await click("Measure distance");
  const canvas = lab.locator("canvas").first();
  const area = await canvas.boundingBox();
  assert.ok(area?.width > 150);
  await canvas.click({ position: { x: area.width * 0.5, y: area.height * 0.5 } });
  await click("Nearest edge");
  await canvas.click({ position: { x: area.width * 0.55, y: area.height * 0.48 } });
  await lab.getByText(/Distance ≈/).waitFor();
  await capture("07-cad");
  await click("Use in chat");
  await lab.getByText(/Mesh bounds/).waitFor();
  assert.equal(await lab.getByRole("checkbox").isChecked(), false);
  await click("Add to draft");
  await lab.getByText("Added to your draft. Review before sending.").waitFor();
  assert.match(await editor.innerText(), /Mesh bounds/);
  const clearDraft = async (input, tab = page) => {
    await input.click();
    await tab.keyboard.press("ControlOrMeta+A");
    await tab.keyboard.press("Backspace");
  };
  await clearDraft(editor);
  await click("Use in chat");
  await lab.getByRole("checkbox").check();
  const stepSaved = page.waitForResponse((r) => r.url() === selection.toString());
  await click("Save and add to draft");
  const step = await (await stepSaved).json();
  assert.equal(step.source.mediaType, "model/step");
  assert.equal(step.size, readFileSync(join(project, "AthenaModel.step")).byteLength);
  await lab.getByText("Added to your draft. Review before sending.").waitFor();
  assert.match(await editor.innerText(), /STEP-[a-f0-9]{24}/);
  assert.ok(
    (
      await call({
        thread: currentThread,
        action: "output",
        name: "selected.step",
        version: step.source.version,
      })
    ).error,
  );
  await clearDraft(editor);
  await click("Wireframe");
  assert.equal(await btn("Wireframe").getAttribute("aria-pressed"), "true");
  await click("Reset view");
  await fileAction("manuscript", "Save to bookshelf");
  await click("Next page");
  await lab.locator('canvas[aria-label="Page 2"]').waitFor();
  await click("Bookmark");
  await lab.locator('button[aria-label="Bookmark"][aria-pressed="true"]').waitFor();
  await lab.locator("[data-pdf-text-layer] span").first().waitFor({ state: "attached" });
  const find = lab
    .locator("[data-pdf-text-layer] span")
    .filter({ hasText: /[a-zA-Z]{5}/ })
    .first();
  await find.waitFor();
  const term = (await find.textContent()).match(/[a-zA-Z]{5}/)[0];
  await click("Find in paper");
  await lab.getByRole("searchbox").fill(term);
  await lab.locator(".pdf-find-match").first().waitFor();
  await capture("08-pdf");
  await click("Close search");
  await find.dblclick();
  await click("Use in chat");
  await lab.locator("blockquote").waitFor();
  await click("Use in chat");
  const exported = page.waitForEvent("download");
  await click("Export book with bookmarks");
  const saved = await exported;
  assert.equal(saved.suggestedFilename(), "manuscript.pdf.athenabook");
  await saved.saveAs(join(temp, "saved.athenabook"));
  await click("Full screen");
  await click("Spread");
  await lab.locator('canvas[aria-label="Page 3"]').waitFor();
  await capture("08-spread");
  await click("Exit full screen");
  await click("Back to library");
  await page.reload();
  await openLab();
  await click("Bookshelf");
  const shelfDownload = page.waitForEvent("download");
  await click("Export visible books with reading history");
  const savedShelf = await shelfDownload;
  await savedShelf.saveAs(join(temp, "library.athenashelf"));
  const shelfBytes = readFileSync(join(temp, "library.athenashelf"));
  assert.equal(shelfBytes.subarray(0, 8).toString(), "ATHSHLF1");
  assert.ok(shelfBytes.readUInt32LE(8) >= 2);
  await capture("10-shelf");
  await lab
    .getByRole("button", { name: /manuscript/i })
    .first()
    .click();
  await lab.locator('canvas[aria-label="Page 2"]').waitFor();
  assert.equal(await btn("Bookmark").getAttribute("aria-pressed"), "true");
  console.log("T3 file actions, CAD and PDF reading position after reload passed");
  await lab.locator("input[type=file]").setInputFiles({
    name: "metrics.csv",
    mimeType: "text/csv",
    buffer: Buffer.from("epoch,loss,score\n1,1.4,0.1\n2,0.4,0.8\n"),
  });
  await click("score");
  await click("Line");
  await lab.locator("svg polyline").first().waitFor();
  await click("Table");
  await lab.getByRole("cell", { name: "0.8", exact: true }).waitFor();
  const add = async (name, content) =>
    lab.locator("input[type=file]").setInputFiles({
      name,
      mimeType: name.endsWith(".json") ? "application/json" : "text/csv",
      buffer: Buffer.from(content),
    });
  await add(
    "manual.json",
    JSON.stringify({
      baseline_balanced_accuracy: 0.8,
      proposed_balanced_accuracy: 0.6,
      minimum_improvement: 0.1,
      reproduced: true,
      supported: true,
    }),
  );
  await lab.getByText("Below threshold", { exact: true }).waitFor();
  await lab.getByText("User supplied · unverified", { exact: true }).waitFor();
  await lab.getByText("Unverified", { exact: true }).waitFor();
  assert.equal(await lab.getByText("Matched", { exact: true }).count(), 0);
  await capture("05-unverified");
  await add("missing.csv", "time,score,group\n0,10,start\n1,,gap\n1000,30,end\n");
  await lab.getByText("Missing 1", { exact: true }).waitFor();
  assert.equal(await lab.locator("svg polyline").count(), 0);
  await click("Table");
  await lab.getByRole("cell", { name: "gap" }).waitFor();
  await lab.getByRole("cell", { name: "30", exact: true }).waitFor();
  await capture("06-missing");
  await click("This conversation");
  const download = page.waitForEvent("download");
  await lab.getByText("Research archive", { exact: true }).click();
  const archive = await download;
  assert.equal(archive.suggestedFilename(), "project.athena");
  assert.ok(readFileSync(await archive.path()).length > 300);
  assert.deepEqual(errors, []);
  const localized = await browser.newContext({
    locale: "ko-KR",
    storageState: await page.context().storageState(),
  });
  const korean = await localized.newPage();
  await korean.goto(page.url());
  const research = korean.getByRole("button", { name: "결과물", exact: true });
  await research.waitFor({ timeout: 12000 });
  if ((await research.getAttribute("aria-pressed")) !== "true") await research.click();
  await korean.getByRole("button", { name: "서재", exact: true }).waitFor({ timeout: 5000 });
  await korean.getByRole("button", { name: "이 대화", exact: true }).click();
  await korean.getByText("연구 묶음", { exact: true }).waitFor();
  await capture("03-outputs-ko", korean);
  await korean.getByText("새 스레드", { exact: true }).first().waitFor();
  const koreanLab = korean.locator('section[aria-label="Athena"]');
  await koreanLab.locator("input[type=file]").setInputFiles(join(temp, "saved.athenabook"));
  await koreanLab.locator('canvas[aria-label$=" 2"]').waitFor();
  await korean.setViewportSize({ width: 390, height: 844 });
  const back = korean.getByRole("button", { name: "대화로 돌아가기", exact: true });
  await back.waitFor();
  const rect = await koreanLab.boundingBox();
  assert.ok(rect.width >= 388);
  assert.equal(await koreanLab.getByRole("button", { name: "두 쪽" }).first().isEnabled(), false);
  await capture("09-mobile", korean);
  const textButton = koreanLab.getByRole("button", { name: "텍스트 보기", exact: true });
  await textButton.click();
  const article = koreanLab.locator('article[data-athena-page="2"]');
  await article.waitFor();
  assert.ok((await article.innerText()).includes(term));
  assert.ok(await article.evaluate((element) => element.scrollWidth <= element.clientWidth + 1));
  await capture("09-mobile-text", korean);
  await textButton.click();
  await koreanLab.locator('canvas[aria-label$=" 2"]').waitFor();
  await back.click();
  await koreanLab.waitFor({ state: "hidden" });
  await korean.setViewportSize({ width: 1366, height: 820 });
  const koEditor = korean.locator('[contenteditable="true"]:visible').first();
  await clearDraft(koEditor, korean);
  await korean.keyboard.insertText("상자 설계 실험을 진행해 줘.");
  await korean.keyboard.press("Enter");
  await korean
    .getByText(/공학 플러그인을 실행할까요/)
    .first()
    .waitFor({ timeout: 25000 });
  await capture("02-ko-approval", korean);
  await korean.getByRole("button", { name: "승인", exact: true }).first().click({ timeout: 6000 });
  await korean.getByText("상자 설계 완료", { exact: true }).first().waitFor();
  await localized.close();
  await clearDraft(editor);
  await add("observations.csv", "time,score\n" + "1,4\n2,8\n".repeat(5000));
  await lab
    .getByText(/observations.csv ·/)
    .first()
    .waitFor();
  await click("Use in chat");
  await click("Save and add to draft");
  await lab.getByText("Added to your draft. Review before sending.").waitFor();
  const draft = await editor.innerText();
  assert.match(draft, /CSV-[a-f0-9]{24}/);
  assert.doesNotMatch(draft, /sha256|\{"source"/);
  assert.doesNotMatch(draft, /1,4\n2,8/);
  await editor.click();
  await page.keyboard.press("Enter");
  await page
    .getByText(/선택한 CSV 원본/)
    .first()
    .waitFor({ timeout: 25000 });
  await page.getByRole("button", { name: "Approve", exact: true }).first().click();
  await page
    .getByText("CSV verified across 10000 rows", { exact: true })
    .first()
    .waitFor({ timeout: 20000 });
  await click("This conversation");
  await lab.getByText("Column statistics", { exact: true }).waitFor();
  await lab
    .getByText(/Count 10000 · Mean 6/)
    .first()
    .waitFor();
  await capture("12-file-results");
  if (process.env.ATHENA_TEST_LOCAL_APPS === "1") {
    const runLocal = async (tool) => {
      await clearDraft(editor);
      await page.keyboard.insertText(tool + " local fixture");
      await page.keyboard.press("Enter");
      await page
        .getByText(/공학 플러그인을 실행할까요/)
        .first()
        .waitFor({ timeout: 25000 });
      await btn("Approve").first().click();
      await page
        .getByText(tool.toLowerCase() + " local outputs ready", { exact: true })
        .first()
        .waitFor({ timeout: 40000 });
      await click("This conversation");
    };
    await runLocal("FreeCAD");
    await lab
      .getByText(/FreeCAD · STEP · 48/)
      .first()
      .waitFor();
    await lab.getByText("AthenaModel.step", { exact: true }).first().click();
    await lab
      .getByText(/48 × 30 × 26 mm/)
      .first()
      .waitFor();
    await lab.locator("canvas").first().waitFor();
    await capture("13-freecad");
    await runLocal("ngspice");
    await lab
      .getByText(/ngspice · Cutoff 159\./)
      .first()
      .waitFor();
    await lab.getByText("Frequency response", { exact: true }).first().click();
    await lab.locator("svg polyline").first().waitFor();
    const logScale = btn("Logarithmic X axis");
    assert.equal(await logScale.getAttribute("aria-pressed"), "true");
    await capture("14-ngspice");
    await logScale.click();
    assert.equal(await logScale.getAttribute("aria-pressed"), "false");
    await click("This conversation");
    await lab.getByText("Step response", { exact: true }).first().click();
    await lab.locator("svg polyline").first().waitFor();
    await lab.getByText("v_out_v", { exact: true }).first().waitFor();
    await capture("15-transient");
    console.log(
      "Locally installed FreeCAD and ngspice passed in chat, with live STEP, frequency and transient views.",
    );
  }
  const mainThread = currentThread;
  const mainURL = page.url();
  const disposableRow = page
    .locator("[data-thread-item]")
    .filter({ hasText: "New thread" })
    .first();
  await disposableRow.click();
  await clearDraft(editor);
  await page.keyboard.insertText("상자 설계 임시 보관 시험");
  await page.keyboard.press("Enter");
  await page
    .getByText(/공학 플러그인을 실행할까요/)
    .first()
    .waitFor({ timeout: 25000 });
  await btn("Approve").first().click();
  await page.getByText("상자 설계 완료", { exact: true }).first().waitFor({ timeout: 25000 });
  await openLab();
  await click("This conversation");
  await lab.getByText("box.stl", { exact: true }).first().waitFor();
  const removedThread = currentThread;
  excludedResearch = "athena-chat-" + createHash("sha256").update(removedThread).digest("hex");
  assert.notEqual(removedThread, mainThread);
  const db = join(
    temp,
    "home",
    "userdata",
    "athena-chat-" + createHash("sha256").update(removedThread).digest("hex"),
    "native.db",
  );
  assert.ok(existsSync(db));
  const cad = (await call({ thread: removedThread, action: "outputs" })).outputs.find(
    (r) => r.name === "box.stl",
  );
  assert.ok(cad);
  for (let i = 0; i < 50 && !(await stored(removedThread, "box.stl")); i++) await delay(100);
  assert.equal(await stored(removedThread, "box.stl"), true);
  const row = page
    .locator("[data-thread-item]")
    .filter({ hasText: "상자 설계 임시 보관 시험" })
    .first();
  await row.click({ button: "right" });
  await page.getByText("Delete", { exact: true }).last().click();
  const confirm = page.getByRole("alertdialog").or(page.getByRole("dialog")).last();
  if (await confirm.isVisible())
    await confirm
      .getByRole("button", { name: /^(Confirm|Delete|OK|Continue)$/i })
      .first()
      .click({ timeout: 5000 });
  await row.waitFor({ state: "hidden", timeout: 6000 });
  await page.goto(mainURL);
  await openLab();
  const hidden = await call({ thread: removedThread, action: "outputs" });
  assert.deepEqual(hidden.outputs, []);
  assert.ok(
    (await call({ thread: removedThread, action: "output", name: cad.name, version: cad.version }))
      .error,
  );
  assert.equal(
    (
      await page.request.post(selection.toString(), {
        data: { thread: removedThread, data: "eA==", sha256: "0".repeat(64) },
      })
    ).status(),
    404,
  );
  assert.ok(existsSync(db));
  assert.equal(await stored(removedThread, "box.stl"), true);
  assert.ok(
    (await call({ thread: mainThread, action: "outputs" })).outputs.some(
      (r) => r.name === "manuscript.md",
    ),
  );
  console.log(
    "Deleting a disposable chat hides its research and prevents attachments while retaining the separate files and project copy",
  );
  await page
    .getByRole("button", { name: /^New thread(?:$| \()/ })
    .first()
    .click();
  await openLab();
  await click("This conversation");
  await lab.getByText("No outputs yet").waitFor();
  const fresh = currentThread;
  assert.notEqual(fresh, mainThread);
  await add("first-message.csv", "time,score\n" + "1,4\n2,8\n".repeat(5000));
  await lab
    .getByText(/first-message\.csv ·/)
    .first()
    .waitFor();
  await click("Use in chat");
  await lab
    .getByText(/files wait in server memory/)
    .first()
    .waitFor();
  const stagedResponse = page.waitForResponse(
    (response) => response.url() === selection.toString(),
  );
  await click("Save and add to draft");
  assert.equal((await (await stagedResponse).json()).draft, true);
  await lab.getByText("Added to your draft. Review before sending.").waitFor();
  assert.equal(
    existsSync(
      join(
        temp,
        "home",
        "userdata",
        "athena-chat-" + createHash("sha256").update(fresh).digest("hex"),
        "native.db",
      ),
    ),
    false,
  );
  await editor.click();
  await page.keyboard.press("Enter");
  await page
    .getByText(/선택한 CSV 원본/)
    .first()
    .waitFor({ timeout: 25000 });
  await btn("Approve").first().click();
  await page
    .getByText("CSV verified across 10000 rows", { exact: true })
    .first()
    .waitFor({ timeout: 20000 });
  const promoted = await call({ action: "outputs", thread: fresh });
  assert.ok(promoted.outputs.some((r) => r.name === "observations-analysis.json"));
  assert.equal(promoted.study.experiments, 1);
  console.log(
    "First-message file selection promotes only the chosen data in its new conversation.",
  );
  assert.deepEqual(errors, []);
  console.log(
    "Untrusted verdict, missing cells, STEP and CSV selection, Korean CAD approval, mobile reader and restored book passed",
  );
  verified = true;
  console.log("Korean UI passed");
  console.log(
    "CSV, authenticated read-only output endpoint, thread isolation and archive download passed",
  );
} catch (err) {
  await capture("error").catch(() => {});
  const debug = join(temp, "codex.log");
  if (existsSync(debug)) console.error(readFileSync(debug, "utf8").slice(-1600));

  throw err;
} finally {
  await browser?.close();
  if (server.exitCode === null && !server.signalCode) {
    const exited = once(server, "exit");
    server.kill("SIGTERM");
    const timeout = setTimeout(() => server.kill("SIGKILL"), 5000);
    await exited;
    clearTimeout(timeout);
  }
  try {
    if (verified && process.argv.includes("--verify-handoff")) {
      const binary = join(root, "target/athena-native-adapter/debug");
      const web = join(temp, "home"),
        native = join(temp, "rust-home");
      const migrate = join(binary, "athena-migrate");
      const source = join(web, "userdata/statev2.sqlite");
      const digest = () => createHash("sha256").update(readFileSync(source)).digest("hex");
      const before = digest();
      const args = [
        "--from",
        web,
        "--into",
        native,
        "--project",
        project,
        "--books",
        join(temp, "library.athenashelf"),
      ];
      execFileSync(migrate, [...args, "--check"], { stdio: "inherit" });
      assert.equal(existsSync(native), false);
      execFileSync(migrate, args, { stdio: "inherit" });
      assert.ok(existsSync(join(native, "t3-code.sqlite")));
      assert.ok(excludedResearch);
      assert.equal(existsSync(join(native, "userdata", excludedResearch)), false);
      assert.throws(() => execFileSync(migrate, args, { stdio: "pipe" }), /must not already exist/);
      assert.equal(digest(), before);
      renameSync(web, join(temp, "source-disabled"));
      console.log(
        "Dry run, isolated migration, unchanged source, deleted thread exclusion and existing destination refusal passed",
      );
      execFileSync(
        join(binary, "examples/verify_handoff"),
        [temp, ...(process.argv.includes("--native-turn") ? ["--native-turn"] : [])],
        { stdio: "inherit" },
      );
    }
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}
