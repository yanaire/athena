import assert from "node:assert/strict";

// Uses the actual Effect RPC decoders, including nested result types.
export function* testForge({ client, first, send, wait, projectId, thread, cli, Effect }) {
  const trackers = yield* client["issueTrackers.list"]({});
  assert.deepEqual(trackers.trackers.map((t) => t.tracker).sort(), ["jira", "linear"]);
  const result = yield* client["issues.list"]({ state: "open", projectId });
  assert.deepEqual(result.errors, []);
  assert.equal(result.entries[0].displayKey, "#42");
  const scope = { projectId, tracker: "github", host: "github.com", scope: "sample/test" };
  const ref = { ...scope, key: "42" };
  const entry = yield* client["issues.detail"](ref);
  assert.equal(entry.title, "한글 이슈");
  assert.equal(entry.events[0].detail, "help");
  assert.equal(entry.comments[0].body, "질문");
  assert.equal((yield* client["issues.templates"](scope)).templates[0].name, "Bug");
  assert.equal((yield* client["issues.candidates"](scope)).assignees[0].login, "fixture");
  yield* client["issues.comment"]({ ...ref, body: "offline" });
  assert.equal(
    (yield* client["issues.create"]({
      ...scope,
      title: "New issue",
      body: "",
      labels: [],
      assignees: [],
    })).key,
    "43",
  );
  const link = {
    ...ref,
    type: "thread.issue.link",
    title: entry.title,
    url: entry.url,
    displayKey: entry.displayKey,
    source: "manual",
  };
  yield* send(thread, link);
  yield* send(thread, link);
  assert.equal(
    (yield* wait(thread, (p) => p.thread.issues?.length === 1)).thread.issues[0].key,
    "42",
  );
  assert.equal((yield* client["issues.linkedThreads"](ref)).threads[0].id, thread);
  yield* send(thread, { ...ref, type: "thread.issue.unlink" });
  assert.equal((yield* client["issues.linkedThreads"](ref)).threads.length, 0);
  console.log("OK  Issues, templates, candidates, comments, create and thread links");
  const pr = { projectId, host: "github.com", repository: "sample/test", number: 7 };
  const invoke = (name, extra = {}) => client["pullRequests." + name]({ ...pr, ...extra });
  const { accountId } = yield* invoke("routing");
  assert.equal((yield* invoke("routingIdentity")).accountId, accountId);
  const prs = yield* client["pullRequests.list"]({ state: "open", projectId });
  assert.deepEqual(prs.errors, []);
  assert.equal(prs.entries[0].number, 7);
  const detail = yield* invoke("detail", { expectedAccountId: accountId });
  assert.equal(detail.title, "안녕하세요");
  assert.equal(detail.checks[0].status, "pending");
  const head = detail.headSha;
  assert.equal((yield* invoke("checks")).checks[0].name, "unit");
  assert.equal((yield* invoke("preview")).title, detail.title);
  assert.equal((yield* invoke("summary")).additions, 4);
  assert.equal((yield* invoke("changeBreakdown")).code.deletions, 2);
  assert.equal((yield* invoke("listStats", { refs: [pr] })).stats[0].deletions, 2);
  assert.equal((yield* invoke("filterOptions", { kind: "labels" })).labels[0].name, "help");
  assert.equal((yield* invoke("reviewerCandidates")).candidates[0].isRequested, true);
  assert.equal((yield* invoke("labelCandidates")).candidates[0].isApplied, false);
  assert.equal(yield* invoke("stack"), null);
  const activity = yield* invoke("activity");
  assert.equal(activity.reviewThreads[0].comments[0].body, "comment");
  assert.equal(activity.commits[0].additions, 4);
  assert.equal(
    (yield* invoke("threadComments", { threadId: "T_1", cursor: "next" })).comments.length,
    1,
  );
  const file = "src/test.rs";
  const files = yield* invoke("diffFileContents", {
    changeType: "change",
    oldPath: file,
    newPath: file,
  });
  assert.deepEqual(files, { oldContents: "a", newContents: "b" });
  assert.equal((yield* invoke("filesViewed")).files[0].state, "viewed");
  yield* invoke("setFilesViewed", { files: [{ path: file, viewed: false }] });
  yield* invoke("setThreadResolution", { threadId: "T_1", resolved: true });
  yield* invoke("comment", { body: "Local comment" });
  yield* invoke("submitReview", {
    expectedHeadSha: head,
    verdict: "comment",
    body: "Feedback",
    comments: [{ path: file, body: "Inline", position: { kind: "added", newLine: 3 } }],
  });
  const resultAction = yield* invoke("runAction", {
    action: "close",
    replyWithSummary: true,
    expectedHeadSha: head,
  });
  assert.equal(resultAction.state, "closed");
  const { projectId: _pid, ...key } = pr;
  yield* send(thread, {
    ...key,
    type: "thread.pull-request.link",
    source: "manual",
    url: detail.url,
  });
  yield* send(thread, {
    ...key,
    type: "thread.pull-request.watch",
    watching: true,
    until: "merged",
  });
  const updated = yield* wait(thread, (p) => p.thread.pullRequests?.[0]?.watch?.headSha === head);
  assert.equal(updated.thread.pullRequests[0].snapshot.title, detail.title);
  yield* send(thread, { ...key, type: "thread.pull-request.watch", watching: false });
  assert.equal((yield* invoke("linkedThreads")).threads[0].id, thread);
  yield* invoke("reportState", { reference: pr, state: "closed" });
  yield* invoke("invalidate", { reference: pr });
  assert.ok((yield* first("pullRequests.subscribeRefreshes", { scoped: true })).revision > 0);
  assert.ok((yield* first("pullRequests.subscribeLinkedThreadRefreshes")) > 0);
  yield* send(thread, { ...key, type: "thread.pull-request.unlink" });
  console.log("OK  Pull requests, diff, reviews, actions, refresh and watch");
  yield* client["server.updateSettings"]({
    patch: {
      reviewGuidesEnabled: true,
      reviewGuideModelSelection: { instanceId: "codex", model: "fixture" },
    },
  });
  assert.equal((yield* invoke("generateReviewGuide")).run._tag, "Running");
  let read;
  for (let attempt = 0; attempt < 14; attempt++) {
    read = yield* invoke("reviewGuide");
    if (read.run?._tag !== "Running") break;
  }
  assert.equal(read.run, null, JSON.stringify(read.run));
  assert.equal(read.guide.stops[0].title, "파일 확인");
  console.log("OK  Review guide through offline provider");
  yield* client["server.updateSettings"]({ patch: { workflowsEnabled: true } });
  const script = `
    const {workflow,step,issues,pullRequests,store}=T3;
    const gate=store.entry("gate",Schema.Boolean);
    workflow("triage",{version:1,payload:Schema.String},Effect.fn(function* (project){
      const item=yield* step("note",{},Effect.gen(function*(){
        const list=yield* issues.list({project});
        const issue=yield* issues.read({project,url:list[0].url});
        yield* issues.comment(issue,"once");
        if(Option.isNone(yield* gate.get)) throw new Error("retry after writing");
        const created=yield* issues.create({project,title:"New issue"});
        return {title:issue.title,key:created.key};
      }));
      const pr=yield* step("pull",{},Effect.gen(function*(){
        const entries=yield* pullRequests.list({project});
        return yield* pullRequests.read({project,url:entries[0].url});
      }));
      const waited=yield* pullRequests.wait("checks",pr,{until:"checks",timeout:"500 millis"});
      return {item, pr:pr.number, timedOut:Option.isNone(waited)};
    }));
  `;
  const definition = { name: "triage.ts", source: script };
  assert.deepEqual((yield* client["workflows.saveDefinition"](definition)).problems, []);
  const run = cli(
    "workflow",
    "start",
    "triage",
    "--key",
    "one",
    "--input",
    JSON.stringify(projectId),
  );
  const until = function* (status) {
    let doc;
    for (let i = 0; i < 50; i++) {
      doc = yield* client["workflows.get"](run);
      if (doc.run.status === status) return doc;
      yield* Effect.sleep("50 millis");
    }
    assert.fail(JSON.stringify(doc.run));
  };
  const paused = yield* until("paused");
  assert.match(paused.run.detail, /retry after writing/);
  cli("workflow", "store", "set", "gate", "true");
  yield* client["workflows.resume"](run);
  const done = yield* until("completed");
  assert.deepEqual(done.run.result, {
    item: { title: entry.title, key: "43" },
    pr: 7,
    timedOut: true,
  });
  assert.equal(done.references.length, 3);
  assert.equal(
    (yield* client["workflows.about"]({ subject: entry.url, issue: ref })).runs[0].runId,
    run.runId,
  );
  yield* client["workflows.deleteDefinition"]({ name: definition.name });
  yield* client["server.updateSettings"]({ patch: { workflowsEnabled: false } });
  console.log(
    "OK  Workflow issue and pull request calls, replay-safe comment, references and check timeout",
  );
}
