import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const requireQa = createRequire(new URL('../qa/package.json', import.meta.url));
const { parseHTML } = requireQa('linkedom');
const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const sources = ['activity-labels', 'result-files', 'workflow-graph', 'hyra-workspace', 'side-view-workbench', 'autonomous-research-loop'];
const scripts = Object.fromEntries(sources.map(name => [name, read('../ui/' + name + '.js')]));
const markup = '<!doctype html><html><head><meta charset="utf-8"><link rel="icon" href="data:,"></head><body><main id="athena-codex" data-native-desktop="true">'
  + '<button id="ac-panel-toggle">Open Side View</button><div class="ac-composer-dock"></div></main></body></html>';
const scope = { projectId: 'research-lab', sessionId: 'signal-study' };
const otherScope = { ...scope, sessionId: 'other-conversation' };
const runId = 'current-request';
const historyId = 'saved-request';
const execution = { ...scope, runId, taskId: 'measure', parentTaskId: 'report', agentSessionId: 'analysis-worker' };
const task = (id, title, fields = {}) => ({
  ...scope, runId, id, title, status: 'running', dependencies: [], toolIds: [], artifactIds: [], ...fields,
});
const tasks = [
  task('report', 'Integrate measurements', { dependencies: ['measure', 'measure'], role: 'coordinator' }),
  task('measure', 'Calculate CSV statistics', { parentTaskId: 'report', attemptId: 'attempt-retry', role: 'analyst' }),
  task('review', 'Check source metadata', { parentTaskId: 'report', role: 'reviewer' }),
];
const attempts = [
  { ...execution, id: 'attempt-original', attemptId: 'attempt-original', status: 'failed', error: 'Original attempt hit a worker limit', fileIds: [] },
  { ...execution, id: 'attempt-retry', attemptId: 'attempt-retry', status: 'running', retryOfAttemptId: 'attempt-original', fileIds: [] },
];
const tools = [
  { ...execution, id: 'tool-old', attemptId: 'attempt-original', name: 'Extract observed statistics', status: 'succeeded', logs: [] },
  { ...execution, id: 'tool-retry', attemptId: 'attempt-retry', name: 'Validate revised statistics', status: 'running', logs: [] },
];
const processes = [
  { ...execution, id: 'process-old', processId: 'process-old', toolId: 'tool-old', attemptId: 'attempt-original',
    status: 'succeeded', job: { program: 'Calculate old sample' } },
  { ...execution, id: 'process-retry', processId: 'process-retry', toolId: 'tool-retry', attemptId: 'attempt-retry',
    status: 'timed_out', job: { program: 'Calculate revised sample' } },
];
const savedArtifact = { ...execution, id: 'host-result', version: 'result-v2', title: 'Saved sample statistics', kind: 'table',
  attemptId: 'attempt-original', toolId: 'tool-old', processId: 'process-old', status: 'ready', evidence: [],
  review: { status: 'unreviewed', version: 'result-v2' } };
const snapshot = (fields = {}) => ({ ...scope, mode: 'runtime', revision: 1,
  run: { id: runId, status: 'running' }, tasks, attempts, processes, tools, artifacts: [savedArtifact], events: [], ...fields });
const nativeOnly = (fields = {}) => snapshot({ run: { id: null }, tasks: [], attempts: [], processes: [], tools: [], artifacts: [], ...fields });
const unsafe = '<img src="https://unexpected.invalid/x" onerror="window.fixtureExecuted=1"><script>window.fixtureExecuted=1</script>';
const paperText = '# Exact stored manuscript\n';
const paper = { project: scope.projectId, name: 'manuscript.md', version: 3, media_type: 'text/markdown',
  sha256: createHash('sha256').update(paperText).digest('hex'), size: Buffer.byteLength(paperText) };
const pins = { projectId: scope.projectId, name: paper.name, version: paper.version, sha256: paper.sha256 };
const discovery = { stage: 'discovery', attempt: 1, artifacts: [], output: { records: [] } };
const report = { stage: 'report', attempt: 2, artifacts: [paper], output: { files: 1 } };
const trial = (attempt, score, reproduced = true) => ({ stage: 'verify', attempt, artifacts: [], output: {
  baseline_balanced_accuracy: 0.6, proposed_balanced_accuracy: score, minimum_improvement: 0.05, reproduced, supported: true,
} });
const checkpoint = (checkpointTasks = [discovery, report], fields = {}) => ({ live: false, pause_requested: false,
  study: { goal: 'Compare held-out synthetic signal classifiers', status: 'completed', active: [],
    attempt: 2, tasks: checkpointTasks, ...fields } });
const event = (fields = {}) => ({ schemaVersion: 1, kind: 'verification.completed', ...scope,
  executionId: runId, workerId: 'independent-checker', timestampUnixMs: 1740000000000, artifact: {
    name: 'verification.json', version: 2, sha256: 'e'.repeat(64), mediaType: 'application/json', verificationState: 'independently_verified',
  }, payload: { mcnemar_p: 0.031 }, ...fields });
const clone = value => JSON.parse(JSON.stringify(value));
const tick = () => new Promise(resolve => setImmediate(resolve));

function fixture(t, { workspace = snapshot(), nativeView = null, events = [], intercept, offline = false } = {}) {
  const { window: domWindow, document } = parseHTML(markup);
  // LinkeDOM's window forwards custom properties to globalThis. Isolate each app instance.
  const window = new Proxy(Object.create(null), { get: (owned, key) => Object.hasOwn(owned, key) ? owned[key] : domWindow[key] });
  const root = document.querySelector('main');
  window.matchMedia = () => ({ matches: false });
  window.innerWidth = 1280;
  // LinkeDOM omits focus, select assignment and layout. Keep only the browser behavior needed by these controls.
  let focused = null;
  Object.defineProperty(document, 'activeElement', { get: () => focused });
  Object.defineProperty(window.HTMLElement.prototype, 'focus', { configurable: true, value() { focused = this; } });
  Object.defineProperty(window.SVGElement.prototype, 'focus', { configurable: true, value() { focused = this; } });
  Object.defineProperty(window.HTMLSelectElement.prototype, 'value', { configurable: true,
    get() { return [...this.options].find(option => option.hasAttribute('selected'))?.value ?? this.options[0]?.value ?? ''; },
    set(value) { for (const option of this.options) option.toggleAttribute('selected', option.value === String(value)); },
  });
  Object.defineProperty(window.HTMLElement.prototype, 'open', { configurable: true,
    get() { return this.hasAttribute('open'); }, set(value) { this.toggleAttribute('open', value); },
  });
  const calls = [], navigation = [], unknown = [], listeners = new Map(), intervals = new Set();
  window.AthenaApp = {
    getState: () => ({ projectId: workspace.projectId, sessionId: workspace.sessionId, workspace,
      capabilities: { autonomousStudy: !offline } }),
    openWorkspace: (...args) => navigation.push(args),
    openSurfaceTab: (...args) => navigation.push(args),
  };
  if (!offline) window.__TAURI__ = {
    core: { async invoke(command, args) {
      calls.push([command, clone(args)]);
      const result = intercept?.(command, args);
      if (result !== undefined) return result;
      switch (command) {
        case 'native_study_get':
        case 'native_study_status': return nativeView;
        case 'native_study_list': return nativeView ? [nativeView] : [];
        case 'native_study_events': return events;
        case 'native_study_discover_tools': return [];
        case 'native_publication_read': return { receipt: paper, text: paperText };
        default: unknown.push(command); throw new Error('Unexpected native command: ' + command);
      }
    } },
    event: { async listen(name, handler) {
      if (!listeners.has(name)) listeners.set(name, new Set());
      listeners.get(name).add(handler);
      return () => listeners.get(name).delete(handler);
    } },
  };
  const context = { window, document, AbortController, URL, Blob, Date, navigator: {},
    MutationObserver: window.MutationObserver, CustomEvent: window.CustomEvent, setTimeout, clearTimeout,
    Option: function Option(text, value) {
      const option = document.createElement('option');
      option.textContent = text; option.value = value;
      return option;
    },
    requestAnimationFrame: callback => setTimeout(callback, 0), cancelAnimationFrame: clearTimeout,
    setInterval(callback, delay) { const id = setInterval(callback, delay); intervals.add(id); return id; }, clearInterval,
  };
  for (const [name, source] of Object.entries(scripts)) runInNewContext(source, context, { filename: name + '.js' });
  window.AthenaSideView.mount(root);
  t.after(() => {
    window.AthenaAutonomousLoop.close?.();
    window.AthenaSideView.close();
    for (const id of intervals) clearInterval(id);
    assert.deepEqual(unknown, []);
    assert.deepEqual(calls.filter(([name]) => /^native_study_(start|cancel|pause|resume)$/.test(name)), []);
  });
  const q = selector => document.querySelector(selector);
  const panel = () => q('#sv-workflow .arl-panel');
  const required = (node, name) => { assert.ok(node, name); return node; };
  return { window, document, panel, calls, navigation, q,
    project: (data = workspace, view = nativeView, history = events) => window.AthenaAutonomousLoop.project(data, view, history),
    async open() { window.AthenaSideView.open('workflow'); await tick(); return required(panel(), 'Workflow mounts the DAG automatically'); },
    async workspace(next) {
      workspace = next;
      Object.assign(root.dataset, { projectId: next.projectId, sessionId: next.sessionId, runId: next.run?.id ?? '' });
      await window.AthenaAutonomousLoop.refresh();
      await tick();
    },
    async notify(detail) { for (const listener of listeners.get('athena-native-study') ?? []) listener({ payload: detail }); await tick(); },
    selectRun(value) {
      const select = required(panel().querySelector('select[aria-label="Workflow request"]'), 'Workflow request selector');
      select.value = value;
      select.dispatchEvent(new window.Event('change', { bubbles: true }));
    },
    node(id) { return required([...panel().querySelectorAll('[data-arl-node]')].find(node => node.getAttribute('data-arl-node') === id), id); },
    inspect() { return required(panel().querySelector('.arl-inspector'), 'Workflow inspector'); },
    click(node) { required(node, 'Clickable control').dispatchEvent(new window.Event('click', { bubbles: true })); },
    button(name, host = panel()) {
      return required([...host.querySelectorAll('button, [role="button"]')].find(button =>
        button.getAttribute('aria-label') === name || button.textContent.trim() === name), name);
    },
    key(node, key) {
      const event = new window.Event('keydown', { bubbles: true, cancelable: true });
      Object.defineProperty(event, 'key', { value: key });
      node.dispatchEvent(event);
      return event;
    },
  };
}

const ids = records => Array.from(records, record => record.id).sort();
const graphIds = panel => [...panel.querySelectorAll('svg [data-arl-node]')].map(node => node.getAttribute('data-arl-node')).sort();
const edges = graph => clone(graph.edges).map(({ source, target, kind }) => [source, target, kind]).sort();
const nodeById = (graph, id) => graph.nodes.find(node => node.id === id);

test('projects recorded waitFor and delegation edges once in the child-to-coordinator direction', t => {
  const f = fixture(t);
  assert.deepEqual(edges(f.project()), [['measure', 'report', 'dependency'], ['review', 'report', 'delegation']]);
  const pureDelegation = f.project(snapshot({ tasks: tasks.map(item => ({ ...item, dependencies: [] })) }));
  assert.deepEqual(edges(pureDelegation), [['measure', 'report', 'delegation'], ['review', 'report', 'delegation']]);
  for (const id of ['measure', 'review', 'report']) assert.equal(nodeById(f.project(), id).rank, nodeById(pureDelegation, id).rank);
});

test('ranks the actual dependencies and leaves unrelated tasks at the same rank regardless of timestamps', t => {
  const data = snapshot({ tasks: [task('final', 'Write summary', { dependencies: ['analysis'] }),
    task('source', 'Read sample', { createdAt: 1 }), task('analysis', 'Analyze sample', { dependencies: ['source'] }),
    task('unrelated', 'Read other sample', { createdAt: 1000 })] });
  const before = clone(data);
  const graph = fixture(t, { workspace: data }).project();
  assert.deepEqual(['source', 'unrelated', 'analysis', 'final'].map(id => nodeById(graph, id).rank), [0, 0, 1, 2]);
  assert.deepEqual(edges(graph), [['analysis', 'final', 'dependency'], ['source', 'analysis', 'dependency']]);
  assert.deepEqual(data, before);
});

test('reports dependency cycles and self-loops without inventing an order within a cycle', t => {
  const graph = fixture(t, { workspace: snapshot({ tasks: [task('a', 'First', { dependencies: ['b'] }),
    task('b', 'Second', { dependencies: ['a'] }), task('tail', 'Downstream', { dependencies: ['b'] }),
    task('self', 'Self dependency', { dependencies: ['self'] })] }) }).project();
  assert.deepEqual(Array.from(graph.cyclicIds).sort(), ['a', 'b', 'self']);
  assert.equal(nodeById(graph, 'a').rank, nodeById(graph, 'b').rank);
  assert.ok(nodeById(graph, 'tail').rank > nodeById(graph, 'b').rank);
  assert.equal(graph.edges.filter(edge => edge.cyclic).length, 3);
});

test('filters out foreign runs, sessions and projects before attaching dependencies or evidence', t => {
  const foreign = [
    { runId: historyId }, { sessionId: otherScope.sessionId }, { projectId: 'foreign-project' },
  ];
  const data = snapshot({
    tasks: [...tasks, ...foreign.map((owner, index) => task('foreign-' + index, 'Foreign task', owner))],
    attempts: [...attempts, ...foreign.map((owner, index) => ({ ...attempts[0], id: 'wrong-attempt-' + index, ...owner }))],
    processes: [...processes, ...foreign.map((owner, index) => ({ ...processes[0], id: 'wrong-process-' + index, ...owner }))],
    tools: [...tools, ...foreign.map((owner, index) => ({ ...tools[0], id: 'wrong-tool-' + index, ...owner }))],
    artifacts: [savedArtifact, ...foreign.map((owner, index) => ({ ...savedArtifact, id: 'wrong-file-' + index, ...owner }))],
  });
  const graph = fixture(t, { workspace: data }).project();
  assert.deepEqual(ids(graph.nodes), ['measure', 'report', 'review']);
  const node = nodeById(graph, 'measure');
  assert.deepEqual(ids(node.attempts), ids(attempts));
  assert.deepEqual(ids(node.processes), ids(processes));
  assert.deepEqual(ids(node.tools), ids(tools));
  assert.deepEqual(ids(node.artifacts), [savedArtifact.id]);
});

test('keeps exact attempt, process and tool identities and their own recorded outcome during retry', t => {
  const graph = fixture(t).project();
  const node = nodeById(graph, 'measure');
  assert.equal(node.task.status, 'running');
  assert.equal(node.task.attemptId, 'attempt-retry');
  assert.deepEqual(clone(node.attempts).map(({ id, status }) => [id, status]), [['attempt-original', 'failed'], ['attempt-retry', 'running']]);
  assert.deepEqual(clone(node.processes).map(({ id, attemptId, toolId, status }) => [id, attemptId, toolId, status]), [
    ['process-old', 'attempt-original', 'tool-old', 'succeeded'], ['process-retry', 'attempt-retry', 'tool-retry', 'timed_out'],
  ]);
  assert.deepEqual(clone(node.tools).map(({ id, attemptId, status }) => [id, attemptId, status]), [
    ['tool-old', 'attempt-original', 'succeeded'], ['tool-retry', 'attempt-retry', 'running'],
  ]);
});

test('mounts a single read-only SVG in the normal Side View tab without a launcher form', async t => {
  const f = fixture(t);
  f.click(f.q('#ac-panel-toggle'));
  f.click(f.q('#sv-tab-workflow'));
  await tick();
  const panel = f.panel();
  assert.ok(panel);
  assert.equal(f.q('#sv-tab-workflow').getAttribute('aria-selected'), 'true');
  assert.deepEqual(graphIds(panel), ['measure', 'report', 'review']);
  const dependency = panel.querySelector('svg path[data-arl-edge="dependency"]');
  const delegation = panel.querySelector('svg path[data-arl-edge="delegation"]');
  assert.ok(dependency?.hasAttribute('marker-end'));
  assert.ok(delegation?.hasAttribute('stroke-dasharray'));
  assert.equal(delegation.hasAttribute('marker-end'), false);
  assert.equal(f.q('#sv-workflow form, #sv-workflow [name="goal"], .ac-composer-dock [data-arl-entry]'), null);
  assert.doesNotMatch(panel.textContent, /Start Autonomous Research|Cancel run/i);
  f.window.AthenaSideView.setTab('terminal');
  await f.open();
  assert.equal(f.document.querySelectorAll('#sv-workflow .arl-panel').length, 1);
});

test('selection in the SVG reveals the owning task and keeps all retry outcomes in its inspector', async t => {
  const f = fixture(t);
  await f.open();
  f.click(f.node('measure'));
  const inspector = f.inspect();
  assert.match(inspector.textContent, /Calculate CSV statistics/);
  assert.match(inspector.textContent, /Failed/i);
  assert.match(inspector.textContent, /Running/i);
  assert.match(inspector.textContent, /Calculate old sample/);
  assert.match(inspector.textContent, /Calculate revised sample/);
  assert.match(inspector.textContent, /Timed out/i);
  const details = [...inspector.querySelectorAll('dt')].map(term => [term.textContent, term.nextElementSibling.textContent]);
  assert.ok(details.some(([term, value]) => term === 'Tool' && /Validate revised statistics.*Running.*Attempt 2/i.test(value)));
  assert.ok(details.some(([term, value]) => term === 'Process' && /Calculate old sample.*(Succeeded|Complete).*Attempt 1/i.test(value)));
  assert.ok(details.some(([term, value]) => term === 'Process' && /Calculate revised sample.*Timed out.*Attempt 2/i.test(value)));
  assert.doesNotMatch(inspector.textContent, /Check source metadata|Integrate measurements.*Failed/);
});

test('saved request selection isolates graph, inspector and history and can return to the current run', async t => {
  const earlier = task('earlier', 'Saved calibration', { runId: historyId, status: 'succeeded' });
  const f = fixture(t, { workspace: snapshot({ tasks: [...tasks, earlier] }) });
  const panel = await f.open();
  assert.deepEqual(graphIds(panel), ['measure', 'report', 'review']);
  f.click(f.node('measure'));
  assert.match(f.inspect().textContent, /Calculate CSV statistics/);
  f.selectRun(historyId);
  assert.deepEqual(graphIds(f.panel()), ['earlier']);
  assert.doesNotMatch(f.inspect().textContent, /CSV statistics|Saved sample statistics/);
  f.click(f.node('earlier'));
  assert.match(f.inspect().textContent, /Saved calibration/);
  f.selectRun(runId);
  assert.deepEqual(graphIds(f.panel()), ['measure', 'report', 'review']);
  assert.doesNotMatch(f.inspect().textContent, /Saved calibration/);
});

test('a conversation switch clears the selected historical request, task and evidence', async t => {
  const old = task('earlier', 'Old conversation calibration', { runId: historyId });
  const f = fixture(t, { workspace: snapshot({ tasks: [...tasks, old] }) });
  await f.open();
  f.selectRun(historyId);
  f.click(f.node('earlier'));
  await f.workspace(snapshot({ ...otherScope, revision: 2, run: { id: 'new-request' },
    tasks: [task('new-task', 'New conversation task', { ...otherScope, runId: 'new-request' })] }));
  assert.deepEqual(graphIds(f.panel()), ['new-task']);
  assert.doesNotMatch(f.panel().textContent, /Old conversation calibration|Saved sample statistics/);
});

test('an artifact link opens the exact host artifact version and never reads it as a native publication', async t => {
  const f = fixture(t);
  await f.open();
  f.click(f.node('measure'));
  const control = [...f.inspect().querySelectorAll('button, a')].find(button => button.textContent.includes(savedArtifact.title));
  f.click(control);
  assert.deepEqual(clone(f.navigation), [['artifacts', { artifactId: savedArtifact.id, version: savedArtifact.version }]]);
  assert.deepEqual(f.calls.filter(([name]) => name === 'native_publication_read'), []);
});

test('native stage records have readable titles and retain all actual attempts', t => {
  const view = checkpoint([discovery, trial(1, 0.67), trial(2, 0.78), report]);
  const f = fixture(t, { workspace: nativeOnly(), nativeView: view });
  const graph = f.project();
  const verification = graph.nodes.find(node => /verification/i.test(node.task.title));
  assert.ok(verification);
  assert.deepEqual(clone(verification.attempts).map(({ number, status }) => [number, status]), [[1, 'completed'], [2, 'completed']]);
  assert.equal(verification.task.role, 'verify');
  assert.equal(verification.task.status, 'completed');
  assert.equal(graph.nodes.filter(node => /verification/i.test(node.task.title)).length, 1);
  assert.equal(graph.nodes.length, 3);
  assert.equal(graph.edges.length, 0, 'Native checkpoints do not record task edges');
});

test('unbound checkpoints and other-session worker events cannot be attached to a host request', t => {
  const events = [event(), event({ executionId: historyId }), event({ sessionId: otherScope.sessionId, workerId: 'wrong-session' }),
    event({ projectId: 'other-project', workerId: 'wrong-project' })];
  const f = fixture(t, { nativeView: checkpoint(), events });
  const graph = f.project();
  assert.equal(graph.nodes.length, tasks.length + 1);
  assert.equal(graph.nodes.filter(node => !tasks.some(task => task.id === node.id)).length, 1);
  assert.ok(!JSON.stringify(graph.nodes.map(node => node.task.title)).includes('manuscript'));
  assert.ok(!graph.nodes.some(node => node.artifacts?.some(artifact => artifact.name === paper.name)));
});

test('the request chooser opens unbound native study history separately from host request records', async t => {
  const f = fixture(t, { nativeView: checkpoint() });
  await f.open();
  assert.deepEqual(graphIds(f.panel()), ['measure', 'report', 'review']);
  f.selectRun('');
  const studyNodes = graphIds(f.panel());
  assert.equal(studyNodes.length, 2);
  assert.match(f.panel().textContent, /Literature search/);
  assert.match(f.panel().textContent, /Research outputs/);
  assert.doesNotMatch(f.panel().textContent, /Calculate CSV statistics|Saved sample statistics/);
  f.selectRun(runId);
  assert.deepEqual(graphIds(f.panel()), ['measure', 'report', 'review']);
});

test('an earlier native response cannot restore a checkpoint or events after the user switches conversations', async t => {
  const oldResponse = Promise.withResolvers();
  const oldHistory = Promise.withResolvers();
  const f = fixture(t, { workspace: nativeOnly(), intercept(name, args) {
    if (args.sessionId === scope.sessionId && ['native_study_get', 'native_study_status'].includes(name)) return oldResponse.promise;
    if (args.sessionId === scope.sessionId && name === 'native_study_events') return oldHistory.promise;
    if (args.sessionId === otherScope.sessionId && ['native_study_get', 'native_study_status'].includes(name)) {
      return checkpoint([{ ...discovery, stage: 'review' }], { goal: 'New conversation checkpoint' });
    }
  } });
  await f.open();
  assert.ok(f.calls.some(([name, args]) => /native_study_(get|status)/.test(name) && args.sessionId === scope.sessionId));
  await f.workspace(nativeOnly({ ...otherScope, revision: 2 }));
  const current = graphIds(f.panel());
  assert.equal(current.length, 1, 'The new conversation checkpoint must render before the old response');
  assert.match(f.node(current[0]).textContent, /Evidence and topic selection/);
  oldResponse.resolve(checkpoint([report]));
  oldHistory.resolve([event({ workerId: 'stale-worker' })]);
  await tick();
  assert.deepEqual(graphIds(f.panel()), current);
  assert.doesNotMatch(f.panel().textContent, /manuscript|stale-worker/i);
});

test('empty and partially reported runs do not display inferred workers, tools, verdicts or results', async t => {
  const f = fixture(t, { workspace: nativeOnly(), offline: true });
  const empty = await f.open();
  assert.deepEqual(graphIds(empty), []);
  assert.match(empty.textContent, /no .*?(workflow|task|request|run)|no .*?record/i);
  const stub = task('pending', 'Pending verification plan', { status: 'queued', artifactIds: ['missing-id'], toolIds: ['missing-tool'] });
  await f.workspace(snapshot({ revision: 2, tasks: [stub], attempts: [], processes: [], tools: [], artifacts: [] }));
  f.click(f.node('pending'));
  const graph = f.project();
  const node = nodeById(graph, 'pending');
  for (const key of ['attempts', 'processes', 'tools', 'artifacts']) assert.equal(node[key].length, 0, key);
  assert.doesNotMatch(f.inspect().textContent, /missing-id|missing-tool|independently verified|champion|accuracy/i);
  assert.deepEqual(f.calls, []);
});

test('renders untrusted records as inert text without interpreting SVG or HTML', async t => {
  const f = fixture(t, { workspace: snapshot({ tasks: [task('unsafe', unsafe, { description: unsafe })] }) });
  const panel = await f.open();
  f.click(f.node('unsafe'));
  assert.equal(panel.querySelector('img, script, iframe, object, embed, foreignObject, [onerror]'), null);
  assert.equal(f.window.fixtureExecuted, undefined);
  assert.match(panel.textContent, /<img/);
});

test('the SVG viewport supports zoom in, zoom out, fit and actual size', async t => {
  const f = fixture(t);
  const panel = await f.open();
  const viewport = panel.querySelector('.arl-viewport');
  assert.ok(viewport);
  Object.defineProperties(viewport, { clientWidth: { value: 180 }, clientHeight: { value: 150 } });
  viewport.getBoundingClientRect = () => ({ width: 180, height: 150 });
  const zoom = () => Number.parseInt(f.panel().querySelector('output').textContent, 10);
  f.click(f.button('Actual size'));
  assert.equal(zoom(), 100);
  f.click(f.button('Zoom in'));
  assert.ok(zoom() > 100);
  f.click(f.button('Zoom out'));
  assert.equal(zoom(), 100);
  f.click(f.button('Fit graph'));
  assert.ok(zoom() > 0 && zoom() < 100);
  f.click(f.button('Actual size'));
  assert.equal(zoom(), 100);
});

test('SVG nodes are keyboard reachable, expose selection, and activate with Enter and Space', async t => {
  const f = fixture(t);
  await f.open();
  let node = f.node('measure');
  assert.equal(node.getAttribute('role'), 'button');
  assert.equal(node.getAttribute('tabindex'), '0');
  assert.match(node.getAttribute('aria-label'), /Calculate CSV statistics/);
  node.focus();
  f.key(node, 'Enter');
  assert.match(f.inspect().textContent, /Calculate CSV statistics/);
  node = f.node('measure');
  assert.equal(node.getAttribute('aria-pressed'), 'true');
  assert.equal(f.document.activeElement, node);
  node = f.node('review');
  node.focus();
  f.key(node, ' ');
  assert.match(f.inspect().textContent, /Check source metadata/);
  assert.equal(f.node('review').getAttribute('aria-pressed'), 'true');
  assert.equal(f.node('measure').getAttribute('aria-pressed'), 'false');
});

test('a completed review marks exactly its current attempt as requiring revision', async t => {
  const reviewed = task('verdict', 'Review sample validity', { status: 'succeeded', attemptId: 'verified-attempt' });
  const pending = task('pending-verdict', 'Await independent findings', { status: 'succeeded', attemptId: 'pending-attempt' });
  const retried = task('retried', 'Check repaired sample', { status: 'succeeded', attemptId: 'new-attempt' });
  const review = (id, reviewed, attemptId, state = 'completed') => ({ id, state, verdict: 'changes_required',
    reviewer: { ...scope, runId, taskId: reviewed.id, attemptId, agentSessionId: 'reviewer-session' } });
  const f = fixture(t, { workspace: snapshot({ tasks: [reviewed, pending, retried], reviews: [
    review('current-review', reviewed, reviewed.attemptId), review('pending-review', pending, pending.attemptId, 'pending'),
    review('earlier-review', retried, 'old-attempt'),
  ] }) });
  const graph = f.project();
  assert.equal(nodeById(graph, 'verdict').revision, true);
  assert.equal(nodeById(graph, 'pending-verdict').revision, false);
  assert.equal(nodeById(graph, 'retried').revision, false);
  await f.open();
  assert.match(f.node('verdict').textContent, /revision|changes required/i);
  assert.doesNotMatch(f.node('pending-verdict').textContent, /revision|changes required/i);
  assert.doesNotMatch(f.node('retried').textContent, /revision|changes required/i);
  f.click(f.node('verdict'));
  assert.match(f.inspect().textContent, /revision|changes required/i);
});

test('a manuscript assessment marks only the current document edition and producing attempt', t => {
  const output = { ...savedArtifact, documentId: 'sample-manuscript', documentVersion: 'edition-3', attemptId: 'attempt-retry' };
  const document = { projectId: scope.projectId, documentId: output.documentId, version: output.documentVersion,
    currentVersion: output.documentVersion, assessment: { verdict: 'changes_required' } };
  const f = fixture(t);
  const producer = (doc, artifact = output) => nodeById(f.project(snapshot({ artifacts: [artifact], manuscripts: [doc] })), output.taskId);
  assert.equal(producer(document).verdict, 'changes_required');
  assert.equal(producer(document).revision, true);
  for (const [name, doc, artifact] of [
    ['foreign project', { ...document, projectId: 'other-project' }],
    ['different document', { ...document, documentId: 'other-manuscript' }],
    ['different result edition', { ...document, version: 'edition-2', currentVersion: 'edition-2' }],
    ['superseded edition', { ...document, currentVersion: 'edition-4' }],
    ['earlier producing attempt', document, { ...output, attemptId: 'attempt-original' }],
  ]) {
    assert.equal(producer(doc, artifact).revision, false, name);
  }
});

test('a scoped native notification refreshes its recorded worker outcome and artifact', async t => {
  let history = [event({ kind: 'tool.started', artifact: null, payload: { toolName: 'Physical tolerance check' } })];
  const f = fixture(t, { intercept(name) { if (name === 'native_study_events') return history; } });
  await f.open();
  const worker = f.project(snapshot(), null, history).nodes.find(node => node.events.length);
  assert.match(f.node(worker.id).textContent, /Running/i);
  history = [...history, event()];
  const eventsRead = () => f.calls.filter(([name]) => name === 'native_study_events').length;
  const before = eventsRead();
  await f.notify(otherScope);
  assert.equal(eventsRead(), before);
  await f.notify(scope);
  assert.ok(eventsRead() > before);
  assert.match(f.node(worker.id).textContent, /Verified/i);
  f.click(f.node(worker.id));
  assert.match(f.inspect().textContent, /verification\.json/);
  assert.match(f.inspect().textContent, /Physical tolerance check/);
});

test('verification event metrics and artifact links require a valid pinned receipt', async t => {
  const forged = event({ artifact: { ...event().artifact, sha256: 'invalid' }, payload: { mcnemar_p: 0.9 } });
  const unverified = event({ workerId: 'published-worker', artifact: { ...event().artifact, verificationState: 'published' }, payload: { mcnemar_p: 0.8 } });
  const f = fixture(t, { events: [forged, unverified] });
  await f.open();
  const graph = f.project();
  for (const node of graph.nodes.filter(node => node.events.length)) {
    assert.equal(node.verdict, null);
    f.click(f.node(node.id));
    assert.doesNotMatch(f.inspect().textContent, /McNemar|0\.[89]/);
  }
  const node = graph.nodes.find(node => node.events.some(record => record.workerId === forged.workerId));
  f.click(f.node(node.id));
  assert.doesNotMatch(f.inspect().textContent, /verification\.json/);
});

test('a rejected native verification has its own task state and preserves the reported verdict', async t => {
  const rejected = event({ artifact: { ...event().artifact, verificationState: 'rejected' }, payload: { verified: false } });
  const f = fixture(t, { workspace: nativeOnly(), events: [rejected] });
  await f.open();
  const [worker] = graphIds(f.panel());
  const card = f.node(worker);
  assert.equal(card.getAttribute('data-status'), 'rejected');
  f.click(card);
  assert.match(f.inspect().textContent, /Independent verification rejected this edition/);
  assert.doesNotMatch(f.inspect().textContent, /More evidence requested|Changes requested/);
});

test('native publication opens only the selected pinned edition and renders its stored manuscript', async t => {
  const malformed = { ...paper, name: 'unpinned-manuscript.md', sha256: 'no-digest' };
  const wrongProject = { ...paper, project: 'foreign-project', name: 'foreign-manuscript.md' };
  const f = fixture(t, { workspace: nativeOnly(), nativeView: checkpoint([{
    ...report, artifacts: [paper, malformed, wrongProject],
  }]) });
  await f.open();
  const output = f.project().nodes.find(node => node.editions.some(ref => ref.name === paper.name));
  assert.ok(output);
  assert.deepEqual(clone(output.editions), [paper]);
  f.click(f.node(output.id));
  const control = [...f.inspect().querySelectorAll('button, a')].find(item =>
    item.textContent.includes(paper.name) || item.getAttribute('aria-label')?.includes(paper.name));
  f.click(control);
  await tick();
  assert.deepEqual(f.calls.filter(([name]) => name === 'native_publication_read'), [['native_publication_read', pins]]);
  assert.match(f.panel().textContent, /Exact stored manuscript/);
  assert.doesNotMatch(f.panel().textContent, /unpinned-manuscript|foreign-manuscript/);
});

test('a size-less event edition stays pinned after new work and rejects a different returned digest', async t => {
  const text = '{"verified":true}';
  const receipt = { project: scope.projectId, name: 'verification.json', version: 2, media_type: 'application/json',
    sha256: createHash('sha256').update(text).digest('hex'), size: Buffer.byteLength(text) };
  const verification = event({ artifact: { name: receipt.name, version: receipt.version, sha256: receipt.sha256,
    mediaType: receipt.media_type, verificationState: 'independently_verified' } });
  const followup = event({ kind: 'tool.started', timestampUnixMs: verification.timestampUnixMs + 1,
    artifact: null, payload: { toolName: 'Check next sample' } });
  let reply = { receipt, text };
  const f = fixture(t, { workspace: nativeOnly(), events: [verification, followup], intercept(name) {
    if (name === 'native_publication_read') return reply;
  } });
  await f.open();
  const [worker] = graphIds(f.panel());
  assert.equal(graphIds(f.panel()).length, 1);
  assert.equal(f.node(worker).getAttribute('data-status'), 'running');
  f.click(f.node(worker));
  assert.match(f.inspect().textContent, /Check next sample · Running/);
  const verdict = [...f.inspect().querySelectorAll('dt')].find(term => term.textContent === 'Recorded verdict');
  assert.equal(verdict?.nextElementSibling.textContent, 'Verified');
  const openEdition = () => f.click(f.button('Open verification.json · v2', f.inspect()));
  openEdition();
  await tick();
  const reader = () => f.panel().querySelector('.arl-reader');
  assert.equal(reader().querySelector('pre').textContent, text);
  reply = { receipt: { ...receipt, sha256: 'a'.repeat(64) }, text: 'Unverified bytes' };
  openEdition();
  await tick();
  assert.match(reader().querySelector('[role="alert"]').textContent, /Edition verification failed/);
  assert.doesNotMatch(reader().textContent, /Unverified bytes|"verified":true/);
  const request = ['native_publication_read', { projectId: scope.projectId, name: receipt.name,
    version: receipt.version, sha256: receipt.sha256 }];
  assert.deepEqual(f.calls.filter(([name]) => name === 'native_publication_read'), [request, request]);
});

test('a private .athena bundle invokes native save for the exact selected edition', async t => {
  const bundleBytes = Buffer.from('Private study bundle fixture');
  const bundle = { project: scope.projectId, name: 'study-' + 'b'.repeat(64) + '-project.athena', version: 4,
    sha256: createHash('sha256').update(bundleBytes).digest('hex'), size: bundleBytes.length, media_type: 'application/x-athena-bundle' };
  const f = fixture(t, { workspace: nativeOnly(), nativeView: checkpoint([{ ...report, artifacts: [bundle] }]), intercept(name) {
    if (name === 'native_publication_save') return true;
  } });
  await f.open();
  const [output] = graphIds(f.panel());
  f.click(f.node(output));
  f.click(f.button('Save project.athena · v4', f.inspect()));
  await tick();
  assert.deepEqual(f.calls.filter(([name]) => name.startsWith('native_publication_')), [
    ['native_publication_save', { projectId: scope.projectId, name: bundle.name, version: bundle.version, sha256: bundle.sha256 }],
  ]);
  assert.match(f.panel().querySelector('.arl-reader').textContent, /Bundle saved/);
  assert.deepEqual(f.navigation, []);
});

test('the Canvas retains verified iterations and rejects a response for a different publication edition', async t => {
  const view = checkpoint([trial(1, 0.68), trial(2, 0.79, false), report]);
  const f = fixture(t, { workspace: nativeOnly(), nativeView: view, intercept(name) {
    if (name === 'native_publication_read') return { receipt: { ...paper, version: paper.version + 1 }, text: unsafe };
  } });
  await f.window.AthenaAutonomousLoop.open('canvas');
  const canvas = f.q('#sv-canvas');
  assert.equal(f.q('#sv-tab-canvas').getAttribute('aria-selected'), 'true');
  const chart = [...canvas.querySelectorAll('svg')].find(node => /balanced accuracy/i.test(node.getAttribute('aria-label') ?? ''));
  assert.ok(chart);
  assert.equal(chart.querySelectorAll('circle').length, 1);
  assert.match(chart.querySelector('circle title').textContent, /Iteration 1 · 0\.68/);
  f.click(f.button('Open Paper', canvas));
  await tick();
  assert.deepEqual(f.calls.filter(([name]) => name === 'native_publication_read'), [['native_publication_read', pins]]);
  assert.match(canvas.querySelector('.arl-reader [role="alert"]').textContent, /Edition verification failed/);
  assert.doesNotMatch(canvas.textContent, /window\.fixtureExecuted/);
  assert.equal(canvas.querySelector('img, script, [onerror]'), null);
});

async function browserWorkflow(t, { workspace = snapshot(), reviews } = {}) {
  const { chromium } = requireQa('playwright');
  const browser = await chromium.launch({ executablePath: process.env.ATHENA_TEST_CHROMIUM,
    args: process.platform === 'darwin' ? ['--single-process'] : [], timeout: 3500 });
  let page;
  const errors = [], requests = [], rpc = [];
  t.after(async () => {
    try {
      assert.deepEqual(errors, []);
      assert.deepEqual(requests, []);
      if (page) assert.deepEqual(await page.evaluate(() => window.fixtureViolations), []);
    } finally { await browser.close(); }
  });
  page = await browser.newPage({ viewport: { width: 420, height: 800 } });
  page.setDefaultTimeout(2200);
  page.on('pageerror', error => errors.push(error.message));
  const nativeCsp = JSON.parse(read('../../../src-tauri/tauri.conf.json')).app.security.csp;
  const csp = reviews ? nativeCsp.replace(/connect-src[^;]*/, "connect-src 'self'") : nativeCsp;
  const origin = reviews ? 'http://athena.fixture' : 'http://tauri.localhost';
  const css = ['side-view-workbench', 'autonomous-research-loop'];
  const assets = new Map([['/', ['text/html; charset=utf-8', markup.replace('</head>',
    css.map(name => `<link rel="stylesheet" href="/${name}.css">`).join('')
      + sources.map(name => `<script src="/${name}.js" defer></script>`).join('') + '</head>')]]]);
  for (const name of sources) assets.set('/' + name + '.js', ['text/javascript; charset=utf-8', scripts[name]]);
  for (const name of css) assets.set('/' + name + '.css', ['text/css; charset=utf-8', read('../ui/' + name + '.css')]);
  await page.route('**/*', route => {
    const request = route.request();
    const url = new URL(request.url());
    if (reviews && url.origin === origin && url.pathname === '/api/rpc') {
      rpc.push({ method: request.method(), contentType: request.headers()['content-type'], body: request.postDataJSON() });
      return route.fulfill({ json: { result: { schemaVersion: 1, projectId: workspace.projectId, reviews } } });
    }
    const asset = url.origin === origin && assets.get(url.pathname);
    if (asset) return route.fulfill({ headers: { 'content-type': asset[0], 'content-security-policy': csp }, body: asset[1] });
    requests.push(url.href);
    return route.abort();
  });
  await page.addInitScript(({ workspace, hosted }) => {
    window.AthenaHosted = hosted;
    window.AthenaApp = { getState: () => ({ ...workspace, workspace }) };
    window.fixtureViolations = [];
    document.addEventListener('securitypolicyviolation', event => window.fixtureViolations.push(event.effectiveDirective));
  }, { workspace, hosted: Boolean(reviews) });
  await page.goto(origin);
  await page.locator('#ac-panel-toggle').click();
  await page.getByRole('tab', { name: 'Workflow', exact: true }).click();
  return { page, panel: page.locator('#sv-workflow .arl-panel'), rpc };
}

test('Chromium renders and keyboard-operates the SVG in the narrow Side View under shipped CSP', { timeout: 12000 }, async t => {
  const { page, panel } = await browserWorkflow(t);
  const viewport = panel.locator('.arl-viewport');
  assert.ok(await viewport.isVisible());
  const node = panel.locator('svg [data-arl-node="measure"]');
  await node.focus();
  await page.keyboard.press('Enter');
  assert.match(await panel.locator('.arl-inspector').textContent(), /Calculate CSV statistics/);
  assert.equal(await node.evaluate(element => document.activeElement === element), true);
  assert.equal(await node.getAttribute('aria-pressed'), 'true');
  const size = async () => viewport.evaluate(el => ({ client: el.clientWidth, content: el.scrollWidth }));
  await panel.getByRole('button', { name: 'Actual size', exact: true }).click();
  const initial = await size();
  assert.ok(initial.content > initial.client);
  await viewport.evaluate(el => { el.scrollLeft = 0; el.scrollTop = 0; });
  const bounds = await viewport.boundingBox();
  await page.mouse.move(bounds.x + 100,bounds.y + 9);
  await page.mouse.down();
  await page.mouse.move(bounds.x + 40,bounds.y + 9,{steps:4});
  await page.mouse.up();
  assert.ok(await viewport.evaluate(el => el.scrollLeft >= 50), 'Dragging the background pans the graph');
  await panel.getByRole('button', { name: 'Fit graph', exact: true }).click();
  const fitted = await size();
  assert.ok(fitted.content < initial.content);
  assert.ok(fitted.content <= fitted.client + 1);
  assert.equal(await panel.locator('svg path[data-arl-edge="dependency"]').count(), 1);
  assert.equal(await panel.locator('svg path[data-arl-edge="delegation"]').count(), 1);
});


test('hosted getResearch sends the active scope and drives the selected SVG review and inspector', { timeout: 12000 }, async t => {
  const review = (id, attemptId, verdict, finding, reviewer = {}) => ({ id, state: 'completed', verdict, findings: [finding],
    reviewer: { ...execution, attemptId, ...reviewer } });
  const reviews = [
    review('previous-review', 'attempt-original', 'changes_required', 'Repair the earlier input mapping'),
    review('current-review', 'attempt-retry', 'insufficient_evidence', 'Collect another independent sample'),
    review('foreign-session', 'attempt-retry', 'supported', 'Other conversation review', otherScope),
    review('foreign-run', 'attempt-retry', 'supported', 'Other request review', { runId: historyId }),
    review('source-review', 'source-attempt', 'supported', 'Source review supports the claim', { taskId: 'review' }),
  ];
  const workspace = snapshot({ projects: [{ id: scope.projectId, researchWorkflow: true }],
    tasks: tasks.map(row => {
      if (row.id === execution.taskId) return { ...row, status: 'succeeded' };
      if (row.id === 'review') return { ...row, status: 'succeeded', attemptId: 'source-attempt' };
      return row;
    }) });
  const { panel, rpc } = await browserWorkflow(t, { workspace, reviews });
  const node = panel.locator(`svg [data-arl-node="${execution.taskId}"][data-status="changes_required"]`);
  await node.waitFor();
  await node.click();
  assert.equal(await node.getAttribute('aria-pressed'), 'true');
  const inspector = panel.locator('.arl-inspector');
  assert.match(await inspector.textContent(), /More evidence requested/);
  const rows = await inspector.locator('dt').evaluateAll(terms => terms.map(term => [term.textContent, term.nextElementSibling.textContent]));
  assert.ok(rows.some(([label, value]) => label === 'Verification' && value === 'Insufficient evidence'));
  assert.ok(rows.some(([label, value]) => label === 'Earlier review' && value === 'Attempt 1 · Changes required'));
  assert.match(await inspector.textContent(), /Repair the earlier input mapping/);
  assert.match(await inspector.textContent(), /Collect another independent sample/);
  assert.doesNotMatch(await inspector.textContent(), /Other conversation review|Other request review/);
  const supported = panel.locator('svg [data-arl-node="review"]');
  await supported.click();
  assert.equal(await supported.getAttribute('data-status'), 'succeeded');
  assert.match(await inspector.textContent(), /Source review supports the claim/);
  assert.doesNotMatch(await inspector.textContent(), /Verified|More evidence requested/);
  assert.ok(rpc.length >= 1);
  for (const request of rpc) assert.deepEqual(request, { method: 'POST', contentType: 'application/json',
    body: { method: 'getResearch', args: [scope.projectId, scope.sessionId] } });
});
