#!/usr/bin/env node
// Offline gh peer for the Rust host. No subprocesses, no network.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

const args = process.argv.slice(2);
if (args[0] === "--version") {
  console.log("gh version 0.0.0");
  process.exit(0);
}
assert.equal(args[0], "api");
assert.equal(args[args.indexOf("--hostname") + 1], "github.com");
const method = args[args.indexOf("--method") + 1];
const path = args.at(-1);
const body = args.includes("--input") ? JSON.parse(readFileSync(0, "utf8")) : {};
if (args.includes("Accept: application/vnd.github.diff") && path === "repos/sample/test/pulls/7") {
  process.stdout.write(
    "diff --git a/src/test.rs b/src/test.rs\n--- a/src/test.rs\n+++ b/src/test.rs\n@@ -1 +1 @@\n-a\n+b\n" +
      'diff --git "a/경로 파일\\".md" "b/경로 파일\\".md"\n--- "a/경로 파일\\".md"\n+++ "b/경로 파일\\".md"\n@@ -1 +1 @@\n-처음\n+저장\n',
  );
  process.exit(0);
}
if (path === "repos/sample/test/pulls/7/files?per_page=30&page=2") {
  console.log(
    JSON.stringify([
      { filename: "docs/renamed.md", previous_filename: "docs/old.md", status: "renamed" },
      { filename: "large.bin", status: "modified", additions: 35, deletions: 14 },
    ]),
  );
  process.exit(0);
}
const reply = (value) => {
  console.log(JSON.stringify(value));
  process.exit(0);
};
const date = "2026-02-03T01:02:03Z";
const user = { id: 100, login: "fixture", name: "Fixture", avatarUrl: null };
const host = "https://github.com/sample/test";
const issue = {
  id: "I_42",
  number: 42,
  author: user,
  createdAt: date,
  updatedAt: date,
  closedAt: null,
  title: "한글 이슈",
  body: "More context",
  url: host + "/issues/42",
  state: "OPEN",
  labels: { nodes: [{ name: "help", color: "9f03be" }] },
  assignees: { nodes: [user] },
  viewerCanUpdate: true,
  viewerCanClose: true,
  comments: {
    totalCount: 1,
    nodes: [{ id: "IC_30", body: "질문", createdAt: date, author: user }],
  },
  timelineItems: {
    nodes: [
      {
        id: "T_1",
        __typename: "LabeledEvent",
        createdAt: date,
        actor: user,
        label: { name: "help" },
      },
    ],
  },
};
const pr = {
  id: "P_7",
  number: 7,
  title: "안녕하세요",
  author: user,
  url: host + "/pull/7",
  body: "Review me",
  createdAt: date,
  updatedAt: date,
  state: "OPEN",
  headRefName: "fix",
  baseRefName: "main",
  headRefOid: "a".repeat(40),
  baseRefOid: "b".repeat(40),
  mergeable: "MERGEABLE",
  additions: 4,
  deletions: 2,
  changedFiles: 1,
  repository: { nameWithOwner: "sample/test", visibility: "PUBLIC" },
  headRepository: { nameWithOwner: "sample/test" },
  labels: { nodes: [] },
  isDraft: false,
  viewerCanUpdate: true,
  maintainerCanModify: true,
};
const comment = { id: "C_2", body: "comment", author: user, createdAt: date };
Object.assign(pr, {
  comments: { nodes: [comment] },
  reviewRequests: { nodes: [{ requestedReviewer: user }] },
  commits: {
    nodes: [
      {
        commit: {
          id: "M_2",
          oid: pr.headRefOid,
          committedDate: date,
          messageHeadline: "fixture",
          statusCheckRollup: {
            state: "PENDING",
            contexts: { nodes: [{ name: "unit", status: "IN_PROGRESS" }] },
          },
        },
      },
    ],
  },
  files: {
    nodes: [{ path: "src/test.rs", additions: 4, deletions: 2, viewerViewedState: "VIEWED" }],
  },
  reviewThreads: {
    nodes: [
      {
        id: "T_1",
        line: 1,
        path: "src/test.rs",
        diffSide: "RIGHT",
        comments: { nodes: [comment] },
      },
    ],
  },
});
if (path.startsWith("repos/sample/test/actions/runs?head_sha=")) {
  reply({ workflow_runs: [{ id: 1, workflow_id: 8, head_sha: pr.headRefOid }] });
}
if (path.startsWith("repos/sample/test/actions/runs/1/jobs?")) {
  reply({
    jobs: [{ id: 3, run_id: 1, head_sha: pr.headRefOid, name: "test", conclusion: "failure" }],
  });
}
if (path === "repos/sample/test/actions/jobs/3/logs") {
  console.log("old output\\nfailure".replace("\\n", "\n"));
  process.exit(0);
}
if (path === "repos/sample/test/actions/jobs/3/rerun" && method === "POST") {
  reply({});
}
if (path.startsWith("repos/sample/test/pulls?state=open&head=")) {
  reply([]);
}
if (path === "repos/sample/test/pulls" && method === "POST") {
  assert.equal(body.head, "test-agent");
  assert.equal(body.base, "main");
  assert.equal(body.title, "Fixture PR");
  reply({ number: 8 });
}
if (path === "repos/sample/test/pulls/7") {
  reply({ head: { sha: pr.headRefOid }, base: { sha: pr.baseRefOid } });
}
if (path.startsWith("repos/sample/test/pulls/7/files?")) {
  reply([
    {
      filename: "src/test.rs",
      status: "modified",
      additions: 4,
      deletions: 2,
      patch: "@@ -1,1 +1,1 @@\n-a\n+b",
    },
  ]);
}
if (path.startsWith("repos/sample/test/compare/")) {
  reply({ merge_base_commit: { sha: pr.baseRefOid } });
}
if (path.startsWith("repos/sample/test/contents/src/test.rs?")) {
  reply({
    encoding: "base64",
    content: Buffer.from(path.includes(pr.headRefOid) ? "b" : "a").toString("base64"),
  });
}
if (path === "repos/sample/test/pulls/7/reviews" && method === "POST") {
  assert.equal(body.commit_id, pr.headRefOid);
  assert.equal(body.comments[0].side, "RIGHT");
  assert.equal(body.comments[0].line, 3);
  reply({ id: 200 });
}
if (path === "repos/sample/test/stacks?pull_request=7") {
  reply([]);
}
if (path === "user") {
  reply(user);
}
if (path === "repos/sample/test/labels?per_page=100") {
  reply(issue.labels.nodes);
}
if (path === "repos/sample/test/assignees?per_page=100") {
  reply([user]);
}
if (path === "repos/sample/test/issues/42/comments" && method === "POST") {
  if (body.body === "once") {
    writeFileSync(process.env.FIXTURE_LOG + ".issue", "posted", { flag: "wx" });
    reply({ id: 2 });
  }
  assert.deepEqual(body, { body: "offline" });
  reply({ id: 1 });
}
if (path === "repos/sample/test/issues" && method === "POST") {
  assert.equal(body.title, "New issue");
  reply({
    number: 43,
    title: body.title,
    html_url: host + "/issues/43",
    created_at: date,
    updated_at: date,
    state: "open",
  });
}
if (path === "graphql") {
  const { query, variables: v } = body;
  const op = query.match(/(?:query|mutation) (\w+)/)?.[1];
  if (query.includes("$owner:")) {
    assert.equal(v.owner, "sample");
    assert.equal(v.name, "test");
  }
  const repo = { viewerPermission: "WRITE", issue, pullRequest: pr };
  const result = (value) => reply({ data: { viewer: user, repository: repo, ...value } });
  switch (op) {
    case "IssueSearchWithStatus":
    case "IssueSearch":
      assert.match(v.q, /repo:sample\/test is:issue/);
      result({ search: { nodes: [issue], pageInfo: { hasNextPage: false } } });
      break;
    case "IssueDetailWithStatus":
    case "IssueDetail":
      assert.equal(v.number, 42);
      assert.match(query, /fragment Reactions/);
      result({});
      break;
    case "PullRequestList":
    case "PullRequestSearch":
      repo.pullRequests = { nodes: [pr] };
      result({ search: repo.pullRequests });
      break;
    case "ReviewerCandidates":
      repo.assignableUsers = { nodes: [user] };
      result({});
      break;
    case "RepositoryLabels":
    case "LabelCandidates":
      repo.labels = issue.labels;
      result({});
      break;
    case "PullRequestSummary":
    case "PullRequestCore":
    case "PullRequestActivity":
    case "PullRequestStats":
    case "PullRequestPreview":
    case "PullRequestFilesViewed":
    case "PullRequestFileStats":
    case "PullRequestNodeId":
    case "ReviewThreads":
    case "PullRequestActionState":
      assert.equal(v.number, 7);
      repo.mergeCommitAllowed = true;
      result({});
      break;
    case "PullRequestCommitStats":
      result({ nodes: [{ oid: pr.headRefOid, additions: 4, deletions: 2 }] });
      break;
    case "ReviewThreadComments":
      result({ node: { pullRequest: pr, comments: { nodes: [comment] } } });
      break;
    case "PullRequestSubject":
      assert.equal(v.subjectId, "T_1");
      result({ node: { id: "T_1", threadPullRequest: pr } });
      break;
    case "ResolveReviewThread":
      assert.equal(v.threadId, "T_1");
      result({});
      break;
    case "AddComment":
      assert.equal(v.subjectId, pr.id);
      result({});
      break;
    case "SetFileViewed":
      assert.equal(v.path, "src/test.rs");
      result({});
      break;
    case "ClosePullRequest":
      assert.equal(v.pullRequestId, pr.id);
      reply({ data: { closePullRequest: { pullRequest: { ...pr, state: "CLOSED" } } } });
      break;
    case "IssueTemplates":
      result({
        repository: {
          issueTemplates: [
            { name: "Bug", filename: "bug.md", body: "Steps", title: "Bug", about: "A bug" },
          ],
        },
      });
      break;
  }
  throw new Error("Unhandled offline operation " + op);
}
throw new Error("Unexpected offline route " + method + " " + path);
