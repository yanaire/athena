import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
export async function test({ session, launch, dispatch, Effect, env, stop }) {
  const trace = () => readFileSync(env.FIXTURE_LOG, "utf8");
  const sample = () => trace().split("sample-run\n").length;
  const init = sample();
  const tid = randomUUID();
  try {
    await session(function* ({ client, wait, projectId, first, send }) {
      const change = (enabled) =>
        client["server.updateSettings"]({ patch: { promptSuggestionsEnabled: enabled } });
      const check = (id) => first("orchestration.subscribePromptSuggestion", { threadId: id });
      const expect = (id, run) =>
        first("orchestration.subscribePromptSuggestion", { threadId: id }, (v) => v?.runId === run);
      yield* change(false);
      yield* client["orchestration.launchThread"](launch(projectId, tid, "disabled-suggestions"));
      const before = yield* wait(tid, (v) => v.runs.at(-1)?.completedAt);
      assert.equal(before.runs[0].status, "completed");
      assert.equal(yield* check(tid), null);
      assert.equal(sample(), init);
      yield* change(true);
      yield* send(tid, dispatch("suggest-codex"));
      const result = yield* wait(tid, (v) => v.runs.length === 2 && v.runs[1].completedAt);
      assert.equal(result.runs[1].status, "completed");
      const suggested = yield* expect(tid, result.runs[1].id);
      assert.equal(suggested.text, "다음 단계도 진행해 줘");
      assert.equal(sample(), init + 1);
      yield* send(tid, { ...dispatch("held"), dispatchMode: { type: "defer_start" } });
      const queued = yield* wait(tid, (v) => v.runs[2]?.status === "queued");
      assert.equal(yield* check(tid), null);
      yield* send(tid, { type: "queued-run.cancel", runId: queued.runs[2].id });
      const cancelled = yield* wait(tid, (v) => v.runs[2]?.status === "cancelled");
      assert.equal(cancelled.runs[2].startedAt, null);
      assert.deepEqual(yield* check(tid), suggested);
      assert.equal(sample(), init + 1);
      const claude = randomUUID();
      yield* client["orchestration.launchThread"](
        launch(projectId, claude, "suggest-claude", "claudeAgent"),
      );
      const answer = yield* wait(claude, (v) => v.runs[0]?.completedAt);
      assert.equal(
        answer.runs[0].status,
        "completed",
        JSON.stringify(answer.turnItems.at(-1)?.failure),
      );
      const choice = yield* expect(claude, answer.runs[0].id);
      assert.equal(choice.text, "테스트도 실행해 줘");
      assert.ok(trace().includes("claude-suggest"));
      const projection = yield* client["orchestration.getThreadProjection"]({ threadId: claude });
      assert.ok(!JSON.stringify(projection).includes(choice.text));
      yield* change(false);
      assert.equal(yield* check(tid), null);
      assert.equal(yield* check(claude), null);
      yield* change(true);
      assert.equal(yield* check(tid), null);
      yield* change(false);
      console.log(
        "OK  Optional Codex and Claude prompt suggestions, late delivery, history isolation and revocation",
      );
    });
  } finally {
    await stop();
  }
}
