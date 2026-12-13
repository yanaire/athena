// A restricted fake WS lists a pair of synthetic repos. No Git action, real
// file edit or terminal is needed to drive the production Rust/WASM UI.
import assert from "node:assert/strict";

export async function testDiffRepositories({
  page, origin, streams, config, next, requests, permissions, projects, thread, shells, previews,
}) {
  const root = "/fixture", api = root + "/api", web = root + "/web";
  const repos = { folders: [
    { name: "api", state: "git", path: api },
    { name: "web", state: "git", path: web },
    { name: "docs", state: "plain", path: root + "/docs" },
    { name: "deleted", state: "missing", path: root + "/old" },
  ] };
  const button = name => page.getByRole("button", { name, exact: true });
  const open = () => button("변경").click();
  const close = () => button("패널 닫기").click();
  const panel = page.locator(".side-panel");
  const refresh = () => panel.getByRole("button", { name: "새로고침", exact: true }).click();
  const picker = panel.getByRole("combobox", { name: "변경 사항 저장소" });
  const saved = () => page.evaluate(() => Object.keys(sessionStorage)
    .filter(k => k.startsWith("t3/diff-repository/v1/"))
    .map(k => [JSON.parse(k.slice("t3/diff-repository/v1/".length)), sessionStorage.getItem(k)]));
  const request = async (tag, action) => {
    const [[r]] = await Promise.all([next("diff:" + tag), action()]);
    return r;
  };
  const list = async action => {
    const r = await request("workspace.listFolders", action);
    assert.deepEqual(r.payload, { projectId: "p" });
    return r;
  };
  const body = label => ({ sources: [{ title: "Working tree", diff:
    "diff --git a/item.txt b/item.txt\n--- a/item.txt\n+++ b/item.txt\n@@ -1 +1,2 @@\n original\n+" + label + "\n" }] });
  const preview = async (action, cwd, label, sourceKind = "working-tree", ignoreWhitespace = false) => {
    const r = await request("review.getDiffPreview", action);
    assert.deepEqual(r.payload, { cwd, sourceKind, ignoreWhitespace });
    if (!label) return r;
    r.ok(body(label));
    await panel.locator(".diff .addition").filter({ hasText: label }).waitFor();
    assert.equal((await panel.locator(".diff .addition").last().innerText()).trim(), "+" + label);
  };
  const restore = async (action, cwd, label, folders = repos) => {
    const prior = previews.length;
    const r = await list(action);
    await streams.config();
    assert.equal(previews.length, prior, "no premature Diff before the current list");
    await preview(() => r.ok(folders), cwd, label);
  };
  const env = async id => {
    const start = requests.length;
    config.environment.environmentId = id;
    await streams.config();
    await page.getByRole("heading", { name:"Fixture", exact:true }).waitFor();
    assert.equal(await panel.count(), 0);
    await page.locator('.nav-row[title="Fixture"]').click();
    await streams.config();
    assert.ok(!requests.slice(start).some(r => /^(?:workspace\.|review\.)/.test(r.tag)));
    await open();
  };
  const start = requests.length;
  const priorRoot = projects[0].workspaceRoot;
  const priorEnv = config.environment.environmentId;
  projects[0].workspaceRoot = root;
  config.environment.environmentId = "env-a";
  await page.setViewportSize({ width: 1200, height: 850 });
  await page.goto(origin + "/thread/thread");
  await button("파일").click();
  await page.getByText("ime.txt", { exact: true }).click();
  const editor = page.getByLabel("파일 내용");
  await editor.fill("편집 중인 줄");
  const initial = await list(open);
  const plain = await preview(() => initial.ok(repos), root, null);
  await preview(() => plain.fail("Not a Git repository"), api, "content-api-main");
  assert.deepEqual(await picker.locator("option").allTextContents(), ["api", "web"]);
  assert.equal(await picker.inputValue(), api);
  assert.deepEqual(await saved(), [], "a plain workspace default is not an explicit choice");
  await preview(() => picker.selectOption(web), web, "content-web-main");
  await button("파일").click();
  assert.equal(await editor.inputValue(), "편집 중인 줄");
  const empty = await list(open);
  await preview(() => empty.ok({ folders: [] }), root, "empty catalog");
  await restore(refresh, root, "root");
  assert.deepEqual(await picker.locator("option").allTextContents(), ["현재 작업 폴더", "api", "web"]);
  await preview(() => picker.selectOption(api), api, "content-api-main");
  assert.equal(await picker.inputValue(), api);
  assert.deepEqual(await saved(), [[["owner", "env-a", "p", "thread"], api]]);
  await button("파일").click();
  assert.equal(await editor.inputValue(), "편집 중인 줄");
  await editor.fill("");
  await restore(open, api, "content-api-main");
  await preview(() => panel.getByRole("button", { name: "브랜치 비교", exact: true }).click(),
    api, "branch-api", "branch-range");
  await preview(() => panel.getByRole("checkbox").click(), api, "without-spaces", "branch-range", true);
  await close();
  console.log("OK  Diff: list before reads, preview only, editor draft retained, branch and whitespace controls");

  await restore(open, api, "API after reopen");
  const late = await preview(() => picker.selectOption(web), web, null);
  await preview(() => picker.selectOption(api), api, "only current API");
  late.ok(body("obsolete web"));
  await streams.config();
  assert.equal((await panel.locator(".diff .addition").last().innerText()).trim(), "+only current API");
  const oldList = await list(refresh);
  await restore(refresh, api, "new catalog API");
  oldList.ok({ folders: [{ name: "stale", path: "/outside", state: "git" }] });
  await streams.config();
  assert.equal(await picker.inputValue(), api);
  assert.equal(await picker.locator("option").count(), 3);
  assert.equal(previews.some(r => r.cwd === "/outside"), false);
  await restore(() => page.locator('.nav-row[title="Other conversation"]').click(), root, "other root");
  await preview(() => picker.selectOption(web), web, "content-web-main");
  await restore(() => page.locator('.nav-row[title="Fixture"]').click(), api, "API on return");
  await restore(() => env("env-b"), root, "other environment");
  await restore(() => env("env-a"), api, "restored API");
  await page.reload();
  await restore(open, api, "after reload");
  shells.session = "another";
  await page.reload();
  await restore(open, root, "other session");
  shells.session = "owner";
  await page.reload();
  await restore(open, api, "original session");
  assert.equal(await page.evaluate(() => Object.keys(localStorage)
    .some(k => k.startsWith("t3/diff-repository/"))), false);
  console.log("OK  Diff: superseded catalogs and patches ignored, thread/environment/session boundaries, reload");

  const savedChoice = await saved();
  const failed = await list(refresh);
  await preview(() => failed.fail(), root, "fallback root");
  await panel.getByRole("status").filter({ hasText: "현재 작업 폴더" }).waitFor();
  assert.deepEqual(await saved(), savedChoice);
  await restore(refresh, api, "retry API");
  const task = "/tasks/t";
  const mapped = { taskFolder: { projectId: "p", projectPath: task,
    repositories: [{ repositoryPath: api, worktreePath: task + "/api" }] } };
  const prior = previews.length;
  thread.worktreePath = task;
  const [[mapping], folders] = await Promise.all([next("diff:workspace.taskFolder"), list(streams.shell)]);
  assert.deepEqual(mapping.payload, { worktreePath: task });
  folders.ok(repos);
  await streams.config();
  assert.equal(previews.length, prior);
  await preview(() => mapping.ok(mapped), task + "/api", "task API");
  assert.deepEqual(await picker.locator("option").allTextContents(), ["현재 작업 폴더", "api"]);
  assert.deepEqual(await saved(), savedChoice, "task cwd is not the stored source");
  const [[mapping2], list2] = await Promise.all([next("diff:workspace.taskFolder"), list(refresh)]);
  mapping2.ok({ taskFolder: { ...mapped.taskFolder, projectId: "different" } });
  await preview(() => list2.ok(repos), task, "mismatched task");
  assert.equal(await picker.count(), 0);
  assert.deepEqual(await saved(), savedChoice);
  delete thread.worktreePath;
  await restore(streams.shell, api, "back to project");
  console.log("OK  Diff: transient failure preserves choice, task mapping waits for both replies, wrong project ignored");

  await page.setViewportSize({ width: 390, height: 844 });
  await preview(() => picker.selectOption(web), web, "phone web");
  assert.equal(await panel.evaluate(p => p.scrollWidth <= p.clientWidth + 1), true);
  await restore(refresh, root, "web removed", { folders: [repos.folders[0]] });
  assert.equal(await picker.inputValue(), "");
  assert.deepEqual(await saved(), [[["owner", "env-a", "p", "other"], web]]);
  await restore(refresh, root, "one root", { folders: [] });
  assert.equal(await picker.count(), 0);
  await close();
  await page.setViewportSize({ width: 1200, height: 850 });
  const original = [...permissions];
  permissions.splice(0, permissions.length, "orchestration:read", "filesystem:read");
  await page.reload();
  await restore(open, root, "read only");
  await preview(() => picker.selectOption(api), api, "read-only API");
  await close();
  permissions.splice(0, permissions.length, "orchestration:read");
  const fence = requests.length;
  await page.reload();
  await page.getByLabel("대화 검색").waitFor();
  assert.equal(await button("변경").count(), 0);
  assert.deepEqual(requests.slice(fence).filter(r => /^(workspace\.|review\.)/.test(r.tag)), []);
  assert.deepEqual(requests.slice(start).filter(r => r.type !== "thread.visit" &&
    /^(git\.|vcs\.|projects\.write|orchestration\.dispatch|workspace\.add)/.test(r.tag)), []);
  permissions.splice(0, permissions.length, ...original);
  projects[0].workspaceRoot = priorRoot;
  config.environment.environmentId = priorEnv;
  console.log("OK  Diff: 390px, removed and sole checkout, read-only permission, no editor or Git writes");
}
