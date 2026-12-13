// Run after scripts/build-web, with T3_SOURCE and T3_TEST_CHROME as in managed-policy.mjs.
// The built Rust/WASM UI is real. HTTP, WS, PTY and guest event-stream responses
// are in-memory fixtures; no host profile, terminal or model is started.
import assert from "node:assert/strict";
import { testDiffFolds } from "./diff-folds.mjs";
import { testDiffCommits } from "./diff-commits.mjs";
import { testDiffRepositories } from "./diff-repository.mjs";
import { testChatLayout } from "./chat-layout.mjs";
import { testFavorites } from "./model-favorites.mjs";
import { testPreferences } from "./model-preferences.mjs";
import { testPicker } from "./model-picker.mjs";
import { testProjectScope } from "./project-scope.mjs";
import { testQueueEdit } from "./queue-edit.mjs";
import { testQueueDetail } from "./queue-detail.mjs";
import { testQueueRetry } from "./queue-retry.mjs";
import { testQueueResume } from "./queue-resume.mjs";
import { testStash } from "./stash.mjs";
import { testSidebarSearch } from "./sidebar-search.mjs";
import { testSidebarTime } from "./sidebar-time.mjs";
import { testSidebarToolbar } from "./sidebar-toolbar.mjs";
import { testSubagents } from "./subagents.mjs";
import { testTerminalTabs } from "./terminal-tabs.mjs";
import { EventEmitter, once } from "node:events";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { openPage } from "../../server/tests/web-fixture.mjs";

const web = fileURLToPath(new URL("../", import.meta.url));
const dist = resolve(process.env.T3_WEB_DIST || join(web, "../target/web-dist"));
const origin = "http://127.0.0.1:17778";
const files = new Map([
  ["/t3/ui.css", [join(web, "ui.css"), "text/css"]],
  ["/t3/t3.js", [join(dist, "t3.js"), "text/javascript"]],
  ["/t3/t3_bg.wasm", [join(dist, "t3_bg.wasm"), "application/wasm"]],
]);
const permissions = ["orchestration:read", "orchestration:operate", "terminal:operate",
  "filesystem:read", "filesystem:write"];
const thread = { id: "thread", projectId: "p", title: "Fixture", status: "completed", latestRunId: "one",
  modelSelection: { instanceId: "demo", model: "offline" } };
const other = { ...thread, id: "other", title: "Other conversation", latestRunId: "other:1" };
const projects = [{ id: "p", title: "Fixture" }];
const streams = {};
const shells = { session: "owner", metadata: { type: "snapshot", managerId: "one", terminals: [] },
  attaches: [], exited: new Set() };
let sequence = 0;
const config = { environment: { environmentId: "env-a" }, settings: { defaultRuntimeMode: "approval-required" },
  providers: [{ instanceId: "demo", driver: "codex", installed: true, enabled: true,
    displayName: "Demo", models: [{ name: "Test", slug: "offline" }] }] };
const { browser, page, check } = await openPage(origin);
const events = new EventEmitter();
const next = (name) => once(events, name, { signal: AbortSignal.timeout(10_000) });
function historyRow(id, text, fields = {}) {
  return { sourceThreadId: thread.id, sourceItemId: id, visibility: "local", item: {
    id, messageId: id, threadId: thread.id, createdBy: "user", creationSource: "web",
    type: "user_message", text, ...fields,
  } };
}
let historyCursor = null;
let visible = [historyRow("initial", "처음")];
const pages = [];
const messages = [];
const selections = [];
const requests = [];
const previews = [];
const writes = [];
const saves = [];
const grants = [];
const proposals = [];
const queue = { runs: [], messages: [], turnItems: [], runtimeRequests: [], method: "browser-session-cookie" };

// Keyboard layouts vary. In particular, macOS/WebKit may clear isComposing
// before the confirming Enter but still mark it as an IME key (229).
function key(field, init) {
  return field.evaluate((el, init) => {
    const event = new KeyboardEvent("keydown", {
      bubbles: true, cancelable: true, key: "Enter", code: "Enter", ...init,
    });
    el.dispatchEvent(event);
    return event.defaultPrevented;
  }, init);
}
async function noSubmission(field) {
  for (const modifiers of [
    { ctrlKey: true, keyCode: 229 }, { metaKey: true, isComposing: true },
    { shiftKey: true, ctrlKey: true }, { altKey: true, metaKey: true },
    { code: "" }, { repeat: true, ctrlKey: true },
  ]) {
    const prevented = await key(field, modifiers);
    if (!modifiers.repeat) assert.equal(prevented, false, JSON.stringify(modifiers));
  }
}
async function choose(mode) {
  await page.getByRole("button", { name: "설정", exact: true }).click();
  await page.getByLabel("전송 단축키").selectOption(mode);
  await page.getByRole("dialog").getByRole("button", { name: "닫기" }).click();
}

try {
  page.setDefaultTimeout(10_000);
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.fallback();
    const entry = files.get(url.pathname);
    if (entry) return route.fulfill({ path: entry[0], contentType: entry[1] });
    if (["/", "/guest"].includes(url.pathname) || url.pathname.startsWith("/thread/") || url.pathname.startsWith("/threads/"))
      return route.fulfill({ path: join(web, "index.html"), contentType: "text/html" });
    if (url.pathname === "/api/auth/session" || url.pathname === "/api/guest/session")
      return route.fulfill({ json: { authenticated: true, sessionId: shells.session, permissions, sessionMethod: queue.method } });
    if (url.pathname === "/api/auth/logout") return route.fulfill({ json: {} });
    if (url.pathname === "/pair") return route.fulfill({ body: "<title>pair</title>", contentType: "text/html" });
    if (url.pathname === "/api/auth/websocket-ticket/rpc")
      return route.fulfill({ json: { ticket: "offline" } });
    if (url.pathname === "/api/orchestration/threads/thread/history") {
      const cursor = url.searchParams.get("cursor");
      pages.push(cursor);
      const reply = next("finish-page:" + cursor);
      events.emit("loading:" + cursor);
      const [body] = await reply;
      return route.fulfill({ json: body });
    }
    if (url.pathname === "/api/attachments/upload/fixture") {
      const finish = next("finish-upload");
      events.emit("uploading");
      await finish;
      return route.fulfill({ status: 204 });
    }
    if (url.pathname === "/api/guest/messages") {
      proposals.push(route.request().postDataBuffer().toString());
      events.emit("proposal");
      return route.fulfill({ status: 204 });
    }
    return route.fulfill({ status: 404 });
  });
  await page.routeWebSocket("ws://127.0.0.1:17778/ws?*", (ws) => {
    ws.onMessage((text) => {
      const packet = JSON.parse(text);
      const { _tag, tag, id: requestId, payload } = packet;
      if (_tag === "Ack") return events.emit("ack:" + packet.requestId);
      if (_tag !== "Request") return;
      requests.push({ tag, type: payload?.type });
      const delayedEdit = queue.delayEdit && tag === "orchestration.dispatchCommand" && payload.type === "queued-run.edit";
      const resume = tag === "orchestration.dispatchCommand" && payload.type === "queue.resume";
      if (tag === "orchestration.dispatchCommand" && payload.type?.startsWith("queued-run."))
        events.emit("queue-item", payload);
      const detail = tag === "orchestration.getThreadProjection";
      const diff = ["workspace.listFolders", "workspace.taskFolder", "review.getDiffPreview", "review.getBranchCommits"].includes(tag);
      if (tag === "review.getDiffPreview") previews.push(payload);
      const closing = tag === "terminal.close";
      if (tag === "server.updateSettings" || resume || detail || diff || closing || delayedEdit) {
        const finish = (exit) => ws.send(JSON.stringify({ _tag: "Exit", requestId, exit }));
        return events.emit(delayedEdit ? "queue-edit-reply" : closing ? "terminal-close" : diff ? "diff:" + tag : detail ? "queue-detail" : resume ? "queue-resume" : "favorite", {
          payload, ...(delayedEdit && { disconnect: () => ws.close() }),
          ok: (value) => finish({ _tag: "Success", value }),
          fail: (message = "rejected") => finish({ _tag: "Failure", cause: [{error:{message}}] }),
        });
      }
      const chunk = (item) => ws.send(JSON.stringify({ _tag: "Chunk", requestId, values: [item] }));
      let value = {};
      // Ack fences negative checks (e.g. a late, stale prediction must stay hidden).
      const publish = async (value) => {
        const ack = next("ack:" + requestId);
        chunk(value);
        await ack;
      };
      if (tag === "subscribeServerConfig") {
        streams.config = () => publish({ config });
        return chunk({ config });
      }
      if (tag === "orchestration.subscribeShell") {
        const shell = () => ({ snapshot: { projects, threads: [thread, other] } });
        streams.shell = () => publish(shell());
        return chunk(shell());
      }
      if (tag === "orchestration.searchThreads") {
        const reply = (threads) => ws.send(JSON.stringify({
          _tag: "Exit", requestId, exit: { _tag: "Success", value: { threads } },
        }));
        return events.emit("searchThreads", { query: payload.query, reply });
      }
      if (tag === "orchestration.subscribeThread") {
        const t = payload.threadId === "thread" ? thread : other;
        const detail = () => ({ snapshotSequence: ++sequence, historyCursor: t === thread ? historyCursor : null,
          projection: { thread: t, visibleTurnItems: t === thread ? visible : [],
          messages: t === thread ? queue.messages : [],
          runtimeRequests: t === thread ? queue.runtimeRequests : [],
          turnItems: t === thread ? queue.turnItems : [],
          runs: [{ id: t.latestRunId, status: t.status, completedAt: t.status === "completed" ? "2026-01-01T00:00:00Z" : null },
            ...(t === thread ? queue.runs : [])] } });
        streams.detail = () => publish(detail());
        return chunk(detail());
      }
      if (tag === "orchestration.subscribePromptSuggestion") {
        const t = payload.threadId === "thread" ? thread : other;
        streams.hint = publish;
        events.emit("subscribed:" + t.id);
        return chunk({ runId: t.latestRunId, text: "점검 " + t.latestRunId });
      }
      if (tag === "orchestration.dispatchCommand" && payload.type === "message.dispatch") {
        messages.push(payload.text);
        selections.push(payload.modelSelection);
        events.emit("message", payload);
      }
      if (tag === "assets.createUrl") {
        grants.push(payload.resource);
        const ready = next("finish-check");
        events.emit("checking-file");
        return ready.then(([ok]) => {
          const value = ok ? { relativeUrl: "/api/assets/fixture/stash.txt" } : {};
          ws.send(JSON.stringify({ _tag: "Exit", requestId, exit: { _tag: "Success", value } }));
        });
      }
      if (tag === "attachments.createUploadUrl")
        value = { attachmentId: "fixture", relativeUrl: "/api/attachments/upload/fixture" };
      if (tag === "subscribeTerminalMetadata") {
        streams.terminals = publish;
        events.emit("terminal-metadata");
        return chunk(shells.metadata);
      }
      if (tag === "terminal.attach") {
        const { threadId, terminalId, rows, cols } = payload;
        streams.activeTerminal = publish;
        shells.attaches.push(payload);
        events.emit("terminal-attach", payload);
        return chunk({ type: "snapshot", snapshot: { threadId, terminalId, rows, cols,
          pid: shells.exited.has(terminalId) ? null : 21, history: "snap:" + threadId + ":" + terminalId } });
      }
      if (tag === "terminal.write") {
        writes.push(payload.data);
        events.emit("write:" + payload.data);
      }
      if (tag === "projects.listEntries") value = { entries: [{ kind: "file", path: "ime.txt" }] };
      if (tag === "projects.readFile") value = { relativePath: "ime.txt", revision: "1", contents: "" };
      if (tag === "projects.writeFile") {
        saves.push(payload.contents);
        events.emit("save");
      }
      ws.send(JSON.stringify({ _tag: "Exit", requestId, exit: { _tag: "Success", value } }));
    });
  });
  await page.goto(origin);
  const composer = page.getByLabel("메시지", { exact: true });
  // Drive Chromium's native composition pipeline as well as the cross-engine
  // event sequences below. This exercises a real textarea, not a system IME.
  const ime = await page.context().newCDPSession(page);
  const preedit = text => ime.send("Input.imeSetComposition", {
    text, selectionStart: text.length, selectionEnd: text.length,
  });
  const commit = text => ime.send("Input.insertText", { text });
  await composer.focus();
  await preedit("ㅇ");
  await preedit("안");
  await commit("안녕");
  assert.equal(await composer.inputValue(), "안녕");
  await noSubmission(composer);
  await key(composer, { key: ",", ctrlKey: true, keyCode: 229 });
  assert.equal(await page.getByRole("dialog").count(), 0);
  assert.equal(await composer.inputValue(), "안녕");
  await composer.press("Shift+Enter");
  await page.keyboard.insertText("하세요");
  await Promise.all([next("message"), composer.press("Enter")]);
  assert.deepEqual(messages, ["안녕\n하세요"]);
  await choose("mod-enter-multiline");
  await composer.fill("한 줄");
  await Promise.all([next("message"), composer.press("Enter")]);
  await composer.fill("첫 줄\n다음 줄");
  await composer.press("Enter");
  assert.equal(await composer.inputValue(), "첫 줄\n다음 줄\n");
  await Promise.all([next("message"), composer.press("Control+Enter")]);
  assert.deepEqual(messages, ["안녕\n하세요", "한 줄", "첫 줄\n다음 줄"]);
  await choose("mod-enter");
  await page.reload();
  await composer.fill("항상");
  await composer.press("Enter");
  assert.equal(await composer.inputValue(), "항상\n");
  await Promise.all([next("message"), composer.press("Meta+Enter")]);
  await choose("enter");
  await composer.fill("화면 키보드");
  await page.evaluate(() => Object.defineProperty(navigator, "virtualKeyboard", {
    value: { boundingRect: { height: 300 }, overlaysContent: true }, configurable: true,
  }));
  await composer.press("Enter");
  assert.equal(await composer.inputValue(), "화면 키보드\n");
  await Promise.all([next("message"), composer.press("Control+Enter")]);
  assert.deepEqual(messages.slice(3), ["항상", "화면 키보드"]);
  await page.evaluate(() => delete navigator.virtualKeyboard);
  console.log("OK  Owner composer: IME, modifiers, repeat, persisted send modes, software keyboard");

  await testPicker({ page, composer, config, streams, key, messages, selections, next });

  await testFavorites({ page, composer, config, streams, key, messages, requests, permissions, next });

  await testPreferences({ page, composer, config, streams, thread, requests, messages, selections, next });

  await testSubagents({ page, thread, other, streams, messages });
  await testSidebarToolbar({ page, composer, other, projects, streams, key, messages, requests, permissions, next });
  await testSidebarSearch({
    page, origin, composer, thread, other, next, key, streams, requests, permissions, messages, config, projects,
  });
  const savedVisible = visible;
  await testChatLayout({ page, composer, messages, next, events, preedit, commit, key, historyRow,
    show: async (rows) => { visible = rows; await streams.detail(); },
  });
  visible = savedVisible;
  await streams.detail();
  await testQueueResume({
    page, origin, composer, thread, queue, streams, events, next, key, requests, messages, permissions,
    sequence: () => sequence,
  });
  await testQueueDetail({
    page, composer, thread, queue, streams, next, requests, messages, permissions, config, pages, grants,
    show: async (rows) => {
      visible = rows ?? savedVisible;
      historyCursor = rows ? "earlier-queue" : null;
      await streams.detail();
    },
  });
  await testQueueEdit({
    page, composer, thread, queue, streams, next, requests, messages, key, preedit, commit, config, pages, grants,
  });
  const before = [...messages];
  const waitHint = (text) => page.waitForFunction(
    (value) => document.querySelector(".compose.owner textarea")?.placeholder.startsWith(value),
    text || "무엇을 도와드릴까요?",
  );
  const accept = async (which) => {
    await composer.press(which);
    assert.equal(await composer.inputValue(), "점검 one");
    assert.ok(await composer.evaluate((el) => el === document.activeElement && el.selectionStart === el.value.length));
    await composer.fill("");
    await waitHint("점검 one"); // Only Escape dismisses; clearing accepted text offers it again.
  };
  assert.equal(streams.hint, undefined);
  config.settings.promptSuggestionsEnabled = true;
  await streams.config();
  await waitHint("점검 one");
  await page.getByLabel("대화 검색").focus();
  assert.equal(await key(composer, { key: "ArrowRight" }), false);
  await composer.focus();
  for (const which of ["Tab", "ArrowRight", "Escape"]) {
    for (const option of ["ctrlKey", "metaKey", "shiftKey", "altKey", "isComposing", "repeat", "keyCode"]) {
      assert.equal(await key(composer, { key: which, [option]: option === "keyCode" ? 229 : true }),
        false, which + ":" + option);
    }
  }
  assert.equal(await composer.inputValue(), "");
  // An edit is already visible in the DOM but has not yet generated an input event.
  await composer.evaluate((el) => { el.value = "초안"; });
  assert.equal(await key(composer, { key: "ArrowRight" }), false);
  assert.equal(await composer.inputValue(), "초안");
  await composer.fill("작성 중");
  await composer.press("ArrowRight");
  await composer.press("Escape");
  assert.equal(await composer.inputValue(), "작성 중");
  await composer.fill("");
  await waitHint("점검 one");
  await accept("Tab");
  await accept("ArrowRight");
  await Promise.all([next("uploading"), page.locator("#attachments").setInputFiles({
    name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("local fixture"),
  })]);
  await waitHint(null);
  await composer.focus();
  assert.equal(await key(composer, { key: "Tab" }), false);
  assert.equal(await key(composer, { key: "ArrowUp" }), false);
  events.emit("finish-upload");
  const file = page.getByRole("button", { name: /notes[.]txt/ });
  await file.waitFor();
  await waitHint(null);
  assert.equal(await key(composer, { key: "ArrowRight" }), false);
  assert.equal(await composer.inputValue(), "");
  assert.equal(await key(composer, { key: "ArrowUp" }), false);
  await file.click();
  await waitHint("점검 one");
  await composer.press("Escape");
  await waitHint(null);
  assert.ok(await composer.evaluate((el) => el === document.activeElement));
  await streams.hint({ runId: "one", text: "재전송" });
  await waitHint(null);
  await page.getByTitle("Other conversation", { exact: true }).click();
  await waitHint("점검 other:1");
  await Promise.all([next("subscribed:thread"), page.locator('.nav-row[title="Fixture"]').click()]);
  await streams.hint({ runId: "one", text: "다시 열기" });
  await waitHint(null);
  thread.latestRunId = "two";
  await streams.shell();
  await streams.hint({ runId: "two", text: "다음 실행" });
  await waitHint(null); // The detail stream has not caught up.
  await streams.detail();
  await waitHint("다음 실행");
  thread.status = "running";
  thread.latestRunId = "three";
  await streams.shell();
  await waitHint(null); // Hide the previous offer before receiving the new detail.
  await streams.detail();
  await streams.hint({ runId: "three", text: "아직 실행 중" });
  await waitHint(null);
  thread.status = "completed";
  await streams.shell();
  await streams.detail();
  await waitHint("아직 실행 중");
  await streams.hint({ runId: "two", text: "이전 실행" });
  await waitHint(null);
  await streams.hint({ runId: "three", text: "최신 실행" });
  await waitHint("최신 실행");
  config.settings.promptSuggestionsEnabled = false;
  await streams.config();
  await waitHint(null);
  await composer.focus();
  assert.equal(await key(composer, { key: "ArrowRight" }), false);
  assert.equal(await composer.inputValue(), "");
  assert.deepEqual(messages, before);
  console.log("OK  Prompt suggestions: Tab/Right, Escape across navigation, focus, IME, stale streams, live settings");

  const up = () => composer.press("ArrowUp");
  const down = () => composer.press("ArrowDown");
  const expectDraft = async text => assert.equal(await composer.inputValue(), text);
  const select = (a, b = a) => composer.evaluate((el, [a, b]) => el.setSelectionRange(a, b), [a, b]);
  const multiline = "둘째 🙂\n다음 줄";
  visible = [
    historyRow("first", "처음"), historyRow("multi", multiline),
    historyRow("dup", "최근"), historyRow("reply", "answer", { type: "assistant_message" }),
    historyRow("chip", "최근 [private](t3-context://v1/thread/thread_X)", {
      context: { records: [{ contextId: "thread_X", title: "private" }] },
    }),
    historyRow("auto", "bot", { createdBy: "agent" }),
    historyRow("guest", "guest", { context: { guest: { text: "guest" } } }),
    historyRow("schedule", "clock", { scheduledTaskId: "scheduled" }),
    historyRow("foreign", "elsewhere", { threadId: other.id }),
    historyRow("empty", "  "),
  ];
  await streams.detail();
  await page.getByLabel("대화 검색").focus();
  assert.equal(await key(composer, { key: "ArrowUp" }), false);
  await composer.focus();
  for (const which of ["ArrowUp", "ArrowDown"]) {
    for (const option of ["ctrlKey", "metaKey", "shiftKey", "altKey", "isComposing", "repeat", "keyCode"]) {
      assert.equal(await key(composer, { key: which, [option]: option === "keyCode" ? 229 : true }),
        false, which + ":" + option);
    }
  }
  await up();
  await expectDraft("최근");
  await select(0, 1);
  assert.equal(await key(composer, { key: "ArrowUp" }), false);
  await select(0);
  await up();
  await expectDraft(multiline);
  assert.equal(await key(composer, { key: "ArrowUp" }), false);
  await up(); // First move the caret within the editor.
  await expectDraft(multiline);
  await up();
  await expectDraft("처음");
  await down();
  await expectDraft(multiline);
  await down();
  await expectDraft("최근");
  await down();
  await expectDraft("");
  await up();
  await page.keyboard.insertText(" 수정");
  await up();
  await down();
  await expectDraft("최근 수정");
  await composer.fill("");
  await up();
  await page.getByTitle("Other conversation", { exact: true }).click();
  await page.locator(".conversation .welcome").waitFor();
  await expectDraft("");
  await composer.fill("최근");
  await down();
  await expectDraft("최근");
  await page.locator('.nav-row[title="Fixture"]').click();
  await page.getByText("처음", { exact: true }).waitFor();
  await down(); // Restored drafts are not active history positions.
  await expectDraft("최근");
  await composer.fill("");
  const wrapped = "줄바꿈 없이 긴 글 ".repeat(50).trim();
  visible.push(historyRow("wrap", wrapped));
  await streams.detail();
  await up();
  await expectDraft(wrapped);
  assert.equal(await key(composer, { key: "ArrowUp" }), false);
  await select(0);
  assert.equal(await key(composer, { key: "ArrowDown" }), false);
  await up();
  await expectDraft("최근");
  await composer.fill("");
  assert.deepEqual(messages, before);
  console.log("OK  Prompt history: direct text, deduplication, IME, selection, wrapped rows, edits and thread switches");

  visible = [historyRow("active", "페이지 시작")];
  historyCursor = "p1";
  await streams.detail();
  await page.getByText("페이지 시작", { exact: true }).waitFor();
  await up();
  const request = async cursor => Promise.all([next("loading:" + cursor), up()]);
  const reply = async (cursor, text, nextCursor, extra) => {
    events.emit("finish-page:" + cursor, { items: [historyRow(cursor, text, extra)], nextCursor });
    await page.getByText(text, { exact: true }).waitFor();
  };
  await request("p1");
  await up(); // Ignore extra presses while a page is in flight.
  await reply("p1", "도구", "p2", { createdBy: "system" });
  await expectDraft("페이지 시작");
  assert.deepEqual(pages, ["p1"]); // No automatic scan past a page without a typed prompt.
  await request("p2");
  await page.keyboard.insertText(" 수정");
  await reply("p2", "이전 둘", "p3");
  await expectDraft("페이지 시작 수정");
  await composer.fill("");
  await up();
  await up();
  await expectDraft("이전 둘");
  await request("p3");
  await down(); // Cancel automatic recall but still render the earlier messages.
  await reply("p3", "이전 셋", "p4");
  await expectDraft("페이지 시작");
  await up();
  await up();
  await request("p4");
  await page.getByLabel("대화 검색").focus();
  await composer.focus();
  await reply("p4", "이전 넷", "p5");
  await expectDraft("이전 셋");
  await up();
  await request("p5");
  await reply("p5", "이전 다섯", null);
  await expectDraft("이전 다섯");
  assert.deepEqual(pages, ["p1", "p2", "p3", "p4", "p5"]);
  assert.deepEqual(messages, before);
  await composer.fill("");
  console.log("OK  Prompt history pages: one page per press, fresh entry, no overwrite after editing, Down or blur");

  await testStash({ page, composer, key, grants, events, next, config, streams });
  assert.deepEqual(messages, before);

  await page.getByRole("button", { name: "파일", exact: true }).click();
  await page.getByText("ime.txt", { exact: true }).click();
  const editor = page.getByLabel("파일 내용");
  await editor.fill("문자 입력");
  await key(editor, { key: "s", ctrlKey: true, keyCode: 229 });
  await key(editor, { key: "s", metaKey: true, isComposing: true });
  await Promise.all([next("save"), editor.press("Control+s")]);
  assert.deepEqual(saves, ["문자 입력"]);
  assert.equal(await composer.inputValue(), "unsent owner text");
  assert.equal(await page.locator("[data-stash-badge]").count(), 0);
  console.log("OK  File save and global shortcuts do not intercept IME keys");

  await page.getByRole("button", { name: "터미널", exact: true }).click();
  await page.getByRole("button", { name: "종료", exact: true }).waitFor();
  const terminal = page.getByLabel("터미널 입력");
  await terminal.focus();
  await preedit("ㅅ");
  await preedit("세");
  await Promise.all([next("write:새"), commit("새")]);
  await preedit("ㅂ");
  await preedit(""); // A canceled candidate must never reach the PTY.
  assert.equal(await terminal.inputValue(), "");
  await ime.detach();
  await key(terminal, { keyCode: 229 });
  await terminal.evaluate((el) => {
    const compose = (type, data) => el.dispatchEvent(new CompositionEvent(type, { data, bubbles: true }));
    const input = (data, inputType, isComposing = false) => {
      el.value = data;
      el.dispatchEvent(new InputEvent("input", { data, inputType, isComposing, bubbles: true }));
    };
    compose("compositionstart", "");
    input("ㅎ", "insertCompositionText", true);
    input("하", "insertCompositionText");
    el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    input("한", "insertCompositionText", true);
    compose("compositionend", "한");
    input("한", "insertCompositionText"); // Echo, not a second character.
    input("한", "insertText");            // Intentional duplicate.
    compose("compositionstart", "");
    compose("compositionend", "글");      // No trailing input event.
    // Some keyboards deliver compositionend before the last input mutation.
    compose("compositionstart", "");
    input("ㄷ", "insertCompositionText", true);
    compose("compositionend", "다");
    input("다", "insertFromComposition");
    compose("compositionstart", "");
    input("ㅊ", "insertCompositionText", true);
    compose("compositionend", ""); // The field can still hold an abandoned preedit.
  });
  // A following non-composing key is a fence for the serial terminal.write queue.
  await Promise.all([next("write:\t"), terminal.press("Tab")]);
  assert.deepEqual(writes, ["새", "한", "한", "글", "다", "\t"]);
  console.log("OK  Terminal commits Korean text once; preedit/confirm/echo are not sent");
  await testDiffRepositories({ page, origin, streams, config, next, requests, permissions, projects, thread, shells, previews });
  await testDiffFolds({ page, origin, streams, config, next, requests, permissions, projects, shells });
  await testDiffCommits({ page, origin, streams, config, next, requests, permissions, projects, shells, previews });
  await testTerminalTabs({ page, origin, shells, streams, config, next, requests, permissions });

  assert.equal(await page.evaluate(() => Object.keys(sessionStorage).some(k => k.startsWith("t3/diff-repository/"))), false);
  await page.addInitScript(() => {
    window.EventSource = class extends EventTarget {
      constructor() {
        super();
        window.guestView = (pending) => this.dispatchEvent(new MessageEvent("message", {
          data: JSON.stringify({ type: "view", view: { title: "Guest",
            messages: Array.from({ length: pending }, () => ({ status: "pending" })) } }),
        }));
        setTimeout(() => window.guestView(0), 0);
      }
      close() {}
    };
  });
  await page.goto(origin + "/guest?share=ABcdEFGHijklMNOPQRST_f");
  const guest = page.getByLabel("메시지 제안");
  await guest.fill("제안");
  await page.getByText("공유 중", { exact: true }).waitFor();
  await noSubmission(guest);
  await page.evaluate(() => window.guestView(3));
  await page.getByText("소유자 검토 대기 중", { exact: true }).waitFor();
  await guest.press("Control+Enter");
  await page.evaluate(() => window.guestView(0));
  await Promise.all([next("proposal"), guest.press("Enter")]);
  assert.equal(proposals.length, 1);
  assert.match(proposals[0], /제안/);
  console.log("OK  Guest composer: IME never submits, owner review queue limit still applies");
  await testSidebarTime({ page, origin, thread, other, streams, composer, messages, requests });
  // The final queue fixture also needs the installed timer to cross the RPC deadline.
  await testQueueRetry({
    page, origin, composer, thread, queue, streams, next, requests, messages, permissions, config, pages, grants,
  });
  check();
} finally {
  await browser.close();
}

await testProjectScope({ origin, web, dist });
