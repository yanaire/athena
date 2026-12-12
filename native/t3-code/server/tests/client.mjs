// Run with Node from the native/t3-code directory after building the Rust binary and preparing
// the fork. This test intentionally imports the real Effect client used by T3.
import { testForge } from "./forge-client.mjs";
import { createRequire } from "node:module";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import {
  chmod,
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rm,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve, delimiter } from "node:path";
import { pathToFileURL } from "node:url";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";

const source = resolve(process.env.T3_SOURCE || "../..");
const runtime = join(source, "packages/client-runtime");
const require = createRequire(join(runtime, "package.json"));
const moduleFromFork = (key) => import(pathToFileURL(require.resolve("effect/" + key)));
const [Effect, Layer, Stream, Socket, RpcClient, Serialization] = await Promise.all(
  ["Effect", "Layer", "Stream", "socket/Socket", "rpc/RpcClient", "rpc/RpcSerialization"].map(
    moduleFromFork,
  ),
);
const { makeWsRpcProtocolClient } = await import(
  pathToFileURL(join(runtime, "src/rpc/protocol.ts"))
);
const root = await realpath(await mkdtemp(join(tmpdir(), "t3code-contract-")));
const workspace = join(root, "project");
const log = join(root, "provider.log");
const binary = resolve(process.env.T3_SERVER_BINARY || "target/debug/t3-server");
const git = (...args) =>
  execFileSync(
    "git",
    [
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "-c",
      "core.hooksPath=/dev/null",
      "-c",
      "commit.gpgSign=false",
      ...args,
    ],
    { cwd: workspace, encoding: "utf8" },
  ).trim();
let env = {
  ...process.env,
  PATH: root + delimiter + process.env.PATH,
  HOME: root,
  SHELL: "/bin/sh",
  FIXTURE_LOG: log,
};
for (const name of Object.keys(env)) {
  if (name.startsWith("T3CODE_") || name === "T3_TEST_RELAY") delete env[name];
}
let proc;

async function stop(signal = "SIGINT") {
  if (!proc || proc.exitCode !== null || proc.signalCode !== null) return;
  const exited = once(proc, "exit");
  proc.kill(signal);
  const [code] = await exited;
  if (signal === "SIGINT") assert.equal(code, 0);
}

async function session(callback, timeout) {
  proc = spawn(binary, ["--base-dir", join(root, "state"), workspace], {
    env,
    stdio: ["ignore", "pipe", "inherit"],
  });
  const { run } = await connect(proc);
  return run(callback, timeout);
}

async function connect(child, expectedWorkspace = workspace) {
  const reader = createInterface({ input: child.stdout });
  const line = await reader[Symbol.asyncIterator]().next();
  assert.ok(line.value?.startsWith("pairingUrl:"), "Rust host failed to start");
  const { origin, hash } = new URL(line.value.slice("pairingUrl:".length).trim());
  const credential = new URLSearchParams(hash.slice(1)).get("token");
  const login = await fetch(origin + "/api/auth/browser-session", {
    method: "POST",
    headers: { "content-type": "application/json", origin },
    body: JSON.stringify({ credential }),
  });
  assert.equal(login.status, 200);
  const cookie = login.headers.get("set-cookie").split(";")[0];
  return {
    origin,
    cookie,
    run: (callback, timeout) => runClient(origin, cookie, callback, expectedWorkspace, timeout),
  };
}

async function runClient(origin, cookie, callback, expectedWorkspace, timeout = "25 seconds") {
  const { ticket } = await (
    await fetch(origin + "/api/auth/websocket-ticket/rpc", { method: "POST", headers: { cookie } })
  ).json();
  const url = origin.replace("http", "ws") + "/ws?orchestrationProtocol=2&wsTicket=" + ticket;
  const transport = RpcClient.layerProtocolSocket().pipe(
    Layer.provide(Serialization.layerJson),
    Layer.provide(
      Socket.layerWebSocket(url).pipe(Layer.provide(Socket.layerWebSocketConstructorGlobal)),
    ),
  );
  const program = Effect.gen(function* () {
    const client = yield* makeWsRpcProtocolClient;
    const first = (method, input = {}, predicate = () => true) =>
      Stream.runHead(Stream.filter(client[method](input), predicate)).pipe(
        Effect.map((option) => option.value),
      );
    const { config } = yield* first("subscribeServerConfig");
    assert.equal(config.cwd, expectedWorkspace);
    assert.equal(config.settings.defaultRuntimeMode, "approval-required");
    const { snapshot } = yield* first("orchestration.subscribeShell", {
      compactShell: true,
      compactIds: true,
      acceptShellDeltas: true,
    });
    const projectId = snapshot.projects[0].id;
    const wait = (threadId, condition) =>
      first(
        "orchestration.subscribeThread",
        { threadId },
        (item) => item.kind === "snapshot" && condition(item.projection),
      ).pipe(Effect.map((item) => item.projection));
    const send = (threadId, fields) =>
      client["orchestration.dispatchCommand"]({ threadId, commandId: randomUUID(), ...fields });
    yield* callback({ client, first, wait, send, projectId, config, snapshot, origin, cookie });
  });
  await Effect.runPromise(
    program.pipe(Effect.provide(transport), Effect.scoped, Effect.timeout(timeout)),
  );
}

const launch = (projectId, threadId, text, instanceId = "codex") => ({
  commandId: randomUUID(),
  threadId,
  projectId,
  creationSource: "web",
  title: text,
  modelSelection: { instanceId, model: "fixture" },
  runtimeMode: "approval-required",
  interactionMode: "default",
  workspaceStrategy: { type: "root" },
  initialMessage: { text, messageId: randomUUID(), attachments: [] },
});
const pending = (p) => p.runtimeRequests.some((r) => r.status === "pending");
const dispatch = (text) => ({
  type: "message.dispatch",
  createdBy: "user",
  creationSource: "web",
  messageId: randomUUID(),
  text,
  attachments: [],
  dispatchMode: { type: "start_immediately" },
});
const thread = randomUUID();

try {
  await mkdir(workspace);
  env.CODEX_HOME = join(root, ".codex");
  env.CLAUDE_CONFIG_DIR = join(root, ".claude");
  env.FIXTURE_KEY = "env-value";
  await mkdir(join(env.CODEX_HOME, "skills", "fixture-skill"), { recursive: true });
  await writeFile(
    join(env.CODEX_HOME, "skills", "fixture-skill", "SKILL.md"),
    "---\nname: fixture-skill\ndescription: Local only\n---\nNot model context",
  );
  await writeFile(
    join(env.CODEX_HOME, "config.toml"),
    '[mcp_servers.discovery]\ncommand="skipped"\nenv={API_KEY="secret-to-ignore"}\n',
  );
  await copyFile(new URL("forge-peer.mjs", import.meta.url), join(root, "gh"));
  await chmod(join(root, "gh"), 0o700);
  await copyFile(new URL("agent-tools.mjs", import.meta.url), join(root, "agent-tools.mjs"));
  for (const name of ["codex", "claude"]) {
    await copyFile(new URL("provider.mjs", import.meta.url), join(root, name));
    await chmod(join(root, name), 0o700);
  }
  await writeFile(join(root, "package.json"), '{"type":"module"}');
  await writeFile(join(workspace, "readme.md"), "한글\n");
  git("init", "-b", "main");
  git("add", ".");
  git("commit", "-m", "initial");
  const original = git("rev-parse", "HEAD");
  const index = git("write-tree");
  await session(function* ({ client, first, wait, send, projectId }) {
    const resources = yield* client["server.getHostResources"]({});
    assert.ok(resources.totalMemoryBytes > 0);
    const monitor = yield* first("subscribeResourceTelemetry");
    assert.equal(monitor.health.native.status, "healthy");
    const processes = yield* client["server.getProcessDiagnostics"]({});
    assert.ok(processes.processes.some((p) => p.pid === processes.serverPid));
    for (const method of [
      "server.getResourceTelemetryHistory",
      "server.getProcessResourceHistory",
    ]) {
      const history = yield* client[method]({ windowMs: 60000, bucketMs: 5000 });
      assert.ok(history.buckets.length > 0);
    }
    assert.ok((yield* first("server.getDatabaseStorage")).databaseBytes > 0);
    assert.equal(yield* first("server.getStorageCleanupReport"), null);
    const report = yield* client["server.runStorageCleanup"]({});
    assert.equal(report.trigger, "manual");
    assert.deepEqual(yield* first("server.getStorageCleanupReport"), report);
    assert.ok((yield* client["server.getTraceDiagnostics"]({})).recordCount > 0);
    const usage = yield* client["server.getUsageSummary"]({
      sinceDay: "2026-01-01",
      untilDay: "2026-01-02",
      timeZone: "UTC",
    });
    assert.equal(usage.contractVersion, 6);
    const binding = { key: "mod+shift+0", command: "sidebar.toggle", when: "!terminalFocus" };
    const bound = yield* client["server.upsertKeybinding"](binding);
    assert.equal(bound.keybindings.at(-1).shortcut.key, "0");
    yield* client["server.removeKeybinding"](binding);
    assert.equal(
      (yield* client["workspace.scanFolders"]({ workspaceRoot: workspace })).isGitRepository,
      true,
    );
    console.log("OK  Diagnostics, workspace discovery and shortcut overrides");
    const taskInput = {
      projectId,
      title: "Local timer",
      prompt: "Test",
      enabled: false,
      schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
      interactionMode: "default",
      runtimeMode: "approval-required",
      workspaceStrategy: { type: "root" },
      modelSelection: { instanceId: "codex", model: "fixture" },
    };
    const { task } = yield* client["scheduledTasks.upsert"](taskInput);
    assert.equal((yield* first("scheduledTasks.subscribe")).tasks[0].id, task.id);
    const { task: hook } = yield* client["scheduledTasks.upsert"]({
      ...taskInput,
      id: task.id,
      schedule: { type: "webhook", signature: null, filters: [{ path: "body.id", op: "exists" }] },
    });
    assert.ok(hook.webhook.path.startsWith("/api/hooks/"));
    assert.deepEqual(
      (yield* client["scheduledTasks.listWebhookDeliveries"]({
        id: task.id,
        acceptAnyOutcome: true,
      })).deliveries,
      [],
    );
    yield* client["scheduledTasks.delete"]({ id: task.id });
    const file = {
      name: "local.ts",
      source:
        'T3.workflow("local", {version:1,payload:Schema.String},Effect.fn(function* (p){return p;}));',
    };
    const written = yield* client["workflows.saveDefinition"](file);
    assert.deepEqual(written.problems, []);
    assert.equal((yield* client["workflows.getDefinition"]({})).files[0].name, file.name);
    assert.equal((yield* first("workflows.subscribe")).workflows[0].name, "local");
    assert.equal((yield* first("workflows.counts")).total, 0);
    yield* client["workflows.deleteDefinition"]({ name: file.name });
    console.log("OK  Scheduled tasks, webhooks and workflow definitions");
    const discovery = yield* client["tools.agentMcpServers"]({});
    const imported = discovery.servers.find((v) => v.name === "discovery");
    assert.deepEqual(imported.valuesToEnter, ["API_KEY"]);
    assert.ok(!JSON.stringify(discovery).includes("secret-to-ignore"));
    const backend = {
      enabled: true,
      transport: {
        type: "stdio",
        command: "inert",
        args: ["${FIXTURE_KEY}"],
        env: [{ name: "API_KEY", value: "keep-private-123", sensitive: true }],
      },
    };
    yield* client["server.updateSettings"]({
      patch: { mcpServers: { first: backend }, disabledSkills: ["fixture-skill"] },
    });
    const remoteConfig = yield* client["server.getSettings"]({});
    assert.ok(!JSON.stringify(remoteConfig).includes("keep-private-123"));
    const variable = remoteConfig.mcpServers.first.transport.env[0];
    assert.equal(variable.valueRedacted, true);
    assert.equal(variable.value, "");
    const renamed = {
      ...backend,
      transport: {
        ...backend.transport,
        env: [{ ...variable, name: "AUTH", storedAs: { server: "first", variable: "API_KEY" } }],
      },
    };
    yield* client["server.updateSettings"]({
      patch: { mcpServers: { first: null, fixture: renamed } },
    });
    const configured = yield* client["tools.list"]({ projectId });
    assert.equal(configured.mcpServers.length, 1);
    assert.equal(configured.mcpServers[0].name, "fixture");
    assert.equal(configured.skills.find((v) => v.name === "fixture-skill").enabled, false);
    const input = launch(projectId, thread, "approval");
    const result = yield* client["orchestration.launchThread"](input);
    assert.equal(result.threadId, thread);
    const duplicate = yield* client["orchestration.launchThread"](input);
    assert.equal(duplicate.sequence, result.sequence);
    const waiting = yield* wait(thread, pending);
    const requestId = waiting.runtimeRequests[0].id;
    yield* send(thread, { type: "runtime-request.respond", requestId, decision: "accept" });
    const done = yield* wait(thread, (p) => p.runs[0].completedAt !== null);
    assert.equal(done.runs[0].status, "completed", JSON.stringify(done.turnItems.at(-1)));
    const uploaded = yield* client["provider.uploadFeedback"]({
      threadId: thread,
      reason: "Offline only",
    });
    assert.equal(uploaded.feedbackId, "mock-feedback");
    assert.equal(done.messages.at(-1).text, "안녕하세요 🌎");
    assert.equal(done.messages.at(-1).streaming, false);
    yield* send(thread, {
      type: "thread.tool-overrides.set",
      toolOverrides: { mcpServers: { fixture: false }, skills: { "fixture-skill": true } },
    });
    const switches = yield* client["tools.list"]({ threadId: thread });
    assert.equal(switches.mcpServers[0].enabled, false);
    assert.equal(switches.mcpServers[0].settingsEnabled, true);
    assert.equal(switches.skills.find((v) => v.name === "fixture-skill").enabled, true);
    console.log("OK  Tool inventory, skill switches and encrypted credentials after MCP rename");
    git("remote", "add", "origin", "https://github.com/sample/test.git");
    try {
      const cli = (...args) =>
        JSON.parse(
          execFileSync(
            resolve(binary, "../t3"),
            ["--base-dir", join(root, "state"), "--json", ...args],
            { env, encoding: "utf8" },
          ),
        );
      yield* testForge({ client, first, wait, send, projectId, thread, cli, Effect });
    } finally {
      git("remote", "remove", "origin");
    }
    assert.equal(
      done.checkpoints.find((cp) => cp.appRunOrdinal === 1).files[0].path,
      "approved.txt",
    );
    const delta = yield* client["orchestration.getTurnDiff"]({
      threadId: thread,
      fromTurnCount: 0,
      toTurnCount: 1,
    });
    assert.match(delta.diff, /승인/);
    assert.equal(git("rev-parse", "HEAD"), original);
    assert.equal(git("write-tree"), index);
    const refs = yield* client["vcs.listRefs"]({ cwd: workspace });
    assert.equal(refs.refs[0].name, "main");
    const preview = yield* client["review.getDiffPreview"]({ cwd: workspace });
    assert.match(preview.sources[0].diff, /approved.txt/);
    const files = yield* client["projects.searchContents"]({
      cwd: workspace,
      query: "승인",
      limit: 10,
      caseSensitive: true,
      wholeWord: false,
      useRegex: false,
    });
    assert.equal(files.matches[0].path, "approved.txt");
    const related = yield* client["orchestration.getThreadFamily"]({ threadId: thread });
    assert.equal(related.threads[0].id, thread);
    const hits = yield* client["orchestration.searchThreads"]({ query: "안녕", limit: 5 });
    assert.equal(hits.matches[0].threadId, thread);
    const found = yield* client["orchestration.searchThread"]({ threadId: thread, query: "안녕" });
    assert.equal(found.match.entryId, done.messages.at(-1).id);
    const item = yield* client["orchestration.getTurnItem"]({
      threadId: thread,
      itemId: done.turnItems[0].id,
    });
    assert.equal(item.item.id, done.turnItems[0].id);
    const terminal = { threadId: thread, terminalId: "term-1" };
    const opened = yield* client["terminal.open"]({
      ...terminal,
      cwd: workspace,
      cols: 84,
      rows: 22,
    });
    assert.ok(opened.pid > 0);
    yield* client["terminal.resize"]({ ...terminal, cols: 90, rows: 30 });
    const bad = yield* Effect.flip(
      client["terminal.write"]({ ...terminal, data: "X", expectedPid: opened.pid + 1 }),
    );
    assert.equal(bad._tag, "TerminalProcessChangedError");
    yield* client["terminal.write"]({
      ...terminal,
      expectedPid: opened.pid,
      data: "stty size; printf '\\355\\225\\234\\352\\270\\200\\n'\r",
    });
    yield* first("terminal.observe", terminal, (item) =>
      (item.snapshot?.history ?? item.data ?? "").includes("한글"),
    );
    const reattach = yield* first("terminal.attach", { ...terminal, cwd: workspace, resume: true });
    assert.match(reattach.snapshot.history, /30 90/);
    assert.equal(reattach.snapshot.pid, opened.pid);
    yield* client["terminal.clear"](terminal);
    const cleared = yield* first("terminal.observe", terminal);
    assert.ok(!cleared.snapshot.history.includes("한글"));
    yield* client["terminal.write"]({ ...terminal, data: "exit 7\r" });
    const exited = yield* first("subscribeTerminalMetadata", {}, (ev) =>
      ev.terminals?.some((t) => t.status === "exited"),
    );
    assert.equal(exited.terminals[0].exitCode, 7);
    yield* client["terminal.close"](terminal);
    assert.equal((yield* first("subscribeTerminalMetadata")).terminals.length, 0);
    console.log("OK  Native PTY, UTF-8, resize, stale process, reconnect and exit");
    const claude = randomUUID();
    yield* client["orchestration.launchThread"](
      launch(projectId, claude, "decline", "claudeAgent"),
    );
    const second = yield* wait(claude, pending);
    yield* send(claude, {
      type: "runtime-request.respond",
      requestId: second.runtimeRequests[0].id,
      decision: "decline",
    });
    const reply = yield* wait(claude, (p) => p.runs[0].completedAt !== null);
    assert.equal(reply.messages.at(-1).text, "Declined.");
    assert.equal(reply.messages.length, 2);
    yield* client["server.updateSettings"]({
      patch: { mcpServers: { fixture: null }, disabledSkills: [] },
    });
    assert.deepEqual((yield* client["tools.list"]({ projectId })).mcpServers, []);
    const { snapshot } = yield* first("orchestration.subscribeShell");
    assert.ok(snapshot.threads.some((t) => t.id === thread && t.status === "completed"));
  });
  await stop();
  assert.equal(
    (await readFile(join(root, "state", "t3-code.sqlite"))).includes("keep-private-123"),
    false,
  );
  console.log("OK  Effect RPC, approvals, Claude, Codex, search and checkpoints");
  await session(function* ({ wait, send }) {
    yield* send(thread, dispatch("resume"));
    const done = yield* wait(thread, (p) => p.runs.length === 2 && p.runs[1].completedAt !== null);
    assert.equal(done.runs[1].status, "completed");
    yield* send(thread, dispatch("interrupt"));
    const live = yield* wait(thread, pending);
    yield* send(thread, { type: "run.interrupt", runId: live.runs.at(-1).id });
    yield* wait(thread, (p) => p.runs.at(-1).status === "interrupted");
    yield* send(thread, dispatch("crash"));
    yield* wait(thread, pending);
  });
  await stop("SIGKILL");
  await session(function* ({ client }) {
    const projection = yield* client["orchestration.getThreadProjection"]({ threadId: thread });
    assert.equal(projection.runs.at(-1).status, "interrupted");
    assert.equal(projection.runtimeRequests.at(-1).status, "cancelled");
    assert.equal(projection.runs.length, 4);
  });
  await stop();
  assert.deepEqual((await readFile(log, "utf8")).trim().split("\n"), [
    "thread/start",
    "turn:approval",
    "thread/resume",
    "turn:resume",
    "thread/resume",
    "turn:interrupt",
    "thread/resume",
    "turn:crash",
  ]);
  console.log("OK  Resume, idempotency, cancellation and crash recovery");
  await session(function* ({ projectId }) {
    const cli = (...args) =>
      JSON.parse(
        execFileSync(
          join(resolve(binary, ".."), "t3"),
          ["--base-dir", join(root, "state"), "thread", ...args, "--json"],
          { env, encoding: "utf8", timeout: 9000 },
        ),
      );
    const started = cli(
      "start",
      projectId,
      "cli hello",
      "--provider",
      "codex",
      "--model",
      "fixture",
      "--wait",
    );
    assert.equal(started.reply, "안녕하세요 🌎");
    const continued = cli("send", started.threadId, "cli reply", "--wait");
    assert.equal(continued.status, "completed");
    assert.equal(
      cli("show", started.threadId, "--messages", "1").messages[0].text,
      "안녕하세요 🌎",
    );
    assert.ok(cli("list", "--project", projectId).some((item) => item.id === started.threadId));
    let awaiting;
    try {
      cli("send", started.threadId, "approval", "--wait");
    } catch (error) {
      awaiting = error;
    }
    assert.equal(awaiting?.status, 2);
    cli("stop", started.threadId);
    console.log("OK  Host CLI start, send, wait, stop, list and show");
  });
  await stop();
  await session(function* ({ client, projectId, wait }) {
    const parent = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, parent, "mcp-test"));
    const done = yield* wait(parent, (p) => p.runs[0].completedAt !== null);
    assert.equal(done.runs[0].status, "completed", JSON.stringify(done.turnItems.at(-1)?.failure));
    assert.equal(done.thread.title, "tool-tested");
    assert.equal(done.runs.length, 1);
    assert.equal(done.subagents.length, 1);
    assert.equal(done.subagents[0].status, "completed");
    assert.equal(done.subagents[0].result, "안녕하세요 🌎");
    console.log("OK  MCP caller scope, protected settings, child run, result and replay");
    const next = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, next, "mcp-async"));
    const woken = yield* wait(next, (p) => p.runs.length === 2 && p.runs[1].completedAt !== null);
    assert.equal(
      woken.messages.filter((m) => m.senderThreadId === woken.subagents[0].childThreadId).length,
      1,
    );
    const tree = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, tree, "mcp-stop"));
    const work = yield* wait(tree, pending);
    assert.equal(work.subagents.length, 1);
    const command = (fields) =>
      client["orchestration.dispatchCommand"]({
        threadId: tree,
        commandId: randomUUID(),
        ...fields,
      });
    yield* command({ ...dispatch("keep this"), dispatchMode: { type: "queue_after_active" } });
    yield* command({ type: "thread.stop" });
    const stopped = yield* wait(tree, (p) => p.runs[0].status === "interrupted");
    assert.equal(stopped.subagents[0].status, "interrupted");
    assert.equal(stopped.runs[1].queueHeld, true);
    const c = yield* client["orchestration.getThreadProjection"]({
      threadId: work.subagents[0].childThreadId,
    });
    assert.equal(c.runs[0].status, "interrupted");
    assert.equal(c.runtimeRequests[0].status, "cancelled");
    yield* command({ type: "queue.resume" });
    const resumed = yield* wait(tree, (p) => p.runs[1].completedAt !== null);
    assert.equal(resumed.runs[1].status, "completed");
    assert.equal(resumed.runs.length, 2);
    console.log("OK  Asynchronous completion once, stop descendants, hold queue and resume");
  });
  await stop();
  git("remote", "add", "origin", "https://github.com/sample/test.git");
  git("branch", "test-agent");
  env.GIT_ALLOW_PROTOCOL = "file";
  env.OFFLINE_GIT = execFileSync("which", ["git"], { encoding: "utf8" }).trim();
  await writeFile(
    join(root, "git"),
    [
      "#!/bin/sh",
      'for arg in "$@"; do',
      '  if [ "$arg" = push ]; then printf "%s\\n" "$@" >> "$FIXTURE_LOG.push"; exit 0; fi',
      "done",
      'exec "$OFFLINE_GIT" "$@"',
      "",
    ].join("\n"),
    { mode: 0o700 },
  );
  await session(function* ({ client, projectId, wait, send }) {
    const tid = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, tid, "mcp-forge"));
    const approval = yield* wait(tid, (p) => pending(p) || p.runs[0].completedAt !== null);
    assert.ok(pending(approval), JSON.stringify(approval.turnItems.at(-1)?.failure));
    assert.match(approval.turnItems.at(-1).prompt, /test-agent/);
    yield* send(tid, {
      type: "runtime-request.respond",
      requestId: approval.runtimeRequests[0].id,
      decision: "accept",
    });
    const done = yield* wait(tid, (p) => p.runs[0].completedAt !== null);
    assert.equal(done.runs[0].status, "completed", JSON.stringify(done.turnItems.at(-1)?.failure));
    assert.deepEqual(
      done.thread.pullRequests.map((p) => p.number),
      [8],
    );
  });
  await stop();
  const pushes = await readFile(log + ".push", "utf8");
  assert.equal(pushes.split("push\n").length, 2);
  assert.ok(pushes.includes(original + ":refs/heads/test-agent"));
  git("remote", "remove", "origin");
  console.log(
    "OK  MCP issues, PRs, stale head rejection, CI logs, review and approved offline push",
  );
  await session(function* ({ client, projectId, wait }) {
    const tid = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, tid, "mcp-secret"));
    for (const [label, answer] of [
      ["Token", { type: "save", secret: "secret-reference-123" }],
      ["Decline", { type: "decline" }],
      [
        "Private files",
        { type: "save", values: { login: "example", password: "only-files-example" } },
      ],
    ]) {
      const stage = yield* wait(
        tid,
        (p) =>
          p.runs[0].completedAt !== null ||
          p.turnItems.some((t) => t.secretStatus === "pending" && t.label === label),
      );
      const card = stage.turnItems.find((t) => t.secretStatus === "pending");
      assert.equal(card?.label, label, JSON.stringify(stage.turnItems.at(-1)?.failure));
      yield* client["secrets.answerRequest"]({ threadId: tid, turnItemId: card.id, answer });
    }
    const done = yield* wait(tid, (p) => p.runs[0].completedAt !== null);
    assert.equal(done.runs[0].status, "completed", JSON.stringify(done.turnItems.at(-1)?.failure));
    assert.deepEqual(
      done.turnItems.filter((t) => t.type === "secret_request").map((t) => t.secretStatus),
      ["saved", "declined", "saved", "cancelled"],
    );
    assert.doesNotMatch(JSON.stringify(done), /only-files-example|secret-reference-123/);
  });
  await stop();
  const store = await readFile(join(root, "state", "t3-code.sqlite"));
  assert.ok(!store.includes("secret-reference-123") && !store.includes("only-files-example"));
  console.log(
    "OK  Private input, one card per retry, refusal, file permissions, timeout, no plaintext in projection or database",
  );
  await session(function* ({ client, projectId, wait }) {
    const tid = randomUUID();
    yield* client["server.updateSettings"]({ patch: { agentFeedback: { mode: "on-request" } } });
    yield* client["orchestration.launchThread"](launch(projectId, tid, "mcp-feedback"));
    const done = yield* wait(tid, (p) => p.runs[0].completedAt !== null);
    assert.equal(done.runs[0].status, "completed", JSON.stringify(done.turnItems.at(-1)?.failure));
    const card = done.turnItems.find((v) => v.type === "feedback_request");
    assert.equal(card.feedbackStatus, "pending");
    assert.equal(card.preview.trace.entries[0].text, undefined);
    assert.equal(card.conversationTrace.entries[0].text, "mcp-feedback");
    assert.doesNotMatch(JSON.stringify(card), /a@b|private\/test/);
    const answer = {
      threadId: tid,
      turnItemId: card.id,
      answer: "send",
      includeConversation: false,
    };
    yield* client["agentFeedback.answerRequest"](answer);
    const repeat = yield* Effect.flip(client["agentFeedback.answerRequest"](answer));
    assert.equal(repeat.reason, "already_answered");
    const feedback = (...args) =>
      JSON.parse(
        execFileSync(
          join(resolve(binary, ".."), "t3"),
          ["--base-dir", join(root, "state"), "feedback", ...args, "--json"],
          { env, encoding: "utf8", timeout: 9000 },
        ),
      );
    const reports = feedback("list");
    assert.equal(reports.length, 1);
    assert.equal(reports[0].sent, false);
    assert.equal(reports[0].trace.textTurns, 0);
    yield* client["server.updateSettings"]({ patch: { agentFeedback: { mode: "auto" } } });
    assert.equal(
      feedback("--kind", "bug", "--subject", "general", "--expected", "x", "--actual", "y").sent,
      false,
    );
    assert.equal(feedback("list").length, 2);
    yield* client["server.updateSettings"]({ patch: { agentFeedback: { mode: "off" } } });
    console.log("OK  Feedback policy, scrubbed preview, local CLI and exactly one response");
  });
  await stop();
  await session(function* ({ client, projectId, wait, send }) {
    const tid = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, tid, "mcp-move"));
    const stage = yield* wait(tid, (p) => pending(p) || p.runs[0].completedAt !== null);
    assert.ok(pending(stage), JSON.stringify(stage.turnItems.at(-1)?.failure));
    yield* send(tid, {
      type: "runtime-request.respond",
      requestId: stage.runtimeRequests[0].id,
      decision: "accept",
    });
    const done = yield* wait(tid, (p) => p.runs.length === 2 && p.runs[1].completedAt !== null);
    assert.equal(done.runs[1].status, "completed");
    assert.equal(done.thread.branch, "t3-test/continue");
    assert.equal(done.messages.at(-1).text, "안녕하세요 🌎");
    const path = done.thread.worktreePath;
    assert.equal(git("-C", path, "rev-parse", "HEAD"), original);
    assert.equal(git("-C", path, "status", "--porcelain"), "");
    assert.equal(git("branch", "--show-current"), "main");
    console.log("OK  Worktree handoff and continuation in a clean checkout");
  });
  await stop();
  await mkdir(join(env.CLAUDE_CONFIG_DIR, "projects"), { recursive: true });
  const scriptPath = join(env.CLAUDE_CONFIG_DIR, "projects", "check.js");
  await writeFile(scriptPath, "// local workflow");
  await session(function* ({ client, wait, projectId }) {
    const threadId = randomUUID();
    yield* client["orchestration.launchThread"](
      launch(projectId, threadId, "claude-workflow", "claudeAgent"),
    );
    const p = yield* wait(
      threadId,
      (p) => p.messages.some((m) => m.text === "Parent") || p.runs[0].completedAt !== null,
    );
    assert.equal(p.runs[0].status, "running", JSON.stringify(p.turnItems.at(-1)));
    assert.equal(p.subagents[0].workflow.totalTokens, 3);
    assert.equal(
      p.messages.some((m) => m.text === "Internal"),
      false,
    );
    const script = yield* client["orchestration.getWorkflowScript"]({ threadId, scriptPath });
    assert.equal(script.contents, "// local workflow");
    const subagentId = p.subagents[0].id;
    yield* client["orchestration.stopWorkflow"]({ threadId, subagentId });
    const complete = yield* wait(threadId, (p) => p.runs[0].completedAt !== null);
    assert.equal(complete.subagents[0].status, "interrupted");
    assert.equal(complete.runs[0].status, "completed");
    const native = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, native, "native-agents"));
    const collab = yield* wait(native, (p) => p.runs[0].completedAt !== null);
    assert.equal(collab.subagents.length, 1);
    assert.equal(collab.subagents[0].result, "Inspected file");
    assert.equal(collab.subagents[0].status, "completed");
    console.log("OK  Claude workflow progress, read, stop and Codex native subagents");
  });
  await stop();
  await session(function* testApps({ client, wait, send, projectId }) {
    const threadId = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, threadId, "app-ui"));
    const done = yield* wait(threadId, (p) => p.runs[0].completedAt !== null);
    const item = done.turnItems.find((v) => v.type === "dynamic_tool");
    assert.ok(item, JSON.stringify(done.turnItems.at(-1)?.failure));
    const target = { threadId, itemId: item.id };
    const app = (yield* client["orchestration.getTurnItem"](target)).item.output.t3McpApp;
    assert.equal(app.server, "demo");
    assert.deepEqual(app.csp.resourceDomains, ["https://example.org"]);
    const info = yield* client["mcpApps.toolInfo"]({ ...target, name: "update" });
    assert.ok(info.callable && info.readOnly);
    const hidden = yield* client["mcpApps.toolInfo"]({ ...target, name: "private" });
    assert.ok(!hidden.callable);
    assert.ok(
      yield* Effect.isFailure(
        client["mcpApps.callTool"]({ ...target, name: "private", arguments: {} }),
      ),
    );
    const result = yield* client["mcpApps.callTool"]({
      ...target,
      name: "update",
      arguments: { id: 12 },
    });
    assert.equal(result.structuredContent.id, 12);
    const contents = yield* client["mcpApps.readResource"]({ ...target, uri: "ui://demo/display" });
    assert.match(contents.contents[0].text, /demo/);
    const update = client["mcpApps.updateModelContext"];
    assert.ok(
      yield* Effect.isFailure(
        update({ ...target, conversationThreadId: threadId, content: [{ type: "other" }] }),
      ),
    );
    const other = randomUUID();
    yield* client["orchestration.launchThread"](launch(projectId, other, "Other"));
    assert.ok(
      yield* Effect.isFailure(update({ ...target, conversationThreadId: other, content: [] })),
    );
    yield* update({
      ...target,
      conversationThreadId: threadId,
      content: [{ type: "text", text: "Selected item" }],
    });
    yield* send(threadId, dispatch("follow-app"));
    const after = yield* wait(
      threadId,
      (p) => p.runs.length === 2 && p.runs[1].completedAt !== null,
    );
    assert.equal(after.runs[1].status, "completed");
    yield* update({ ...target, conversationThreadId: threadId });
    console.log("OK  MCP app snapshots, source binding, hidden tools and model context");
  });
  await stop();
  env.FIXTURE_BRIDGE = binary;
  await (await import("./gateway.mjs")).gatewayTest({ session, launch, Effect, stop });
  await (
    await import("./peer.mjs")
  ).peerTest({ session, connect, launch, Effect, stop, root, env, workspace, dispatch, binary });
  await (await import("./diagnostics.mjs")).diagnosticTest({ session, root, Effect, stop });
  await (
    await import("./update.mjs")
  ).updateTest({ Effect, Stream, binary, connect, workspace, root, env });
  await (await import("./browser.mjs")).browserTest({ session, launch, Effect, stop, env });
  await (await import("./device.mjs")).deviceTest({ session, root, launch, Effect, stop, env });
  await (await import("./suggest.mjs")).test({ session, launch, dispatch, Effect, env, stop });
  await (await import("./http-extra.mjs")).test({ session, stop, git, Effect });
  await (await import("./http-extra.mjs")).preview({ session, stop, Effect });
  await (await import("./service.mjs")).test({ env, root, workspace, binary });
  await (await import("./pair.mjs")).test({ env, root, workspace, binary, connect });
  await (await import("./connect-login.mjs")).test({ env, root, workspace, binary });
  await (await import("./organize.mjs")).test({ session, stop, Effect, launch });
  await (
    await import("./connect.mjs")
  ).test({ session, root, launch, dispatch, Effect, Stream, env, stop });
  if (process.env.T3_TEST_WEB)
    await (await import("./workspace-web.mjs")).webTest({ session, stop, workspace, Effect });
  await (await import("./voice.mjs")).test({ session, stop, env, root, Effect });
  await (await import("./registry.mjs")).registryTest({ session, root, Effect, dispatch, stop });
  await (await import("./usage.mjs")).usageTest({ session, root, Effect, stop });
  await (await import("./setup.mjs")).setupTest({ session, root, Effect, stop });
  await (await import("./generator.mjs")).generatorTest({ session, launch, Effect, stop });
  await (
    await import("./sessions.mjs")
  ).sessionsTest({ session, root, env, workspace, Effect, dispatch, stop });
  if (process.argv.includes("--with-codex")) {
    const { offlineCodex } = await import("./responses.mjs");
    const peer = await offlineCodex(root);
    env = peer.env;
    const native = randomUUID();
    try {
      await session(function* ({ client, wait, projectId }) {
        yield* client["orchestration.launchThread"](
          launch(projectId, native, "first offline request"),
        );
        const result = yield* wait(native, (p) => p.runs[0].completedAt !== null);
        assert.equal(
          result.runs[0].status,
          "completed",
          JSON.stringify(result.turnItems.at(-1)?.failure),
        );
        assert.equal(result.messages.at(-1).text, "오프라인 응답 1");
      });
      await stop();
      await session(function* ({ wait, send }) {
        yield* send(native, dispatch("second offline request"));
        const result = yield* wait(
          native,
          (p) => p.runs.length === 2 && p.runs[1].completedAt !== null,
        );
        assert.equal(
          result.runs[1].status,
          "completed",
          JSON.stringify(result.turnItems.at(-1)?.failure),
        );
        assert.equal(result.messages.at(-1).text, "오프라인 응답 2");
      });
      assert.equal(peer.received.length, 2);
      assert.ok(JSON.stringify(peer.received[1]).includes("first offline request"));
      console.log("OK  Installed Codex app-server, offline Responses and real session resume");
    } finally {
      await stop();
      peer.close();
    }
  }
} finally {
  await stop();
  await rm(root, { recursive: true, force: true });
}
