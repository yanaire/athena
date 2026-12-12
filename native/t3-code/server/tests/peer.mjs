// Two isolated Rust hosts driven by T3's real runtime and Effect codecs.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync, unlinkSync } from "node:fs";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { randomUUID } from "node:crypto";
import { join } from "node:path";

export async function peerTest({
  session,
  connect,
  launch,
  Effect,
  stop,
  root,
  env,
  workspace,
  binary,
  dispatch,
}) {
  const repo = join(root, "remote-site");
  const git = (cwd, ...args) =>
    execFileSync("git", ["-c", "core.hooksPath=/dev/null", ...args], {
      cwd,
      encoding: "utf8",
    }).trim();
  git(root, "clone", "--quiet", "--no-local", workspace, repo);
  const upstream = "https://github.com/test/example.git";
  git(repo, "remote", "add", "upstream", upstream);
  git(workspace, "remote", "add", "upstream", upstream);
  const child = spawn(binary, ["--base-dir", join(root, "remote"), repo], {
    env: { ...env, GIT_ALLOW_PROTOCOL: "file" },
    stdio: ["ignore", "pipe", "inherit"],
  });
  try {
    const remote = await connect(child, repo);
    const set = (client, enabled) =>
      client["server.updateSettings"]({ patch: { linkedEnvironmentsEnabled: enabled } });
    const credential = (access = "full-access") =>
      Effect.promise(async () => {
        const r = await fetch(remote.origin + "/api/auth/pairing-token", {
          method: "POST",
          headers: { "content-type": "application/json", cookie: remote.cookie },
          body: JSON.stringify({ access, purpose: "peer-link" }),
        });
        assert.equal(r.status, 200);
        return (await r.json()).credential;
      });
    const threadId = randomUUID();
    const access = "full-access";
    const delayed = randomUUID();
    let target, scope, project, remoteJob;
    await remote.run(function* ({ client, config, projectId, wait }) {
      yield* set(client, true);
      target = { environmentId: config.environment.environmentId };
      scope = { ...target, threadId };
      project = projectId;
      yield* client["orchestration.launchThread"](launch(projectId, threadId, "remote fixture"));
      yield* wait(threadId, (p) => p.runs[0]?.completedAt);
    });
    await session(function* ({ client, origin, config, first, wait, projectId }) {
      const url = remote.origin;
      const pairingCode = yield* credential();
      const link = (input) => client["peerLinks.link"]({ url, pairingCode, access, ...input });
      yield* set(client, false);
      assert.ok(yield* Effect.isFailure(link({})));
      yield* set(client, true);
      assert.ok(yield* Effect.isFailure(link({ url: origin })));
      assert.ok(
        yield* Effect.isFailure(link({ expectedEnvironmentId: config.environment.environmentId })),
      );
      const result = yield* link({
        url: origin,
        alternateUrls: [url],
        expectedEnvironmentId: target.environmentId,
      });
      assert.deepEqual(result.urls, [url]);
      assert.equal(result.access, access);
      assert.equal(result.environmentId, target.environmentId);
      assert.equal((yield* client["peerLinks.list"]({})).links[0].status, "reachable");
      const names = yield* client["peerLinks.names"]({});
      assert.equal(names.links[0].environmentId, target.environmentId);
      assert.deepEqual(Object.keys(names.links[0]).sort(), ["environmentId", "label"]);
      const snapshot = yield* first("peerLinks.subscribeThread", scope);
      assert.equal(snapshot.kind, "snapshot");
      const last = snapshot.projection.turnItems.at(-1);
      const { item } = yield* client["peerLinks.threadItem"]({ ...scope, itemId: last.id });
      assert.equal(item.id, last.id);
      assert.ok(
        yield* Effect.isFailure(
          client["peerLinks.threadHistoryPage"]({ ...scope, cursor: "stale" }),
        ),
      );
      const grant = yield* client["peerLinks.pairClient"](target);
      assert.equal(grant.type, "credential");
      const login = yield* Effect.promise(() =>
        fetch(url + "/api/auth/browser-session", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ credential: grant.credential }),
        }),
      );
      assert.equal(login.status, 200);
      const another = yield* client["peerLinks.pairLink"]({ ...target, access: "read-only" });
      assert.equal(another.type, "credential");
      assert.notEqual(another.credential, grant.credential);
      const agent = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, agent, "mcp-forward"));
      const finished = yield* wait(agent, (p) => p.runs[0]?.completedAt);
      assert.equal(
        finished.runs[0].status,
        "completed",
        JSON.stringify(finished.turnItems.filter((v) => v.type === "error")).slice(-540),
      );
      assert.deepEqual(
        finished.subagents.slice(0, 2).map((t) => t.status),
        ["completed", "cancelled"],
      );
      assert.equal(finished.subagents[0].remoteChild.stoppedThere, true);
      assert.equal(finished.subagents[0].result, "안녕하세요 🌎");
      const joined = yield* wait(
        agent,
        (p) => p.runs[1]?.completedAt && p.subagents.every((row) => row.remoteChild?.stoppedThere),
      );
      assert.equal(joined.subagents.length, 3);
      assert.equal(joined.runs[1].status, "completed");
      const replies = joined.messages.filter(
        (m) => m.linkedSender?.threadId === joined.subagents[0].remoteChild.threadId,
      );
      assert.equal(replies.length, 1);
      assert.ok(replies[0].text.includes("안녕하세요 🌎"));
      yield* Effect.promise(() =>
        remote.run(function* ({ snapshot, wait }) {
          const remoteTask = snapshot.threads.find((v) => v.title === "Remote task");
          assert.equal(remoteTask.delegatedFrom.threadId, agent);
          assert.equal(remoteTask.delegatedFrom.environmentId, config.environment.environmentId);
          const cancelled = yield* wait(
            finished.subagents[1].remoteChild.threadId,
            (p) => p.runs[0]?.completedAt,
          );
          assert.equal(cancelled.runs[0].status, "interrupted");
          const child = snapshot.threads.find((v) => v.title === "Forwarded 👋");
          assert.ok(child);
          assert.equal(child.linkOrigin.access, "full-access");
          const p = yield* wait(child.id, () => true);
          const sender = p.messages[0].linkedSender;
          assert.equal(sender.threadId, agent);
          assert.equal(sender.environmentId, config.environment.environmentId);
          assert.equal(sender.title, "mcp-forward");
        }),
      );
      const card = randomUUID();
      yield* client["orchestration.launchThread"]({
        ...launch(projectId, card, "mcp-link-card"),
        runtimeMode: "full-access",
      });
      const w = yield* wait(card, (p) => p.runs[0]?.completedAt);
      assert.equal(w.runs[0].status, "completed");
      const items = w.turnItems.filter((v) => v.type === "link_request");
      assert.equal(items.length, 1);
      const decline = { threadId: card, turnItemId: items[0].id, answer: { type: "decline" } };
      yield* client["peerLinks.answerRequest"](decline);
      assert.ok(yield* Effect.isFailure(client["peerLinks.answerRequest"](decline)));
      const closed = yield* wait(card, (p) => p.runs[1]?.completedAt);
      assert.equal(closed.runs[1].status, "completed");
      assert.equal(closed.turnItems.find((v) => v.id === items[0].id).linkStatus, "declined");
      yield* client["orchestration.launchThread"](launch(projectId, delayed, "mcp-remote-restart"));
      const awaiting = yield* wait(
        delayed,
        (p) => p.runs[0]?.completedAt && p.subagents[0]?.status === "waiting",
      );
      remoteJob = awaiting.subagents[0].remoteChild.threadId;
      console.log("OK  Remote delegation, idempotent follow-up, parent wake and cancellation");
      console.log(
        "OK  Cross-host launch, scoped retry, mode ceiling, sender, wait and permission card",
      );
      console.log(
        "OK  Peer registration, address identity, two-host history, items and client pairing",
      );
    });
    await stop();
    await remote.run(function* ({ wait, send }) {
      const p = yield* wait(remoteJob, (p) =>
        p.runtimeRequests.some((r) => r.status === "pending"),
      );
      yield* send(remoteJob, {
        type: "runtime-request.respond",
        requestId: p.runtimeRequests[0].id,
        decision: "accept",
      });
      yield* wait(remoteJob, (p) => p.runs[0].completedAt);
    });
    unlinkSync(join(repo, "approved.txt"));
    await session(function* ({ client, first, wait, send, projectId }) {
      const resumed = yield* wait(delayed, (p) => p.runs[1]?.completedAt);
      assert.equal(resumed.runs.length, 2);
      assert.equal(resumed.subagents[0].status, "completed");
      assert.equal(
        resumed.messages.filter((m) => m.linkedSender?.threadId === remoteJob).length,
        1,
      );
      console.log("OK  Remote response while offline wakes the parent once after restart");
      assert.equal(
        (yield* first("peerLinks.subscribeThread", scope)).projection.thread.projectId,
        project,
      );
      const relink = yield* client["peerLinks.link"]({
        url: remote.origin,
        access: "approval-required",
        pairingCode: yield* credential("approval-required"),
      });
      assert.equal(relink.access, "approval-required");
      assert.equal((yield* client["peerLinks.pairClient"](target)).reason, "link_access");
      const here = randomUUID();
      yield* client["orchestration.launchThread"](launch(projectId, here, "mcp-handoff"));
      const done = yield* wait(here, (p) => p.runs[0]?.completedAt);
      assert.equal(done.runs[0].status, "completed");
      const proposal = done.turnItems.find((v) => v.type === "handoff_request");
      assert.equal(proposal.handoffStatus, "pending");
      const options = yield* client["threadHandoff.options"]({ threadId: here });
      assert.equal(options.options[0].projectId, project);
      const added = join(workspace, "temp-move.txt");
      writeFileSync(added, "staged fixture");
      git(workspace, "add", "--", "temp-move.txt");
      writeFileSync(added, "working fixture");
      try {
        const move = { ...target, threadId: here, turnItemId: proposal.id };
        const landed = yield* client["threadHandoff.start"](move);
        assert.equal(landed.state, "departed", landed.lastError);
        assert.match(landed.threadId, /^thread:import:[a-f0-9]{32}$/);
        assert.ok(yield* Effect.isFailure(send(here, dispatch("cannot send"))));
        assert.ok(yield* Effect.isFailure(client["threadHandoff.start"](move)));
        const result = yield* wait(here, (p) => p.thread.handoff?.state === "departed");
        assert.equal(result.turnItems.find((v) => v.id === proposal.id).handoffStatus, "accepted");
        yield* Effect.promise(() =>
          remote.run(function* ({ client, wait }) {
            const p = yield* wait(landed.threadId, (p) => p.runs[0]?.completedAt);
            assert.equal(p.runs.length, 1);
            assert.equal(p.runs[0].status, "completed");
            assert.equal(p.messages[0].text, "mcp-handoff");
            assert.ok(p.messages.some((m) => m.text === "Finish after moving."));
            assert.equal(p.thread.linkOrigin.access, "approval-required");
            const path = p.thread.worktreePath;
            assert.notEqual(path, repo);
            assert.equal(readFileSync(join(path, "temp-move.txt"), "utf8"), "working fixture");
            assert.equal(git(path, "show", ":temp-move.txt"), "staged fixture");
            assert.equal(git(repo, "status", "--porcelain"), "");
            yield* client["threadHandoff.adopt"]({ threadId: landed.threadId });
            yield* wait(landed.threadId, (p) => p.thread.linkOrigin?.adopted);
          }),
        );
        assert.equal(git(workspace, "show", ":temp-move.txt"), "staged fixture");
        assert.equal(readFileSync(added, "utf8"), "working fixture");
        console.log(
          "OK  Two-repository handoff, staged and unstaged work, continuation, read-only origin and adoption",
        );
      } finally {
        git(workspace, "restore", "--staged", "temp-move.txt");
        unlinkSync(added);
      }
      assert.deepEqual(yield* client["peerLinks.unlink"](target), {
        removed: true,
        endedThere: true,
      });
      assert.equal((yield* client["peerLinks.list"]({})).links.length, 0);
      assert.ok(yield* Effect.isFailure(first("peerLinks.subscribeThread", scope)));
      yield* set(client, false);
      console.log("OK  Encrypted link restart, re-pair, access narrowing and remote revoke");
    });
    await stop();
  } finally {
    git(workspace, "remote", "remove", "upstream");
    if (child.exitCode === null && child.signalCode === null) {
      const exited = once(child, "exit");
      child.kill("SIGINT");
      await exited;
    }
  }
}
