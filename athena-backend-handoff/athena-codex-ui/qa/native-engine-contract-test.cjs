'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const UI_ROOT = path.resolve(__dirname, '..');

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
  return win;
}

function loadScript(win, relPath) {
  const code = fs.readFileSync(path.join(UI_ROOT, relPath), 'utf8');
  vm.runInContext(code, vm.createContext(win), { filename: relPath });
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

  // Engine dataset & mode gating on Native M1
  assert.equal(root.dataset.engineKind, 'native-m1');
  const options = Array.from(root.querySelectorAll('#ac-mode-select option'));
  assert.equal(options.find(o => o.getAttribute('value') === 'single').hasAttribute('disabled'), false);
  assert.equal(options.find(o => o.getAttribute('value') === 'team').hasAttribute('disabled'), true);
  assert.equal(options.find(o => o.getAttribute('value') === 'autonomous').hasAttribute('disabled'), true);

  // Tools tab reflects M1 capabilities honestly
  const toolsText = root.querySelector('#ac-inspector-tools-slot').textContent;
  assert.match(toolsText, /Numeric Statistics Tool/);
  assert.match(toolsText, /Enabled/);
  assert.match(toolsText, /openai\/gpt-5-mini/);
  assert.match(toolsText, /Unavailable on M1/);
  const enabledToolButtons = Array.from(root.querySelectorAll('#ac-inspector-tools-slot button:not([disabled])'));
  assert.equal(enabledToolButtons.length, 0);

  // Specialist bots do not claim execution on M1
  const analystLabel = root.querySelector('[data-art-bot="data-analyst"] small').textContent;
  assert.equal(analystLabel, 'Single-agent mode (M1)');

  // Selecting a bot discloses that mention routing is not connected yet
  root.querySelector('[data-art-bot="data-analyst"]').click();
  const banner = root.querySelector('#ac-bot-direct-banner');
  assert.equal(banner.hidden, false);
  assert.match(banner.textContent, /Display focus only/);
  assert.match(banner.textContent, /Bot routing is not connected yet; prompts are handled by Chief/);

  // When a future host advertises mention_routing, banner updates accordingly
  api.update({
    mode: 'runtime',
    engineKind: 'native-m1',
    capabilities: ['native_v1', 'numeric_tool', 'mention_routing'],
    run: { status: 'idle' },
    tasks: []
  });
  assert.match(root.querySelector('#ac-bot-direct-banner').textContent, /Direct routing active via connected host/);

  api.destroy();
  assert.equal(root.dataset.engineKind, undefined);
});
