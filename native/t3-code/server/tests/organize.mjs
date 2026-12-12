import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";

export async function test({ session, stop, Effect, launch }) {
  const thread = randomUUID();
  const search = "설계 🔎";
  try {
    await session(function* ({ client, projectId, send, wait, first }) {
      const cmd = (type, fields = {}) => send(thread, { type: "thread." + type, ...fields });
      const detail = () => client["orchestration.getThreadProjection"]({ threadId: thread });
      yield* client["orchestration.launchThread"](
        launch(projectId, thread, "organize local fixture"),
      );
      const done = yield* wait(thread, (p) => p.runs[0]?.status === "completed");
      const visitedAt = new Date(Date.now() + 300).toISOString();
      yield* cmd("visit", { visitedAt, opened: true, searchQuery: "  설계    🔎 " });
      yield* cmd("visit", {
        visitedAt: "2000-01-01T00:00:00Z",
        opened: true,
        searchQuery: "Second",
      });
      const seen = yield* detail();
      assert.equal(String(seen.thread.updatedAt), String(done.thread.updatedAt));
      assert.equal(seen.thread.opens.score, 1);
      assert.deepEqual(
        seen.thread.opens.picks.map((v) => v.query),
        ["second", search],
      );
      assert.ok(String(seen.thread.lastVisitedAt).includes(visitedAt.slice(0, 10)));
      yield* cmd("mark-unread");
      const unread = yield* detail();
      assert.notEqual(String(unread.thread.lastVisitedAt), String(seen.thread.lastVisitedAt));
      assert.equal(String(unread.thread.updatedAt), String(done.thread.updatedAt));
      const fails = function* (command) {
        const result = yield* Effect.exit(command);
        assert.equal(result._tag, "Failure");
      };
      yield* fails(cmd("snooze", { snoozedUntil: "2001-01-01T00:00:00Z" }));
      yield* fails(cmd("pin.reorder", { orderKey: "abc" }));
      yield* fails(cmd("settle", { expectedLatestRunId: "stale" }));
      yield* cmd("snooze", { snoozedUntil: new Date(Date.now() + 3600000).toISOString() });
      assert.ok((yield* detail()).thread.snoozedUntil);
      yield* cmd("pin", { orderKey: "a" });
      assert.equal((yield* detail()).thread.snoozedUntil, null);
      yield* cmd("pin.reorder", { orderKey: "b" });
      const beforeTags = yield* detail();
      yield* cmd("tag.set", { tag: "Review", tagged: true });
      yield* cmd("tag.set", { tag: "Review", tagged: true });
      const updated = yield* detail();
      assert.equal(updated.thread.pinOrderKey, "b");
      assert.deepEqual(updated.thread.tags, ["Review"]);
      assert.equal(String(updated.thread.updatedAt), String(beforeTags.thread.updatedAt));
      assert.equal(String(updated.updatedAt), String(beforeTags.updatedAt));
      yield* cmd("settle", { expectedLatestRunId: done.runs[0].id });
      const settled = yield* detail();
      assert.equal(settled.thread.settledOverride, "settled");
      assert.equal(settled.thread.pinnedAt, null);
      yield* cmd("unsettle", { reason: "user" });
      yield* cmd("auto-settle.set", { enabled: false });
      const { snapshot } = yield* first("orchestration.subscribeShell", {});
      const row = snapshot.threads.find((t) => t.id === thread);
      assert.ok(row.autoSettleDisabledAt);
      assert.equal(row.settledOverride, "active");
      yield* cmd("archive");
    });
    console.log(
      "OK  Read watermark, open history, tags, pin order, stale settlement and snooze constraints",
    );
  } finally {
    await stop();
  }
}
