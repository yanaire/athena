// Run last in the disposable page: the simulated minute clock must be installed
// before the owner app creates its timer and should not affect other scenarios.
import assert from "node:assert/strict";

export async function testSidebarTime({ page, origin, thread, other, streams, composer, messages, requests }) {
  const before = messages.slice();
  await page.goto("about:blank");
  await page.clock.install({ time: new Date("2026-06-10T12:00:17Z") });
  Object.assign(thread, {
    updatedAt: "2026-06-10T12:00:10Z",
    latestUserMessageAt: "2026-06-10T11:59:45Z",
    latestRunRequestedAt: "2026-06-10T11:57:00Z",
    latestRunStartedAt: "2026-06-10T11:58:00Z",
    latestRunCompletedAt: "2026-06-10T11:59:00Z",
    lastVisitedAt: "2026-06-10T12:00:12Z",
    runningSubagentCount: 2,
  });
  Object.assign(other, {
    latestRunRequestedAt: "2026-06-10T18:00:00+09:00",
    latestRunCompletedAt: null,
    updatedAt: "2026-06-10T11:59:58Z",
  });
  await page.goto(origin + "/thread/thread");
  const row = page.locator(".nav-row.selected");
  const neighbor = page.locator('.nav-row[title="Other conversation"]');
  const badge = row.getByRole("img", { name: "서브에이전트 2개 실행 중" });
  const age = row.locator("time");
  const compact = async () => {
    assert.ok(await row.evaluate(el => el.clientWidth >= el.scrollWidth));
    assert.ok(await page.locator(".navigation").evaluate(el => el.clientWidth >= el.scrollWidth));
    await badge.waitFor();
  };
  await row.getByText("지금", { exact: true }).waitFor();
  assert.equal(await age.getAttribute("datetime"), "2026-06-10T11:59:45.000Z");
  assert.equal(await neighbor.locator("time").textContent(), "3시간");
  assert.equal(await neighbor.locator("time").getAttribute("datetime"), "2026-06-10T09:00:00.000Z");
  await compact();
  await composer.fill("시계 갱신 후에도 유지할 초안");
  await row.focus();
  const count = requests.filter(r => r.tag === "orchestration.dispatchCommand").length;
  await page.clock.fastForward(45_000);
  await row.getByText("1분", { exact: true }).waitFor();
  assert.equal(await age.getAttribute("aria-label"), "최근 활동 1분 전");
  await page.clock.fastForward(3_600_000);
  await row.getByText("1시간", { exact: true }).waitFor();
  assert.ok(await row.evaluate(el => document.activeElement === el));
  assert.equal(await composer.inputValue(), "시계 갱신 후에도 유지할 초안");
  assert.equal(requests.filter(r => r.tag === "orchestration.dispatchCommand").length, count);
  console.log("OK  Sidebar time: message/run beats edit, clock minute/hour rollovers, no new visit, draft and focus retained");

  await page.setViewportSize({ width: 850, height: 720 });
  thread.title = "제목이 아주 긴 대화 ".repeat(10);
  thread.pendingRuntimeRequest = { kind: "user_input", id: "private-input" };
  await streams.shell();
  await row.getByText("입력 필요").waitFor();
  assert.equal(await age.count(), 0);
  await compact();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "사이드바 전환" }).click();
  await compact();
  thread.pendingRuntimeRequest = null;
  thread.pinnedAt = "2026-06-10T12:55:00Z";
  await streams.shell();
  await row.getByText("고정", { exact: true }).waitFor();
  assert.equal(await age.count(), 0);
  thread.pinnedAt = null;
  thread.latestUserMessageAt = "2026-06-08T12:00:00Z";
  thread.latestRunStartedAt = thread.latestRunRequestedAt = thread.latestRunCompletedAt = null;
  other.latestRunRequestedAt = null;
  other.updatedAt = "not an activity timestamp";
  await streams.shell();
  await row.getByText("2일", { exact: true }).waitFor();
  await compact();
  assert.equal(await neighbor.locator("time").count(), 0);
  await neighbor.press("Enter");
  await page.locator(".navigation").waitFor({ state: "hidden" });
  await page.getByRole("button", { name: "사이드바 전환" }).click();
  await page.locator('.nav-row.selected[title="Other conversation"]').waitFor();
  assert.deepEqual(messages, before);
  console.log("OK  Sidebar time: pending input and pin take priority, invalid date hidden, badge and phone selection retained");
}
