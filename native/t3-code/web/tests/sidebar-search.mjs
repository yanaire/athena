// Real keyboard and focus in a compiled Rust page. The WS fixture deliberately
// answers identical query strings in reverse order. No live service is used.
import assert from "node:assert/strict";

export async function testSidebarSearch({
  page, origin, composer, thread, other, next, key, streams, requests, permissions, messages, config, projects,
}) {
  const before = messages.slice();
  const start = requests.length;
  const field = page.getByRole("combobox", { name: "대화 검색", exact: true });
  const list = page.getByRole("listbox", { name: "대화 검색 결과" });
  const clear = page.getByRole("button", { name: "검색어 지우기" });
  const drawer = page.getByRole("button", { name: "사이드바 전환" });
  const focused = () => field.evaluate(el => document.activeElement === el);
  const search = async query => {
    const [[request]] = await Promise.all([next("searchThreads"), field.fill(query)]);
    assert.equal(request.query, query);
    return request;
  };
  const refresh = async () => {
    const [[request]] = await Promise.all([next("searchThreads"), streams.shell()]);
    return request;
  };
  async function collapsed() {
    assert.equal(await field.getAttribute("aria-expanded"), "false");
    assert.equal(await field.getAttribute("aria-controls"), null);
    assert.equal(await field.getAttribute("aria-activedescendant"), null);
    assert.equal(await list.count(), 0);
  }
  async function active(index, title) {
    const id = "sidebar-thread-search-result-" + index;
    const selected = list.locator("#" + id + '[aria-selected=true]');
    await selected.waitFor();
    assert.equal(await selected.getAttribute("title"), title);
    assert.equal(await selected.getAttribute("tabindex"), "-1");
    assert.equal(await list.getByRole("option", { selected: true }).count(), 1);
    assert.equal(await field.getAttribute("aria-expanded"), "true");
    assert.equal(await field.getAttribute("aria-controls"), await list.getAttribute("id"));
    assert.equal(await field.getAttribute("aria-activedescendant"), id);
    assert.ok(await focused());
  }

  await collapsed();
  const first = await search("테스트");
  const changed = await search("other");
  const again = await search("테스트");
  await collapsed();
  assert.equal(await key(field, { key: "Enter" }), false);
  again.reply([thread, other]);
  await active(0, thread.title);
  await field.press("ArrowUp");
  await active(1, other.title);
  changed.reply([thread]);
  first.reply([thread]);
  await streams.config(); // Same socket: the Ack fences both stale replies.
  await active(1, other.title);
  for (const code of ["ArrowDown", "ArrowUp", "Enter", "Escape"]) {
    for (const guard of [{ isComposing: true }, { keyCode: 229 }]) {
      assert.equal(await key(field, { code, key: code, ...guard }), false);
    }
  }
  await active(1, other.title);
  await field.evaluate(el => { el.value = "uncommitted"; });
  assert.equal(await key(field, { key: "Enter" }), false);
  await field.evaluate(el => { el.value = "테스트"; });
  assert.equal(await field.inputValue(), "테스트");
  assert.equal(await page.locator(".nav-row.selected").getAttribute("title"), thread.title);
  const old = await refresh();
  const newer = await refresh();
  newer.reply([other, thread]);
  await active(0, other.title);
  old.reply([thread]);
  await streams.config();
  await active(0, other.title);
  await field.press("Enter");
  await list.locator('[aria-current="page"][title="Other conversation"]').waitFor();
  assert.equal(new URL(page.url()).pathname, "/thread/other");
  await active(0, other.title);
  const option = list.locator('[title="Fixture"]');
  await option.hover();
  await active(1, thread.title);
  await option.click();
  await list.locator('[aria-current="page"][title="Fixture"]').waitFor();
  await active(1, thread.title);
  await field.press("Escape");
  await collapsed();
  assert.ok(await focused());
  console.log("OK  Search: IME/229, cyclic cursor follows identity after reorder, A-B-A and same-query stale replies, Enter and click keep focus");

  const many = Array.from({ length: 32 }, (_, i) => ({
    ...thread, id: "result-" + i, title: "검색 결과 " + i + " 긴 제목".repeat(24),
  }));
  (await search("검색")).reply(many);
  await active(0, many[0].title);
  await field.press("ArrowUp");
  await active(31, many[31].title);
  const visible = () => list.evaluate(el => {
    const result = el.querySelector('[aria-selected="true"]').getBoundingClientRect();
    const bounds = el.getBoundingClientRect();
    return result.top >= bounds.top - 1 && result.bottom <= bounds.bottom + 1;
  });
  assert.ok(await visible());
  assert.ok(await list.evaluate(el => el.scrollTop > 0 && el.clientWidth >= el.scrollWidth));
  await field.press("ArrowDown");
  await active(0, many[0].title);
  assert.ok(await visible());
  (await refresh()).reply([other]);
  await list.locator('[title="Other conversation"]').waitFor();
  await active(0, other.title);
  (await refresh()).reply([]);
  await list.waitFor({ state: "hidden" });
  await collapsed();
  assert.equal(await key(field, { key: "ArrowUp" }), false);
  assert.equal(await key(field, { key: "Enter" }), false);
  const late = await search("환경 전환");
  const environment = config.environment.environmentId;
  config.environment.environmentId = "other-search-environment";
  await streams.config();
  late.reply([other]);
  config.environment.environmentId = environment;
  await streams.config();
  await collapsed();
  assert.equal(await field.inputValue(), "");
  console.log("OK  Search: 32 results scroll both directions, shrink/empty remove dangling targets, environment change drops late results");

  assert.equal(new URL(page.url()).pathname, "/");
  await page.locator('.nav-row[title="Fixture"]').click();
  await page.waitForURL("**/thread/thread");
  const temporary = { id: "temporary", title: "Temporary" };
  const removed = { ...other, id: "removed", projectId: temporary.id };
  projects.push(temporary);
  await streams.shell();
  (await search("temporary")).reply([removed]);
  await active(0, removed.title);
  projects.pop();
  const refetch = await refresh();
  await collapsed();
  assert.equal(await key(field, { key: "Enter" }), false);
  refetch.reply([removed]);
  await streams.config();
  await collapsed();
  assert.equal(new URL(page.url()).pathname, "/thread/thread");
  await field.press("Escape");
  console.log("OK  Search: disappearing project cannot be opened during refetch or restored by a late result");

  const viewport = page.viewportSize();
  const allowed = permissions.slice();
  permissions.splice(0, permissions.length, "orchestration:read");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await drawer.click();
  const viewerStart = requests.length;
  (await search("보기")).reply([thread, other]);
  await active(0, thread.title);
  await field.press("ArrowDown");
  await active(1, other.title);
  await field.press("Enter");
  await field.waitFor({ state: "hidden" });
  assert.equal(new URL(page.url()).pathname, "/thread/other");
  await drawer.click();
  assert.equal(await field.inputValue(), "보기");
  await clear.click();
  await collapsed();
  assert.ok(await focused());
  assert.equal(await page.locator(".nav-row.selected").getAttribute("title"), other.title);
  assert.equal(await page.getByRole("button", { name: "+ 새 대화" }).count(), 0);
  assert.ok(!requests.slice(viewerStart).some(r => r.tag === "orchestration.dispatchCommand"));
  permissions.splice(0, permissions.length, ...allowed);
  await page.setViewportSize(viewport);
  await page.goto(origin + "/thread/thread");
  await composer.waitFor();
  assert.deepEqual(messages, before);
  for (const { tag, type } of requests.slice(start)) {
    if (tag === "orchestration.dispatchCommand") assert.equal(type, "thread.visit");
    assert.notEqual(tag, "orchestration.launchThread");
  }
  console.log("OK  Search: read-only phone keyboard navigation, retained query, clear refocus, no write or thread launch");
}
