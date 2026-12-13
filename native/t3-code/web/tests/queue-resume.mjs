// Delivery is mocked, not the UI. Only the explicit queue control may send
// queue.resume; it carries a thread ID and no per-message or provider input.
import assert from "node:assert/strict";

export async function testQueueResume({
  page, origin, composer, thread, queue, streams, events, next, key, requests, messages, permissions, sequence,
}) {
  const start = requests.length;
  const before = messages.slice();
  const viewport = page.viewportSize();
  const control = page.getByRole("button", { name: "보류한 대기열 전체 재개", exact: true });
  const box = page.locator(".queue");
  const send = page.getByRole("button", { name: "전송", exact: true });
  const releases = () => requests.slice(start).filter(r => r.type === "queue.resume").length;
  const current = () => page.getByRole("status").filter({ hasText: "대기열 3개 · 2개 보류 중" });
  const verify = req => {
    assert.deepEqual(Object.keys(req).sort(), ["commandId", "threadId", "type"]);
    assert.equal(req.threadId, thread.id);
    assert.equal(req.type, "queue.resume");
    assert.ok(req.commandId);
  };
  const ready = async () => {
    await page.locator('button[aria-label="보류한 대기열 전체 재개"]:enabled').waitFor();
    assert.equal(await control.getAttribute("type"), "button");
    assert.equal(await control.getAttribute("aria-busy"), "false");
  };
  const held = (id, state) => ({
    id, userMessageId: "msg-" + id, threadId: thread.id,
    status: "queued", queueHeld: state, completedAt: null,
  });
  queue.runs = [held("a", true), held("b", false), held("c", true)];
  queue.messages = queue.runs.map(({ userMessageId, id: runId, threadId }, i) => ({
    role: "user", createdBy: "user", creationSource: "web", runId, threadId, attachments: [],
    id: userMessageId, text: ["검토할 첫 메시지", "긴제목".repeat(120), "손님이 작성한 질문"][i],
    context: i === 2 ? { guest: { name: "Guest" } } : {},
  }));
  await streams.detail();
  await current().waitFor();
  await ready();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await ready();
  await current().waitFor();
  assert.equal(await page.locator(".timeline .column > .queue:last-child").count(), 1);
  assert.equal(await page.locator(".compose-wrap .queue").count(), 0);
  for (const loc of [box, page.locator(".compose.owner .bar.options")])
    assert.ok(await loc.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
  const rect = await control.boundingBox();
  assert.ok(rect.x + rect.width <= 390 && rect.y + rect.height <= 844);
  assert.equal(await box.getByRole("button", { name: "수정" }).count(), 2);
  assert.equal(await box.getByRole("button", { name: "시작" }).count(), 3);
  await composer.press("Enter");
  await composer.press("Control+Enter");
  await composer.evaluate(el => el.form.requestSubmit());
  for (const guard of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }])
    assert.ok(await key(control, guard));
  await streams.detail();
  assert.equal(releases(), 0);
  assert.deepEqual(messages, before);
  console.log("OK  Queue: held count, guest restrictions and 390px layout; no release on mount, reload, form submit, IME or repeat");

  await composer.fill("새 요청");
  await send.waitFor();
  assert.equal(await control.count(), 0);
  const [[typed]] = await Promise.all([next("message"), send.click()]);
  assert.equal(typed.text, "새 요청");
  assert.equal(typed.type, "message.dispatch");
  await ready();
  const file = { name: "queue-note.txt", mimeType: "text/plain", buffer: Buffer.from("note") };
  await Promise.all([next("uploading"), page.locator("#attachments").setInputFiles(file)]);
  assert.equal(await control.count(), 0);
  assert.ok(await send.isDisabled());
  events.emit("finish-upload");
  await page.getByRole("button", { name: /queue-note/ }).waitFor();
  assert.equal(await control.count(), 0);
  const [[attached]] = await Promise.all([next("message"), send.click()]);
  assert.equal(attached.type, "message.dispatch");
  assert.deepEqual(attached.attachments.map(a => a.name), [file.name]);
  await ready();
  assert.equal(releases(), 0);
  for (const [name, type] of [["수정","edit"], ["시작","start"], ["취소","cancel"]]) {
    let action = box.getByRole("button", { name, exact: true }).first();
    if (type === "edit") {
      await action.click();
      await box.getByLabel("대기 메시지 수정").fill("수정됨");
      action = box.getByRole("button", { name: "수정 저장", exact: true });
    }
    const [[req]] = await Promise.all([next("queue-item"), action.click()]);
    assert.equal(req.type, "queued-run." + type);
    assert.equal(req.runId, "a");
    if (type === "edit") assert.equal(req.text, "수정됨");
    await ready();
  }
  assert.equal(releases(), 0);
  console.log("OK  Queue: typed text and attachments still dispatch messages; individual edit/start/cancel stay run-scoped");

  const [[failed]] = await Promise.all([next("queue-resume"), control.evaluate(el => { el.click(); el.click(); })]);
  verify(failed.payload);
  assert.ok(await control.isDisabled());
  assert.equal(await control.getAttribute("aria-busy"), "true");
  await streams.detail();
  assert.equal(releases(), 1);
  failed.fail();
  await page.getByRole("alert").filter({ hasText: "rejected" }).waitFor();
  await ready();
  await page.getByRole("button", { name: "알림 닫기" }).click();
  const [[retry]] = await Promise.all([next("queue-resume"), control.press("Enter")]);
  verify(retry.payload);
  assert.notEqual(retry.payload.commandId, failed.payload.commandId);
  retry.ok({ sequence: sequence() + 2 });
  await streams.detail();
  assert.ok(await control.isDisabled());
  assert.ok(await composer.isEnabled());
  await control.evaluate(el => el.click());
  queue.runs.forEach(run => { run.queueHeld = false; });
  await streams.detail();
  await send.waitFor();
  assert.equal(await current().count(), 0);
  assert.equal(await control.count(), 0);
  assert.equal(releases(), 2);
  assert.ok(await box.getByRole("button", { name: "시작" }).first().isEnabled());
  console.log("OK  Queue: double click emits one scoped command, explicit Enter retries failures, ack before refresh cannot release twice");

  queue.runs[0].queueHeld = true;
  queue.runtimeRequests = [{ id: "not-yet-loaded", status: "pending" }];
  await streams.detail();
  assert.equal(await control.count(), 0);
  // The card appears once the corresponding turn item arrives; a bare
  // pending ID is already enough to hide Resume, never to infer approval.
  queue.turnItems = [{ id: "not-yet-loaded", type: "approval_request",
    title: "Fixture approval", prompt: "Only this prompt",
    options: [{ decision: "accept" }, { decision: "decline" }] }];
  await streams.detail();
  await page.getByRole("button", { name: "한 번 허용", exact: true }).waitFor();
  assert.equal(await box.count(), 0);
  assert.equal(await control.count(), 0);
  assert.equal(releases(), 2);
  queue.turnItems = [];
  queue.runtimeRequests = [];
  thread.status = "running";
  await streams.detail();
  assert.equal(await control.count(), 0);
  thread.status = "completed";
  thread.archivedAt = "2026-01-01T00:00:00Z";
  await streams.detail();
  assert.equal(await control.count(), 0);
  assert.equal(await box.count(), 0);
  delete thread.archivedAt;
  await streams.detail();
  await ready();
  const [[early]] = await Promise.all([next("queue-resume"), control.click()]);
  verify(early.payload);
  queue.runs[0].queueHeld = false;
  await streams.detail();
  early.ok({ sequence: sequence() });
  queue.runs[0].queueHeld = true;
  await streams.detail();
  await ready();
  assert.equal(releases(), 3);
  const allowed = permissions.slice();
  permissions.splice(0, permissions.length, "orchestration:read");
  await page.reload();
  await page.locator(".message.user").first().waitFor();
  assert.equal(await box.count(), 0);
  assert.equal(await box.getByRole("button").count(), 0);
  assert.equal(await control.count(), 0);
  assert.equal(releases(), 3);
  permissions.splice(0, permissions.length, ...allowed);
  await page.setViewportSize(viewport);
  await page.goto(origin + "/thread/thread");
  await ready();
  console.log("OK  Queue: no release for pending input, active work, archived or read-only; refresh before ack and later re-hold supported");

  const [[delayed]] = await Promise.all([next("queue-resume"), control.press("Space")]);
  verify(delayed.payload);
  delayed.ok({ sequence: sequence() + 1 });
  await page.getByRole("alert").filter({ hasText: "재개 후 대기열" }).waitFor({ timeout: 12_000 });
  await ready();
  assert.equal(releases(), 4);
  assert.deepEqual(messages, [...before, "새 요청", ""]);
  await page.getByRole("button", { name: "알림 닫기" }).click();
  console.log("OK  Queue: stalled refresh unlocks with a warning and no automatic retry");

  const [[late]] = await Promise.all([next("queue-resume"), control.click()]);
  verify(late.payload);
  await page.locator('.nav-row[title="Other conversation"]').click();
  await page.locator('.nav-row.selected[title="Other conversation"]').waitFor();
  await send.waitFor();
  await composer.fill("다른 대화에서 작성 중");
  late.fail();
  await streams.config();
  assert.equal(await control.count(), 0);
  assert.equal(await page.getByRole("alert").count(), 0);
  assert.equal(await composer.inputValue(), "다른 대화에서 작성 중");
  await composer.fill("");
  await page.locator('.nav-row[title="Fixture"]').click();
  await ready();
  assert.equal(releases(), 5);
  queue.runs = [];
  queue.messages = [];
  await streams.detail();
  await box.waitFor({ state: "hidden" });
  await send.waitFor();
  console.log("OK  Queue: late reply never targets a new thread or overwrites its draft; returning does not release again");
}
