// Drive the compiled WebAssembly in the same isolated HTTP/WebSocket fixture as
// keyboard-ime.mjs. No real thread is created and the server supplies no model.
import assert from "node:assert/strict";

export async function testSidebarToolbar({
  page, composer, other, projects, streams, key, messages, requests, permissions, next,
}) {
  const before = messages.slice();
  const priorDraft = await composer.inputValue();
  const draft = "현재 프로젝트의 미전송 초안";
  await composer.fill(draft);
  const start = requests.length;
  const button = (name) => page.getByRole("button", { name, exact: true });
  const search = page.getByRole("combobox", { name: "대화 검색" });
  const create = button("+ 새 대화");
  const clear = button("검색어 지우기");
  const row = page.locator('.nav-row[title="Fixture"]');
  const selected = (label) => page.locator('.nav-row.selected[title="' + label + '"]');
  const focused = locator => locator.evaluate(el => el === document.activeElement);
  const aligned = async () => {
    const [a, b] = await Promise.all([search.boundingBox(), create.boundingBox()]);
    assert.ok(a && b && a.width > 75 && a.x + a.width < b.x);
    assert.ok(Math.abs(a.y + a.height / 2 - b.y - b.height / 2) < 1);
    assert.ok(await page.locator(".navigation").evaluate(el => el.scrollWidth <= el.clientWidth));
  };
  const second = { id: "p2", title: "Second project" };
  const previous = other.projectId;
  projects.push(second);
  other.projectId = second.id;
  await streams.shell();
  await button(second.title).waitFor();
  await aligned();
  const [[hit]] = await Promise.all([next("searchThreads"), search.fill("Other")]);
  assert.equal(hit.query, "Other");
  hit.reply([other]);
  await page.getByRole("option", { name: /Other conversation.*Second project/ }).waitFor();
  assert.equal(await row.count(), 0);
  await clear.click();
  await row.waitFor();
  assert.equal(await search.inputValue(), "");
  assert.ok(await focused(search));
  await button(second.title).press("Enter");
  await selected(other.title).waitFor();
  await search.press("Tab");
  assert.ok(await focused(create));
  await page.keyboard.press("Enter");
  await page.getByRole("heading", { name: second.title, exact: true }).waitFor();
  assert.equal(new URL(page.url()).pathname, "/");
  assert.equal(await composer.inputValue(), "");
  await row.press("Enter");
  await selected("Fixture").waitFor();
  assert.equal(await composer.inputValue(), draft);
  await composer.fill(priorDraft);
  console.log("OK  Sidebar: inline search, clear refocus, second project + Tab/Enter new draft, no submission");

  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 850, height: 720 });
  await aligned();
  await page.setViewportSize({ width: 390, height: 844 });
  await button("사이드바 전환").click();
  await aligned();
  const [[late]] = await Promise.all([next("searchThreads"), search.fill("기록".repeat(28))]);
  for (const guard of [{ isComposing: true }, { keyCode: 229 }]) {
    assert.equal(await key(search, { key: "Escape", code: "Escape", ...guard }), false);
    assert.equal(await search.inputValue(), late.query);
    assert.ok(await focused(search));
  }
  await aligned();
  await search.press("Escape");
  assert.equal(await search.inputValue(), "");
  assert.ok(await focused(search));
  late.reply([{ ...other, title: "Stale result" }]);
  await streams.shell();
  await row.waitFor();
  assert.equal(await page.getByText("Stale result").count(), 0);
  await search.press("Escape");
  await search.waitFor({ state: "hidden" });
  await page.setViewportSize(viewport);
  await search.waitFor();
  console.log("OK  Sidebar: compact and phone widths, IME/229, Escape clears before closing, stale reply ignored");

  projects.pop();
  other.projectId = previous;
  const allowed = permissions.slice();
  permissions.splice(0, permissions.length, "orchestration:read");
  await page.reload();
  await row.waitFor();
  assert.equal(await create.count(), 0);
  assert.equal(await button("프로젝트에 대화 추가").count(), 0);
  const [[viewer]] = await Promise.all([next("searchThreads"), search.fill("Other")]);
  viewer.reply([other]);
  await page.locator('.nav-row[title="Other conversation"]').waitFor();
  await clear.press("Enter");
  await row.waitFor();
  assert.ok(await focused(search));
  permissions.splice(0, permissions.length, ...allowed);
  await page.reload();
  await composer.waitFor();
  await create.waitFor();
  assert.deepEqual(messages, before);
  for (const { tag, type } of requests.slice(start)) {
    if (tag === "orchestration.dispatchCommand") assert.equal(type, "thread.visit");
    assert.notEqual(tag, "orchestration.launchThread");
  }
  console.log("OK  Sidebar: read-only search and keyboard clear without a thread launch or write");
}
