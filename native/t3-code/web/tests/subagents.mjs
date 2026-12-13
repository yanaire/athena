// The thread shell is the only source of this badge. In particular, a
// completed task can still be pending delivery after its worker has stopped.
import assert from "node:assert/strict";

export async function testSubagents({ page, thread, other, streams, messages }) {
  const initial = structuredClone(thread);
  const before = messages.slice();
  const row = page.locator('.nav-row[title="Fixture"]');
  const solo = page.locator('.nav-row[title="Other conversation"]');
  const label = (n) => "서브에이전트 " + n + "개 실행 중";
  const badge = row.getByRole("img", { name: /서브에이전트/ });
  async function expectBadge(count) {
    await streams.shell();
    if (count > 0) {
      const icon = row.getByRole("img", { name: label(count), exact: true });
      await icon.waitFor({ state: "visible" });
      assert.equal(await icon.textContent(), String(count));
      assert.equal(await icon.getAttribute("title"), label(count));
      assert.equal(await icon.evaluate(el => el.tabIndex), -1);
      assert.ok(await page.getByRole("button", { name: new RegExp("Fixture.*" + label(count)) }).isVisible());
    } else {
      await badge.waitFor({ state: "detached" });
    }
    assert.equal(await solo.locator(".subagents").count(), 0);
    assert.equal(await row.evaluate(el => el.outerHTML.includes("not-for-display")), false);
    assert.ok(await row.evaluate(el => el.clientWidth >= el.scrollWidth));
  }
  const prior = other.status;
  other.status = thread.status = "running";
  thread.pendingBackgroundTasks = [];
  thread.runningSubagentCount = 2;
  await expectBadge(2);
  await row.focus();
  thread.runningSubagentCount = 1;
  await expectBadge(1);
  assert.ok(await row.evaluate(el => document.activeElement === el));
  delete thread.runningSubagentCount;
  await expectBadge(0);
  assert.ok(await row.evaluate(el => document.activeElement === el));
  console.log("OK  Sidebar: live shell 2 to 1 to hidden without queued tasks, accessible name and focus retained");

  // Compare v0.1.15 presentThreadShell → resolveThreadListRowStatus.
  // Waiting for a child must not become an action for the user.
  const pending = { kind: "subagent", taskId: "not-for-display-worker" };
  const wait = row.getByText("대기 중", { exact: true });
  async function expectWait(count, visible) {
    await expectBadge(count);
    const state = visible ? "visible" : "detached";
    await wait.waitFor({ state });
    await row.locator(".dot.thread-wait").waitFor({ state });
    assert.equal(await solo.locator(".thread-wait-label").count(), 0);
    if (visible) {
      assert.ok(await page.getByRole("button", { name: /Fixture.*대기 중/ }).isVisible());
      assert.equal(await wait.evaluate(el => el.tabIndex), -1);
    }
  }
  thread.runningSubagentCount = 2;
  await expectWait(2, false);
  thread.status = "completed";
  thread.pendingBackgroundTasks = [pending, { ...pending, taskId: "not-for-display-worker-2" }];
  await expectWait(2, true);
  thread.runningSubagentCount = 1;
  thread.pendingBackgroundTasks = [pending];
  await expectWait(1, true);
  thread.status = "interrupted";
  thread.runningSubagentCount = 0;
  thread.pendingBackgroundTasks = [];
  await expectWait(0, false);
  assert.ok(await row.evaluate(el => document.activeElement === el));
  thread.status = "completed";
  thread.pendingBackgroundTasks = [pending];
  await expectWait(0, true);
  const filter = page.getByRole("combobox", { name: "대화 필터" });
  await filter.selectOption("requests");
  await row.waitFor({ state: "detached" });
  thread.pendingRuntimeRequest = { kind: "approval", id: "not-for-display-approval" };
  await streams.shell();
  await row.getByText("승인 필요", { exact: true }).waitFor();
  assert.equal(await wait.count(), 0);
  thread.pendingRuntimeRequest.kind = "user_input";
  await expectWait(0, false);
  await row.getByText("입력 필요", { exact: true }).waitFor();
  delete thread.pendingRuntimeRequest;
  await filter.selectOption("");
  await expectWait(0, true);
  console.log("OK  Sidebar: Working 2, Waiting 2 and 1, stopped, undelivered zero; passive waits stay out of Requests");

  thread.status = "running";
  thread.runningSubagentCount = 2;
  // An active Rust parent can still be carrying an older roster.
  await expectWait(2, false);
  thread.pendingBackgroundTasks = [];
  thread.blockedOnThreadWait = true;
  await expectWait(2, true);
  thread.status = "waiting";
  await expectWait(2, false);
  await row.locator(".dot.running").waitFor();
  delete thread.blockedOnThreadWait;
  thread.status = "completed";
  thread.pendingBackgroundTasks = [{ kind: "command", awaited: true }];
  await expectWait(2, false);
  await row.locator(".dot.running").waitFor();
  thread.status = "running";
  delete thread.runningSubagentCount;
  console.log("OK  Sidebar: explicit blockedOnThreadWait only during a run; active parent, provider waits and command unaffected");

  thread.pendingBackgroundTasks = [
    { kind: "command", taskId: "not-for-display-command" },
    { kind: "subagent", taskId: "not-for-display-worker", description: "not-for-display-title" },
  ];
  await expectBadge(1);
  thread.runningSubagentCount = 0;
  await expectBadge(0);
  thread.runningSubagentCount = 4;
  thread.pendingRuntimeRequest = { kind: "user_input", id: "not-for-display-request" };
  await expectBadge(4);
  await row.getByText("입력 필요").waitFor();
  await solo.press("Enter");
  await page.locator(".nav-row.selected[title='Other conversation']").waitFor();
  await row.press("Enter");
  await page.locator(".nav-row.selected[title='Fixture']").waitFor();
  assert.deepEqual(messages, before);
  other.status = prior;
  delete thread.pendingBackgroundTasks;
  delete thread.runningSubagentCount;
  delete thread.pendingRuntimeRequest;
  Object.assign(thread, initial);
  await expectBadge(0);
  console.log("OK  Sidebar: legacy subagent-only fallback, explicit zero, pending approval, no task IDs, Enter navigates");
}
