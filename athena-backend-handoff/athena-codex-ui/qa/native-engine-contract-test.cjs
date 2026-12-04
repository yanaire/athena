'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const UI_ROOT = path.resolve(__dirname, '..');

test('Engineering IPC is registered and admitted by the native window capability', () => {
  const tauri = path.resolve(UI_ROOT, '../../src-tauri');
  const handlers = fs.readFileSync(path.join(tauri, 'src/main.rs'), 'utf8');
  const acl = fs.readFileSync(path.join(tauri, 'permissions/native.toml'), 'utf8');
  for (const command of ['native_engineering_catalog', 'native_engineering_configure', 'native_engineering_status',
    'native_engineering_submit', 'native_engineering_chat', 'native_publication_figure']) {
    assert.ok(handlers.includes('::' + command + ','), command);
    assert.ok(acl.includes('"' + command + '"'), command);
  }
});

function createWindow(html = '<!doctype html><html><body><div id="athena-codex"></div></body></html>') {
  const dom = parseHTML(html);
  const win = dom.window;
  win.window = win;
  const store = new Map();
  win.localStorage = {
    getItem: key => (store.has(key) ? store.get(key) : null),
    setItem: (key, val) => store.set(key, String(val)),
    removeItem: key => store.delete(key)
  };
  win.CustomEvent = class CustomEvent extends win.Event {
    constructor(type, init = {}) { super(type, init); this.detail = init.detail; }
  };
  if (win.HTMLSelectElement) {
    Object.defineProperty(win.HTMLSelectElement.prototype, 'value', {
      configurable: true,
      get() { return this._val ?? ''; },
      set(v) { this._val = String(v); }
    });
  }
  let activeEl = win.document.body;
  Object.defineProperty(win.document, 'activeElement', { configurable: true, get: () => activeEl });
  const origFocus = win.HTMLElement?.prototype?.focus;
  if (win.HTMLElement) {
    win.HTMLElement.prototype.focus = function focus() {
      activeEl = this;
      if (typeof origFocus === 'function') origFocus.call(this);
      this.dispatchEvent(new win.Event('focusin', { bubbles: true }));
    };
  }
  return win;
}

function loadScript(win, relPath) {
  const code = fs.readFileSync(path.join(UI_ROOT, relPath), 'utf8');
  const ctx = vm.isContext(win) ? win : vm.createContext(win);
  vm.runInContext(code, ctx, { filename: relPath });
}

function makeEvent(seq, kind, payload = {}, overrides = {}) {
  return {
    version: 1,
    session_id: 'sess-m1-001',
    bot_id: 'chief',
    run_id: 'run-m1-001',
    task_id: 'run-m1-001',
    seq,
    kind,
    payload,
    ...overrides
  };
}

test('a resumed native study records a new run without another user message', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({sessionId:'sess-m1-001'});
  assert.equal(projector.apply(makeEvent(1, 'run.started', {message:'Study sensor drift.'})).applied, true);
  assert.equal(projector.apply(makeEvent(2, 'run.completed', {summary:'Paused.'})).applied, true);
  const continued = {run_id:'resumed-study', task_id:'resumed-study'};
  assert.equal(projector.apply(makeEvent(3, 'run.started', {
    continuation:true, label:'Resume autonomous research'
  }, continued)).applied, true);
  assert.equal(projector.getState().run.id, 'resumed-study');
  assert.deepEqual(Array.from(projector.getState().messages.filter(message => message.role === 'user'), m => m.text), ['Study sensor drift.']);
});

test('Native Engine M1 projector streams single-agent text deltas and keeps missing usage null', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({
    dbId: 'db-local-1',
    projectId: 'proj-alpha',
    sessionId: 'sess-m1-001'
  });

  assert.equal(projector.apply(makeEvent(1, 'run.started', { message: 'Summarize the RC circuit response.' })).applied, true);
  assert.equal(projector.apply(makeEvent(2, 'model.requested', { round: 1, provider: 'openai', model: 'gpt-5-mini' })).applied, true);
  assert.equal(projector.apply(makeEvent(3, 'model.text_delta', { round: 1, text: 'Cutoff frequency ' })).applied, true);

  // Mid-stream check: Chief attribution, partial=true, running state
  let state = projector.getState();
  assert.equal(state.engineKind, 'native-m1');
  assert.equal(state.run.status, 'running');
  assert.equal(state.run.botStatus, 'running');
  assert.equal(state.messages.length, 2);
  assert.equal(state.messages[0].role, 'user');
  assert.equal(state.messages[1].speakerBotId, 'chief');
  assert.equal(state.messages[1].partial, true);
  assert.equal(state.messages[1].text, 'Cutoff frequency ');
  assert.equal(state.timeline[1].kind, 'message');
  assert.equal(state.timeline[1].status, 'streaming');
  assert.equal(state.timeline[1].timestamp, null);
  assert.equal(state.run.usage.inputTokens, null);
  assert.equal(state.run.usage.outputTokens, null);

  assert.equal(projector.apply(makeEvent(4, 'model.text_delta', { round: 1, text: 'is 1.59 kHz.' })).applied, true);
  assert.equal(projector.apply(makeEvent(5, 'model.turn_completed', { round: 1, tool_calls: 0 })).applied, true);
  assert.equal(projector.apply(makeEvent(6, 'run.completed', {})).applied, true);

  state = projector.getState();
  assert.equal(state.lastAppliedSeq, 6);
  assert.equal(state.run.status, 'succeeded');
  assert.equal(state.run.botStatus, 'completed');
  assert.equal(state.messages[1].text, 'Cutoff frequency is 1.59 kHz.');
  assert.equal(state.messages[1].partial, false);
  // Missing usage must remain null (never coerced to 0)
  assert.equal(state.run.usage.inputTokens, null);
  assert.equal(state.run.usage.outputTokens, null);
  assert.equal(state.tasks.length, 1);
  assert.equal(state.tasks[0].id, 'run-m1-001');
  assert.equal(state.tasks[0].botId, 'chief');
  assert.equal(state.artifacts.length, 0);
  assert.equal(state.tasks[0].model, 'gpt-5-mini');
  assert.deepEqual(Array.from(state.timeline, entry => [entry.seq, entry.kind, entry.status]), [
    [1, 'message', 'complete'], [3, 'message', 'complete'], [6, 'task-completion', 'succeeded']
  ]);
});

test('Native Engine M1 projector correlates tool receipts by (run_id, round, id) without fabricating artifacts', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({
    dbId: 'db-local-2',
    sessionId: 'sess-m1-001'
  });

  projector.apply(makeEvent(1, 'run.started', { message: 'Compute mean and std of [10, 12, 14].' }));
  projector.apply(makeEvent(2, 'model.requested', { round: 1, provider: 'anthropic', model: 'claude-sonnet-4' }));
  projector.apply(makeEvent(3, 'tool.started', { round: 1, id: 'call_stats_1', name: 'numeric_stats' }));
  projector.apply(makeEvent(4, 'tool.completed', {
    round: 1,
    id: 'call_stats_1',
    name: 'numeric_stats',
    result: { count: 3, mean: 12, std: 1.632993 }
  }));
  projector.apply(makeEvent(5, 'model.turn_completed', {
    round: 1,
    tool_calls: 1,
    usage: { input_tokens: 140, output_tokens: 45 }
  }));
  projector.apply(makeEvent(6, 'model.requested', { round: 2, provider: 'anthropic', model: 'claude-sonnet-4' }));
  projector.apply(makeEvent(7, 'model.text_delta', { round: 2, text: 'The mean is 12 and std is 1.63.' }));
  projector.apply(makeEvent(8, 'model.turn_completed', {
    round: 2,
    tool_calls: 0,
    usage: { input_tokens: 180, output_tokens: 22 }
  }));
  projector.apply(makeEvent(9, 'run.completed', {}));

  const state = projector.getState();
  assert.equal(state.tools.length, 1);
  assert.equal(state.tools[0].key, 'run-m1-001:1:call_stats_1');
  assert.equal(state.tools[0].status, 'succeeded');
  assert.deepEqual(state.tools[0].result, { count: 3, mean: 12, std: 1.632993 });
  assert.equal(state.tools[0].artifactHandle, null);
  assert.equal(state.artifacts.length, 0);
  assert.equal(state.run.usage.inputTokens, 320);
  assert.equal(state.run.usage.outputTokens, 67);
  assert.equal(state.run.rounds.length, 2);
  assert.equal(state.run.rounds[0].toolCalls, 1);
  assert.equal(state.run.rounds[1].toolCalls, 0);
});

test('Native Engine M1 projector preserves partial text and tool traces on failed, cancelled, and interrupted runs', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');

  for (const terminal of [
    { kind: 'run.failed', payload: { code: 'provider_timeout' }, expectedStatus: 'failed', expectedBot: 'failed' },
    { kind: 'run.cancelled', payload: { code: 'user_cancelled' }, expectedStatus: 'cancelled', expectedBot: 'cancelled' },
    { kind: 'run.interrupted', payload: { reason: 'writer_lost' }, expectedStatus: 'interrupted', expectedBot: 'interrupted' }
  ]) {
    const projector = win.AthenaEngineAdapter.createNativeV1Projector({ sessionId: 'sess-m1-001' });
    projector.apply(makeEvent(1, 'run.started', { message: 'Run analysis' }));
    projector.apply(makeEvent(2, 'model.requested', { round: 1, provider: 'openai', model: 'gpt-5' }));
    projector.apply(makeEvent(3, 'model.text_delta', { round: 1, text: 'Partial output before stop.' }));
    projector.apply(makeEvent(4, 'tool.started', { round: 1, id: 'call_1', name: 'numeric_stats' }));
    projector.apply(makeEvent(5, 'tool.failed', { round: 1, id: 'call_1', name: 'numeric_stats', code: 'invalid_input' }));
    projector.apply(makeEvent(6, terminal.kind, terminal.payload));

    const state = projector.getState();
    assert.equal(state.run.status, terminal.expectedStatus);
    assert.equal(state.run.botStatus, terminal.expectedBot);
    assert.equal(state.messages[1].text, 'Partial output before stop.');
    assert.equal(state.messages[1].partial, true);
    assert.equal(state.timeline.find(entry => entry.message?.role === 'assistant').status, 'partial');
    assert.equal(state.timeline.at(-1).kind, terminal.expectedStatus === 'failed' ? 'error' : 'task-completion');
    assert.equal(state.timeline.at(-1).status, terminal.expectedStatus);
    assert.equal(state.tools[0].status, 'failed');
    assert.equal(state.tools[0].errorCode, 'invalid_input');
  }
});

test('Native Engine M1 projector enforces deduplication, gap replay detection, and unknown version/kind diagnostics', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({
    dbId: 'db-1',
    sessionId: 'sess-m1-001'
  });

  // Unknown version rejected with diagnostic
  const badVer = projector.apply(makeEvent(1, 'run.started', { message: 'hi' }, { version: 2 }));
  assert.equal(badVer.applied, false);
  assert.equal(badVer.reason, 'unknown_version');

  // Valid seq 1
  assert.equal(projector.apply(makeEvent(1, 'run.started', { message: 'hi' })).applied, true);
  // Duplicate seq 1 dropped
  const dupRes = projector.apply(makeEvent(1, 'run.started', { message: 'hi' }));
  assert.equal(dupRes.applied, false);
  assert.equal(dupRes.reason, 'duplicate');
  // Sequence gap (seq 3 when expecting 2) triggers needsReplayFrom = 1
  const gapRes = projector.apply(makeEvent(3, 'model.text_delta', { round: 1, text: 'skipped' }));
  assert.equal(gapRes.applied, false);
  assert.equal(gapRes.reason, 'gap');
  assert.equal(gapRes.needsReplayFrom, 1);
  assert.equal(projector.getState().needsReplayFrom, 1);

  // Unknown kind at contiguous seq 2 advances cursor and records diagnostic
  const unknownRes = projector.apply(makeEvent(2, 'future.event_v2', { foo: 'bar' }));
  assert.equal(unknownRes.applied, false);
  assert.equal(unknownRes.reason, 'unknown_kind');
  assert.equal(projector.getCursor(), 2);

  // Wrong session ignored without error
  const wrongSess = projector.apply(makeEvent(3, 'run.completed', {}, { session_id: 'other-session' }));
  assert.equal(wrongSess.applied, false);
  assert.equal(wrongSess.reason, 'wrong_session');

  const codes = [...projector.getState().diagnostics.map(d => d.code)];
  assert.deepEqual(codes, ['unknown_version', 'sequence_gap', 'unknown_kind']);
});

test('Native desktop validates scoped event identities and never displays fragmented hidden analysis', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({ sessionId: 'sess-m1-001' });
  for (const identity of [{ session_id: undefined }, { run_id: '' }, { task_id: 'other' }, { bot_id: 'invalid bot ID' }]) {
    assert.equal(projector.apply(makeEvent(1, 'run.started', { message: 'Invalid' }, identity)).reason, 'invalid_identity');
    assert.equal(projector.getCursor(), 0);
  }
  projector.apply(makeEvent(1, 'run.started', { message: 'Prompt' }));
  let seq = 1;
  const secret = 'private clue';
  for (const text of 'Start<THINK style=">">' + secret + '<analysis>hidden</analysis></think > end. <thinking/>literal < 4.<thi') {
    projector.apply(makeEvent(++seq, 'model.text_delta', { round: 1, text }));
    assert.doesNotMatch(projector.getState().messages.map(message => message.text).join(' '), /private|hidden|<thi/i);
  }
  projector.apply(makeEvent(++seq, 'run.failed', { code: 'provider_timeout' }));
  const assistant = projector.getState().messages[1];
  assert.equal(assistant.text, 'Start end. literal < 4.');
  assert.equal(assistant.partial, true);
});

test('Native desktop restores the captured desktop journal and exact tool result', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const { events } = require('./native-journal-fixture.json');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({ sessionId: events[0].session_id });
  for (const event of events) assert.equal(projector.apply(event).applied, true, event.kind);
  const state = projector.getState();
  assert.equal(state.lastAppliedSeq, events.length);
  assert.equal(state.run.status, 'succeeded');
  assert.equal(state.messages[0].text, events[0].payload.message.content);
  assert.equal(state.messages.length, 2);
  assert.match(state.messages[1].text, /5\.0/);
  assert.deepEqual(state.tools[0].result, { count: 3, min: 2, max: 10, mean: 5 });
  assert.equal(state.artifacts.length, 0);
  assert.deepEqual({ ...state.run.usage }, { inputTokens: 473, outputTokens: 179 });
});

test('Native desktop restores a persisted non-Chief actor and rejects changes to the run identity', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({ sessionId: 'sess-m1-001' });
  const actor = { bot_id: 'statistics.bot', task_id: '90fb15fd-eca7-4581-8224-e1c66520f5bd', run_id: 'bca113ea-343d-4435-a516-c450005643af' };
  assert.equal(projector.apply(makeEvent(1, 'run.started', { message: { role: 'user', content: 'Bot request' } }, actor)).applied, true);
  assert.equal(projector.apply(makeEvent(2, 'model.text_delta', { round: 1, text: 'Wrong task' }, { ...actor, task_id: 'another-task' })).reason, 'run_identity_changed');
  assert.equal(projector.apply(makeEvent(3, 'model.text_delta', { round: 1, text: 'Recorded reply' }, actor)).applied, true);
  projector.apply(makeEvent(4, 'run.completed', { round: 1 }, actor));
  assert.equal(projector.getState().messages[1].speakerBotId, actor.bot_id);
  assert.equal(projector.getState().messages[1].text, 'Recorded reply');
  assert.equal(projector.getState().run.taskId, actor.task_id);
  assert.equal(projector.getCursor(), 4);
});

test('Native desktop deduplicates usage by round and closes unconfirmed tools without creating receipts', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({ sessionId: 'sess-m1-001' });
  projector.apply(makeEvent(1, 'run.started', { message: 'Prompt' }));
  projector.apply(makeEvent(2, 'model.requested', { round: 1, provider: 'ollama', model: 'local-model' }));
  const usage = { input_tokens: 12, output_tokens: 0 };
  projector.apply(makeEvent(3, 'model.turn_completed', { round: 1, usage, tool_calls: 0 }));
  projector.apply(makeEvent(4, 'model.turn_completed', { round: 1, usage, tool_calls: 0 }));
  const tool = { round: 1, name: 'descriptive_stats', id: 'stats' };
  assert.equal(projector.apply(makeEvent(5, 'tool.completed', { ...tool, result: { mean: 2 } })).reason, 'unmatched_tool_receipt');
  projector.apply(makeEvent(6, 'tool.started', tool));
  assert.equal(projector.apply(makeEvent(7, 'tool.completed', tool)).reason, 'missing_tool_result');
  projector.apply(makeEvent(8, 'run.completed', { round: 1, usage, tool_calls: 0 }));
  const state = projector.getState();
  assert.equal(state.run.usage.inputTokens, 12);
  assert.equal(state.run.usage.outputTokens, 0);
  assert.equal(state.tools.length, 1);
  assert.equal(state.tools[0].status, 'stopped');
  assert.equal(state.tools[0].result, null);
  assert.equal(state.tools[0].artifactHandle, null);
  assert.equal(state.artifacts.length, 0);
});

test('Native Team attributes exact child receipts and keeps missing outcomes unknown', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({ sessionId: 'sess-m1-001' });
  const children = ['worker-a', 'worker-b'].map((bot, i) => ({
    bot_id: bot, bot_revision: 1, session_id: 'child-session-' + i,
    task_id: 'child-task-' + i, run_id: 'child-run-' + i
  }));
  projector.apply(makeEvent(1, 'run.started', { message: { role: 'user', content: 'Team check' } }));
  projector.apply(makeEvent(2, 'model.requested', { round: 1, provider: 'ollama', model: 'local-model', context_policy: 'team-v1' }));
  const tool = { round: 1, id: 'call-team', name: 'delegate_team' };
  projector.apply(makeEvent(3, 'tool.started', { ...tool, team: { depth: 1, max_parallel: 2, children } }));
  assert.equal(projector.getState().run.mode, 'team');
  assert.deepEqual(Array.from(projector.getState().tools[0].members, member => member.state), ['delegated', 'delegated']);
  projector.apply(makeEvent(4, 'tool.completed', { ...tool, result: { children: [
    { ...children[0], state: 'run.completed', result: { text: 'Public <think>hidden</think>result.' } },
    { ...children[1], task_id: 'unmatched-task', state: 'run.completed', result: { text: 'Mismatched result' } }
  ] } }));
  projector.apply(makeEvent(5, 'run.interrupted', { reason: 'writer_lost' }));
  const state = projector.getState();
  assert.equal(state.tools[0].members[0].text, 'Public result.');
  assert.equal(state.tools[0].members[1].state, 'unreported');
  assert.equal(state.tools[0].members[1].text, null);
  assert.equal(state.artifacts.length, 0);
  assert.deepEqual(Array.from(state.tasks.slice(1), task => [task.id, task.parentTaskId, task.workerRunId, task.status, task.dependencies.length]), [
    ['child-task-0', 'run-m1-001', 'child-run-0', 'succeeded', 0],
    ['child-task-1', 'run-m1-001', 'child-run-1', 'unreported', 0]
  ]);
  assert.deepEqual(Array.from(state.timeline, entry => [entry.seq, entry.kind, entry.status]), [
    [1, 'message', 'complete'],
    [3, 'tool-invocation', 'running'],
    [3, 'agent-delegation', 'delegated'],
    [3, 'agent-delegation', 'delegated'],
    [4, 'tool-result', 'succeeded'],
    [4, 'agent-status', 'succeeded'],
    [4, 'message', 'complete'],
    [5, 'agent-status', 'unreported'],
    [5, 'task-completion', 'interrupted']
  ]);
  const result = state.timeline.find(entry => entry.message?.role === 'assistant');
  assert.equal(result.botId, 'worker-a');
  assert.equal(result.workerRunId, 'child-run-0');
  assert.equal(result.message.text, 'Public result.');
});

test('Native streamed Markdown renders unfinished math and excludes external media', () => {
  const win = createWindow();
  loadScript(win, 'ui/markdown.js');
  const { render } = win.AthenaMarkdown;
  assert.match(render('$$ x'), /\$\$ x/);
  const output = render('[Source](https://example.invalid/) ![Figure](https://example.invalid/chart.png)', { externalMedia: false });
  assert.match(output, /Source.*Figure/);
  assert.doesNotMatch(output, /<a |<img /);
});

test('AthenaEngineAdapter resolves legacy-pi vs native-m1 capabilities and approval aliases', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const { resolveCapabilities } = win.AthenaEngineAdapter;

  const legacy = resolveCapabilities({
    mode: 'runtime',
    capabilities: { decideApproval: true }
  });
  assert.equal(legacy.engineKind, 'legacy-pi');
  assert.equal(legacy.approvals, true);
  assert.equal(legacy.multiBotDelegation, true);
  assert.equal(legacy.mcp, true);
  assert.equal(legacy.mentionRouting, false);

  const nativeM1 = resolveCapabilities({
    mode: 'runtime',
    engineKind: 'native-m1',
    activeModel: 'openai/gpt-5-mini',
    capabilities: ['native_v1', 'numeric_tool', 'decide_approval']
  });
  assert.equal(nativeM1.engineKind, 'native-m1');
  assert.equal(nativeM1.singleAgent, true);
  assert.equal(nativeM1.multiBotDelegation, false);
  assert.equal(nativeM1.numericTool, true);
  assert.equal(nativeM1.approvals, true);
  assert.equal(nativeM1.mcp, false);
  assert.equal(nativeM1.plugins, false);
  assert.equal(nativeM1.skills, false);
  assert.equal(nativeM1.browserLinks, false);
  assert.equal(nativeM1.files, false);
  assert.equal(nativeM1.activeModel, 'openai/gpt-5-mini');
  const desktop = { engineKind: 'native', capabilities: { descriptiveStats: true }, activeModel: 'local-model' };
  assert.equal(resolveCapabilities({ ...desktop, modelTools: true }).numericTool, true);
  assert.equal(resolveCapabilities({ ...desktop, modelTools: false }).numericTool, false);
});

test('AthenaResearchTeam gates modes, tools, specialist attribution, and Direct Bot Focus honestly by capability', () => {
  const win = createWindow(`<!doctype html><html><body>
    <div id="athena-codex">
      <section id="ac-sidebar-team"></section>
      <div id="ac-mode-switcher"></div>
      <div id="ac-bot-direct-banner" hidden></div>
      <nav id="ac-inspector-nav">
        <button data-inspector-tab="team">Team</button>
        <button data-inspector-tab="flow">Flow</button>
        <button data-inspector-tab="results">Results</button>
        <button data-inspector-tab="tools">Tools</button>
      </nav>
      <button id="ac-panel-expand" data-action="toggle-panel-expand"></button>
      <div id="ac-inspector-team-slot"></div>
      <div id="ac-inspector-tools-slot"></div>
    </div>
  </body></html>`);
  loadScript(win, 'ui/engine-adapter.js');
  loadScript(win, 'ui/research-team.js');

  const root = win.document.getElementById('athena-codex');
  const api = win.AthenaResearchTeam.mount(root, {
    getSnapshot: () => ({
      mode: 'runtime',
      engineKind: 'native-m1',
      activeModel: 'openai/gpt-5-mini',
      capabilities: ['native_v1', 'numeric_tool'],
      run: { status: 'running' },
      tasks: [{ id: 'run-m1-001', parentTaskId: null, title: 'CSV statistics run', status: 'running' }]
    })
  });

  assert.equal(root.dataset.engineKind, 'native-m1');
  assert.equal(root.querySelector('#ac-mode-switcher').hidden, true);
  assert.equal(root.querySelectorAll('#ac-sidebar-team [data-art-bot]').length, 1);
  assert.match(root.querySelector('#ac-inspector-tools-slot').textContent, /Descriptive statisticsReady/);
  assert.equal(root.querySelectorAll('#ac-inspector-tools-slot button:not([disabled])').length, 0);
  api.destroy();
  assert.equal(root.dataset.engineKind, undefined);
});

test('native bot focus stays independent of delegation scope, member choices and replay', () => {
  const win = createWindow('<div id="athena-codex"><section id="ac-sidebar-team"></section><div id="ac-mode-switcher"></div><div id="ac-bot-direct-banner"></div><div id="ac-inspector-team-slot"></div></div>');
  loadScript(win, 'ui/engine-adapter.js');
  loadScript(win, 'ui/research-team.js');
  const root = win.document.querySelector('#athena-codex');
  const alice = { id: 'persisted-analyst', name: 'Data Analyst', role: 'worker', revision: 4, enabled: true, model: 'analysis-v4' };
  let snapshot = { mode: 'runtime', engineKind: 'native-m1', projectId: 'p', teamMode: 'team',
    capabilities: ['native_v1','team_mode','bot_registry','bot_direct'], bots: [alice],
    teamOptions: [{ id: alice.id, name: alice.name, selected: false }] };
  const membership = [];
  const api = win.AthenaResearchTeam.mount(root, {
    nativeDesktop: true, getSnapshot: () => snapshot,
    onTeamMemberChange: (id, checked) => membership.push([id, checked]),
    onModeChange: value => { snapshot = { ...snapshot, teamMode: value }; api.update(snapshot); }
  });
  api.update(snapshot);
  const active = {...snapshot, tasks:[{id:'r',runId:'r',botId:'chief',mode:'team',status:'running'}]};
  api.update(active);
  assert.doesNotMatch(root.querySelector('#ac-sidebar-team [data-art-bot="chief"]').textContent,/Coordinating/);
  api.update({...active,tools:[{runId:'r',name:'delegate_team',members:[{botId:alice.id}]}]});
  assert.match(root.querySelector('#ac-sidebar-team [data-art-bot="chief"]').textContent,/Coordinating/);
  api.update(snapshot);
  const select = root.querySelector('#ac-mode-select');
  assert.deepEqual(Array.from(select.options, option => option.textContent), ['This bot only', 'Allow team delegation']);
  assert.equal(select.value, 'team');
  root.querySelector('[data-art-bot="persisted-analyst"]').click();
  assert.equal(api.getActiveBot().id, alice.id);
  assert.deepEqual(membership, []);
  assert.match(root.querySelector('#ac-bot-direct-banner').textContent, /Messages go to Data Analyst/);
  const check = root.querySelector('[data-art-team-member]');
  check.checked = true;
  check.dispatchEvent(new win.Event('change', { bubbles: true }));
  assert.deepEqual(membership, [[alice.id, true]]);
  api.setMode('single');
  api.update({ ...snapshot, run: { status: 'succeeded' } });
  assert.equal(api.getActiveBot().id, alice.id);
  assert.equal(root.querySelector('[data-art-team-member]'), null);
  api.update({ ...snapshot, projectId: 'other', bots: [] });
  assert.equal(api.getActiveBot(), null);
  api.destroy();
});

test('U8 PR #41 defect remediation: authentic Rust M1 NDJSON trace, usage dedupe, missing session_id, project isolation, cancel tool settlement, full gap recovery, and reasoning/secret redaction', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const adapter = win.AthenaEngineAdapter;

  // Honest bridge status: never claims live Tauri Native Bridge until attached
  const bridge = adapter.getBridgeStatus();
  assert.equal(bridge.nativeBridgeConnected, false);
  assert.equal(bridge.status, 'backend_pending');

  // Authentic Rust crates/athena-runtime/src/lib.rs NDJSON event stream (2 rounds: tool + final answer)
  const rustNdjson = [
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 1, kind: 'run.started', payload: { message: 'Compute stats for [2, 4, 6]' } }),
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 2, kind: 'model.requested', payload: { round: 1, provider: 'ollama', model: 'qwen2.5:7b' } }),
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 3, kind: 'tool.started', payload: { round: 1, id: 'call_0', name: 'numeric_stats' } }),
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 4, kind: 'tool.completed', payload: { round: 1, id: 'call_0', name: 'numeric_stats', result: { count: 3, mean: 4, variance: 2.666667 } } }),
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 5, kind: 'model.turn_completed', payload: { round: 1, usage: { input_tokens: 110, output_tokens: 30 }, tool_calls: 1 } }),
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 6, kind: 'model.requested', payload: { round: 2, provider: 'ollama', model: 'qwen2.5:7b' } }),
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 7, kind: 'model.text_delta', payload: { round: 2, text: '<think>private chain</think>Mean is 4. Key sk-live1234567890abcdef hidden.' } }),
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 8, kind: 'model.turn_completed', payload: { round: 2, usage: { input_tokens: 150, output_tokens: 20 }, tool_calls: 0 } }),
    // Same round 2 usage repeated on run.completed must NOT double-count tokens!
    JSON.stringify({ version: 1, session_id: 's-rust-1', run_id: 'r-rust-1', bot_id: 'chief', task_id: 'r-rust-1', seq: 9, kind: 'run.completed', payload: { round: 2, usage: { input_tokens: 150, output_tokens: 20 }, tool_calls: 0 } })
  ].join('\n');

  const p1 = adapter.createNativeV1Projector({ dbId: 'rust-db', projectId: 'proj-1', sessionId: 's-rust-1' });
  const res = p1.applyNdjson(rustNdjson);
  assert.equal(res.appliedCount, 9);
  const st1 = p1.getState();
  assert.equal(st1.run.usage.inputTokens, 260, 'Round 2 usage must not be double counted');
  assert.equal(st1.run.usage.outputTokens, 50);
  assert.equal(st1.messages[1].text.includes('private chain'), false, 'Hidden <think> block must be stripped');
  assert.equal(st1.messages[1].text.includes('sk-live1234567890abcdef'), false, 'API key must be redacted');
  assert.match(st1.messages[1].text, /Mean is 4\./);
  assert.equal(st1.artifacts.length, 0);

  // Missing session_id & wrong project_id rejected explicitly
  assert.equal(p1.apply({ version: 1, session_id: '', run_id: 'r', bot_id: 'chief', task_id: 'r', seq: 10, kind: 'run.started', payload: {} }).reason, 'missing_session_id');
  assert.equal(p1.apply({ version: 1, project_id: 'other-proj', session_id: 's-rust-1', run_id: 'r', bot_id: 'chief', task_id: 'r', seq: 10, kind: 'run.started', payload: {} }).reason, 'wrong_project');

  // Cancel settles still-running tool (no zombie spinner)
  const p2 = adapter.createNativeV1Projector({ sessionId: 's-cancel' });
  p2.apply({ version: 1, session_id: 's-cancel', run_id: 'r-c', bot_id: 'chief', task_id: 'r-c', seq: 1, kind: 'run.started', payload: { message: 'Run' } });
  p2.apply({ version: 1, session_id: 's-cancel', run_id: 'r-c', bot_id: 'chief', task_id: 'r-c', seq: 2, kind: 'tool.started', payload: { round: 1, id: 'call_x', name: 'numeric_stats' } });
  p2.apply({ version: 1, session_id: 's-cancel', run_id: 'r-c', bot_id: 'chief', task_id: 'r-c', seq: 3, kind: 'run.cancelled', payload: { code: 'user_cancelled' } });
  assert.equal(p2.getState().tools[0].status, 'cancelled');
  assert.equal(p2.getState().tools[0].errorCode, 'user_cancelled');

  // Full multi-event gap recovery via applyReplayBatch
  const p3 = adapter.createNativeV1Projector({ sessionId: 's-gap' });
  p3.apply({ version: 1, session_id: 's-gap', run_id: 'r-g', bot_id: 'chief', task_id: 'r-g', seq: 1, kind: 'run.started', payload: { message: 'Gap test' } });
  // Seq 4 arrives early -> gap from 1 to target 4
  assert.equal(p3.apply({ version: 1, session_id: 's-gap', run_id: 'r-g', bot_id: 'chief', task_id: 'r-g', seq: 4, kind: 'run.completed', payload: {} }).reason, 'gap');
  assert.equal(p3.getState().needsReplayFrom, 1);
  // Partial replay (seq 2 only) MUST NOT clear needsReplayFrom before target seq 4 is reached
  p3.apply({ version: 1, session_id: 's-gap', run_id: 'r-g', bot_id: 'chief', task_id: 'r-g', seq: 2, kind: 'model.requested', payload: { round: 1, provider: 'ollama', model: 'm' } });
  assert.equal(p3.getState().needsReplayFrom, 1);
  // Full replay batch fills 3 & 4 -> clears needsReplayFrom cleanly
  const replay = p3.applyReplayBatch([
    { version: 1, session_id: 's-gap', run_id: 'r-g', bot_id: 'chief', task_id: 'r-g', seq: 4, kind: 'run.completed', payload: {} },
    { version: 1, session_id: 's-gap', run_id: 'r-g', bot_id: 'chief', task_id: 'r-g', seq: 3, kind: 'model.text_delta', payload: { round: 1, text: 'Recovered.' } }
  ]);
  assert.equal(replay.appliedCount, 2);
  assert.equal(replay.needsReplayFrom, null);
  assert.equal(p3.getState().run.status, 'succeeded');
  assert.equal(p3.getState().messages[1].text, 'Recovered.');
});

test('Scoped research evidence, selected manuscript editions, palette focus and schedule draft preservation', () => {
  const win = createWindow(`<!doctype html><html><body><div id="athena-codex">
    <div id="knowledge-slot"></div><div id="hyra-slot"></div><div id="paper-slot"></div>
    </div></body></html>`);
  win.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  for (const file of ['knowledge','settings','command-palette','hyra-workspace','paper-studio','workspace-hub'])
    loadScript(win, 'ui/' + file + '.js');
  const root = win.document.getElementById('athena-codex');
  const scope = {projectId:'project-rc',sessionId:'session-a'};
  const knowledge = win.AthenaKnowledge.mount(root.querySelector('#knowledge-slot'), { projectId: scope.projectId });
  root.querySelector('[name="note-title"]').value = 'Operator calibration note';
  root.querySelector('[name="note-body"]').value = 'Measurements use millivolts.';
  root.querySelector('.akn-note-form').dispatchEvent(new win.Event('submit', { bubbles:true, cancelable:true }));
  const operatorNote = knowledge.getState().sources.find(source => source.title === 'Operator calibration note');
  assert.ok(operatorNote);
  const unrelated = {createdBy:{projectId:'other'},title:'Unrelated work'};
  const book = {createdBy:scope,title:'Windowing method',level:'observation'};
  const report = {plan:{objective:'Analyze selected signal',stages:['Measure RMS']}};
  const hyra = win.AthenaHyraWorkspace.mount(root.querySelector('#hyra-slot'), {
    getSnapshot: () => scope, getResearchFlow: () => ({...scope,report}), getKnowledgeState: () => knowledge.getState(),
    getResearchState: () => ({...scope,snapshot:{schemaVersion:1,projectId:scope.projectId,books:[unrelated,book]}})
  });
  assert.match(root.querySelector('#hyra-slot').textContent,/Analyze selected signal/);
  hyra.setTab('books');
  assert.match(root.querySelector('#hyra-slot').textContent,/Windowing method/);
  assert.match(root.querySelector('#hyra-slot').textContent,/Project sources.*Operator calibration note/);
  assert.doesNotMatch(root.querySelector('#hyra-slot').textContent,/Unrelated work|RC low-pass filter · Brief/);
  hyra.update({...scope,sessionId:'session-b'});
  assert.doesNotMatch(root.querySelector('#hyra-slot').textContent,/Windowing method/);
  assert.match(root.querySelector('#hyra-slot').textContent,/Operator calibration note/);
  hyra.update({projectId:'other',sessionId:'another-session'});
  assert.doesNotMatch(root.querySelector('#hyra-slot').textContent,/Operator calibration note/);
  hyra.destroy();

  let expanded = false;
  const paper = win.AthenaPaperStudio.mount(root.querySelector('#paper-slot'), {
    getSnapshot: () => scope, onStudioToggle: v => { expanded = v; }
  });
  const toggle = root.querySelector('[data-aps-action="toggle-studio"]');
  paper.setStudioExpanded(true);
  assert.equal(expanded,false);
  const edition = {...scope,documentId:'ms-1',title:'Motor activity',version:'3',text:'Observed signal.',
    evidence:[{sourceId:'emg-csv',version:1}],review:{status:'in_review'}};
  paper.selectEdition(edition);
  assert.equal(expanded,false);
  toggle.click();
  assert.equal(expanded,true);
  const panes = root.querySelector('#paper-slot .aps-three-pane');
  assert.equal(panes.childElementCount,3);
  assert.match(panes.textContent,/Observed signal/);
  assert.match(panes.textContent,/emg-csv · v1/);
  paper.update({...scope,events:[{kind:'model.text_delta'}]});
  assert.equal(expanded,true);
  assert.equal(root.querySelector('#paper-slot .aps-three-pane'),panes);
  paper.selectEdition({...edition,version:'4'});
  assert.equal(expanded,false);
  paper.setStudioExpanded(true);
  paper.update({...scope,sessionId:'session-b'});
  assert.equal(expanded,false);
  assert.equal(toggle.disabled,true);
  paper.destroy();

  // Defect 3: Command Palette focus works while Settings modal is open (Settings focusin trap yields)
  const settings = win.AthenaSettings.mount(root);
  const palette = win.AthenaCommandPalette.mount(root, {
    getSnapshot: () => ({ mode: 'runtime' }),
    getBots: () => [{ id: 'chief', name: 'Chief', caption: 'Coordinator' }]
  });
  settings.open('models');
  assert.equal(settings.isOpen(), true);
  palette.open();
  assert.equal(palette.isOpen(), true);
  assert.equal(root.dataset.commandPaletteOpen, 'true');
  const paletteInput = root.querySelector('#acp-search-input');
  paletteInput.focus();
  // Dispatch focusin on document to exercise settings.js focusin trap
  win.document.dispatchEvent(new win.Event('focusin', { bubbles: true }));
  assert.equal(win.document.activeElement, paletteInput, 'Settings focus trap must not steal focus from Command Palette input');
  palette.close(false);
  assert.equal(root.dataset.commandPaletteOpen, undefined);
  palette.destroy();

  // Defect 1 + Defect 4: WorkspaceHub reads real knowledge.sources AND preserves Scheduler draft across snapshots
  const hub = win.AthenaWorkspaceHub.mount(root, {
    getSnapshot: () => ({ mode: 'runtime' }),
    getKnowledgeState: () => knowledge.getState(),
    getBots: () => [{ id: 'chief', name: 'Chief' }, { id: 'paper-explorer', name: 'Paper Explorer' }]
  });
  assert.doesNotMatch(root.querySelector('#awh-memory-slot').textContent, /[0-9]+ sources/);

  root.dataset.settingsOpen = 'true';
  const titleInput = root.querySelector('[data-awh-sched-form] [name="title"]');
  titleInput.value = 'Weekly EMG literature digest';
  titleInput.focus();
  // Fire multiple streaming workspace snapshot updates while Settings is open
  hub.update({ mode: 'runtime', run: { status: 'running' }, tasks: [{ id: 't1', status: 'running' }] });
  hub.update({ mode: 'runtime', run: { status: 'succeeded' }, tasks: [{ id: 't1', status: 'succeeded' }] });
  const afterInput = root.querySelector('[data-awh-sched-form] [name="title"]');
  assert.equal(afterInput, titleInput, 'Scheduler input element must not be destroyed on snapshot update');
  assert.equal(afterInput.value, 'Weekly EMG literature digest', 'Scheduler draft text must survive snapshots');
  assert.equal(win.document.activeElement, titleInput, 'Scheduler input focus must survive snapshots');

  hub.destroy();
  settings.destroy();
  knowledge.destroy();
});


test('Native publication actions bind measurements, mission approval, writing and export to exact editions and active conversation', async () => {
  const win = createWindow(), host = win.document.querySelector('#athena-codex');
  loadScript(win,'ui/native-research-actions.js');
  loadScript(win,'ui/native-results.js');
  const projectId = 'lab', sessionId = 'chat', calls = [];
  const edition = (name, media_type = 'application/json') => ({name,project:projectId,version:1,sha256:'a'.repeat(64),media_type,size:234});
  const csv = edition('signal.csv','text/csv'), metrics = edition('emg-metrics.json'), plan = edition('experiment-plan.json');
  const mission = '12345678-abcd-4abc-8abc-123456789abc', paper = 'paper-' + mission;
  const manifest = edition('mission-'+mission+'-manifest.json'), proposal = edition('mission-'+mission+'-1-proposal.json');
  const checkpoint = edition('mission-'+mission+'-1-checkpoint.json');
  const received = edition(paper+'-receipt.json'), draft = edition(paper+'-refine.txt','text/plain'), source = edition('discovery-crossref.json');
  const assessed = {input:plan,worker:{bot:'a',result:{mean:2}},reviewer:{bot:'r',result:{mean:2}},reproduced:true,hypothesis_supported:true};
  const status = phase => ({phase,manifest:{receipt:manifest,data:{id:mission,title:'Review signal'}},
    iterations:[{number:1,proposal:{receipt:proposal,data:{note:{text:'Compare the registered target.'}}},checkpoint:phase==='goal_met'?{receipt:checkpoint}:null}]});
  const catalog = [
    [csv,'condition,time_s,amplitude_mv\nA,0,1'],
    [metrics,{schema_version:1,input:csv,synthetic:true,window_samples:32,conditions:{A:{samples:32,rms_mv:2,window_rms_mv:[2]}}}],
    [plan,{input:{goal:'Compare RMS',units:'mV',expected_mean:2,tolerance:0.1}}],
    [checkpoint,{approval:edition('approved.json'),assessed}],
    [received,{id:paper,status:'human_review_required',draft_claims_verified:false,frozen_inputs:edition(paper+'-inputs.json'),
      evidence:edition(paper+'-evidence.json'),latest_draft:draft,reviewed_draft:draft,decisions:[{draft,review:edition(paper+'-review.txt','text/plain')}],stages:[]}],
    [source,{papers:[]}]
  ];
  const capabilities = {numericMission:true,emgAnalysis:true,paperWriting:true,paperExport:true};
  const bots = [['chief','overall'],['engineering-bot','mission'],['data-analyst','worker'],['research-verifier','reviewer'],['paper-explorer','worker']].map(([id,role])=>({project:projectId,id,name:id,role,enabled:true,revision:1}));
  let workflowBots;
  let selected = sessionId, changes = 0, timeoutSeconds = 45, maxTokens = 1024;
  const executionScope = () => ({lead:null,members:(workflowBots || bots).filter(b=>b.id!=='chief').map(b=>({botId:b.id,revision:b.revision})),
    allowDelegation:true,timeoutSeconds,maxTokens,costLimit:'local_only'});
  const result = win.AthenaNativeResults.mount(host,{
    getContext:() => ({projectId,sessionId:selected,bots,workflowBots,capabilities,timeoutSeconds,maxTokens,executionScope}),failure:e=>e.message,onCommitted:()=>changes++,
    invoke:async (name,args) => {
      calls.push({name,args});
      if (name === 'publication_list') return {editions:catalog.map(([r])=>r)};
      if (name === 'publication_read') {
        const [receipt,body] = catalog.find(([r])=>r.name===args.name);
        return {receipt,text:typeof body === 'string' ? body : JSON.stringify(body),truncated:false};
      }
      assert.equal(args.projectId,projectId); assert.equal(args.sessionId,sessionId);
      assert.deepEqual(args.scope,executionScope());
      if (name === 'numeric_mission' || name === 'paper_write') {
        assert.equal(args.timeoutSeconds,timeoutSeconds);
        assert.equal(args.maxTokens,maxTokens);
      } else {
        assert.ok(!Object.hasOwn(args,'timeoutSeconds'));
        assert.ok(!Object.hasOwn(args,'maxTokens'));
      }
      if (name === 'emg_analyze') return {input:csv,metrics,figure:edition('emg-condition-rms.svg','image/svg+xml'),
        windows:edition('emg-windows.csv','text/csv'),verification:edition('emg-computation-check.json'),summary:edition('emg-summary.txt','text/plain')};
      if (name === 'numeric_mission') return args.action.kind==='plan_emg' ? plan :
        status({propose:'approval_required',approve:'approved',run:'goal_met'}[args.action.kind]);
      if (name === 'paper_write') return {receipt:received};
      if (name === 'paper_export') return {files:[edition('reviewed.tex','text/plain')]};
      throw new Error(name);
    }
  });
  const turn = () => new Promise(resolve => setImmediate(resolve));
  const field = label => [...host.querySelectorAll('.ac-research-actions label')].find(n => n.firstElementChild.textContent===label)?.lastElementChild;
  const click = async name => {
    const b = [...host.querySelectorAll('button')].find(btn=>btn.textContent===name);
    assert.ok(b,'Missing button '+name); b.click(); await turn();
  };
  result.show(projectId,true,true,false,false);
  await turn();
  result.openEdition(csv); await turn();
  await click('Analyze selected CSV');
  assert.equal(calls.filter(c=>c.name==='emg_analyze').length,0);
  field('Sample provenance').value='synthetic';
  await click('Analyze selected CSV');
  assert.equal(calls.at(-1).args.synthetic,true);
  assert.equal(calls.at(-1).args.source.sha256,csv.sha256);
  await click('Open emg-metrics.json · v1');
  field('Condition').value='A'; field('Research goal').value='Compare RMS';
  field('Expected mean window RMS (mV)').value='2'; field('Tolerance (mV)').value='0.1';
  assert.equal(field('Worker').value,'data-analyst'); assert.equal(field('Independent reviewer').value,'research-verifier');
  field('Worker').value='paper-explorer'; field('Worker').dispatchEvent(new win.Event('change'));
  field('Worker').dispatchEvent(new win.Event('focus')); assert.equal(field('Worker').value,'paper-explorer');
  workflowBots=bots.filter(bot=>bot.id==='paper-explorer');
  await click('Register hypothesis'); assert.equal(calls.filter(c=>c.name==='numeric_mission').length,0);
  workflowBots=undefined; field('Independent reviewer').dispatchEvent(new win.Event('focus'));
  await click('Register hypothesis');
  assert.equal(calls.at(-1).args.action.source.name,metrics.name);
  await click('Open experiment-plan.json · v1');
  field('Mission title').value='Review signal'; assert.equal(field('Overall coordinator').value,'chief'); assert.equal(field('Mission planner').value,'engineering-bot');
  assert.equal(field('Mission time budget in seconds').value,'45');
  assert.equal(field('Mission time budget in seconds').max,'45');
  field('Mission time budget in seconds').value = '30';
  await click('Request mission proposal');
  assert.equal(calls.at(-1).args.action.kind,'propose');
  assert.equal(calls.at(-1).args.action.timeout_seconds,30);
  timeoutSeconds=25; maxTokens=512;
  assert.ok(![...host.querySelectorAll('button')].some(b=>b.textContent==='Run approved experiment'));
  field('Reason for approval').value='Review the registered condition';
  await click('Approve this proposal');
  assert.equal(calls.at(-1).args.action.proposal_sha256,proposal.sha256);
  await click('Run approved experiment');
  assert.equal(calls.at(-1).args.action.kind,'run');
  await click('Open recorded checkpoint');
  field('Manuscript title').value='EMG results'; assert.equal(field('Planner').value,'chief'); assert.equal(field('Writer').value,'paper-explorer'); assert.equal(field('Reviewer').value,'research-verifier'); assert.equal(field('Figure author').value,'');
  await click('Load project editions');
  field('discovery-crossref.json · v1').checked = true;
  await click('Write and review manuscript');
  assert.equal(calls.at(-1).args.plan.name,plan.name);
  assert.equal(calls.at(-1).args.sources[0].sha256,source.sha256);
  await click('Open '+received.name+' · v1');
  await click('Export reviewed edition');
  assert.equal(calls.at(-1).args.receipt.name,received.name);
  assert.equal(changes,7);
  selected='different';
  await click('Export reviewed edition');
  assert.equal(changes,7);
  result.show(projectId,true,true,false,false);
  await turn();
  assert.equal(host.querySelector('.ac-research-actions'),null);
});

test('workflow continuation requires the exact edition and keeps the originating chat run through replay', () => {
  const win = createWindow();
  loadScript(win,'ui/engine-adapter.js');
  const projectId = 'emg';
  const receipt = (name,version) => ({project:projectId,name,version,sha256:'a'.repeat(64),size:12,session:null,run:null,media_type:'application/json'});
  const metrics = receipt('emg-metrics.json',3), source = {...receipt('recording.csv',2),media_type:'text/csv'};
  const checkpoint = receipt('mission-bf27820a-0494-4769-b1ac-84bc8657c50b-1-checkpoint.json',1);
  const project = events => {
    const projector = win.AthenaEngineAdapter.createNativeV1Projector({projectId,sessionId:'sess-m1-001'});
    for (const event of events) assert.ok(projector.apply(event).applied,event.kind);
    return JSON.parse(JSON.stringify(projector.getState()));
  };
  const emg = [
    makeEvent(1,'run.started',{message:'Compare the synthetic EMG conditions.'}),
    makeEvent(2,'workflow.started',{stage:'emg_analysis',source:{name:source.name,version:source.version,sha256:source.sha256}}),
    makeEvent(3,'run.completed',{workflowReceipt:{editions:[metrics,source],next:{kind:'register_hypothesis',receipt:metrics}}}),
  ];
  const extra = {run_id:'numeric-result',task_id:'numeric-result'};
  const follow = (next,kind='run.completed') => project([...emg,makeEvent(4,'run.started',{message:'Run the approved experiment.'},extra),
    makeEvent(5,kind,{workflowReceipt:{editions:[checkpoint],next}},extra)]);
  const next = {kind:'continue_manuscript',receipt:checkpoint,analysis:metrics};
  const saved = follow(next);
  assert.equal(saved.messages[0].workflow.source.name,source.name);
  assert.equal(saved.artifacts[0].runId,saved.messages[0].runId);
  assert.equal(saved.artifacts[1].next,undefined);
  assert.deepEqual(saved.artifacts[2].next,next);
  assert.equal(saved.artifacts[2].runId,extra.run_id);
  assert.deepEqual(follow(next),saved);
  for (const invalid of [{...next,receipt:{...checkpoint,version:2}}, {...next,analysis:{...metrics,project:'other'}},
      {...next,kind:'run_approved'}, {...next,kind:'unknown'}]) {
    assert.equal(follow(invalid).artifacts[2].next,undefined);
  }
  assert.equal(follow(next,'run.cancelled').artifacts.length,2);
});

test('research task lifecycle binds producer identities, revisions and project publications across replay', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const projector = () => win.AthenaEngineAdapter.createNativeV1Projector({projectId:'p',sessionId:'sess-m1-001'});
  const receipt = {project:'p',name:'emg-metrics.json',version:1,sha256:'a'.repeat(64),size:3,media_type:'application/json',session:null,run:null};
  const analyst = {operation:'emg_analysis',botId:'analyst',botRevision:2,sessionId:'analysis-session',runId:'analysis-run',taskId:'analysis-task',delegated:true};
  const lead = {operation:'literature_search',botId:'chief',botRevision:1,sessionId:'sess-m1-001',runId:'run-m1-001',taskId:'literature-task',delegated:false};
  const journal = [
    makeEvent(1,'run.started',{message:'EMG and relevant literature'}),
    makeEvent(2,'workflow.started',{stage:'emg_analysis',source:receipt}),
    makeEvent(3,'workflow.task_started',analyst),
    makeEvent(4,'workflow.task_started',lead),
    makeEvent(5,'workflow.task_completed',{...analyst,editions:[receipt]}),
    makeEvent(6,'workflow.task_failed',{...lead,code:'paper_source_unavailable'}),
    makeEvent(7,'run.completed',{workflowReceipt:{editions:[receipt]}})
  ];
  const p = projector();
  journal.slice(0,3).forEach(event => assert.equal(p.apply(event).applied,true));
  assert.equal(p.apply(journal[5]).reason,'gap');
  assert.equal(p.getState().tasks.length,2);
  journal.slice(3).forEach(event => assert.equal(p.apply(event).applied,true));
  assert.equal(p.apply(journal[4]).reason,'duplicate');
  const state = p.getState();
  const [direct,worker,lookup] = state.tasks;
  assert.equal(direct.status,'succeeded');
  assert.equal(worker.status,'succeeded');
  assert.equal(worker.parentTaskId,direct.id);
  assert.equal(worker.botId,'analyst');
  assert.equal(worker.editions[0].sha256,receipt.sha256);
  assert.equal(worker.terminalSeq,5);
  assert.equal(lookup.status,'failed');
  assert.equal(lookup.delegated,false);
  assert.equal(lookup.errorCode,'paper_source_unavailable');
  assert.equal(state.messages.length,1);
  assert.equal(state.teamResults.length,0);
  assert.equal(state.artifacts.length,1);
  const published = state.timeline.filter(entry => entry.kind === 'artifact');
  assert.deepEqual(Array.from(published, entry => [entry.seq, entry.runId, entry.taskId, entry.botId, entry.workerRunId]), [
    [5, 'run-m1-001', 'analysis-task', 'analyst', 'analysis-run']
  ]);
  const replayed = projector();
  journal.forEach(event => replayed.apply(event));
  assert.deepEqual(JSON.parse(JSON.stringify(replayed.getState().tasks)),JSON.parse(JSON.stringify(state.tasks)));
  assert.deepEqual(JSON.parse(JSON.stringify(replayed.getState().timeline)),JSON.parse(JSON.stringify(state.timeline)));

  const bad = projector();
  let seq = 0;
  const apply = (kind,payload) => bad.apply(makeEvent(++seq,kind,payload));
  apply('run.started',{message:'EMG'});
  assert.equal(apply('workflow.task_started',analyst).applied,false);
  apply('workflow.started',{stage:'emg_analysis',source:receipt});
  assert.equal(apply('workflow.task_started',{...analyst,delegated:false}).applied,false);
  assert.equal(apply('workflow.task_started',{...analyst,sessionId:lead.sessionId}).applied,false);
  assert.equal(apply('workflow.task_started',{...lead,botId:'analyst'}).applied,false);
  assert.equal(apply('workflow.task_started',analyst).applied,true);
  assert.equal(apply('workflow.task_started',{...analyst,taskId:'other'}).applied,false);
  assert.equal(apply('workflow.task_started',{...analyst,operation:'literature_search',taskId:'other'}).applied,false);
  for (const change of [{botId:'another'}, {botRevision:1}, {sessionId:'foreign'}, {runId:'wrong'}, {taskId:'another'},
    {editions:[{...receipt,project:'foreign'}]}, {editions:[{...receipt,sha256:'invalid'}]},
    {editions:[{...receipt,run:'foreign'}]}, {editions:[]}, {editions:[receipt,receipt]}]) {
    assert.equal(apply('workflow.task_completed',{...analyst,editions:[receipt],...change}).applied,false);
  }
  assert.equal(apply('workflow.task_failed',{...analyst,code:'unexpected private detail'}).applied,false);
  assert.equal(apply('workflow.task_cancelled',{...analyst,code:'cancelled'}).applied,true);
  assert.equal(apply('workflow.task_completed',{...analyst,editions:[receipt]}).applied,false);
  assert.equal(apply('workflow.task_started',lead).applied,true);
  apply('run.interrupted',{reason:'writer_lost'});
  assert.equal(bad.getState().tasks[1].status,'cancelled');
  assert.equal(bad.getState().tasks[2].status,'unreported');
  assert.equal(bad.getState().artifacts.length,0);
});

test('actual Rust EMG registry, measured editions and cancelled literature task replay into the native Inspector', () => {
  const win = createWindow();
  loadScript(win,'ui/engine-adapter.js');
  const events = JSON.parse(fs.readFileSync(path.join(UI_ROOT,'../../docs/integration/evidence/emg-delegated-tool-events.json'),'utf8'));
  const p = win.AthenaEngineAdapter.createNativeV1Projector({projectId:'p',sessionId:'s'});
  for (const event of events) assert.equal(p.apply(event).applied,true);
  const state = p.getState();
  assert.equal(state.tasks.length,3);
  const [,analysis,literature] = state.tasks;
  assert.equal(analysis.status,'succeeded');
  assert.equal(analysis.editions.length,5);
  assert.equal(analysis.botId,'data-analyst');
  assert.equal(analysis.editions.find(receipt => receipt.name === 'emg-condition-rms.svg').sha256,'c9cce74f7ef596feeafa47f4fa9acc307498f52576b48f6bc67cbc7d9460f5b6');
  assert.equal(literature.status,'cancelled');
  assert.equal(literature.botId,'paper-explorer');
  assert.equal(literature.editions.length,0);
  assert.equal(state.messages.at(-1).role,'status');
  assert.equal(state.messages.at(-1).speakerBotId,null);
  assert.equal(state.messages.some(entry => entry.speakerBotId === literature.botId || entry.speakerBotId === analysis.botId),false);
});

test('manuscript model stages bind real child sessions and keep editorial disposition distinct from successful execution', () => {
  const win = createWindow();
  loadScript(win,'ui/engine-adapter.js');
  const p = win.AthenaEngineAdapter.createNativeV1Projector({projectId:'p',sessionId:'sess-m1-001'});
  const plan = {name:'experiment-plan.json',version:1,sha256:'a'.repeat(64)};
  const lead = {operation:'paper_outline',botId:'chief',botRevision:1,sessionId:'outline-s',runId:'outline-r',taskId:'outline-task',delegated:false};
  const review = {operation:'paper_review',botId:'research-verifier',botRevision:3,sessionId:'review-s',runId:'review-r',taskId:'review-task',delegated:true};
  const revision = {...review,operation:'paper_review_revision',sessionId:'revision-s',runId:'revision-r',taskId:'revision-task'};
  const edition = task => ({project:'p',name:task.operation+'.txt',version:1,sha256:'f'.repeat(64),size:6,media_type:'text/plain',run:task.runId,session:task.sessionId});
  const actors = [{id:'research-verifier',revision:3,name:'Research Verifier'}];
  let seq = 0;
  const apply = (kind,payload) => p.apply(makeEvent(++seq,kind,payload)).applied;
  apply('run.started',{message:'Draft a paper.'});
  assert.equal(apply('workflow.started',{stage:'paper_writing',source:plan}),true);
  assert.equal(apply('workflow.task_started',{...lead,operation:'emg_analysis'}),false);
  assert.equal(apply('workflow.task_started',{...lead,runId:'run-m1-001',sessionId:'sess-m1-001'}),false);
  assert.equal(apply('workflow.task_started',lead),true);
  assert.equal(apply('workflow.task_completed',{...lead,editions:[edition(lead)]}),true);
  assert.equal(apply('workflow.task_started',{...review,inputEditions:[{...edition(lead),sha256:'a'.repeat(64)}]}),false);
  assert.equal(apply('workflow.task_started',{...review,inputEditions:[{...edition(lead),project:'foreign'}]}),false);
  assert.equal(apply('workflow.task_started',{...review,inputEditions:[edition(lead)]}),true);
  assert.equal(apply('workflow.task_completed',{...review,editions:[edition(review)],editorialStatus:'accepted'}),false);
  assert.equal(apply('workflow.task_completed',{...review,editions:[edition(lead)],editorialStatus:'rejected'}),false);
  assert.equal(apply('workflow.task_completed',{...review,editions:[edition(review)],editorialStatus:'rejected'}),true);
  assert.equal(apply('workflow.task_started',{...revision,inputEditions:[edition(lead),edition(review)]}),true);
  assert.equal(apply('workflow.task_completed',{...revision,editions:[edition(revision)],editorialStatus:'human_review_required'}),true);
  const [,outline,initial,final] = p.getState().tasks;
  assert.deepEqual([...initial.dependencies],[lead.taskId]);
  assert.deepEqual([...final.dependencies],[lead.taskId,review.taskId]);
  assert.equal(win.AthenaEngineAdapter.describeWorkflowTask(outline,actors).participants,'Chief');
  assert.equal(win.AthenaEngineAdapter.describeWorkflowTask(initial,actors).status,'Completed · Draft rejected');
  assert.equal(win.AthenaEngineAdapter.describeWorkflowTask(final,actors).status,'Completed · Human review required');
  assert.equal(win.AthenaEngineAdapter.describeWorkflowTask(final,actors).title,'Revised manuscript review');
  assert.equal(p.getState().messages.length,1);
});

test('reopened native manuscript journal projects each actual producer, dependency and rejected review', () => {
  const win = createWindow();
  loadScript(win,'ui/engine-adapter.js');
  const events = JSON.parse(fs.readFileSync(path.join(UI_ROOT,'../../docs/integration/evidence/manuscript-stage-events.json'),'utf8'));
  const p = win.AthenaEngineAdapter.createNativeV1Projector({projectId:'study',sessionId:'study-chat'});
  for (const event of events) assert.equal(p.apply(event).applied,true,event.kind);
  const tasks = p.getState().tasks.filter(task => task.operation);
  assert.equal(tasks.length,8);
  assert.deepEqual(Array.from(tasks,task => task.dependencies.length),[0,1,2,3,3,2,3,2]);
  for (const task of tasks) {
    assert.equal(task.status,'succeeded');
    assert.ok(task.editions.every(file => file.session === task.workerSessionId && file.run === task.workerRunId));
  }
  const review = tasks.find(task => task.operation === 'paper_review');
  const revision = tasks.find(task => task.operation === 'paper_revision');
  assert.ok(revision.dependencies.includes(review.id));
  assert.equal(tasks.at(-1).editorialStatus,'rejected');
  assert.equal(review.editorialStatus,'rejected');
});

test('failed MCP calls expose the audit pinned to the same project, session and run', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const start = makeEvent(1,'run.started',{message:'Run a local MCP tool'});
  const projector = win.AthenaEngineAdapter.createNativeV1Projector({projectId:'project',sessionId:start.session_id});
  projector.apply(start);
  const audit = {project:'project',session:start.session_id,run:start.run_id,name:'mcp-call-' + start.run_id + '.json',
    version:1,sha256:'a'.repeat(64),size:128,media_type:'application/json'};
  projector.apply(makeEvent(2,'run.failed',{code:'outcome_unknown',workflowReceipt:{editions:[audit,
    {...audit,session:'another-session'},{...audit,name:'record.json'}]}}));
  assert.equal(projector.getState().artifacts.length,1);
  assert.equal(projector.getState().artifacts[0].receipt.name,audit.name);
});

test('a direct research call restores its tool and edition without inventing a chat or model turn', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const p = win.AthenaEngineAdapter.createNativeV1Projector({projectId:'proj-alpha'});
  const name = 'analyze_attached_csv';
  const receipt = {project:'proj-alpha',name:'output.json',version:1,media_type:'application/json',
    size:12,sha256:'a'.repeat(64),session:'sess-m1-001',run:'run-m1-001'};
  const result = {mean:7.5};
  const batch = [
    makeEvent(1,'run.started',{source:'direct',tool:name}),
    makeEvent(2,'tool.started',{source:'direct',name,argumentsSha256:'b'.repeat(64)}),
    makeEvent(3,'run.completed',{source:'direct',name,result,workflowReceipt:{editions:[receipt,{...receipt,session:'foreign'}]}})
  ];
  p.applyReplayBatch(batch);
  const state = p.getState();
  assert.equal(state.diagnostics.length,0);
  assert.equal(state.messages.length,0);
  assert.equal(state.tools[0].result.mean,7.5);
  assert.equal(state.tools[0].status,'succeeded');
  assert.equal(state.artifacts.length,1);
  assert.equal(state.artifacts[0].receipt.sha256,receipt.sha256);
  assert.equal(state.run.rounds.length,0);
});

test('MCP audit artifacts must match the completed call project, session and run', () => {
  const win = createWindow();
  loadScript(win, 'ui/engine-adapter.js');
  const audit = {project:'proj-alpha',name:'mcp-call-00000000-0000-4000-8000-000000000000.json',
    version:1,media_type:'application/json',size:15,sha256:'c'.repeat(64),session:'sess-m1-001',run:'run-m1-001'};
  for (const [candidate, expected] of [[audit,1],[{...audit,run:'other'},0],[{...audit,project:'other'},0]]) {
    const p = win.AthenaEngineAdapter.createNativeV1Projector({projectId:'proj-alpha'});
    const call = {round:1,id:'call',name:'mcp_1_double'};
    p.applyReplayBatch([makeEvent(1,'run.started',{message:'Double 19.'}),
      makeEvent(2,'tool.started',call),makeEvent(3,'tool.completed',{...call,result:{audit:candidate}})]);
    assert.equal(p.getState().artifacts.length,expected);
  }
});
