// Mirrors 2 unstarted prompts followed by 100 cancelled prompts. Bounded
// snapshots keep all runs but only the last 100 visible author messages.
// The detail lookup has no snapshot wrapper and must never become a page load.
import assert from "node:assert/strict";

export async function testQueueDetail({
  page, composer, thread, queue, streams, next, requests, messages, permissions, config, pages, grants, show,
}) {
  const start = requests.length;
  const initial = [messages.length, pages.length, grants.length];
  const viewport = page.viewportSize();
  const box = page.locator(".queue");
  const preview = page.getByRole("region", { name: "대기 메시지 원문" });
  const read = i => box.locator(".bar").nth(i).getByRole("button", { name: /원문 확인|다시 확인/ });
  const count = () => requests.slice(start).filter(v => v.tag === "orchestration.getThreadProjection").length;
  const button = name => preview.getByRole("button", { name, exact: true });
  const close = () => button("원문 닫기").click();
  const visiblePreview = () => preview.evaluate(el => {
    const rect = el.getBoundingClientRect(), clip = el.parentElement.getBoundingClientRect();
    const timeline = el.closest(".timeline").getBoundingClientRect();
    return rect.top >= Math.max(clip.top, timeline.top)
      && rect.bottom <= Math.min(clip.bottom, timeline.bottom);
  });
  const original = "방문 기록 B 수정본\n    다음 문단";
  const oldFile = { id: "hidden-attachment-id", name: "note.txt", sizeBytes: 20,
    mimeType: "text/plain", type: "file", url: "private-link" };
  const prompts = Array.from({ length: 102 }, (_, i) => ({
    id: "author-" + i, threadId: thread.id, runId: "run-" + i,
    role: "user", createdBy: "user", creationSource: "web",
    text: ["private-A", original][i] ?? "cancelled-" + i,
    attachments: i < 2 ? [oldFile] : [],
  }));
  queue.runs = prompts.map(({ id, runId }, i) => ({
    id: runId, threadId: thread.id, userMessageId: id, ordinal: i + 1,
    status: ["preparing", "queued"][i] ?? "cancelled", queueHeld: i === 0,
    queuePosition: i === 1 ? 2 : null, completedAt: i < 2 ? null : "2026-01-01T00:00:00Z",
  }));
  queue.messages = prompts.slice(2);
  const visible = queue.messages.map(row => ({
    visibility: "local", sourceThreadId: thread.id, sourceItemId: row.id, item: {
      ...row, type: "user_message", messageId: row.id, inputIntent: "queued_turn",
    },
  }));
  const detail = () => structuredClone({ thread, runs: queue.runs, messages: prompts, visibleTurnItems: visible });
  const request = async i => {
    const last = count();
    const [[readRequest]] = await Promise.all([next("queue-detail"), read(i).press("Enter")]);
    assert.deepEqual(readRequest.payload, { threadId: thread.id });
    await preview.getByRole("status").waitFor();
    assert.equal(count(), last + 1);
    return readRequest;
  };
  const hidden = async () => {
    await streams.config();
    assert.equal(await preview.count(), 0);
    assert.equal(await box.getByRole("button", { name: "수정", exact: true }).count(), 0);
  };
  await show(visible);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await read(1).waitFor();
  await hidden();
  assert.equal(count(), 0);
  const timeline = page.locator(".timeline");
  const scroll = async (bottom) => timeline.evaluate(async (el, bottom) => {
    el.scrollTop = bottom ? el.scrollHeight : 220;
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    return el.scrollTop;
  }, bottom);
  const resize = async height => {
    await page.setViewportSize({ width: 390, height });
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  };
  const pinned = await composer.boundingBox();
  const reading = await scroll(false);
  assert.equal(reading, 220);
  assert.ok((await box.boundingBox()).y > 844);
  await resize(436);
  assert.equal(await timeline.evaluate(el => el.scrollTop), reading);
  await resize(844);
  queue.runs[1].queueHeld = true;
  await streams.detail();
  await box.getByRole("status").filter({ hasText: "2개 보류 중" }).waitFor();
  assert.equal(await timeline.evaluate(el => el.scrollTop), reading);
  assert.deepEqual(await composer.boundingBox(), pinned);
  queue.runs[1].queueHeld = false;
  await streams.detail();
  assert.ok(await scroll(true) > reading);
  assert.equal(count(), 0);
  console.log("OK  Queue layout: live changes stay in the timeline without pulling the reader or moving the composer");
  await composer.fill("별도 작성 중인 초안");
  (await request(1)).ok(detail());
  await button("원문 수정").waitFor();
  assert.ok(await visiblePreview());
  assert.equal(await preview.locator("p").textContent(), original);
  assert.equal(await preview.getByRole("listitem").textContent(), "note.txt · 20 B");
  for (const unsafe of ["private-A", "hidden-attachment-id", "private-link"])
    assert.ok(!(await page.locator("body").textContent()).includes(unsafe));
  assert.equal(await preview.locator("a,img,iframe,textarea").count(), 0);
  assert.ok(await box.evaluate(el => el.clientWidth >= el.scrollWidth));
  assert.ok(!await page.evaluate(v => JSON.stringify(localStorage).includes(v), "수정본"));
  assert.ok(await preview.evaluate(el => el === document.activeElement));
  await page.keyboard.press("Tab");
  assert.ok(await button("원문 수정").evaluate(el => el === document.activeElement));
  await page.keyboard.press("Enter");
  const field = preview.getByRole("textbox", { name: "대기 메시지 수정" });
  assert.equal(await field.inputValue(), original);
  assert.ok(await field.evaluate(el => el === document.activeElement));
  assert.ok(await visiblePreview());
  await resize(436);
  assert.ok(await visiblePreview());
  assert.ok(await field.evaluate(el => el === document.activeElement));
  const compact = await composer.boundingBox();
  assert.ok(compact.y + compact.height <= 436);
  await resize(844);
  assert.ok(await button("수정 저장").isDisabled());
  assert.ok(await box.getByRole("button", { name: "시작" }).first().isDisabled());
  const replacement = original + "\n수정 완료";
  await field.fill(replacement);
  const [[edit]] = await Promise.all([next("queue-item"), button("수정 저장").click()]);
  assert.deepEqual(Object.keys(edit).sort(), ["commandId", "runId", "text", "threadId", "type"]);
  assert.equal(edit.runId, "run-1");
  assert.equal(edit.threadId, thread.id);
  assert.equal(edit.type, "queued-run.edit");
  assert.equal(edit.text, replacement);
  await hidden();
  assert.equal(await composer.inputValue(), "별도 작성 중인 초안");
  await composer.fill("");
  console.log("OK  Queue detail: 102 rows, explicit owner read only, selected multiline text and file labels, no grants or attachment rewrite");

  const older = await request(0);
  const latest = await request(1);
  await composer.focus();
  assert.equal(await scroll(false), reading);
  latest.ok(detail());
  await button("원문 수정").waitFor();
  older.ok(detail());
  await streams.config();
  assert.ok(await composer.evaluate(el => el === document.activeElement));
  assert.equal(await timeline.evaluate(el => el.scrollTop), reading);
  assert.deepEqual(await composer.boundingBox(), pinned);
  assert.equal(await preview.locator("p").textContent(), original);
  await scroll(true);
  await streams.detail();
  await hidden();
  const pending = await request(1);
  await streams.detail();
  pending.ok(detail());
  await hidden();
  const stale = await request(1);
  const past = detail();
  queue.runs[1].queueHeld = true;
  await streams.detail();
  stale.ok(past);
  await hidden();
  const changed = await request(1);
  changed.ok(past);
  await preview.getByRole("alert").waitFor();
  assert.equal(await button("원문 수정").count(), 0);
  await close();
  assert.equal(count(), 6);
  console.log("OK  Queue detail: reverse replies, later revisions and mismatched hold state discard the preview without auto-fetching");

  const late = await request(1);
  await page.evaluate(() => document.activeElement.blur());
  assert.equal(await scroll(false), reading);
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "BODY");
  late.ok(detail());
  await button("원문 수정").waitFor();
  await streams.config();
  assert.equal(await timeline.evaluate(el => el.scrollTop), reading);
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "BODY");
  await scroll(true);
  await close();
  console.log("OK  Queue layout: a late preview leaves an unfocused reader at the same scroll offset");
  const guest = detail();
  guest.messages[1].context = { guest: { text: "guest-private" } };
  (await request(1)).ok(guest);
  await preview.getByRole("alert").waitFor();
  assert.ok(!(await preview.textContent()).includes(original));
  assert.equal(await button("원문 수정").count(), 0);
  (await request(1)).fail();
  await preview.getByRole("alert").waitFor();
  (await request(1)).ok(detail());
  await button("원문 수정").click();
  await field.fill("not-saved");
  queue.runs[1].status = "cancelled";
  queue.runs[1].completedAt = "now";
  await streams.detail();
  await hidden();
  assert.equal(await field.count(), 0);
  const fileOnly = detail();
  fileOnly.messages[0].text = "";
  (await request(0)).ok(fileOnly);
  await preview.getByText("첨부 파일만 있는 메시지").waitFor();
  assert.equal(await preview.getByRole("listitem").textContent(), "note.txt · 20 B");
  await close();
  console.log("OK  Queue detail: guest attribution is never editable, failure needs retry, cancelled edit discarded and file-only held run readable");

  await page.setViewportSize(viewport);
  const a = await request(0);
  const env = config.environment.environmentId;
  config.environment.environmentId = "different-environment";
  await streams.config();
  await preview.waitFor({ state:"hidden" });
  a.ok(detail());
  await hidden();
  config.environment.environmentId = env;
  await streams.config();
  await page.getByRole("heading", { name:"Fixture", exact:true }).waitFor();
  assert.equal(await read(0).count(), 0);
  await page.locator('.nav-row[title="Fixture"]').click();
  await read(0).waitFor();
  const b = await request(0);
  await page.locator('.nav-row[title="Other conversation"]').click();
  await page.locator('.nav-row.selected[title="Other conversation"]').waitFor();
  b.ok(detail());
  await hidden();
  await page.locator('.nav-row[title="Fixture"]').click();
  await read(0).waitFor();
  await hidden();
  const ownerRequests = count();
  assert.equal(ownerRequests, 13);
  queue.method = "bearer-access-token";
  await page.reload();
  await box.waitFor();
  assert.equal(await box.locator(".queue-read").count(), 0);
  queue.method = "browser-session-cookie";
  const oldPermissions = permissions.slice();
  permissions.splice(0, permissions.length, "orchestration:read");
  await page.reload();
  await page.getByText("cancelled-101", { exact: true }).waitFor();
  assert.equal(await box.count(), 0);
  assert.equal(count(), ownerRequests);
  permissions.splice(0, permissions.length, ...oldPermissions);
  queue.messages = [];
  queue.runs = [];
  await show(null);
  await page.reload();
  await composer.waitFor();
  assert.deepEqual([messages.length, pages.length, grants.length], initial);
  const actions = requests.slice(start).filter(r => r.tag === "orchestration.dispatchCommand" && r.type !== "thread.visit");
  assert.deepEqual(actions.map(r => r.type), ["queued-run.edit"]);
  console.log("OK  Queue detail: environment and route changes, bearer and read-only sessions isolated; no history page, download or send");
}
