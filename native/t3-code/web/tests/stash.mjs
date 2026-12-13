// Shared with keyboard-ime.mjs: only its in-memory upload/grant host is used.
import assert from "node:assert/strict";

export async function testStash({ page, composer, key, grants, events, next, config, streams }) {
  const badge = page.locator("[data-stash-badge]");
  const panel = page.getByRole("region", { name: "보관한 메시지" });
  const restore = panel.locator("[data-stash-restore]");
  const closeNotice = async () => page.getByLabel("알림 닫기", { exact: true }).click();
  const expectDraft = async (text) => assert.equal(await composer.inputValue(), text);
  const modS = (chord = "Control+s") => composer.press(chord);
  const sample = '    if ready:\n        print("한글")';
  await composer.focus();
  await modS();
  await panel.getByText(/아직 보관한/).waitFor();
  await composer.press("Escape");
  await panel.waitFor({ state: "hidden" });
  await composer.fill(sample + "  \n");
  for (const options of [{ keyCode: 229 }, { isComposing: true }, { altKey: true }, { shiftKey: true }]) {
    assert.equal(await key(composer, { key: "s", code: "KeyS", ctrlKey: true, ...options }), false);
  }
  assert.equal(await key(composer, { key: "s", ctrlKey: true, repeat: true }), true);
  await page.getByLabel("대화 검색").focus();
  assert.equal(await key(composer, { key: "s", metaKey: true }), false);
  await expectDraft(sample + "  \n");
  await modS("Meta+s");
  await expectDraft("");
  await badge.waitFor();
  await page.reload();
  await badge.waitFor();
  await modS();
  await expectDraft(sample);
  assert.equal(await badge.count(), 0);
  assert.ok(await composer.evaluate(el => el === document.activeElement && el.selectionStart === el.value.length));

  // A full storage area must not clear an unstashed prompt.
  await page.evaluate(() => {
    window.realSetItem = Storage.prototype.setItem;
    Storage.prototype.setItem = function (k, v) {
      if (k.startsWith("t3/stash/")) throw new DOMException("quota", "QuotaExceededError");
      return window.realSetItem.call(this, k, v);
    };
  });
  await modS();
  await expectDraft(sample);
  assert.equal(await badge.count(), 0);
  await page.getByRole("alert").filter({ hasText: /저장 공간/ }).waitFor();
  await closeNotice();
  await page.evaluate(() => { Storage.prototype.setItem = window.realSetItem; delete window.realSetItem; });
  console.log("OK  Stash saves only focused text, keeps indentation after reload, survives quota failure and respects IME");

  // 1 MiB + 1 byte in UTF-8, far fewer in character count. This must never
  // turn into a saved entry that exceeds the restore / send limit.
  await composer.evaluate(el => {
    el.value = "한".repeat(349525) + "aa";
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await modS();
  assert.equal(await composer.evaluate(el => el.value === "한".repeat(349525) + "aa"), true);
  assert.equal(await badge.count(), 0);
  await page.getByRole("alert").filter({ hasText: /1 MiB/ }).waitFor();
  await closeNotice();
  await composer.fill(sample);
  console.log("OK  Stash rejects oversized UTF-8 drafts before clearing text");

  await modS();
  await composer.fill("newer");
  await modS();
  await modS();
  await panel.waitFor();
  assert.match(await restore.first().innerText(), /newer/);
  // Ignoring modified Enter is insufficient on a native button: the browser
  // will synthesize a click unless the default action is canceled.
  await restore.first().focus();
  for (const chord of ["Shift+Enter", "Alt+Enter", "Control+Enter", "Meta+Enter"]) {
    await page.keyboard.press(chord);
    assert.equal(await restore.count(), 2, chord);
    await expectDraft("");
  }
  await composer.focus();
  await composer.press("ArrowDown");
  await composer.press("Enter");
  await expectDraft(sample);
  await panel.waitFor({ state: "hidden" });
  await badge.press("Enter");
  await panel.waitFor();
  await page.keyboard.press("Enter");
  await expectDraft(sample + "\n\nnewer");
  await modS();
  await composer.fill("delete me");
  await modS();
  await modS();
  for (const chord of ["Control+Shift+Backspace", "Meta+Alt+Backspace"]) {
    await composer.press(chord);
    assert.equal(await restore.count(), 2);
  }
  await composer.press("Meta+Backspace");
  assert.equal(await restore.count(), 1);
  await panel.getByRole("button", { name: "보관 메시지 삭제" }).press("Enter");
  await panel.waitFor({ state: "hidden" });
  assert.equal(await badge.count(), 0);
  await expectDraft("");
  console.log("OK  Stash menu: latest first, arrow selection, append, badge Enter, delete button and exact Mod+Backspace");

  await composer.fill("with a file");
  await Promise.all([next("uploading"), page.locator("#attachments").setInputFiles({
    name: "stash.txt", mimeType: "text/plain", buffer: Buffer.from("fixture"),
  })]);
  await modS();
  await expectDraft("with a file");
  assert.equal(await badge.count(), 0);
  await closeNotice();
  events.emit("finish-upload");
  const file = page.getByRole("button", { name: /stash[.]txt/ });
  await file.waitFor();
  await modS();
  await badge.waitFor();
  await expectDraft("");
  assert.equal(await file.count(), 0);

  const switchEnv = async (id) => {
    config.environment.environmentId = id;
    await streams.config();
    await page.getByRole("heading", { name:"Fixture", exact:true }).waitFor();
    // Stash belongs to the environment, draft belongs to the thread.
    if (id === "env-b") assert.equal(await badge.count(), 0);
    assert.equal(await page.locator(".nav-row.selected").count(), 0);
    await page.locator('.nav-row[title="Fixture"]').click();
    await composer.waitFor();
  };
  const startCheck = () => Promise.all([next("checking-file"), modS()]);
  await startCheck();
  await switchEnv("env-b");
  await badge.waitFor({ state: "hidden" });
  events.emit("finish-check", true);
  await expectDraft("");
  await modS();
  await panel.getByText(/아직 보관한/).waitFor();
  assert.equal(grants.length, 1);
  await composer.press("Escape");
  await switchEnv("env-a");
  await badge.waitFor();
  await startCheck();
  events.emit("finish-check", false);
  await page.getByRole("alert").filter({ hasText: /첨부 파일을 확인/ }).waitFor();
  await closeNotice();
  await expectDraft("");
  assert.equal(await file.count(), 0);
  await startCheck();
  await composer.fill("typing during verification");
  events.emit("finish-check", true);
  await badge.waitFor();
  await expectDraft("typing during verification");
  await composer.fill("");
  await startCheck();
  events.emit("finish-check", true);
  await file.waitFor();
  await expectDraft("with a file");
  assert.deepEqual(grants, Array(4).fill({ _tag: "attachment", attachmentId: "fixture" }));
  await switchEnv("env-b");
  await file.waitFor({ state: "hidden" });
  await expectDraft("");
  await switchEnv("env-a");
  await file.waitFor();
  await expectDraft("with a file");
  await file.click();
  await composer.fill("unsent owner text");
  console.log("OK  Stash waits for upload, verifies before take, rejects stale checks and isolates environments");
}
