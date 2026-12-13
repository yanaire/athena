// The server result, not the click, decides whether a loaded author's
// in-memory edit is complete. Never retry or recreate a stale selection.
import assert from "node:assert/strict";

export async function testQueueRetry({
  page, origin, composer, thread, queue, streams, next, requests, messages, permissions, config, pages, grants,
}) {
  const from = requests.length;
  const before = [messages.length, pages.length, grants.length];
  const changes = () => requests.slice(from).filter(r => r.tag === "orchestration.dispatchCommand"
    && r.type !== "thread.visit").map(r => r.type);
  const box = page.locator(".queue");
  const editor = box.getByLabel("대기 메시지 수정");
  const button = name => box.getByRole("button", { name, exact: true });
  const save = button("수정 저장");
  const cancel = button("수정 취소");
  const draft = "별도로 쓰던 메인 초안";
  const changed = "    바뀐 대기 글\n다음 문단";
  const file = { id: "retry-original", type: "file", name: "원본.txt", mimeType: "text/plain", sizeBytes: 20 };
  const setup = () => {
    queue.delayEdit = true;
    queue.runs = [{ id: "retry-run", userMessageId: "retry-message", threadId: thread.id,
      ordinal: 8, status: "queued", queueHeld: true, queuePosition: 1, completedAt: null }];
    queue.messages = [{ id: "retry-message", runId: "retry-run", threadId: thread.id, role: "user",
      creationSource: "web", createdBy: "user", text: "waiting", attachments: [{ ...file }] }];
  };
  const open = async () => {
    await button("수정").click();
    assert.equal(await editor.inputValue(), "waiting");
    await editor.fill(changed);
  };
  let issued = 0;
  const submit = async () => {
    const [[gate]] = await Promise.all([
      next("queue-edit-reply"), save.evaluate(el => { el.click(); el.click(); }),
    ]);
    issued++;
    assert.equal(gate.payload.text, changed);
    assert.equal(gate.payload.runId, "retry-run");
    assert.equal(gate.payload.threadId, thread.id);
    assert.deepEqual(Object.keys(gate.payload).sort(), ["commandId", "runId", "text", "threadId", "type"]);
    await streams.detail();
    assert.equal(await editor.count(), 1, "pending save must keep the editor");
    assert.ok(await editor.isDisabled());
    assert.ok(await cancel.isDisabled());
    assert.ok(await save.isDisabled());
    assert.equal(await composer.inputValue(), draft);
    assert.equal(await editor.inputValue(), changed);
    assert.deepEqual(changes(), Array(issued).fill("queued-run.edit"));
    return gate;
  };
  const fresh = async () => {
    await streams.config();
    await button("수정").waitFor();
    await composer.evaluate(el => el.focus());
    assert.ok(await composer.isEnabled());
    assert.equal(await editor.count(), 0);
    assert.equal(await page.getByRole("alert").count(), 0);
    assert.equal(await composer.inputValue(), draft);
    assert.deepEqual(changes(), Array(issued).fill("queued-run.edit"));
  };
  const restored = async () => {
    await box.getByRole("alert").waitFor();
    assert.ok(await save.isEnabled());
    assert.ok(await editor.isEnabled());
    assert.ok(await cancel.isEnabled());
    assert.equal(await editor.inputValue(), changed);
    assert.equal(await composer.inputValue(), draft);
    assert.equal(await box.getByRole("listitem").textContent(), "원본.txt · 20 B");
    assert.ok(!await page.evaluate(value => [sessionStorage, localStorage]
      .some(store => Object.values(store).some(text => text.includes(value))), "바뀐 대기 글"));
    await streams.detail();
    assert.deepEqual(changes(), Array(issued).fill("queued-run.edit"));
  };
  setup();
  const previousTitle = thread.title;
  thread.title = "Retry";
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.goto(origin + "/thread/thread");
  await composer.fill(draft);
  await open();
  const first = await submit();
  first.fail("rejected");
  await restored();
  const retry = await submit();
  assert.notEqual(retry.payload.commandId, first.payload.commandId);
  assert.equal(await box.getByRole("alert").count(), 0);
  retry.ok({ sequence: 1 });
  await editor.waitFor({ state:"hidden" });
  await fresh();
  console.log("OK  Queue retry: rejection preserves only the in-memory edit, original attachment and main draft; one explicit retry with a new ID");

  await open();
  const stalled = await submit();
  await page.clock.fastForward(300_010);
  await restored();
  await cancel.click();
  stalled.ok({ sequence: 2 });
  await fresh();
  console.log("OK  Queue retry: actual RPC timeout under the synthetic clock, no resend, explicit cancel and late success leave the main draft alone");

  for (const change of [
    () => { queue.runs[0].status = "running"; },
    () => { queue.runs = []; queue.messages = []; },
    () => { queue.messages[0].text = "replaced"; },
    () => { queue.messages[0].attachments[0].id = "new-file"; },
    () => { queue.messages[0].attachments[0].mimeType = "text/html"; },
    () => { queue.messages[0].creationSource = "mobile"; },
    () => { queue.messages[0].context = { guest: { name: "Guest" } }; },
  ]) {
    await open();
    const stale = await submit();
    change();
    await streams.detail();
    await editor.waitFor({ state:"hidden" });
    // Even an identical row reappearing must not resurrect the old update.
    setup();
    await streams.detail();
    stale.fail("stale failure");
    await page.locator(".queue button:enabled").first().waitFor();
    await fresh();
  }
  console.log("OK  Queue retry: start, deletion, author, body and file identity changes discard delayed failures even when a matching row reappears");

  await open();
  const old = await submit();
  await page.locator('.nav-row[title="Other conversation"]').click();
  await page.locator('.nav-row.selected[title="Other conversation"]').waitFor();
  old.fail("wrong thread");
  await streams.config();
  assert.equal(await page.getByRole("alert").count(), 0);
  await page.locator('.nav-row[title="Retry"]').click();
  await button("수정").waitFor();
  await fresh();
  await open();
  const disconnected = await submit();
  const allowed = permissions.slice();
  permissions.splice(0, permissions.length, "orchestration:read");
  await disconnected.disconnect();
  await composer.waitFor({ state:"hidden" });
  await page.locator('.nav-row.selected[title="Retry"]').waitFor();
  assert.equal(await box.count(), 0);
  assert.equal(await editor.count(), 0);
  permissions.splice(0, permissions.length, ...allowed);
  await page.reload();
  await button("수정").waitFor();
  await fresh();
  assert.deepEqual([messages.length, pages.length, grants.length], before);
  assert.ok(!requests.slice(from).some(r => r.tag === "orchestration.getThreadProjection"));
  queue.delayEdit = false;
  thread.title = previousTitle;
  console.log("OK  Queue retry: late cross-thread rejection, disconnect and read-only reauthorization neither expose the editor nor replay a write");
}
