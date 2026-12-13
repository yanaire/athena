// The commit list and patches are independent WS replies so old selections
// can resolve out of order. No real repository, provider, terminal or Git write.
import assert from "node:assert/strict";

function fixture(name, digits) {
  const patches = {};
  const commits = digits.map((digit, i) => {
    const sha = digit.repeat(40);
    const subject = `Synthetic ${name}-main ${2 - i}`;
    const diff = `diff --git a/item.txt b/item.txt\n--- a/item.txt\n+++ b/item.txt\n@@ -1 +1 @@\n-original\n+revision-${name}-main-${2 - i}\n`;
    patches[sha] = { cwd: "/fixture/" + name,
      sources: [{ title: "Commit", kind: "commit", headRef: sha, commitSubject: subject, diff }] };
    return { sha, subject, committedAt: "2026-12-12 12:00:00 +0900" };
  });
  return { list: { commits, truncated: false }, patches };
}

export async function testDiffCommits({
  page, origin, streams, config, next, requests, permissions, projects, shells, previews,
}) {
  const evidence = { api: fixture("api", ["a", "b"]), web: fixture("web", ["c", "d"]) };
  const root = "/fixture", api = root + "/api", web = root + "/web";
  const [latest, older] = evidence.api.list.commits;
  const [current] = evidence.web.list.commits;
  const folders = { folders: [{ name: "api", path: api, state: "git" }, { name: "web", path: web, state: "git" }] };
  const panel = page.locator(".side-panel");
  const button = name => panel.getByRole("button", { name, exact: true });
  const commits = button("커밋"), branch = button("브랜치 비교"), working = button("작업 폴더");
  const repo = panel.getByLabel("변경 사항 저장소");
  const select = panel.getByLabel("비교할 커밋");
  const history = action => read("review.getBranchCommits", action);
  const read = async (tag, action) => {
    const [[r]] = await Promise.all([next("diff:" + tag), action()]);
    return r;
  };
  const preview = async (action, input, ignoreWhitespace = false) => {
    const r = await read("review.getDiffPreview", action);
    assert.deepEqual(r.payload, { ...input, ignoreWhitespace });
    return r;
  };
  const ordinary = async (action, cwd, label, sourceKind = "working-tree") => {
    const r = await preview(action, { cwd, sourceKind });
    r.ok({ sources: [{ title: "Changes", diff: "+" + label }] });
    await panel.locator(".diff").filter({ hasText: label }).waitFor();
  };
  const listing = async (action, cwd, label, kind) => {
    const r = await read("workspace.listFolders", action);
    assert.deepEqual(r.payload, {projectId:"p"});
    await ordinary(() => r.ok(folders), cwd, label, kind);
  };
  const start = requests.length;
  const oldRoot = projects[0].workspaceRoot, oldEnv = config.environment.environmentId, oldSession = shells.session;
  const oldPermissions = [...permissions];
  projects[0].workspaceRoot = root;
  config.environment.environmentId = "commit-env";
  shells.session = "commit-session";
  permissions.splice(0, permissions.length, "orchestration:read", "filesystem:read");
  await page.setViewportSize({ width: 1200, height: 850 });
  // This test switches environments. Do not reload an earlier visit's
  // unscoped /thread/thread URL and accidentally request a different thread.
  await page.goto(origin + "/threads/commit-env/thread");
  await page.locator('.nav-row.selected[title="Fixture"]').waitFor();
  await listing(() => page.getByRole("button", { name:"변경", exact:true }).click(), root, "general");
  await ordinary(() => repo.selectOption(api), api, "working api");
  assert.equal(await working.getAttribute("aria-pressed"), "true");
  assert.equal(requests.slice(start).some(r => r.tag === "review.getBranchCommits"), false);
  const initial = previews.length;
  const list = await history(() => commits.press("Enter"));
  assert.deepEqual(list.payload, { cwd: api });
  await panel.getByText("커밋 목록을 불러오는 중…").waitFor();
  list.ok({ commits: [...evidence.api.list.commits, latest, {sha:"HEAD"}, {sha:"abc1234"}], truncated: true });
  await panel.getByText("최근 커밋 200개까지만 표시합니다.").waitFor();
  assert.equal(await select.locator("option").count(), 3);
  assert.equal(await select.inputValue(), "");
  await page.keyboard.press("Tab");
  assert.equal(await select.evaluate(el => document.activeElement === el), true);
  await select.evaluate((el, other) => {
    el.add(new Option("not listed", other));
    el.value = other;
    el.dispatchEvent(new Event("change", { bubbles: true }));
    el.remove(el.length - 1);
  }, current.sha);
  await streams.config();
  assert.equal(previews.length, initial);
  const first = await preview(() => select.selectOption(older.sha), { cwd: api, commitSha: older.sha });
  const second = await preview(() => select.selectOption(latest.sha), { cwd: api, commitSha: latest.sha });
  second.ok(evidence.api.patches[latest.sha]);
  const addition = panel.locator(".diff .addition").last();
  await panel.locator(".diff").filter({ hasText: "+revision-api-main-2" }).waitFor();
  first.ok(evidence.api.patches[older.sha]);
  await streams.config();
  assert.equal((await addition.innerText()).trim(), "+revision-api-main-2");
  const whitespace = () => panel.getByRole("checkbox").click();
  const compact = await preview(whitespace, { cwd: api, commitSha: latest.sha }, true);
  const cut = structuredClone(evidence.api.patches[latest.sha]);
  cut.sources[0].truncated = true;
  compact.ok(cut);
  await panel.getByRole("status").filter({hasText:"일부만 표시"}).waitFor();
  (await preview(whitespace, { cwd: api, commitSha: latest.sha })).ok(evidence.api.patches[latest.sha]);
  await panel.locator(".diff").filter({ hasText: "+revision-api-main-2" }).waitFor();
  assert.equal(await select.inputValue(), latest.sha);
  assert.equal(await page.evaluate(sha => JSON.stringify(sessionStorage).includes(sha), latest.sha), false);
  console.log("OK  Commits: working default, explicit keyboard scope, verified list SHA only, newer patch wins, whitespace");

  await ordinary(() => branch.click(), api, "branch", "branch-range");
  assert.equal(await select.count(), 0);
  const late = await history(() => commits.click());
  await ordinary(() => repo.selectOption(web), web, "web branch", "branch-range");
  late.ok(evidence.api.list);
  await streams.config();
  assert.equal(await select.count(), 0);
  assert.equal(await branch.getAttribute("aria-pressed"), "true");
  const empty = await history(() => commits.click());
  assert.deepEqual(empty.payload, { cwd: web });
  empty.ok({ commits: [], truncated: false });
  await panel.getByText("비교할 브랜치 커밋이 없습니다.").waitFor();
  assert.equal(await select.count(), 0);
  await ordinary(() => working.click(), web, "web working");
  const failed = await history(() => commits.click());
  failed.fail();
  const retry = () => button("다시 시도").click();
  (await history(retry)).ok(evidence.web.list);
  const wrong = await preview(() => select.selectOption(current.sha), { cwd: web, commitSha: current.sha });
  wrong.ok(evidence.api.patches[latest.sha]);
  await panel.getByText("커밋 정보를 확인할 수 없습니다.").waitFor();
  assert.equal(await panel.locator(".diff").count(), 0);
  await page.setViewportSize({ width:390, height:844 });
  (await history(retry)).ok(evidence.web.list);
  (await preview(() => select.selectOption(current.sha), { cwd: web, commitSha: current.sha }))
    .ok(evidence.web.patches[current.sha]);
  await panel.locator(".diff").filter({ hasText: "+revision-web-main-2" }).waitFor();
  assert.equal(await panel.evaluate(p => p.scrollWidth <= p.clientWidth + 1), true);
  await listing(() => button("새로고침").click(), web, "updated", "branch-range");
  assert.equal(await select.count(), 0);
  await page.setViewportSize({ width:1200, height:850 });
  console.log("OK  Commits: old list invalidated on checkout change, empty and retry, mismatched response rejected, phone refresh");

  (await history(() => commits.click())).ok(evidence.web.list);
  const pending = await preview(() => select.selectOption(current.sha), { cwd:web, commitSha:current.sha });
  await listing(() => page.locator('.nav-row[title="Other conversation"]').click(), root, "new thread");
  pending.ok(evidence.web.patches[current.sha]);
  await streams.config();
  assert.equal(await select.count(), 0);
  assert.equal((await addition.innerText()).trim(), "+new thread");
  const priorList = await history(() => commits.click());
  config.environment.environmentId = "other";
  const crossing = requests.length;
  await streams.config();
  await page.getByRole("heading", { name:"Fixture", exact:true }).waitFor();
  await page.locator('.nav-row[title="Other conversation"]').click();
  await streams.config();
  assert.equal(await select.count(), 0);
  assert.ok(!requests.slice(crossing).some(r => /^(?:workspace\.|review\.)/.test(r.tag)));
  await listing(() => page.getByRole("button", { name:"변경", exact:true }).click(), root, "new environment");
  priorList.ok(evidence.api.list);
  await streams.config();
  assert.equal(await select.count(), 0);
  assert.equal((await addition.innerText()).trim(), "+new environment");
  assert.deepEqual(requests.slice(start).filter(r =>
    /^(git\.|vcs\.|projects\.write|orchestration\.dispatch|workspace\.add)/.test(r.tag)), []);
  await button("패널 닫기").click();
  permissions.splice(0, permissions.length, ...oldPermissions);
  projects[0].workspaceRoot = oldRoot;
  config.environment.environmentId = oldEnv;
  shells.session = oldSession;
  console.log("OK  Commits: thread and environment changes reject late replies; read-only session issues no Git or file writes");
}
