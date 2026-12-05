'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { webcrypto, createHash } = require('node:crypto');
const { MessageChannel } = require('node:worker_threads');
const { parseHTML, EventTarget, Event, CustomEvent } = require('linkedom');

const ui = path.join(__dirname, '../ui');
const pluginDir = path.resolve(__dirname, '../../../examples/plugins/biosignal-stats');
const manifest = JSON.parse(readFileSync(path.join(pluginDir, 'plugin.json')));
const plugin = { manifest, html: readFileSync(path.join(pluginDir, manifest.surfaces[0].entry), 'utf8') };
const pdf = readFileSync(path.join(ui, '../assets/sample-research-note.pdf'));
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const tick = () => new Promise(resolve => setImmediate(resolve));
const json = value => JSON.parse(JSON.stringify(value));
const event = (node, name) => node.dispatchEvent(new Event(name, { bubbles: true, cancelable: true }));
const action = (node, name) => node.querySelector('[data-athena-action="' + name + '"]');
const component = (node, name) => node.querySelector('[data-athena-component="' + name + '"]');

function productData(projectId) {
  const buffers = new Map(), editions = [], texts = new Map();
  function edition(name, media_type, bytes, version = 1) {
    const receipt = { project: projectId, name, version, media_type, size: bytes.length, sha256: hash(bytes) };
    editions.push(receipt);
    texts.set(receipt.sha256, media_type === 'application/pdf' ? null : bytes.toString());
    return receipt;
  }
  function blob(name, media_type, bytes, format) {
    const sha256 = hash(bytes);
    buffers.set(sha256, bytes);
    return { dataset_id: name, version: 1, format, blob: { project_id: projectId, version: 1,
      size_bytes: bytes.length, media_type, sha256 } };
  }
  const datasets = [blob('table', 'text/csv', Buffer.from('name,value\na,1\nb,2\nc,3'), { kind: 'csv' }),
    blob('trace', 'application/octet-stream', Buffer.alloc(512), { kind: 'signal', modality: 'EEG',
      samplingHz: 16, channels: ['A', 'B'] }),
    blob('brain', 'application/x-nifti', Buffer.alloc(64), { kind: 'nifti' })];
  edition('paper.pdf', 'application/pdf', pdf);
  edition('draft.md', 'text/markdown', Buffer.from('First edition'));
  edition('draft.md', 'text/markdown', Buffer.from('Revised discussion'), 2);
  const output = edition('analysis.json', 'application/json', Buffer.from('{"fit":42}'));
  edition('discovery-crossref.json', 'application/json', Buffer.from('{"papers":[]}'));
  const executions = ['running', 'completed'].map((status, i) => ({ request: { projectId, sessionId: 'session', invocation: {} },
    executionId: projectId + '-job-' + i, status, files: i ? [output] : [], inputs: [], verification: [],
    surfaces: i ? [{ kind: 'json', artifact: output }] : [], executionReceipt: i ? { platform: 'linux', duration_ms: 17 } : null }));
  const document = { schema_version: 1, project_id: projectId, notebook_id: 'book', version: 1, history: [],
    dataset_refs: [], cells: [{ cell_id: 'fit', kind: 'code', cell_version: 1, source: '6 * 7', artifact_refs: [],
      outputs: [{ kind: 'text', text: '42', stream: 'stdout' }] }] };
  function ref(id, data) {
    const bytes = Buffer.from(JSON.stringify(data));
    return { projectId, artifactId: id, version: 1, sha256: hash(bytes), mediaType: 'application/json',
      sizeBytes: bytes.length, verificationLevel: 'published' };
  }
  const book = ref('book', document);
  const snapshot = { projectId, tasks: [{ id: 'prepare', title: 'Prepare data', status: 'succeeded' },
    { id: 'analyse', title: 'Analyze', status: 'running', dependencies: ['prepare'] }] };
  const pluginData = { noise_method: 'specified', channels: [{ name: 'ECG', samples: 4, rms: 2,
    peak_to_peak: 5, mean: 1, std: 2, snr_status: 'finite', snr_db: 6 }] };
  const pluginRef = ref('statistics', pluginData);
  const resources = [
    { projectId, kind: 'notebook', title: 'Notebook', document, artifactRef: book,
      notebookRef: { projectId, notebookId: 'book', version: 1, sha256: book.sha256 } },
    { projectId, kind: 'literature', title: 'Evidence', artifactRef: ref('evidence', []) },
    { projectId, kind: 'plugin_surface', title: 'Statistics', artifactRef: pluginRef, plugin, data: pluginData,
      surfaceRef: { surfaceId: 'results', pluginId: manifest.plugin_id, placement: 'workspace', kind: 'data_table', artifact: pluginRef } },
    { projectId, kind: 'research_flow', title: 'Mission board', artifactRef: ref('mission', snapshot), snapshot }
  ];
  return { datasets, editions, buffers, texts, executions, resources, output };
}

function native() {
  let selected = 'alpha';
  const projects = new Map([['alpha', productData('alpha')], ['beta', productData('beta')]]);
  const calls = [], agent = [], tool = [], values = new Map();
  const storage = { getItem: k => values.get(k) ?? null, setItem: (k, v) => values.set(k, v) };
  const snapshot = () => ({ engineKind: 'native', selectedProjectId: selected, selectedSessionId: 'session',
    projects: [...projects.keys()].map(id => ({ id, name: id })), sessions: [{ id: 'session', name: 'Conversation', projectId: selected }],
    capabilities: { publications: true, engineeringRuns: true } });
  const services = {
    storage, usePyramid: false,
    async invoke(command, args, context) {
      calls.push({ command, args, context });
      if (command === 'bootstrap') return snapshot();
      if (command === 'select_project') {
        assert.deepEqual(Object.keys(args), ['projectId']);
        assert.ok(projects.has(args.projectId));
        selected = args.projectId;
        return snapshot();
      }
      if (command === 'create_project') {
        assert.deepEqual(Object.keys(args), ['name']);
        selected = args.name;
        projects.set(selected, productData(selected));
        return snapshot();
      }
      assert.equal(args.projectId, selected);
      const data = projects.get(selected);
      if (command === 'publication_list') {
        const start = args.after ? 2 : 0;
        return { editions: start ? data.editions.slice(start) : data.editions.slice(0, 2),
          nextAfter: start ? null : { name: data.editions[1].name, version: 1 } };
      }
      if (command === 'engineering_status') { assert.equal(args.sessionId, 'session'); return data.executions; }
      if (command === 'paper_search' && args.literature.operation === 'citation_graph') return { edges: [{ citing: 'A', cited: 'B' }] };
      const receipt = data.editions.find(e => e.name === args.name && e.version === args.version && e.sha256 === args.sha256);
      assert.ok(receipt, command + ' requires a pinned edition');
      assert.deepEqual(Object.keys(args).sort(), ['name', 'projectId', 'sha256', 'version']);
      if (command === 'publication_read') return { receipt, text: data.texts.get(receipt.sha256), truncated: false };
      if (command === 'publication_pdf') return [...pdf];
      throw new Error('Unexpected command ' + command);
    },
    async invokeBlob(command, args, context) {
      assert.equal(args.projectId, selected);
      calls.push({ command, args, context });
      const data = projects.get(selected);
      if (command === 'native_blob_list') return data.datasets;
      if (command === 'native_blob_register_dataset') {
        const entry = data.datasets.find(d => d.blob.sha256 === args.sha256);
        return { ...entry, dataset_id: args.datasetId, format: args.format };
      }
      if (command === 'native_blob_read_range') return data.buffers.get(args.sha256).subarray(args.offset, args.offset + args.length);
      if (command === 'native_blob_nifti_slice') return { axis: args.axis, index: args.index, dims: [2, 2, 2],
        width: 2, height: 2, min: 0, max: 3, values: [0, 1, 2, 3], manifest_sha256: hash('plane'), bricks_read: 1 };
      throw new Error('Unexpected blob command ' + command);
    },
    listResources: scope => projects.get(scope.projectId).resources,
    onSendToAgent: s => agent.push(json(s)), onSendToTool: s => tool.push(json(s)),
    getGrants: projectId => manifest.required_permissions.map(capability => ({ projectId, capability })),
    mountPdf(node, bytes) {
      assert.equal(hash(bytes), hash(pdf));
      node.append(node.ownerDocument.createTextNode('PDF pages'));
      return () => node.replaceChildren();
    }
  };
  return { services, projects, snapshot, calls, agent, tool, values };
}

async function fixture(t, n = native()) {
  const { window: dom, document } = parseHTML('<html><body><aside id="native"></aside><main></main></body></html>');
  const window = new EventTarget();
  const context = vm.createContext({ window, document, AbortController, MutationObserver: dom.MutationObserver,
    crypto: webcrypto, structuredClone, CustomEvent, TextEncoder, TextDecoder, Uint8Array, ArrayBuffer,
    setTimeout, clearTimeout });
  for (const name of ['surfaces-contract', 'mcp-app-host', 'surface-renderer', 'engineering-renderers', 'plugin-surface-guest', 'surface-sdk',
    'surface-csv-viewer', 'surface-signal-viewer', 'surface-nifti-viewer', 'native-results', 'native-literature-evidence',
    'surface-notebook', 'workflow-graph', 'workspace-shell', 'native-workspace-state', 'native-workspace-bridge']) {
    vm.runInContext(readFileSync(path.join(ui, name + '.js'), 'utf8'), context, { filename: name + '.js' });
  }
  if (n.workspaceInvoke) n.services.workspaceState = window.AthenaNativeWorkspaceState.connect(n.workspaceInvoke,
    n.workspaceStatus || ((_, error) => assert.ifError(error)));
  const host = document.querySelector('main');
  const bridge = window.AthenaNativeWorkspaceBridge.mount(host, n.services);
  t.after(() => bridge.destroy());
  await bridge.ready;
  const resource = (kind, predicate = () => true) => bridge.project.listResources().find(r => r.kind === kind && predicate(r));
  const view = id => [...host.querySelectorAll('[role=tabpanel]')].find(node => node.dataset.athenaTabId === id);
  async function open(kind, predicate) {
    const r = resource(kind, predicate);
    assert.ok(r, kind);
    const id = bridge.project.openTab(r);
    await bridge.project.whenReady(id);
    const node = view(id);
    assert.equal(node.dataset.athenaState, 'ready', node.textContent);
    return node;
  }
  return { ...n, host, document, window, bridge, view, open, resource, get p() { return bridge.project; } };
}

async function guestRow(t, f, node) {
  const frame = node.querySelector('iframe');
  const { document: initial } = parseHTML(frame.srcdoc);
  const window = new EventTarget(), source = {};
  Object.defineProperty(frame, 'contentWindow', { value: source });
  let doc, channel;
  window.parent = { postMessage(data, _, ports) {
    f.window.dispatchEvent(Object.assign(new Event('message'), { data, ports, origin: 'null', source }));
  } };
  const guest = vm.createContext({ window, document: initial, CustomEvent,
    MessageChannel: class extends MessageChannel { constructor() { super(); channel = this; } } });
  initial.write = html => {
    doc = parseHTML(html).document;
    guest.document = doc;
    for (const script of doc.querySelectorAll('script')) vm.runInContext(script.textContent, guest);
  };
  const update = new Promise(resolve => window.addEventListener('athena:update', resolve, { once: true }));
  vm.runInContext(initial.querySelector('script').textContent, guest);
  t.after(() => { channel.port1.close(); channel.port2.close(); });
  await update;
  assert.equal(doc.querySelector('tbody td').textContent, 'ECG');
  doc.querySelector('select').options[0].selected = true;
  doc.querySelector('button').click();
  for (let i = 0; i < 20 && f.agent.at(-1)?.provenance.sourceKind !== 'surface'; i++) await tick();
  return window;
}

test('Flow 1 · create and switch projects through the explorer and native snapshots', async t => {
  const f = await fixture(t);
  f.host.querySelector('[aria-label="New project name"]').value = 'gamma';
  event(f.host.querySelector('form'), 'submit');
  await tick();
  assert.equal(f.p.projectId, 'gamma');
  const picker = f.host.querySelector('[aria-label="Switch project"]');
  picker.options[0].selected = true;
  event(picker, 'change');
  await tick();
  assert.equal(f.p.projectId, 'alpha');
  assert.deepEqual(f.calls.filter(c => ['create_project', 'select_project'].includes(c.command)).map(c => json(c.args)),
    [{ name: 'gamma' }, { projectId: 'alpha' }]);
  assert.ok(f.document.querySelector('#native'));
});

test('Flow 2 · explorer opens ten product tabs with ten live renderers and reuses the selected edition', async t => {
  const f = await fixture(t);
  for (const [kind, activity] of [['large_csv', 'Datasets'], ['biomedical_signal', 'Datasets'], ['nifti', 'Datasets'],
    ['pdf', 'Literature'], ['manuscript', 'Manuscripts'], ['literature', 'Literature'], ['notebook', 'Datasets'],
    ['engineering_artifact', 'Engineering'], ['plugin_surface', 'Plugins'], ['research_flow', 'Flow']]) {
    f.p.setActivity(activity);
    const ref = f.resource(kind).resourceRef;
    const open = [...f.host.querySelectorAll('[data-athena-action=open-resource]')].find(n => n.dataset.athenaResourceRef === ref);
    open.click();
    const tab = f.p.getLayout().tabs.at(-1);
    await f.p.whenReady(tab.tabId);
    assert.equal(f.view(tab.tabId).dataset.athenaState, 'ready', kind + ': ' + f.view(tab.tabId).textContent);
    assert.equal(f.p.openTab(f.resource(kind)), tab.tabId);
  }
  assert.equal(f.host.querySelectorAll('[role=tab]').length, 10);
});

test('Flow 3 · independent splits, reorder, pin, dirty and docked chat preserve live controls', async t => {
  const f = await fixture(t);
  const a = await f.open('large_csv'), b = await f.open('pdf'), c = await f.open('conversation');
  const [aid, bid, cid] = [a, b, c].map(n => n.dataset.athenaTabId);
  f.p.reorderTab(cid, 0);
  assert.deepEqual(json(f.p.getLayout().groups.primary.tabIds), [cid, aid, bid]);
  f.p.setSplit('horizontal');
  assert.equal(f.p.getLayout().groups.secondary.activeTabId, cid);
  f.p.activateTab(aid);
  f.p.setSplit('vertical');
  const draft = c.querySelector('textarea');
  draft.value = 'preserve this draft';
  event(draft, 'input');
  f.p.dockChat(cid);
  assert.equal(c.parentElement, component(f.host, 'chat-dock'));
  assert.equal(f.p.getLayout().groups.primary.activeTabId, aid);
  f.p.undockChat(cid, 'secondary');
  assert.equal(c.querySelector('textarea'), draft);
  assert.equal(draft.value, 'preserve this draft');
  assert.equal(f.p.getLayout().tabs.find(t => t.tabId === cid).dirty, true);
  f.p.pinTab(aid);
  assert.equal(f.p.closeTab(aid), false);
  f.p.setSplit('single');
  assert.equal(f.p.getLayout().groups.primary.activeTabId, cid);
});

test('Flow 4 · five real selections forward exact provenance to Agent and Tool', { timeout: 10000 }, async t => {
  const f = await fixture(t);
  const a = await f.open('large_csv');
  // Each selection repaints the table, so look up the current checkbox for each row.
  for (const row of [2, 3]) {
    const input = a.querySelector('input[aria-label="Select row ' + row + '"]');
    input.checked = true;
    event(input, 'change');
  }
  action(f.host, 'send-to-agent').click();
  const b = await f.open('biomedical_signal');
  const [start, end] = b.querySelectorAll('input[type=number]');
  start.value = '0.25'; end.value = '1.5'; event(end, 'input');
  action(f.host, 'send-to-agent').click();
  const n = await f.open('nifti');
  const slider = n.querySelector('input[type=range]');
  slider.value = '1'; event(slider, 'input'); await tick();
  action(f.host, 'send-to-agent').click();
  const book = await f.open('notebook');
  event(book.querySelector('[data-stream=stdout]'), 'click');
  action(f.host, 'send-to-agent').click();
  await guestRow(t, f, await f.open('plugin_surface'));
  action(f.host, 'send-to-tool').click();
  assert.deepEqual(f.agent.map(s => s.sourceKind), ['csv_range', 'signal_interval', 'nifti_slice', 'engineering_artifact', 'experiment_result']);
  assert.deepEqual(f.agent[0].range, [1, 2]);
  assert.deepEqual(f.agent[1].range, [0.25, 1.5]);
  assert.equal(f.agent[2].slice, 1);
  assert.equal(f.agent[2].provenance.digest, hash('plane'));
  assert.equal(f.agent[3].provenance.sourceKind, 'notebook_output');
  assert.deepEqual(JSON.parse(f.agent[3].provenance.sourceId), ['book', 1, 'fit', 1, 0]);
  assert.deepEqual(f.agent[4].channels, ['ECG']);
  assert.equal(f.agent[4].provenance.sourceId, 'biosignal-stats/results');
  assert.deepEqual(f.tool[0], f.agent[4]);
  for (const s of f.agent) {
    assert.ok(f.p.listResources().some(r => r.artifactRef?.artifactId === s.artifactId &&
      r.artifactRef.sha256 === s.sha256 && r.artifactRef.version === s.artifactVersion));
    assert.deepEqual(json(f.window.AthenaWorkspaceShell.validateSelection(s, 'alpha')), s);
  }
});

test('Flow 5 · completed execution opens and focuses its receipt-backed result from the panel', async t => {
  const f = await fixture(t);
  f.p.setPanel('execution', { collapsed: false });
  const list = component(f.host, 'job-list');
  assert.match(list.children[0].textContent, /running/);
  assert.equal(list.children[0].querySelector('button'), null);
  action(list.children[1], 'open-execution-result').click();
  const id = f.p.getLayout().groups.primary.activeTabId;
  await f.p.whenReady(id);
  assert.match(f.view(id).textContent, /alpha-job-1 · completed · linux · 17 ms/);
  assert.equal(f.view(id).dataset.athenaKind, 'engineering_artifact');
  assert.equal(f.view(id).dataset.athenaState, 'ready');
});

test('Flow 6 · close aborts pending work, disposes late mounts once and blocks stale writes', async t => {
  const n = native();
  let chat, finish, disposals = 0;
  n.services.mountChat = (_, ctx) => { chat = ctx; return new Promise(resolve => {
    finish = () => resolve({ dispose() { disposals++; } });
  }); };
  const f = await fixture(t, n);
  const id = f.p.openTab(f.resource('conversation')), ready = f.p.whenReady(id);
  f.p.closeTab(id);
  assert.ok(chat.signal.aborted);
  assert.throws(() => chat.setDraft('late'), /closed/);
  finish(); await ready;
  assert.equal(disposals, 1);
  let resolveRead;
  const invoke = n.services.invoke;
  n.services.invoke = (cmd, ...args) => cmd === 'publication_read' ? new Promise(resolve => {
    resolveRead = () => resolve(invoke(cmd, ...args));
  }) : invoke(cmd, ...args);
  const paper = f.p.openTab(f.resource('pdf')), pending = f.p.whenReady(paper);
  f.p.closeTab(paper);
  resolveRead(); await pending;
  assert.equal(f.view(paper), undefined);
  assert.equal(f.calls.some(c => c.command === 'publication_pdf'), false);
});

test('Flow 7 · save, explicit restore and a new app instance recover layout and draft from versioned storage', async t => {
  const n = native(), f = await fixture(t, n);
  const a = await f.open('large_csv'), b = await f.open('research_flow'), c = await f.open('conversation');
  const draft = c.querySelector('textarea');
  draft.value = 'restart draft'; event(draft, 'input');
  f.p.dockChat(c.dataset.athenaTabId);
  f.p.moveTab(b.dataset.athenaTabId, 'secondary');
  f.p.setSplit('vertical'); f.p.setPanel('execution', { collapsed: false, sizeRatio: 0.4 });
  f.p.pinTab(a.dataset.athenaTabId);
  f.p.setActivity('Plugins');
  const expected = json(f.bridge.saveState());
  f.p.setSplit('single');
  await f.bridge.restoreState();
  assert.deepEqual(json(f.p.getLayout()), expected.layout);
  f.bridge.destroy();
  const g = await fixture(t, n);
  for (const tab of g.p.getLayout().tabs) await g.p.whenReady(tab.tabId);
  assert.deepEqual(json(g.p.getLayout()), expected.layout);
  assert.equal(component(g.host, 'chat-dock').querySelector('textarea').value, 'restart draft');
  const completed = g.host.querySelector('[data-athena-job-id="alpha-job-1"]');
  assert.ok(completed);
  assert.match(completed.textContent, /^Engineering run · completed/);
  const saved = n.values.get('athena:workspace-product:v1:alpha');
  assert.equal(JSON.parse(saved).version, 1);
  assert.doesNotMatch(saved, /srcdoc|provenance|executionReceipt|size_bytes|channel statistics/i);
  n.values.set('athena:workspace-product:v1:alpha', JSON.stringify({ ...expected, version: 99 }));
  await g.bridge.restoreState();
  assert.equal(g.p.getLayout().tabs.length, 0);
});

test('Native Workspace queues private references and restores them in a new bridge', async t => {
  const n = native(), saved = new Map();
  n.workspaceInvoke = async (command, { projectId, state }) => {
    assert.equal(projectId, n.snapshot().selectedProjectId);
    if (command === 'workspace_state_load') return saved.get(projectId) || null;
    assert.equal(command, 'workspace_state_save');
    saved.set(projectId, json(state));
  };
  const f = await fixture(t, n);
  const chat = await f.open('conversation'), paper = await f.open('manuscript');
  const draft = chat.querySelector('textarea');
  draft.value = 'Remember this'; event(draft, 'input');
  f.p.dockChat(chat.dataset.athenaTabId);
  f.p.moveTab(paper.dataset.athenaTabId, 'secondary');
  f.p.setSplit('vertical');
  await f.bridge.switchProject('beta');
  assert.equal(f.p.getLayout().tabs.length, 0);
  assert.deepEqual(saved.get('alpha').drafts, [['session', 'Remember this']]);
  assert.equal(saved.get('alpha').layout.split, 'vertical');
  assert.ok(!Object.hasOwn(saved.get('alpha').layout.tabs[0], 'title'));
  assert.doesNotMatch(JSON.stringify(saved.get('alpha')), /Revised discussion/);
  await f.bridge.switchProject('alpha');
  draft.value = 'Retired project';
  assert.throws(() => draft.oninput(), /closed/i);
  f.bridge.destroy();
  const g = await fixture(t, n);
  assert.equal(g.p.getLayout().split, 'single');
  assert.equal(component(g.host, 'chat-dock').querySelector('textarea').value, 'Remember this');
  assert.equal(g.p.getLayout().tabs.length, 2);
  const catalog = n.projects.get('alpha');
  catalog.editions = catalog.editions.filter(edition => edition.media_type !== 'text/markdown');
  await g.bridge.restoreState();
  assert.equal(g.p.getLayout().tabs.length, 1);
  assert.equal(g.p.getLayout().groups.secondary.activeTabId, null);
});

test('A failed Workspace write keeps the current project and retries its draft on the next switch', async t => {
  const n = native(), errors = [];
  let rejectSave = true;
  n.workspaceStatus = (projectId, error) => { if (error) errors.push([projectId, error.message]); };
  n.workspaceInvoke = async (command, { projectId, state }) => {
    if (command === 'workspace_state_load') return null;
    assert.equal(command, 'workspace_state_save');
    assert.equal(projectId, 'alpha');
    assert.deepEqual(json(state.drafts), [['session', 'Keep editing']]);
    if (rejectSave) throw Error('Disk write failed');
  };
  const f = await fixture(t, n);
  const chat = await f.open('conversation');
  const draft = chat.querySelector('textarea');
  draft.value = 'Keep editing'; event(draft, 'input');
  await assert.rejects(f.bridge.switchProject('beta'), /Disk write failed/);
  assert.equal(f.p.projectId, 'alpha');
  assert.equal(chat.querySelector('textarea').value, 'Keep editing');
  assert.ok(!f.calls.some(call => call.command === 'select_project'));
  assert.deepEqual(errors, [['alpha', 'Disk write failed']]);
  rejectSave = false;
  await f.bridge.switchProject('beta');
  assert.equal(f.p.projectId, 'beta');
});

test('Flow 8 · cross-project resources, jobs, publication reads, selections and retired callbacks are rejected', async t => {
  const n = native();
  let oldChat;
  n.services.mountChat = (_, ctx) => { oldChat ||= ctx; };
  const f = await fixture(t, n);
  const a = f.p, paper = f.resource('manuscript');
  const node = await f.open('manuscript'), select = action(node, 'select-manuscript');
  await f.open('conversation');
  const job = action(f.host, 'open-execution-result');
  const other = n.projects.get('beta');
  assert.throws(() => a.openTab({ ...paper, artifactRef: { ...paper.artifactRef, projectId: 'beta' } }), /foreign/i);
  assert.throws(() => a.setJobs('alpha', other.executions), /foreign/i);
  assert.throws(() => a.setJobs('alpha', [{ ...n.projects.get('alpha').executions[1], files: [other.output] }]), /foreign/i);
  await f.bridge.switchProject('beta');
  assert.throws(() => f.p.openTab(paper), /foreign/i);
  assert.equal(f.p.getLayout().tabs.length, 0);
  assert.doesNotMatch(f.host.textContent, /alpha-job|restart draft/);
  assert.deepEqual([...f.host.querySelectorAll('[data-athena-job-id]')].map(row => row.dataset.athenaJobId),
    ['beta-job-0', 'beta-job-1']);
  await f.bridge.switchProject('alpha');
  assert.ok(oldChat.signal.aborted);
  for (const fn of [() => oldChat.setDraft('late'), () => a.setJobs('alpha', []), () => job.click(), () => select.click(),
    () => a.openTab(paper)]) assert.throws(fn, /closed/i);
  assert.equal(f.agent.length + f.tool.length, 0);
  const invoke = n.services.invoke;
  n.services.invoke = (cmd, ...args) => cmd === 'publication_read' ? { receipt: other.output, text: 'foreign payload' } : invoke(cmd, ...args);
  const id = f.p.openTab(f.resource('experiment_result'));
  await f.p.whenReady(id);
  assert.equal(f.view(id).dataset.athenaState, 'unavailable');
  assert.doesNotMatch(f.view(id).textContent, /foreign payload/);
});

const features = {
  'Project Explorer'(f) {
    f.p.setActivity('Datasets');
    const tree = component(f.host, 'project-tree');
    assert.match(tree.textContent, /table · v1/);
    assert.doesNotMatch(tree.textContent, /draft.md/);
    assert.equal(tree.dataset.athenaProjectId, 'alpha');
  },
  async 'Workspace Tabs'(f) {
    const a = await f.open('manuscript'), b = await f.open('pdf');
    f.p.activateTab(a.dataset.athenaTabId);
    const menu = f.host.querySelector('[popover]');
    menu.matches = () => false;
    menu.showPopover = menu.hidePopover = () => {};
    action(f.host, 'tab-menu').click();
    action(f.host, 'tab-later').click();
    assert.deepEqual(json(f.p.getLayout().groups.primary.tabIds), [b.dataset.athenaTabId, a.dataset.athenaTabId]);
    assert.equal(f.p.openTab(f.resource('manuscript')), a.dataset.athenaTabId);
    f.p.setDirty(a.dataset.athenaTabId, true);
    assert.ok(f.host.querySelector('[data-athena-dirty=true]'));
  },
  async 'Split Views'(f) {
    const a = await f.open('manuscript'), b = await f.open('pdf');
    f.p.setSplit('horizontal');
    assert.equal(a.hidden || b.hidden, false);
    assert.equal(a.closest('[data-athena-group]').dataset.athenaGroup, 'primary');
    assert.equal(b.closest('[data-athena-group]').dataset.athenaGroup, 'secondary');
  },
  async 'Dockable Chat'(f) {
    const node = await f.open('conversation');
    const draft = node.querySelector('textarea');
    draft.value = 'consider the control group';
    event(draft, 'input');
    f.p.dockChat(node.dataset.athenaTabId);
    f.p.undockChat(node.dataset.athenaTabId);
    assert.equal(node.querySelector('textarea'), draft);
    assert.equal(draft.value, 'consider the control group');
  },
  async 'Research Inspector'(f) {
    const node = await f.open('manuscript');
    action(node, 'select-manuscript').click();
    await tick();
    assert.match(component(f.host, 'artifact-metadata').textContent, /draft.md · v1 · text\/markdown/);
    assert.match(component(f.host, 'selection-summary').textContent, /manuscript section/);
    action(f.host, 'send-to-tool').click();
    assert.equal(f.tool[0].manuscriptSection, 'draft.md');
  },
  async 'Scientific Dataset'(f) {
    const summary = await f.open('dataset');
    action(summary, 'open-viewer').click();
    const d = f.projects.get('alpha').datasets[0];
    const id = await f.p.registerDataset('registered', d.blob, d.format);
    await f.p.whenReady(id);
    assert.match(f.view(id).textContent, /Rows 1–3/);
    assert.ok(f.resource('dataset', r => r.artifactRef.artifactId === 'registered'));
    assert.deepEqual(json(f.calls.find(c => c.command === 'native_blob_register_dataset').args),
      { projectId: 'alpha', datasetId: 'registered', sha256: d.blob.sha256, format: d.format });
  },
  async 'CSV Viewer'(f) { assert.equal((await f.open('large_csv')).querySelectorAll('tbody tr').length, 3); },
  async 'Signal Viewer'(f) { assert.equal((await f.open('biomedical_signal')).querySelectorAll('svg').length, 2); },
  async 'NIfTI Viewer'(f) {
    const n = await f.open('nifti');
    assert.ok(n.querySelector('input[type=range]'));
    assert.ok(f.calls.some(c => c.command === 'native_blob_nifti_slice'));
  },
  async 'PDF Viewer'(f) {
    const n = await f.open('pdf');
    assert.match(n.textContent, /PDF pages/);
    f.p.closeTab(n.dataset.athenaTabId);
    const invoke = f.services.invoke;
    f.services.invoke = (cmd, ...args) => cmd === 'publication_pdf' ? Buffer.alloc(pdf.length) : invoke(cmd, ...args);
    const id = f.p.openTab(f.resource('pdf'));
    await f.p.whenReady(id);
    assert.match(f.view(id).textContent, /digest/);
  },
  async 'Manuscript'(f) {
    const v1 = await f.open('manuscript'), v2 = await f.open('manuscript', r => r.artifactRef.version === 2);
    assert.match(v1.textContent, /First edition/);
    assert.match(v2.textContent, /Revised discussion/);
    assert.notEqual(v1.dataset.athenaTabId, v2.dataset.athenaTabId);
  },
  async 'Literature'(f) {
    const n = await f.open('literature');
    [...n.querySelectorAll('button')].find(b => b.textContent === 'Citation graph').click();
    await tick();
    assert.match(n.textContent, /A → B/);
    const { args } = f.calls.find(c => c.command === 'paper_search');
    assert.equal(args.literature.editions[0].name, 'discovery-crossref.json');
  },
  async 'Notebook'(f) {
    const node = await f.open('notebook');
    assert.equal(node.querySelector('[data-cell-id=fit] [data-stream]').textContent, '42');
    assert.ok(node.querySelector('[aria-label="Notebook version history"]'));
  },
  async 'Engineering Results'(f) {
    const ex = f.projects.get('alpha').executions[1], receipt = ex.files[0];
    const pub = f.window.AthenaSurfaceContract.createPublicationRefFromReceipt(receipt);
    const id = f.p.onOpenSurfaceTab(pub, { receipt, execution: ex, resultKind: 'json' });
    await f.p.whenReady(id);
    assert.match(f.view(id).textContent, /17 ms/);
    assert.equal(f.view(id).dataset.athenaState, 'ready');
    const other = await f.open('experiment_result');
    assert.equal(other.dataset.athenaKind, 'experiment_result');
  },
  async 'Plugin Surfaces'(f) {
    const calls = f.calls.length, n = await f.open('plugin_surface');
    const frame = n.querySelector('iframe');
    assert.equal(frame.getAttribute('sandbox'), 'allow-scripts');
    assert.ok(frame.getAttribute('csp'));
    assert.equal(f.calls.length, calls);
    f.p.closeTab(n.dataset.athenaTabId);
    assert.equal(n.querySelector('iframe'), null);
    f.services.getGrants = () => [];
    const id = f.p.openTab(f.resource('plugin_surface'));
    await f.p.whenReady(id);
    assert.equal(f.view(id).dataset.athenaState, 'unavailable');
  },
  async 'Research Flow'(f) {
    const n = await f.open('research_flow');
    action(n.querySelector('[data-awg-node=analyse]'), 'inspect-task').click();
    action(f.host, 'send-to-agent').click();
    assert.equal(f.agent[0].graphNodeId, 'analyse');
    assert.match(n.textContent, /Depends on prepare/);
  },
  'Execution Panel'(f) {
    const rows = f.projects.get('alpha').executions;
    f.p.setJobs('alpha', rows.slice(1));
    assert.equal(component(f.host, 'job-list').children.length, 1);
    assert.equal(action(f.host, 'open-execution-result').textContent, 'Open analysis.json · v1');
  }
};
for (const [name, verify] of Object.entries(features)) test('Feature · ' + name, async t => verify(await fixture(t)));
