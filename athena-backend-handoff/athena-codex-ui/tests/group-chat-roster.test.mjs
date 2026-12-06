import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import test from 'node:test';
import vm from 'node:vm';

const require = createRequire(new URL('../qa/package.json', import.meta.url));
const { parseHTML } = require('linkedom');
const source = new vm.Script(
  readFileSync(new URL('../ui/group-chat-roster.js', import.meta.url), 'utf8'),
  { filename: 'ui/group-chat-roster.js' }
);
const plain = value => JSON.parse(JSON.stringify(value));
const settle = () => new Promise(resolve => setImmediate(resolve));

function fixture(storage = new Map(), { shell = false, timers = { setTimeout, clearTimeout } } = {}) {
  const rootId = shell ? 'athena-codex' : 'workspace';
  const page = parseHTML(`
    <html><body><main id="${rootId}">
      <aside class="ac-sidebar-content">
        <a id="existing-nav">Workspace navigation</a>
        ${shell ? '<div id="ac-sidebar-team"></div><div id="ac-live-projects"></div>' : ''}
      </aside>
      <div class="ac-conversation-inner">
        <article id="existing-chat">Original conversation</article>
        ${shell ? '<div id="ac-pi-transcript" class="ac-pi-transcript"></div><div id="ac-connected-activity"></div>' : ''}
      </div>
    </main></body></html>
  `);
  const { document } = page;
  const localStorage = {
    getItem: key => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, String(value)),
    removeItem: key => storage.delete(key)
  };
  // LinkeDOM's window proxy shares unknown properties with the Node global.
  const window = Object.create(page.window, {
    localStorage: { value: localStorage },
    AthenaGroupChatRoster: { writable: true },
    AthenaApp: { writable: true },
    requestAnimationFrame: { value: setImmediate },
    cancelAnimationFrame: { value: clearImmediate }
  });
  const context = vm.createContext({
    window, document, localStorage, console,
    Event: window.Event, CustomEvent: window.CustomEvent,
    AbortController, URL, MutationObserver: window.MutationObserver, queueMicrotask,
    ...timers
  });
  source.runInContext(context);
  const root = document.getElementById(rootId);
  const find = selector => {
    const node = root.querySelector(selector);
    assert.ok(node, 'Expected ' + selector);
    return node;
  };
  const fire = (node, type) => node.dispatchEvent(new window.Event(type, { bubbles: true, cancelable: true }));
  return {
    document, window, root, find, fire, storage,
    api: window.AthenaGroupChatRoster,
    click: selector => fire(find(selector), 'click')
  };
}

function fakeTimers() {
  let nextId = 0;
  const callbacks = new Map();
  return {
    timers: {
      setTimeout(callback) {
        callbacks.set(++nextId, callback);
        return nextId;
      },
      clearTimeout(id) { callbacks.delete(id); }
    },
    get pending() { return callbacks.size; },
    async poll() {
      assert.equal(callbacks.size, 1);
      const [[id, callback]] = callbacks;
      callbacks.delete(id);
      await callback();
    }
  };
}

function snapshot() {
  return {
    projectId: 'p1',
    sessionId: 's1',
    rooms: [
      { id: 's1', title: 'Engineering room', projectId: 'p1' },
      { id: 's2', title: 'Review room', projectId: 'p1' },
      { id: 's3', title: 'Other project room', projectId: 'p2' }
    ],
    bots: [
      { id: 'chief', name: 'Chief Supervisor', role: 'Coordinator' },
      { id: 'analyst', name: 'Evidence Analyst', role: 'Research' }
    ],
    tasks: [{ id: 't1', botId: 'analyst', title: 'Verify provenance', status: 'running' }],
    messages: [
      { id: 'm1', role: 'user', text: 'Review the source data' },
      { id: 'm2', role: 'assistant', speakerBotId: 'chief', text: 'Scope confirmed', model: 'model-receipt', reasoningEffort: 'high' },
      { id: 'm3', role: 'assistant', speakerBotId: 'analyst', text: 'Checking records' }
    ]
  };
}

function setField(field, value) {
  // LinkeDOM's select.value has a getter only.
  if (field.localName === 'select') {
    for (const option of field.options) option.toggleAttribute('selected', option.value === value);
  } else {
    field.value = value;
  }
}

test('renders rooms, bot tasks and messages and leaves existing shell nodes intact on destroy', () => {
  const { api, root, find, click } = fixture();
  const initial = snapshot();
  const injectedText = '<img src=x onerror="alert(1)">';
  initial.messages[0].text = injectedText;
  const opened = [];
  let notify;
  let unsubscribed = 0;
  const sidebar = find('#existing-nav');
  const conversation = find('#existing-chat');
  const view = api.mount(root, {
    getSnapshot: () => initial,
    openRoom: id => opened.push(id),
    subscribe(callback) {
      notify = callback;
      return () => { unsubscribed += 1; };
    }
  });
  const roster = find('.ac-sidebar-content .agr-roster');
  const thread = find('.ac-conversation-inner .agr-thread');
  assert.match(roster.textContent, /Engineering room/);
  assert.match(roster.textContent, /Review room/);
  assert.doesNotMatch(roster.textContent, /Other project room/);
  assert.match(roster.textContent, /Chief Supervisor/);
  assert.match(roster.textContent, /Verify provenance/);
  assert.equal(thread.hidden, true);
  click('[data-agr-room="s1"]');
  assert.equal(thread.hidden, false);
  assert.match(thread.textContent, /Scope confirmed/);
  assert.match(thread.textContent, /Checking records/);
  assert.ok(thread.textContent.includes(injectedText));
  const headers = [...thread.querySelectorAll('.agr-message > header')];
  assert.deepEqual(headers.map(header => header.querySelector('strong')?.textContent),
    ['You', 'Chief Supervisor', 'Evidence Analyst']);
  assert.deepEqual(headers.slice(1).map(header => [
    header.querySelector('.agr-avatar[aria-hidden="true"]')?.textContent,
    header.querySelector('.agr-role')?.textContent
  ]), [['CS', 'Coordinator'], ['EA', 'Research']]);
  assert.equal(thread.querySelector('img, script, [onerror], [onclick]'), null);
  click('[data-agr-room="s2"]');
  assert.deepEqual(opened, ['s2']);
  assert.equal(find('.agr-thread h2').textContent, 'Engineering room');

  const updated = {
    ...initial,
    sessionId: 's2',
    messages: [{ id: 'm4', role: 'user', text: 'Follow-up question' }]
  };
  notify(updated);
  assert.equal(find('.agr-thread h2').textContent, 'Review room');
  assert.match(find('.agr-thread').textContent, /Follow-up question/);
  assert.doesNotMatch(find('.agr-thread').textContent, /Scope confirmed/);
  assert.equal(root.querySelectorAll('.agr-roster').length, 1);
  assert.equal(root.querySelectorAll('.agr-thread').length, 1);
  view.destroy();
  assert.equal(unsubscribed, 1);
  assert.equal(root.querySelector('.agr-roster, .agr-thread'), null);
  assert.equal(find('#existing-nav'), sidebar);
  assert.equal(find('#existing-chat'), conversation);
  notify(updated);
  assert.equal(root.querySelector('.agr-roster, .agr-thread'), null);
});

test('focuses a bot, counts off-view replies once, and marks them read when viewed', () => {
  const { api, root, find, click } = fixture();
  const initial = snapshot();
  const view = api.mount(root, { getSnapshot: () => initial });
  assert.equal(root.querySelector('.agr-unread'), null);
  click('[data-agr-room="s1"]');
  assert.equal(find('[data-agr-room="s1"]').getAttribute('aria-pressed'), 'true');
  assert.equal(find('[data-agr-bot="chief"]').getAttribute('aria-pressed'), 'false');
  click('[data-agr-bot="chief"]');
  assert.equal(find('[data-agr-bot="chief"]').getAttribute('aria-pressed'), 'true');
  assert.equal(find('[data-agr-room="s1"]').getAttribute('aria-pressed'), 'false');
  assert.match(find('.agr-thread').textContent, /Scope confirmed/);
  assert.doesNotMatch(find('.agr-thread').textContent, /Checking records/);
  assert.doesNotMatch(find('.agr-thread').textContent, /Review the source data/);

  const reply = { id: 'm4', role: 'assistant', speakerBotId: 'analyst', text: 'New evidence available' };
  const updated = { ...initial, messages: [...initial.messages, reply] };
  view.update(updated);
  view.update(updated);
  assert.equal(find('[data-agr-bot="analyst"] .agr-unread').textContent.trim(), '1');
  assert.doesNotMatch(find('.agr-thread').textContent, /New evidence available/);
  click('[data-agr-bot="analyst"]');
  assert.equal(find('[data-agr-bot="chief"]').getAttribute('aria-pressed'), 'false');
  assert.equal(find('[data-agr-bot="analyst"]').getAttribute('aria-pressed'), 'true');
  assert.match(find('.agr-thread').textContent, /New evidence available/);
  assert.doesNotMatch(find('.agr-thread').textContent, /Scope confirmed/);
  assert.equal(root.querySelector('.agr-unread'), null);
  view.update(updated);
  assert.equal(root.querySelector('.agr-unread'), null);
  click('[data-agr-room="s1"]');
  assert.equal(find('[data-agr-room="s1"]').getAttribute('aria-pressed'), 'true');
  assert.equal(find('[data-agr-bot="analyst"]').getAttribute('aria-pressed'), 'false');
  assert.match(find('.agr-thread').textContent, /Scope confirmed/);
  click('[data-agr-back]');
  assert.equal(find('[data-agr-room="s1"]').getAttribute('aria-pressed'), 'false');
  assert.equal(find('.agr-thread').hidden, true);
  view.destroy();
});

test('distinguishes working, waiting, verified and idle without inferring verification from success', () => {
  const { api, root, find } = fixture();
  const initial = snapshot();
  initial.bots.push(
    { id: 'reviewer', name: 'Independent Reviewer', role: 'Review' },
    { id: 'scribe', name: 'Lab Scribe', role: 'Recording' }
  );
  initial.tasks.push(
    { id: 't2', botId: 'reviewer', title: 'Approve supporting sources', status: 'verified' },
    { id: 't3', botId: 'scribe', title: 'Archive source notes', status: 'queued' },
    { id: 't4', botId: 'chief', title: 'Confirm study scope', status: 'succeeded' }
  );
  const view = api.mount(root, { getSnapshot: () => initial });
  for (const [bot, state] of [['analyst', 'working'], ['reviewer', 'verified'], ['scribe', 'waiting'], ['chief', 'idle']]) {
    const badge = find(`[data-agr-bot="${bot}"] .agr-state`);
    assert.equal(badge.dataset.status, state);
    assert.equal(badge.textContent, state);
  }
  assert.match(find('[data-agr-bot="chief"]').textContent, /Last task.*Confirm study scope/);
  view.destroy();
});

test('clears host-reported room unread on view and shows only fresh increases off view', () => {
  const { api, root, find, click } = fixture();
  const initial = snapshot();
  const reported = unreadCount => ({
    ...initial,
    rooms: initial.rooms.map(room => room.id === 's1' ? { ...room, unreadCount } : room)
  });
  const badge = '[data-agr-room="s1"] .agr-unread';
  const view = api.mount(root, { getSnapshot: () => reported(3) });
  assert.equal(find(badge).textContent, '3');
  click('[data-agr-room="s1"]');
  assert.equal(root.querySelectorAll(badge).length, 0);

  click('[data-agr-back]');
  view.update(reported(3));
  assert.equal(root.querySelectorAll(badge).length, 0);
  view.update(reported(5));
  assert.equal(find(badge).textContent, '2');

  click('[data-agr-room="s1"]');
  assert.equal(root.querySelectorAll(badge).length, 0);
  view.destroy();
});

test('validates and stores only the selected bot preference while preserving receipt badges', () => {
  const { api, root, window, find, fire, click, storage } = fixture();
  const initial = snapshot();
  const changes = [];
  const recordChange = event => changes.push(plain(event.detail));
  window.addEventListener('athena:bot-config-changed', recordChange);
  const beforeAnalyst = plain(api.getBotConfig('analyst') ?? null);
  const view = api.mount(root, { getSnapshot: () => initial });
  click('[data-agr-room="s1"]');
  click('[data-agr-config="chief"]');
  const form = find('[data-agr-editor]');
  const provider = find('[data-agr-editor] [name="provider"]');
  const model = find('[data-agr-editor] [name="model"]');
  const effort = find('[data-agr-editor] [name="reasoningEffort"]');
  assert.deepEqual(
    [...provider.options].map(option => option.value).filter(Boolean).sort(),
    ['anthropic', 'antigravity', 'gemini', 'local', 'openai']
  );
  assert.deepEqual([...effort.options].map(option => option.value), ['low', 'medium', 'high', 'xhigh']);

  setField(provider, 'local');
  setField(effort, 'medium');
  model.value = 'x'.repeat(4096);
  fire(form, 'submit');
  assert.equal(changes.length, 0);
  assert.equal(storage.size, 0);

  model.value = 'local-test-model';
  const unrecognizedProvider = form.ownerDocument.createElement('option');
  unrecognizedProvider.value = 'unknown-provider';
  provider.append(unrecognizedProvider);
  setField(provider, 'unknown-provider');
  fire(form, 'submit');
  assert.equal(changes.length, 0);
  assert.equal(storage.size, 0);

  const unrecognizedEffort = form.ownerDocument.createElement('option');
  unrecognizedEffort.value = 'unknown-effort';
  effort.append(unrecognizedEffort);
  setField(provider, 'local');
  setField(effort, 'unknown-effort');
  fire(form, 'submit');
  assert.equal(changes.length, 0);
  assert.equal(storage.size, 0);

  setField(effort, 'medium');
  fire(form, 'submit');
  const config = { provider: 'local', model: 'local-test-model', reasoningEffort: 'medium' };
  assert.deepEqual(changes, [{ botId: 'chief', config }]);
  assert.deepEqual(plain(api.getBotConfig('chief')), config);
  assert.deepEqual(plain(api.getBotConfig('analyst') ?? null), beforeAnalyst);

  const message = [...root.querySelectorAll('.agr-message')].find(node => node.textContent.includes('Scope confirmed'));
  assert.ok(message);
  assert.match(message.querySelector('.agr-model').textContent, /model-receipt/);
  assert.match(message.querySelector('.agr-effort').textContent, /high/);
  assert.doesNotMatch(message.textContent, /local-test-model/);
  const unknown = [...root.querySelectorAll('.agr-message')].find(node => node.textContent.includes('Checking records'));
  assert.ok(unknown);
  assert.equal(unknown.querySelector('.agr-model').textContent, 'Model unreported');
  assert.equal(unknown.querySelector('.agr-effort').textContent, 'Effort unreported');
  assert.ok([...storage.values()].some(value => value.includes('local-test-model')));
  view.destroy();

  const reload = fixture(storage);
  const reopened = reload.api.mount(reload.root, { getSnapshot: () => initial });
  reload.click('[data-agr-config="chief"]');
  assert.equal(reload.find('[data-agr-editor] [name="model"]').value, 'local-test-model');
  reopened.destroy();
  window.removeEventListener('athena:bot-config-changed', recordChange);
});

test('uses the supplied OAuth adapter for OpenAI sign-in and renders sanitized Antigravity status', async () => {
  const { api, root, find, fire, click } = fixture();
  const calls = [];
  const view = api.mount(root, {
    getSnapshot: snapshot,
    adapter: {
      async startProviderOAuth(...args) {
        calls.push(args);
      }
    },
    async getAntigravityEnvironment() {
      return {
        agyInstalled: true,
        pythonSdkInstalled: false,
        geminiApiKeyConfigured: true,
        agyPath: '/synthetic/private/agy',
        apiKey: 'SYNTHETIC-PRIVATE-STATUS-VALUE'
      };
    }
  });
  click('[data-agr-config="chief"]');
  click('[data-agr-oauth]');
  await settle();
  assert.deepEqual(calls, [['openai']]);

  const provider = find('[data-agr-editor] [name="provider"]');
  setField(provider, 'antigravity');
  fire(provider, 'change');
  await settle();
  const runtime = find('[data-agr-antigravity]');
  assert.match(runtime.textContent, /agy CLI[\s\S]*Detected/);
  assert.match(runtime.textContent, /Python SDK[\s\S]*Missing/);
  assert.match(runtime.textContent, /Gemini API key[\s\S]*Configured/);
  assert.doesNotMatch(root.innerHTML, /\/synthetic\/private\/agy|SYNTHETIC-PRIVATE-STATUS-VALUE/);
  view.destroy();
});

test('polls a mock OAuth flow and waits for a click before requesting its browser', async () => {
  const clock = fakeTimers();
  const { api, root, find, click, storage } = fixture(undefined, { timers: clock.timers });
  const calls = [];
  let status = 'pending';
  const view = api.mount(root, {
    getSnapshot: snapshot,
    adapter: {
      async startProviderOAuth(...args) {
        calls.push(['start', ...args]);
        return { id: 'test-flow', status: 'pending', authorizeUrl: 'https://auth.openai.com.example.invalid/signin' };
      },
      async getProviderOAuth(id) {
        calls.push(['poll', id]);
        return { status, browserReady: true };
      },
      async openProviderOAuthBrowser(id) { calls.push(['browser', id]); },
      async cancelProviderOAuth(id) { calls.push(['cancel', id]); }
    }
  });
  click('[data-agr-oauth]');
  await settle();
  assert.deepEqual(calls, [['start', 'openai']]);
  assert.match(find('.agr-notice').textContent, /Waiting for ChatGPT sign-in/);
  assert.equal(find('[data-agr-oauth]').disabled, true);
  assert.equal(find('.agr-auth-controls').querySelectorAll('a, [data-agr-browser]').length, 0);
  assert.doesNotMatch(root.innerHTML, /example\.invalid/);
  await clock.poll();
  assert.deepEqual(calls, [['start', 'openai'], ['poll', 'test-flow']]);
  assert.match(find('[data-agr-browser]').textContent, /Open sign-in in browser/);
  assert.doesNotMatch(find('.agr-notice').textContent, /Signed in/);

  click('[data-agr-browser]');
  await settle();
  assert.deepEqual(calls.at(-1), ['browser', 'test-flow']);
  assert.doesNotMatch(find('.agr-notice').textContent, /Signed in/);
  status = 'succeeded';
  await clock.poll();
  assert.deepEqual(calls.at(-1), ['poll', 'test-flow']);
  assert.match(find('.agr-notice').textContent, /Signed in with ChatGPT/);
  assert.equal(find('[data-agr-oauth]').disabled, false);
  assert.equal(root.querySelectorAll('[data-agr-browser], [data-agr-cancel-auth]').length, 0);
  assert.equal(clock.pending, 0);
  assert.equal(storage.size, 0);
  view.destroy();
  assert.equal(calls.some(([method]) => method === 'cancel'), false);
});

test('reports a mock OAuth failure and cancels a pending retry when unmounted', async () => {
  const clock = fakeTimers();
  const { api, root, find, click } = fixture(undefined, { timers: clock.timers });
  const cancelled = [];
  let started = 0;
  const view = api.mount(root, {
    getSnapshot: snapshot,
    adapter: {
      async startProviderOAuth() { return { id: 'test-flow-' + ++started, status: 'pending' }; },
      async getProviderOAuth() { return { status: 'failed' }; },
      async cancelProviderOAuth(id) { cancelled.push(id); }
    }
  });
  click('[data-agr-oauth]');
  await settle();
  await clock.poll();
  assert.match(find('.agr-notice').textContent, /sign-in failed/);
  assert.doesNotMatch(find('.agr-notice').textContent, /Signed in/);
  assert.equal(find('[data-agr-oauth]').disabled, false);
  assert.equal(clock.pending, 0);

  click('[data-agr-oauth]');
  await settle();
  assert.equal(clock.pending, 1);
  view.destroy();
  assert.deepEqual(cancelled, ['test-flow-2']);
  assert.equal(clock.pending, 0);
});

test('uses native delegated messages and requires evidence of group activity for fallback rooms', () => {
  const { api, root, find, click } = fixture();
  const initial = {
    ...snapshot(),
    rooms: [{ id: 's1', title: 'Engineering room', projectId: 'p1' }],
    sessions: [
      { id: 's1', title: 'Engineering room', projectId: 'p1' },
      { id: 'research', title: 'Research room', projectId: 'p1', groupChat: true },
      { id: 'solo', title: 'Private analysis', projectId: 'p1' },
      { id: 'direct', title: 'Direct bot', projectId: 'p1', botId: 'chief', groupChat: true },
      { id: 'foreign', title: 'Foreign research room', projectId: 'p2', groupChat: true }
    ],
    projects: [{ id: 'p1', researchWorkflow: true }],
    runs: [{ id: 'other-run', projectId: 'p2', sessionId: 'foreign', mode: 'team' }],
    timeline: [{
      kind: 'message',
      message: {
        id: 'native-1', role: 'assistant', speakerBotId: 'analyst', sessionId: 'child-session',
        text: 'Native delegated evidence', model: 'native-receipt', reasoningEffort: 'low'
      }
    }]
  };
  const view = api.mount(root, { getSnapshot: () => initial });
  assert.equal(root.querySelector('[data-agr-room="research"]'), null);
  assert.equal(root.querySelector('[data-agr-room="direct"]'), null);
  click('[data-agr-room="s1"]');
  assert.match(find('.agr-thread').textContent, /Native delegated evidence/);
  view.update({ ...initial, rooms: [] });
  assert.equal(root.querySelector('[data-agr-room]'), null);
  view.update({ ...initial, rooms: undefined });
  assert.match(find('[data-agr-room="research"]').textContent, /Research room/);
  assert.equal(root.querySelectorAll('[data-agr-room="s1"], [data-agr-room="solo"], [data-agr-room="direct"], [data-agr-room="foreign"]').length, 0);
  view.update({
    ...initial, rooms: undefined,
    runs: [{ id: 'team-run', projectId: 'p1', sessionId: 's1', mode: 'team' }]
  });
  assert.match(find('[data-agr-room="s1"]').textContent, /Engineering room/);
  view.destroy();
});

function hostedSnapshot() {
  const scope = { projectId: 'p1', sessionId: 's1', runId: 'run-1' };
  const worker = { ...scope, taskId: 'task-1', parentTaskId: 'parent-1', agentSessionId: 'worker-1', attemptId: 'attempt-1' };
  const foreign = {
    projectId: 'p2', sessionId: 's3', runId: 'run-2', taskId: 'task-foreign',
    parentTaskId: 'parent-foreign', agentSessionId: 'worker-foreign', attemptId: 'attempt-foreign'
  };
  return {
    mode: 'runtime',
    projectId: scope.projectId,
    sessionId: scope.sessionId,
    run: { id: scope.runId, status: 'succeeded' },
    sessionBound: true,
    projects: [{ id: 'p1', name: 'Research project', researchWorkflow: true }, { id: 'p2', name: 'Other project' }],
    sessions: [
      { id: 's1', projectId: 'p1', title: 'Research room' },
      { id: 's2', projectId: 'p1', title: 'Private analysis' },
      { id: 's3', projectId: 'p2', title: 'Foreign room', groupChat: true }
    ],
    agents: [
      { ...worker, id: 'reviewer', name: 'Independent Reviewer', role: 'reviewer', status: 'succeeded' },
      { ...foreign, id: 'reviewer-foreign', name: 'Foreign reviewer', role: 'reviewer', status: 'succeeded' }
    ],
    tasks: [{
      ...worker, id: 'task-1', title: 'Check report provenance',
      status: 'succeeded', dependencies: [], toolIds: [], artifactIds: []
    }, {
      ...foreign, id: 'task-foreign', title: 'Foreign task',
      status: 'succeeded', dependencies: [], toolIds: [], artifactIds: []
    }],
    attempts: [{
      ...worker, id: 'attempt-1', status: 'succeeded', fileIds: [],
      model: { provider: 'openai', modelId: 'recorded-reviewer-model', thinkingLevel: 'medium' },
      result: 'Validated the report provenance',
      prompt: 'Synthetic private worker instruction'
    }, {
      ...foreign, id: 'attempt-foreign', status: 'succeeded', fileIds: [], result: 'Foreign execution result'
    }]
  };
}

test('reads host agent attempts with recorded model metadata and masks unbound activity', () => {
  const { api, root, find, click } = fixture();
  const initial = hostedSnapshot();
  const view = api.mount(root, { getSnapshot: () => initial });
  click('[data-agr-room="s1"]');
  assert.match(find('.agr-roster').textContent, /Independent Reviewer/);
  assert.match(find('.agr-roster').textContent, /Check report provenance/);
  const message = find('.agr-message');
  assert.match(message.textContent, /Independent Reviewer/);
  assert.match(message.textContent, /Validated the report provenance/);
  assert.equal(message.querySelector('.agr-model').textContent, 'recorded-reviewer-model');
  assert.equal(message.querySelector('.agr-effort').textContent, 'medium');
  assert.doesNotMatch(root.innerHTML, /Foreign reviewer|Foreign task|Foreign execution result|Synthetic private worker instruction/);

  view.update({
    ...initial,
    sessionBound: false,
    timeline: [{
      kind: 'message',
      message: { id: 'stale-message', role: 'assistant', speakerBotId: 'reviewer', text: 'Stale transcript output' }
    }]
  });
  assert.doesNotMatch(find('.agr-roster').textContent, /Independent Reviewer/);
  assert.doesNotMatch(find('.agr-roster').textContent, /Check report provenance/);
  assert.doesNotMatch(find('.agr-thread').textContent, /Validated the report provenance|Stale transcript output/);
  assert.equal(root.querySelectorAll('.agr-message').length, 0);
  view.destroy();
});

test('mounts on legacy app readiness and follows scoped workspace and transcript publications', async () => {
  const { window, root, find, click } = fixture(undefined, { shell: true });
  let workspace = hostedSnapshot();
  root.dataset.projectId = workspace.projectId;
  root.dataset.sessionId = workspace.sessionId;
  root.dataset.sessionBound = 'true';
  const transcript = find('#ac-pi-transcript');
  transcript.innerHTML = `
    <article class="ac-pi-history-message ac-stream-message" data-stream-key="m-legacy" data-role="user">
      <strong>You</strong><p class="ac-stream-text">Check these published sources</p>
    </article>
    <section class="ac-stream-tool"><p class="ac-stream-text">Synthetic private tool diagnostics</p></section>
  `;
  window.AthenaApp = {
    getState: () => ({ workspace, piRuntime: { models: [] }, researchMode: 'research' })
  };
  assert.equal(root.querySelectorAll('.agr-roster').length, 0);
  window.dispatchEvent(new window.CustomEvent('athena:ready'));
  window.dispatchEvent(new window.CustomEvent('athena:ready'));
  assert.equal(root.querySelectorAll('.agr-roster').length, 1);
  assert.equal(root.querySelectorAll('.agr-thread').length, 1);
  click('[data-agr-room="s1"]');
  assert.match(find('.agr-roster').textContent, /Independent Reviewer/);
  assert.match(find('.agr-thread').textContent, /Check these published sources/);
  assert.match(find('.agr-thread').textContent, /Validated the report provenance/);
  assert.doesNotMatch(find('.agr-roster').textContent, /Private analysis|Foreign room|Foreign reviewer|Foreign task/);
  assert.doesNotMatch(find('.agr-thread').textContent, /Foreign execution result|Synthetic private tool diagnostics/);

  transcript.querySelector('.ac-stream-message .ac-stream-text').textContent = 'Updated scoped transcript';
  await settle();
  await settle();
  assert.match(find('.agr-thread').textContent, /Updated scoped transcript/);
  assert.doesNotMatch(find('.agr-thread').textContent, /Check these published sources/);

  // Legacy renderWorkspace republishes these attributes even when only binding changes.
  workspace = { ...workspace, sessionBound: false };
  root.dataset.sessionBound = 'false';
  root.dataset.projectId = workspace.projectId;
  root.dataset.sessionId = workspace.sessionId;
  transcript.hidden = true;
  await settle();
  await settle();
  assert.doesNotMatch(find('.agr-roster').textContent, /Independent Reviewer|Check report provenance/);
  assert.equal(find('.agr-thread').querySelectorAll('.agr-message').length, 0);
});

test('opens the hosted model-profile sign-in and reports unknown environment when absent', async () => {
  const { api, root, document, window, find, fire, click } = fixture();
  const calls = [];
  window.AthenaApp = {
    openSettings(tab) {
      calls.push(tab);
      const signIn = document.createElement('button');
      signIn.setAttribute('data-amp-oauth', 'openai');
      signIn.addEventListener('click', () => calls.push('profile sign-in'));
      document.getElementById('ast-provider-profiles-slot').append(signIn);
    }
  };
  const slot = document.createElement('div');
  slot.id = 'ast-provider-profiles-slot';
  document.body.append(slot);
  const view = api.mount(root, { getSnapshot: snapshot });
  click('[data-agr-config="chief"]');
  click('[data-agr-oauth]');
  await settle();
  assert.deepEqual(calls, ['models', 'profile sign-in']);

  const provider = find('[data-agr-editor] [name="provider"]');
  setField(provider, 'antigravity');
  fire(provider, 'change');
  await settle();
  const runtime = find('[data-agr-antigravity]');
  assert.equal(runtime.textContent.match(/Not checked/g)?.length, 3);
  view.destroy();
});
