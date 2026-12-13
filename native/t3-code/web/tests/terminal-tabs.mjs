// Unlike profile-wide localStorage in terminalUiStateStore.ts v0.1.15,
// only the current authenticated tab may rehydrate after a refresh.
// This fixture never opens a real shell, reconnects a user or sends input.
import assert from "node:assert/strict";
import { testTerminalNeighbors } from "./terminal-neighbors.mjs";
import { testLastTerminalClose } from "./terminal-close.mjs";
import { testTerminalCycle } from "./terminal-cycle.mjs";

export async function testTerminalTabs({ page, origin, shells, streams, config, next, requests, permissions }) {
  const start = requests.length;
  const button = name => page.getByRole("button", { name, exact: true });
  const open = () => button("터미널").click();
  const hide = () => button("패널 닫기").click();
  const select = page.getByRole("combobox", { name: "터미널 선택" });
  const saved = () => page.evaluate(() => Object.keys(sessionStorage)
    .filter(k => k.startsWith("t3/terminal/v1/"))
    .map(k => [JSON.parse(k.slice("t3/terminal/v1/".length)), JSON.parse(sessionStorage.getItem(k))]));
  const snapshot = (ids = ["omega", "alpha"], managerId = "one") => ({
    type: "snapshot", managerId, terminals: [
      ...ids.map(terminalId => ({ threadId: "thread", terminalId })),
      { threadId: "other", terminalId: "omega" }, { threadId: "other", terminalId: "alpha" },
      { threadId: "thread", terminalId: "foreign", environmentId: "env-z" },
    ],
  });
  const attach = async (action, id, threadId = "thread") => {
    const count = shells.attaches.length;
    const [[request]] = await Promise.all([next("terminal-attach"), action()]);
    assert.equal(request.threadId, threadId);
    assert.equal(request.terminalId, id);
    assert.equal(request.restartIfNotRunning, false);
    await page.locator(".vt-line").filter({ hasText: "snap:" + threadId + ":" + id }).first().waitFor();
    await streams.config();
    assert.equal(await select.inputValue(), id);
    assert.equal(shells.attaches.length, count + 1);
  };
  const switchEnv = async id => {
    const count = shells.attaches.length;
    const start = requests.length;
    config.environment.environmentId = id;
    await streams.config();
    await page.getByRole("heading", { name:"Fixture", exact:true }).waitFor();
    assert.equal(await select.count(), 0);
    await page.locator('.nav-row[title="Fixture"]').click();
    await streams.config();
    assert.equal(shells.attaches.length, count, "no automatic attach across environments");
    assert.ok(!requests.slice(start).some(r => r.tag === "subscribeTerminalMetadata"));
    await open();
  };
  await page.setViewportSize({ width: 1200, height: 850 });
  shells.metadata = snapshot();
  await page.goto(origin + "/thread/thread");
  await attach(open, "alpha");
  await attach(() => select.selectOption("omega"), "omega");
  await hide();
  await attach(() => page.keyboard.press("Control+Backquote"), "omega");
  assert.equal(await select.locator("option").count(), 2);
  assert.deepEqual(await saved(), [[["owner", "env-a", "p", "thread"], ["one", "omega"]]]);
  await attach(() => page.locator('.nav-row[title="Other conversation"]').click(), "alpha", "other");
  await attach(() => page.locator('.nav-row[title="Fixture"]').click(), "omega");
  await attach(() => switchEnv("env-b"), "alpha");
  await attach(() => switchEnv("env-a"), "omega");
  await page.reload();
  await attach(open, "omega");
  shells.session = "new-session";
  await page.reload();
  await attach(open, "alpha");
  shells.session = "owner";
  await page.reload();
  await attach(open, "omega");
  assert.equal(await page.evaluate(() => Object.keys(localStorage).some(k => k.startsWith("t3/terminal/"))), false);
  console.log("OK  Terminal: hide, other thread, environment, reload and another session only restore matching tab IDs");

  const originalPermissions = permissions.slice();
  const beforeReadOnly = requests.length;
  const ownerTabs = await saved();
  permissions.splice(0, permissions.length, "orchestration:read");
  await page.reload();
  await page.locator('.nav-row[title="Fixture"]').waitFor();
  assert.equal(await button("터미널").count(), 0);
  await page.keyboard.press("Control+Backquote");
  await page.keyboard.press("Meta+Backquote");
  await streams.config();
  assert.equal(await select.count(), 0);
  assert.deepEqual(requests.slice(beforeReadOnly).filter(({ tag }) =>
    tag === "subscribeTerminalMetadata" || tag.startsWith("terminal.")), []);
  assert.deepEqual(await saved(), ownerTabs);
  permissions.splice(0, permissions.length, ...originalPermissions);
  await page.reload();
  await attach(open, "omega");
  console.log("OK  Terminal: unavailable toolbar and shortcuts send no terminal requests without terminal:operate");

  // Incomplete metadata is not an empty inventory: no premature main,
  // clearing or restart. Exit alone keeps the inactive terminal's history.
  await hide();
  const count = shells.attaches.length;
  const choices = await saved();
  shells.metadata = { type: "loading", terminals: [] };
  await Promise.all([next("terminal-metadata"), open()]);
  await streams.terminals({ type: "snapshot" });
  await streams.terminals({ type: "snapshot", terminals: [{ terminalId: "alpha" }] });
  await streams.config();
  assert.equal(shells.attaches.length, count);
  assert.deepEqual(await saved(), choices);
  shells.metadata = snapshot();
  await attach(() => streams.terminals(shells.metadata), "omega");
  await streams.activeTerminal({ type: "exited", threadId: "thread", terminalId: "omega" });
  await button("재시작").waitFor();
  shells.exited.add("omega");
  await hide();
  await attach(open, "omega");
  await button("재시작").waitFor();
  shells.exited.clear();
  console.log("OK  Terminal: incomplete lists wait without clearing or spawning; exited tabs restore without restart");

  // Manager replacement invalidates even a reused ID. An old choice that
  // exists only on a different thread cannot be attached after deletion.
  await attach(() => streams.terminals(snapshot(undefined, "two")), "alpha");
  await attach(() => select.selectOption("omega"), "omega");
  await hide();
  shells.metadata = snapshot(["alpha"], "two");
  await attach(open, "alpha");
  await streams.terminals(snapshot(undefined, "two"));
  await attach(() => select.selectOption("omega"), "omega");
  await attach(() => streams.terminals(shells.metadata), "alpha");
  const beforeClose = shells.attaches.length;
  await streams.activeTerminal({ type: "closed", threadId: "thread", terminalId: "alpha" });
  await streams.terminals(snapshot([], "two"));
  await page.locator(".vt-line").filter({ hasText: "snap:" }).first().waitFor({ state: "hidden" });
  await streams.config();
  assert.equal(shells.attaches.length, beforeClose);
  assert.equal((await saved()).some(([key]) =>
    JSON.stringify(key) === JSON.stringify(["owner", "env-a", "p", "thread"])), false);
  assert.deepEqual(requests.slice(start).filter(({ tag }) =>
    tag.startsWith("terminal.") && !["terminal.attach", "terminal.resize"].includes(tag)), []);
  console.log("OK  Terminal: changed manager and removed IDs fall back, final close never creates another shell");

  await testTerminalCycle({ page, shells, requests, streams, next, select, open, hide, attach, snapshot });
  await testLastTerminalClose({ page, shells, requests, streams, next, select, open, hide, attach, snapshot });
  await testTerminalNeighbors({ page, shells, requests, streams, next, select, open, hide, attach, snapshot });
  await page.evaluate(() => sessionStorage.setItem("unrelated", "keep"));
  await button("설정").click();
  await Promise.all([page.waitForURL(origin + "/pair"), button("이 브라우저 로그아웃").click()]);
  assert.deepEqual(await saved(), []);
  assert.equal(await page.evaluate(() => sessionStorage.getItem("unrelated")), "keep");
  console.log("OK  Terminal: fixture logout clears remembered choices without touching unrelated storage");
}
