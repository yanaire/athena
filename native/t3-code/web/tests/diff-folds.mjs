// Local response fixtures: no Git process, file access or live server.
import assert from "node:assert/strict";

const first = "src/a file.rs";
const second = "src/long-" + "segment-".repeat(12) + "note.txt";
const root = "/fixture", api = root + "/api";
const folders = { folders: [{ name:"api", path:api, state:"git" }] };
const fileDiff = (name, label) => [
  "diff --git a/" + name + " b/" + name, "index 87244b..512231 100644",
  "--- a/" + name, "+++ b/" + name, "@@ -1,2 +1,3 @@",
  " line in context\r", "-old", "+" + label, "+diff --git a/not-a-header b/not-a-header", "",
].join("\n");

function fixture(cwd, label, kind = "working-tree", headRef = null) {
  const files = [first, second].map(path =>
    ({ path, previousPath:null, changeType:"change", additions:2, deletions:1 }));
  const diff = fileDiff(first, label) + fileDiff(second, "<b>raw text</b>");
  return {cwd, sources:[{
    title:kind === "commit" ? "Commit" : "Uncommitted", kind, headRef, files, diff, truncated:false,
  }]};
}

export async function testDiffFolds({ page, origin, streams, config, next, requests, permissions, projects, shells }) {
  const panel = page.locator(".side-panel");
  const button = name => panel.getByRole("button", {name, exact:true});
  const files = panel.locator(".diff-file");
  const blocks = panel.locator("pre.diff");
  const fullText = async () => (await blocks.allTextContents()).join("");
  const read = async (tag, action) => {
    const [[r]] = await Promise.all([next("diff:" + tag), action()]);
    return r;
  };
  const request = async (action, input, ignoreWhitespace = false) => {
    const r = await read("review.getDiffPreview", action);
    assert.deepEqual(r.payload, {...input, ignoreWhitespace});
    return r;
  };
  const list = async action => {
    const r = await read("workspace.listFolders", action);
    assert.deepEqual(r.payload, {projectId:"p"});
    return () => r.ok(folders);
  };
  const edited = (cwd = root) => ({cwd, sourceKind:"working-tree"});
  const oldRoot = projects[0].workspaceRoot, oldEnv = config.environment.environmentId;
  const oldPermissions = [...permissions], oldSession = shells.session;
  projects[0].workspaceRoot = root;
  config.environment.environmentId = "fold-env";
  shells.session = "fold-session";
  permissions.splice(0, permissions.length, "orchestration:read", "filesystem:read");
  await page.setViewportSize({width:1200, height:850});
  // This test switches environments. Do not reload an earlier visit's
  // unscoped /thread/thread URL and accidentally request a different thread.
  await page.goto(origin + "/threads/fold-env/thread");
  await page.locator('.nav-row.selected[title="Fixture"]').waitFor();
  const working = fixture(root, "working");
  const open = () => page.getByRole("button", {name:"변경", exact:true}).click();
  (await request(await list(open), edited())).ok(working);
  const fold = button(first + " 접기"), expand = button(first + " 펼치기");
  await fold.waitFor();
  assert.equal(await files.count(), 2);
  assert.equal(await fullText(), working.sources[0].diff);
  assert.equal(await blocks.locator("b").count(), 0);
  assert.deepEqual(await panel.locator(".diff-added").allTextContents(), ["+2","+2"]);
  assert.deepEqual(await panel.locator(".diff-removed").allTextContents(), ["−1","−1"]);
  assert.equal(await fold.getAttribute("aria-expanded"), "true");
  const before = requests.length;
  await fold.press("Enter");
  await expand.waitFor();
  assert.equal(await expand.evaluate(el => el === document.activeElement), true);
  assert.equal(await expand.getAttribute("aria-expanded"), "false");
  assert.equal(await fullText(), fileDiff(second, "<b>raw text</b>"));
  await expand.press("Space");
  await fold.waitFor();
  assert.equal(await fullText(), working.sources[0].diff);
  await fold.click();
  await button("모두 접기").click();
  await button("모두 펼치기").waitFor();
  assert.equal(await blocks.count(), 0);
  await button("모두 펼치기").click();
  await button(second + " 접기").waitFor();
  assert.equal(await fullText(), working.sources[0].diff);
  await fold.click();
  await streams.config();
  await expand.waitFor();
  assert.deepEqual(requests.slice(before), [], "folds and unrelated config updates perform no requests");
  assert.equal(await page.evaluate(name => [sessionStorage,localStorage].some(store =>
    JSON.stringify(store).includes(name)), first), false);
  console.log("OK  Folds: exact CRLF and text, per-file keyboard and focus, collapse all, no requests or persisted filenames");

  const whitespace = () => panel.getByRole("checkbox").click();
  (await request(whitespace, edited(), true)).ok(working);
  await expand.waitFor();
  (await request(whitespace, edited())).ok(working);
  await expand.waitFor();
  await page.setViewportSize({width:390, height:844});
  const repo = panel.getByLabel("변경 사항 저장소");
  const apiWorking = fixture(api, "api");
  (await request(() => repo.selectOption(api), edited(api))).ok(apiWorking);
  await fold.waitFor();
  assert.equal(await fullText(), apiWorking.sources[0].diff);
  await fold.click();
  const sha = "1".repeat(40), nextSha = "2".repeat(40);
  const commits = await read("review.getBranchCommits", () => button("커밋").click());
  commits.ok({commits:[{sha,subject:"First change"},{sha:nextSha,subject:"Next change"}]});
  const choose = hash => panel.getByLabel("비교할 커밋").selectOption(hash);
  const one = fixture(api,"one","commit",sha), two = fixture(api,"two","commit",nextSha);
  (await request(() => choose(sha), {cwd:api,commitSha:sha})).ok(one);
  await fold.waitFor();
  const baseline = requests.length;
  await fold.click();
  await expand.waitFor();
  assert.equal(await panel.evaluate(el => el.scrollWidth <= el.clientWidth+1), true);
  assert.equal(await files.last().evaluate(el => el.scrollWidth <= el.clientWidth+1), true);
  await streams.config();
  assert.deepEqual(requests.slice(baseline), []);
  (await request(() => choose(nextSha), {cwd:api,commitSha:nextSha})).ok(two);
  await fold.waitFor();
  assert.equal(await fullText(), two.sources[0].diff);
  (await request(() => choose(sha), {cwd:api,commitSha:sha})).ok(one);
  await expand.waitFor();
  (await request(() => button("작업 폴더").click(), edited(api))).ok(apiWorking);
  await expand.waitFor();
  await page.setViewportSize({width:1200, height:850});
  const navigate = () => page.locator('.nav-row[title="Other conversation"]').click();
  (await request(await list(navigate), edited())).ok(working);
  await fold.waitFor();
  assert.equal(await fullText(), working.sources[0].diff);
  console.log("OK  Folds: retained while mounted by checkout and commit, no cross-thread hiding, phone fits long paths");

  const samples = [];
  for (const edit of [
    s => { s.files[1].path += ".mismatch"; },
    s => { s.files.pop(); },
    s => { s.diff = s.diff.replace("a/" + second, '"a/quoted\\tname"'); },
    s => { s.diff = fileDiff(first,"intact") + "diff --git a/" + second + " b/" + second + "\nBinary files differ\n"; },
    s => { s.truncated = true; s.diff = s.diff.slice(0,-24); },
  ]) {
    const changed = fixture(root,"unchanged first block");
    edit(changed.sources[0]);
    samples.push(changed);
  }
  await fold.click();
  let ignored = false;
  for (const modified of samples) {
    ignored = !ignored;
    (await request(whitespace,edited(),ignored)).ok(modified);
    await blocks.first().waitFor();
    assert.equal(await files.count(), 0);
    assert.equal(await blocks.count(), 1);
    assert.equal(await fullText(), modified.sources[0].diff);
  }
  await panel.getByRole("status").filter({hasText:"일부만 표시"}).waitFor();
  await button("패널 닫기").click();
  permissions.splice(0, permissions.length, ...oldPermissions);
  projects[0].workspaceRoot = oldRoot;
  config.environment.environmentId = oldEnv;
  shells.session = oldSession;
  console.log("OK  Folds: mixed binary, quoted path, mismatched and truncated previews keep every original character");
}
