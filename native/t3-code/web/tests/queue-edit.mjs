// Edit only an already loaded, local user prompt. An omitted attachment
// field on queued-run.edit preserves the original artifacts on the server.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

export async function testQueueEdit({
  page, composer, thread, queue, streams, next, requests, messages, key, preedit, commit, config, pages, grants,
}) {
  const start = requests.length;
  const initial = [messages.length, pages.length, grants.length];
  const changes = () => requests.slice(start).filter(r => r.tag === "orchestration.dispatchCommand"
    && r.type !== "thread.visit").map(r => r.type);
  const viewport = page.viewportSize();
  const saved = config.keybindings;
  const bindings = JSON.parse(readFileSync(new URL("../../server/contracts/keybindings.json", import.meta.url)));
  config.keybindings = bindings;
  await streams.config();
  const box = page.locator(".queue");
  const field = box.getByRole("textbox", { name: "대기 메시지 수정" });
  const button = name => box.getByRole("button", { name, exact: true });
  const save = button("수정 저장");
  const active = el => el.evaluate(node => node === document.activeElement);
  const up = { altKey: true, key: "ArrowUp", code: "ArrowUp" };
  const source = "정리할 기록\n    세부 내용";
  const draft = "아직 입력하고 있는 새 글";
  const attachment = { id: "secret-original-id", name: "한글 문서.txt", type: "file",
    mimeType: "text/plain", sizeBytes: 17, url: "secret-fetch-url" };
  const setup = async () => {
    // Deliberately unsorted: the target has the last queue position,
    // not the highest ordinal. Automatic and held/preparing rows aren't candidates.
    queue.runs = ["b", "a", "system", "deferred"].map((id, index) => ({
      id, userMessageId: "m-" + id, threadId: thread.id, ordinal: index + 1,
      status: index === 3 ? "preparing" : "queued", queueHeld: index === 3,
      queuePosition: [2, 1, 3, null][index], completedAt: null, startedAt: null,
    }));
    queue.messages = queue.runs.map(({ userMessageId, id: runId }, index) => ({
      id: userMessageId, threadId: thread.id, runId, role: "user", createdBy: "user", creationSource: "web",
      text: [source, "earlier", "automatic", "deferred"][index],
      attachments: index === 0 ? [{ ...attachment }] : [],
      ...(index === 2 && { notification: { kind: "automatic" } }),
    }));
    await streams.detail();
    await box.getByText("earlier", { exact: true }).waitFor();
  };
  const caret = async (a = 0, b = a) => {
    await composer.focus();
    await composer.evaluate((el, [a, b]) => el.setSelectionRange(a, b), [a, b]);
  };
  const closed = async () => {
    await streams.config();
    await field.waitFor({ state: "hidden" });
    assert.equal(await composer.inputValue(), draft);
  };
  const open = async () => {
    await caret();
    assert.ok(await key(composer, up));
    await field.waitFor();
    assert.equal(await field.inputValue(), source);
    assert.ok(await active(field));
  };
  const ignored = async () => {
    await caret();
    assert.ok(!await key(composer, up));
    await closed();
  };
  await setup();
  await composer.fill(draft);
  await caret(1);
  assert.ok(!await key(composer, up));
  await caret(0, 2);
  assert.ok(!await key(composer, up));
  await caret();
  for (const extra of [{ isComposing: true }, { keyCode: 229 }, { ctrlKey: true }, { shiftKey: true },
    { metaKey: true }, { modifierAltGraph: true }])
    assert.ok(!await key(composer, { ...up, ...extra }), JSON.stringify(extra));
  assert.ok(await key(composer, { ...up, repeat: true }));
  await button("시작").first().focus();
  assert.ok(!await key(composer, up));
  await closed();
  assert.equal(await composer.getAttribute("aria-keyshortcuts"), "Alt+ArrowUp");
  const edit = bindings.find(rule => rule.command === "thread.editQueuedMessage");
  config.keybindings = [...bindings, { ...edit, command: "other" }];
  await streams.config();
  await ignored();
  assert.equal(await composer.getAttribute("aria-keyshortcuts"), null);
  config.keybindings = bindings;
  await streams.config();
  assert.equal(await button("수정").count(), 3);
  assert.deepEqual(changes(), []);
  console.log("OK  Queue edit: original composer binding respects a replacement, caret, selection, focus, modifiers, AltGraph, repeat and IME");

  await page.setViewportSize({ width: 390, height: 844 });
  await open();
  assert.equal(await composer.inputValue(), draft);
  assert.equal(await box.getByRole("listitem").textContent(), "한글 문서.txt · 17 B");
  assert.ok(await box.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
  for (const hidden of [attachment.id, attachment.url])
    assert.ok(!(await page.locator("body").innerHTML()).includes(hidden));
  assert.ok(await save.isDisabled());
  assert.ok(await button("시작").first().isDisabled());
  await field.fill("");
  await preedit("ㅎ");
  await preedit("한");
  await commit("한글");
  await field.press("Enter");
  await field.press("Control+Enter");
  assert.equal(await field.inputValue(), "한글\n");
  for (const extra of [{ isComposing: true }, { keyCode: 229 }, { ctrlKey: true }])
    assert.ok(!await key(field, { key: "Escape", ...extra }));
  await composer.evaluate(el => el.form.requestSubmit());
  await streams.detail();
  assert.equal(await field.inputValue(), "한글\n");
  await field.press("Escape");
  await closed();
  assert.ok(await active(composer));
  assert.deepEqual(changes(), []);
  console.log("OK  Queue edit: position-sorted Alt+Up preserves draft and attachments; Korean composition, newline, stale form submit and Escape cannot dispatch");

  await page.setViewportSize(viewport);
  for (const mask of [
    { context: { guest: { name: "Guest" } } }, { createdBy: "system" }, { role: "assistant" },
    { linkedSender: { id: "external" } }, { creationSource: "mcp" }, { inlineContextLength: 8 },
    { text: "[링크](t3-context://v1/thread/demo)", context: { version: 1,
      records: [{ version: 1, kind: "thread", contextId: "demo", threadId: "other", environmentId: "env-a" }] } },
  ]) {
    queue.messages[0] = { ...queue.messages[0], ...mask };
    await streams.detail();
    await ignored();
    assert.equal(await button("수정").count(), 2);
    await setup();
  }
  queue.messages.shift();
  await streams.detail();
  await ignored();
  assert.equal(await button("수정").count(), 2);
  await setup();
  assert.deepEqual(changes(), []);
  console.log("OK  Queue edit: a guest, external, automatic author, structured context or missing last row never redirects Alt+Up to an earlier prompt");

  const example = "문서에 쓸 t3-context: 문자열 및 <terminal_context> 예시";
  queue.messages[0].text = example;
  queue.messages[0].context = { version: 1, records: [] };
  await streams.detail();
  await box.getByText(example, { exact: true }).waitFor();
  await caret();
  await composer.press("Alt+ArrowUp");
  assert.equal(await field.inputValue(), example);
  await field.fill(example + " 수정");
  assert.ok(await save.isEnabled());
  await button("수정 취소").click();
  await closed();
  await setup();
  assert.deepEqual(changes(), []);
  console.log("OK  Queue edit: documentation with literal t3-context: or tag names is visible and editable, not swallowed as metadata");

  for (const invalidate of [
    () => { queue.runs[0].status = "running"; },
    () => { queue.runs[0].completedAt = "cancelled"; },
    () => { queue.messages[0].text = "replaced"; },
    () => { queue.messages[0].attachments[0].id = "changed"; },
    () => { queue.messages[0].createdBy = "agent"; },
  ]) {
    await open();
    await field.fill("not for dispatch");
    invalidate();
    await streams.detail();
    await closed();
    await setup();
  }
  await open();
  await field.fill("no cross-thread edit");
  await page.locator('.nav-row[title="Other conversation"]').click();
  await page.locator('.nav-row.selected[title="Other conversation"]').waitFor();
  assert.equal(await field.count(), 0);
  await page.locator('.nav-row[title="Fixture"]').click();
  await box.waitFor();
  await closed();
  assert.deepEqual(changes(), []);
  console.log("OK  Queue edit: started, cancelled, edited, file-replaced, reattributed and switched-away prompts drop the stale editor");

  await button("수정").nth(1).click();
  assert.equal(await field.inputValue(), "earlier");
  await button("수정 취소").click();
  await closed();
  await open();
  const replacement = "  수정한 내용\n    두 번째 줄";
  await field.fill(replacement);
  await save.focus();
  for (const extra of [{ isComposing: true }, { keyCode: 229 }, { ctrlKey: true }, { repeat: true }])
    assert.ok(await key(save, extra));
  await streams.detail();
  assert.deepEqual(changes(), []);
  const [[action]] = await Promise.all([next("queue-item"), save.press("Enter")]);
  assert.deepEqual(Object.keys(action).sort(), ["commandId", "runId", "text", "threadId", "type"]);
  assert.equal(action.type, "queued-run.edit");
  assert.equal(action.runId, "b");
  assert.equal(action.threadId, thread.id);
  assert.equal(action.text, replacement);
  await closed();
  assert.deepEqual(changes(), ["queued-run.edit"]);
  assert.equal(requests.slice(start).filter(r => r.tag === "orchestration.getThreadProjection").length, 0);
  assert.deepEqual([messages.length, pages.length, grants.length], initial);
  queue.runs = [];
  queue.messages = [];
  await streams.detail();
  await box.waitFor({ state: "hidden" });
  await composer.fill("");
  if (saved === undefined) delete config.keybindings;
  else config.keybindings = saved;
  await streams.config();
  console.log("OK  Queue edit: explicit keyboard save sends exactly one run-scoped text change and no attachment, provider, read or new message");
}
