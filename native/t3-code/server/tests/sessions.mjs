import { mkdir, writeFile, appendFile, symlink, readFile } from "node:fs/promises";
import { join } from "node:path";
import { randomUUID } from "node:crypto";
import { zstdCompressSync } from "node:zlib";
import assert from "node:assert/strict";
export async function sessionsTest({ session, root, env, workspace, Effect, dispatch, stop }) {
  const pi = (env.PI_CODING_AGENT_DIR = join(root, "pi"));
  const codex = join(env.CODEX_HOME, "sessions", "2026", "03", "11");
  const claude = join(env.CLAUDE_CONFIG_DIR, "projects", "-fixture");
  const log = join(pi, "sessions", "test");
  for (const folder of [codex, claude, log]) await mkdir(folder, { recursive: true });
  const at = new Date().toISOString(),
    cwd = workspace;
  const jsonl = (list) => list.map((v) => JSON.stringify({ timestamp: at, ...v }) + "\n").join("");
  const sessionId = randomUUID();
  const claudePath = join(claude, sessionId + ".jsonl");
  const transcript = jsonl([
    { type: "user", sessionId, cwd, message: { content: "request" } },
    {
      type: "assistant",
      message: {
        model: "fixture",
        content: [
          { type: "thinking", text: "not imported" },
          { type: "text", text: "Response" },
        ],
      },
    },
    { type: "user", isSidechain: true, message: { content: "hidden" } },
    { type: "custom-title", customTitle: "Renamed" },
    { aiTitle: "ignored" },
  ]);
  await writeFile(claudePath, transcript);
  await symlink(claudePath, join(claude, "ignored.jsonl"));
  await writeFile(
    join(log, "chat.jsonl"),
    jsonl([
      { type: "session", id: "pi", cwd },
      { type: "message", id: "1", message: { role: "user", content: "Pi" } },
      {
        type: "message",
        id: "2",
        parentId: "1",
        message: { role: "assistant", content: "Discarded" },
      },
      {
        type: "message",
        id: "3",
        parentId: "1",
        message: { role: "assistant", content: "Active" },
      },
    ]),
  );
  const base = randomUUID(),
    archive = join(env.CODEX_HOME, "archived_sessions");
  const parent = jsonl([
    { type: "session_meta", payload: { cwd, id: base } },
    { type: "event_msg", payload: { type: "user_message", message: "첫 요청" } },
  ]);
  await mkdir(archive, { recursive: true });
  await writeFile(
    join(archive, "rollout-" + base + ".jsonl"),
    parent + jsonl([{ type: "event_msg", payload: { type: "user_message", message: "ignored" } }]),
  );
  await writeFile(
    join(codex, "rollout-recent.jsonl.zst"),
    zstdCompressSync(
      jsonl([
        {
          type: "session_meta",
          payload: {
            cwd,
            id: "imported-codex",
            history_base: { thread_id: base, end_byte_offset: Buffer.byteLength(parent) },
          },
        },
        { type: "turn_context", payload: { model: "fixture" } },
        {
          type: "response_item",
          payload: {
            type: "message",
            role: "user",
            content: [{ type: "input_text", text: "Question" }],
          },
        },
        { type: "event_msg", payload: { type: "user_message", message: "Question" } },
        {
          type: "response_item",
          payload: {
            type: "message",
            role: "assistant",
            content: [{ type: "output_text", text: "Correct" }],
          },
        },
      ]),
    ),
  );
  await writeFile(
    join(env.CODEX_HOME, "session_index.jsonl"),
    jsonl([{ id: "imported-codex", thread_name: "Recent thread" }]),
  );
  await session(function* ({ client, projectId, first, send, wait }) {
    const scan = yield* client["agentSessions.scan"]({});
    const candidate = scan.candidates.find((v) => v.path === workspace);
    assert.equal(candidate?.threadCount, 3, JSON.stringify(scan));
    assert.equal(candidate.projectId, projectId);
    assert.deepEqual(candidate.sources.sort(), ["claudeAgent", "codex", "pi"]);
    const action = (expectedWorkspaceRoot) =>
      client["agentSessions.import"]({ projectId, expectedWorkspaceRoot });
    assert.ok(yield* Effect.isFailure(action(root)));
    const installed = yield* action(workspace);
    assert.equal(installed.importedCount, 3, JSON.stringify(installed));
    const duplicate = yield* action(workspace);
    assert.equal(duplicate.importedCount, 0);
    const shell = yield* first("orchestration.subscribeShell");
    const get = (title) => shell.snapshot.threads.find((t) => t.title === title)?.id;
    for (const [title, expected] of [
      ["Pi", ["Pi", "Active"]],
      ["Renamed", ["request", "Response"]],
      ["Recent thread", ["첫 요청", "Question", "Correct"]],
    ]) {
      const threadId = get(title);
      assert.ok(threadId, title);
      const p = yield* client["orchestration.getThreadProjection"]({ threadId });
      assert.equal(p.thread.historyOrigin, "v1_import");
      assert.equal(p.runs.length, 0);
      assert.deepEqual(
        p.messages.map((m) => m.text),
        expected,
      );
      assert.equal(p.visibleTurnItems.length, expected.length);
    }
    yield* send(get("Recent thread"), dispatch("continue-import"));
    const after = yield* wait(get("Recent thread"), (p) => p.runs[0]?.completedAt);
    assert.equal(after.runs[0].status, "completed");
    assert.equal(after.providerThreads.length, 1);
    assert.equal(after.messages.at(-1).text, "안녕하세요 🌎");
  });
  await stop();
  assert.equal(await readFile(claudePath, "utf8"), transcript);
  await appendFile(claudePath, jsonl([{ type: "user", message: { content: "More" } }]));
  await session(function* ({ client, projectId, first }) {
    const update = yield* client["agentSessions.import"]({ projectId });
    assert.equal(update.importedCount, 1);
    const shell = yield* first("orchestration.subscribeShell");
    const found = shell.snapshot.threads.filter((t) => t.title === "Renamed");
    assert.equal(found.length, 1);
    const p = yield* client["orchestration.getThreadProjection"]({ threadId: found[0].id });
    assert.equal(p.messages.at(-1).text, "More");
  });
  await stop();
  console.log(
    "OK  Codex compressed and rewound history, Claude hidden metadata, Pi branch, deduplication and native resume",
  );
}
