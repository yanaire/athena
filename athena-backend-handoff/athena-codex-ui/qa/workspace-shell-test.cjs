'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { createHash } = require('node:crypto');
const { parseHTML } = require('linkedom');

const projectId = 'lab-a', foreign = 'lab-b';
const sha256 = 'cd'.repeat(32);
const json = value => JSON.parse(JSON.stringify(value));
const tick = () => new Promise(resolve => setImmediate(resolve));
function selection(sourceKind, fields = {}, id = projectId) {
  return { projectId: id, artifactId: 'paper', artifactVersion: 2, sha256, sourceKind,
    provenance: { projectId: id, sourceKind: 'reader', sourceId: 'paper/v2', digest: sha256,
      toolVersion: '1.0', seed: 0, recordedAt: '2026-12-01T12:00:00Z' }, ...fields };
}
function memoryStorage() {
  const values = new Map();
  return { getItem: key => values.get(key) ?? null, setItem: (key, value) => values.set(key, value) };
}
function resource(kind, ref = kind, id = projectId) {
  return { projectId: id, kind, resourceRef: ref, tabId: ref, title: ref };
}
function fixture(t, configure = () => ({})) {
  const { window, document } = parseHTML('<html><body><main></main></body></html>');
  const context = vm.createContext({ window, document, AbortController, MutationObserver: window.MutationObserver,
    TextDecoder, TextEncoder, crypto: require('node:crypto').webcrypto, structuredClone });
  for (const name of ['surfaces-contract', 'engineering-renderers', 'surface-csv-viewer', 'surface-signal-viewer',
    'surface-nifti-viewer', 'mcp-app-host', 'plugin-surface-guest', 'surface-sdk', 'workspace-shell']) {
    const file = path.join(__dirname, '../ui', name + '.js');
    vm.runInContext(fs.readFileSync(file, 'utf8'), context, { filename: file });
  }
  const host = document.querySelector('main'), C = window.AthenaSurfaceContract;
  const bytes = new Map(), reads = [], agent = [], tool = [];
  function scientific(kind, title, buffer, signal) {
    const hash = createHash('sha256').update(buffer).digest('hex');
    bytes.set(hash, buffer);
    const viewer = kind === 'nifti' ? 'nifti_2d' : kind;
    const media = { large_csv: 'text/csv', nifti: 'application/x-nifti', biomedical_signal: 'application/octet-stream' };
    const pin = C.createArtifactRef({ dataset_id: title, version: 3, blob: { project_id: projectId, version: 1,
      sha256: hash, size_bytes: buffer.length, media_type: media[kind] } }, projectId, viewer, signal);
    return { kind, title, tabId: title, artifactRef: pin, projectId };
  }
  const csv = scientific('large_csv', 'observations', Buffer.from('id,value\n' +
    Array.from({ length: 80 }, (_, i) => i + ',' + i * 2).join('\n')));
  const signal = scientific('biomedical_signal', 'recording', Buffer.alloc(2 * 4 * 128),
    { modality: 'EEG', encoding: 'float32le-interleaved', samplingHz: 32, channels: ['A', 'B'] });
  const nifti = scientific('nifti', 'volume', Buffer.alloc(64));
  const chat = resource('conversation', 'Chat');
  function invoke(command, args, scope) {
    assert.equal(args.projectId, projectId);
    reads.push({ command, args, scope });
    if (command === 'native_blob_nifti_slice') return { axis: args.axis, index: args.index, dims: [2, 2, 2],
      width: 2, height: 2, min: 0, max: 3, values: [0, 1, 2, 3], manifest_sha256: sha256, bricks_read: 1 };
    assert.equal(command, 'native_blob_read_range');
    return bytes.get(args.sha256).subarray(args.offset, args.offset + args.length);
  }
  const options = { projectId, resources: [csv, signal, nifti, chat], storage: memoryStorage(),
    invoke, onSendToAgent: s => agent.push(s), onSendToTool: s => tool.push(s),
    surfaceRegistry: { conversation(node) { node.append(document.createElement('textarea')); } } };
  Object.assign(options, configure({ window, options, csv, signal, nifti, chat, invoke }));
  const shell = window.AthenaWorkspaceShell.mount(host, options);
  t.after(() => shell.destroy());
  const menu = host.querySelector('[popover]');
  menu.matches = selector => selector === ':popover-open' ? false : window.Element.prototype.matches.call(menu, selector);
  menu.showPopover = menu.hidePopover = () => {};
  const component = name => host.querySelector('[data-athena-component="' + name + '"]');
  const action = (name, inside = host) => inside.querySelector('[data-athena-action="' + name + '"]');
  const view = id => [...host.querySelectorAll('[data-athena-component="surface-host"]')].find(n => n.dataset.athenaTabId === id);
  const act = (name, prop, value) => {
    if (name === 'split') action('split-menu').click();
    if (['pin-tab', 'move-tab', 'dock-chat'].includes(name)) {
      const tab = [...host.querySelectorAll('[role=tab]')].find(n => n.dataset.athenaTabId === value);
      tab.dispatchEvent(new window.Event('contextmenu', { bubbles: true, cancelable: true }));
    }
    [...host.querySelectorAll('[data-athena-action="' + name + '"]')].find(n => n.dataset[prop] === value).click();
  };
  const event = (node, type) => node.dispatchEvent(new window.Event(type, { bubbles: true }));
  async function open(entry, placement) {
    const id = shell.openTab(entry, placement);
    await shell.whenReady(id);
    assert.equal(view(id).dataset.athenaState, 'ready', view(id).textContent);
    return view(id);
  }
  return { document, window, host, shell, options, view, component, action, act, open, event, csv, signal, nifti, chat, reads, agent, tool };
}

test('real CSV and signal tabs retain their controls, viewport, identity and pins on activation', async t => {
  const { shell, open, act, event, csv, signal, reads, component } = fixture(t);
  const a = await open(csv);
  const slider = a.querySelector('input[type=range]');
  slider.value = '40';
  event(slider, 'input');
  await tick();
  const b = await open(signal);
  b.querySelector('fieldset input').checked = false;
  event(b.querySelector('fieldset input'), 'change');
  await tick();
  assert.equal(b.querySelectorAll('svg').length, 1);
  const count = reads.length;
  act('activate-tab', 'athenaTabId', csv.tabId);
  assert.equal(a.hidden, false);
  assert.equal(b.hidden, true);
  assert.equal(a.querySelector('input[type=range]'), slider);
  assert.match(a.querySelector('output').textContent, /Rows 41–72/);
  assert.equal(shell.openTab({ ...signal, title: 'Renamed', tabId: 'another' }), signal.tabId);
  assert.equal(b.querySelectorAll('svg').length, 1);
  assert.equal(reads.length, count);
  act('pin-tab', 'athenaTabId', signal.tabId);
  assert.equal(shell.closeTab(signal.tabId), false);
  assert.equal(shell.getLayout().tabs.length, 2);
  act('pin-tab', 'athenaTabId', signal.tabId);
  act('close-tab', 'athenaTabId', signal.tabId);
  assert.equal(component('workspace-summary').textContent.includes('1 tab ·'), true);
  assert.equal(a.hidden, false);
});

test('split panes keep independent active tabs and all three panels resize and collapse', async t => {
  const { window, host, act, open, shell, csv, signal, component } = fixture(t);
  const a = await open(csv), b = await open(signal);
  act('split', 'athenaSplit', 'horizontal');
  assert.equal(a.closest('[data-athena-group]').dataset.athenaGroup, 'primary');
  assert.equal(b.closest('[data-athena-group]').dataset.athenaGroup, 'secondary');
  assert.ok(!a.hidden && !b.hidden);
  act('split', 'athenaSplit', 'vertical');
  assert.equal(component('workspace-shell').dataset.athenaSplit, 'vertical');
  a.dispatchEvent(new window.Event('focusin', { bubbles: true }));
  assert.equal(component('inspector-title').textContent, csv.title);
  for (const slot of ['explorer', 'inspector', 'execution']) {
    shell.setPanel(slot, { collapsed: false, sizeRatio: 1.5 });
    const separator = host.querySelector('[role=separator][data-athena-panel="' + slot + '"]');
    assert.equal(separator.getAttribute('aria-valuenow'), '90');
    const key = new window.Event('keydown', { bubbles: true });
    key.key = { explorer: 'ArrowLeft', inspector: 'ArrowRight', execution: 'ArrowDown' }[slot];
    separator.dispatchEvent(key);
    assert.equal(separator.getAttribute('aria-valuenow'), '85');
    shell.setPanel(slot, { sizeRatio: 0 });
    assert.equal(shell.getLayout().panels[slot].sizeRatio, 0.1);
    act('toggle-panel', 'athenaPanel', slot);
    assert.equal(separator.parentNode.hidden, true);
    act('toggle-panel', 'athenaPanel', slot);
    assert.equal(separator.parentNode.hidden, false);
  }
  act('move-tab', 'athenaTabId', csv.tabId);
  assert.equal(a.closest('[data-athena-group]').dataset.athenaGroup, 'secondary');
  assert.equal(b.hidden, true);
  act('split', 'athenaSplit', 'single');
  assert.equal(shell.getLayout().groups.primary.activeTabId, csv.tabId);
  assert.deepEqual(json(shell.getLayout().groups.secondary.tabIds), []);
});

test('moving the last secondary tab back collapses the empty split', async t => {
  const { shell, open, csv, signal, component } = fixture(t);
  await open(csv);
  await open(signal);
  shell.setSplit('horizontal');
  assert.deepEqual(json(shell.getLayout().groups.secondary.tabIds), [signal.tabId]);
  shell.moveTab(signal.tabId, 'primary');
  assert.equal(shell.getLayout().split, 'single');
  assert.deepEqual(json(shell.getLayout().groups.primary.tabIds), [csv.tabId, signal.tabId]);
  assert.equal(component('workspace-shell').dataset.athenaSplit, 'single');
});

test('Chat can close, dock and return with its draft while data stays in the center', async t => {
  const { shell, open, component, csv, chat, act } = fixture(t);
  const dataset = await open(csv);
  const conversation = await open(chat);
  conversation.querySelector('textarea').value = 'draft';
  act('dock-chat', 'athenaTabId', chat.tabId);
  assert.equal(conversation.parentNode, component('chat-dock'));
  assert.equal(dataset.hidden, false);
  assert.equal(shell.getLayout().panels.inspector.dockGroup, 'chat');
  act('undock-chat', 'athenaTabId', chat.tabId);
  assert.equal(conversation.querySelector('textarea').value, 'draft');
  assert.equal(conversation.closest('[data-athena-slot]').dataset.athenaSlot, 'workspace-center');
  act('close-tab', 'athenaTabId', chat.tabId);
  assert.equal(dataset.hidden, false);
  await open(chat);
  shell.dockChat(chat.tabId);
  assert.equal(shell.closeTab(chat.tabId), true);
  assert.equal(component('chat-dock').childElementCount, 0);
  assert.equal(dataset.isConnected, true);
});

test('restart restores the project layout, two live pinned editions and docked Chat', async t => {
  const storage = memoryStorage(), make = () => fixture(t, () => ({ storage }));
  const first = make();
  await first.open(first.csv);
  await first.open(first.signal, { group: 'secondary' });
  first.shell.setSplit('vertical');
  first.shell.pinTab(first.csv.tabId);
  await first.open(first.chat);
  first.shell.dockChat(first.chat.tabId);
  first.shell.setActivity('Literature');
  first.shell.setPanel('explorer', { sizeRatio: 0.31, collapsed: true });
  first.shell.setPanel('execution', { sizeRatio: 0.41, collapsed: false });
  first.shell.setSelection(selection('experiment_result'), first.chat.tabId);
  const expected = json(first.shell.getLayout());
  first.shell.destroy();
  const persisted = storage.getItem('athena:workspace-shell:lab-a');
  assert.deepEqual(JSON.parse(persisted), expected);
  assert.doesNotMatch(persisted, /provenance|textarea|blobRef/);

  const second = make();
  await Promise.all(expected.tabs.map(t => second.shell.whenReady(t.tabId)));
  assert.deepEqual(json(second.shell.getLayout()), expected);
  assert.match(second.view(second.csv.tabId).textContent, /Rows 1–32/);
  assert.equal(second.view(second.signal.tabId).querySelectorAll('svg').length, 2);
  assert.equal(second.view(second.chat.tabId).closest('[data-athena-slot]').dataset.athenaSlot, 'inspector');
  assert.equal(second.shell.getSelection(), null);
});

test('invalid schema, scope, panel dimensions and tab ownership discard the entire saved layout', t => {
  const base = fixture(t);
  base.shell.openTab(base.chat);
  const layout = json(base.shell.getLayout());
  for (const mutate of [l => l.workspace.schemaVersion++, l => { l.workspace.projectId = foreign; },
    l => { l.tabs[0].projectId = foreign; }, l => { l.panels.explorer.sizeRatio = 0.01; },
    l => { l.groups.primary.activeTabId = 'absent'; }, l => l.groups.primary.tabIds.push(l.tabs[0].tabId),
    l => { l.tabs[0].payload = 'runtime-only'; }]) {
    const storage = memoryStorage(), invalid = structuredClone(layout);
    mutate(invalid);
    storage.setItem('athena:workspace-shell:lab-a', JSON.stringify(invalid));
    const fresh = fixture(t, () => ({ storage }));
    assert.equal(fresh.shell.getLayout().tabs.length, 0);
    assert.equal(fresh.shell.getLayout().workspace.projectId, projectId);
  }
});

test('switching projects aborts native reads, retires async mounts, purges jobs, and rejects stale callbacks even after switching back', async t => {
  let finishRead, finishMount, oldContext, destroyed = 0, held = true, readSignal;
  const plugin = resource('plugin_surface', 'delayed-plugin');
  const other = resource('conversation', 'Only B', foreign);
  const f = fixture(t, ({ options, invoke }) => ({
    resources: [...options.resources, plugin, other],
    invoke(command, args, scope) {
      if (!held) return invoke(command, args, scope);
      readSignal = scope.signal;
      return new Promise(resolve => { finishRead = () => resolve(invoke(command, args, scope)); });
    },
    surfaceRegistry: { ...options.surfaceRegistry, plugin_surface(node, ctx) {
      if (!held) return;
      oldContext = ctx;
      return new Promise(resolve => { finishMount = () => {
        node.textContent = 'late content';
        resolve({ destroy() { destroyed++; } });
      }; });
    } }
  }));
  const { shell, host, csv, agent, tool, component } = f;
  shell.openTab(csv);
  shell.openTab(plugin);
  const pending = [shell.whenReady(csv.tabId), shell.whenReady(plugin.tabId)];
  oldContext.setSelection(selection('engineering_artifact'));
  shell.setJobs(projectId, [{ projectId, jobId: 'job-A', state: 'running' }]);
  shell.switchProject(foreign);
  assert.ok(readSignal.aborted && oldContext.signal.aborted);
  assert.equal(shell.getSelection(), null);
  assert.equal(shell.getLayout().tabs.length, 0);
  assert.doesNotMatch(host.textContent, /observations|delayed-plugin|job-A/);
  shell.setActivity('Conversations');
  assert.equal(component('resource-list').textContent, 'Only B');
  assert.throws(() => shell.openTab(csv), /project/);
  assert.throws(() => shell.sendToAgent(selection('experiment_result')), /project/);
  assert.throws(() => shell.sendToTool(selection('experiment_result', { provenance: { projectId } }, foreign)), /project/);
  assert.throws(() => shell.setJobs(projectId, []), /project/);
  assert.throws(() => shell.setResources(projectId, []), /project/);
  await f.open(other);
  held = false;
  shell.switchProject(projectId);
  finishMount();
  finishRead();
  await Promise.all(pending);
  await shell.whenReady(csv.tabId);
  assert.equal(destroyed, 1);
  assert.doesNotMatch(host.textContent, /late content|Only B/);
  assert.equal(shell.getSelection(), null);
  assert.throws(() => oldContext.sendToTool(selection('engineering_artifact')), /closed/);
  assert.equal(agent.length + tool.length, 0);
  shell.switchProject(foreign);
  assert.equal(shell.getLayout().groups.primary.activeTabId, other.tabId);
});

test('native controls hand exact CSV rows, signal channels/seconds, and a verified NIfTI slice to Agent and Tool', async t => {
  const { open, event, action, csv, signal, nifti, agent, tool, shell } = fixture(t);
  const a = await open(csv);
  for (const index of [2, 3]) {
    const box = a.querySelectorAll('tbody input')[index];
    box.checked = true;
    event(box, 'change');
  }
  a.querySelector('select').options[1].selected = true;
  event(a.querySelector('select'), 'change');
  action('send-to-tool').click();
  a.querySelector('button').click();
  const b = await open(signal);
  const channel = b.querySelector('fieldset input');
  channel.checked = false;
  event(channel, 'change');
  action('send-to-agent').click();
  action('send-to-tool').click();
  const [start, end] = b.querySelectorAll('input[type=number]');
  start.value = '0.25';
  end.value = '1.5';
  event(end, 'input');
  b.querySelector('.rerun').click();
  action('send-to-tool').click();
  const n = await open(nifti);
  const slider = n.querySelector('input[type=range]');
  slider.value = '1';
  event(slider, 'input');
  await tick();
  assert.equal(action('send-to-tool').disabled, false);
  action('send-to-tool').click();
  assert.equal(agent.length, 3);
  n.querySelector('button').click();
  assert.deepEqual(json(agent), json(tool));
  const expected = [
    [csv, 'csv_range', { range: [2, 3], channels: ['value'] }],
    [signal, 'signal_channels', { channels: ['B'] }],
    [signal, 'signal_interval', { range: [0.25, 1.5], channels: ['B'] }],
    [nifti, 'nifti_slice', { slice: 1 }]
  ];
  for (const [i, [entry, sourceKind, coordinates]] of expected.entries()) {
    const pin = entry.artifactRef, plane = sourceKind === 'nifti_slice';
    assert.deepEqual(json(agent[i]), {
      projectId, artifactId: pin.artifactId, artifactVersion: pin.version, sha256: pin.sha256, sourceKind, ...coordinates,
      provenance: { projectId, sourceKind: entry.kind, sourceId: pin.dataVersionKey + (plane ? ':axial' : ''),
        digest: plane ? sha256 : pin.sha256 }
    });
  }
  assert.equal(shell.getSelection().slice, 1);
});

test('all explorer contexts open project-scoped resources; registry selections travel with their original provenance', async t => {
  const cases = [
    ['Conversations', 'conversation'], ['Missions', 'mission'], ['Datasets', 'dataset'],
    ['Literature', 'literature', 'literature_passage', { passage: 'Evidence from the methods section.' }],
    ['Literature', 'pdf'], ['Manuscripts', 'manuscript', 'manuscript_section', { manuscriptSection: 'Methods' }],
    ['Engineering', 'engineering_artifact', 'engineering_artifact'], ['Engineering', 'experiment_result', 'experiment_result'],
    ['Flow', 'research_flow', 'research_graph_node', { graphNodeId: 'node-1' }], ['Plugins', 'plugin_surface']
  ];
  const entries = cases.map(([, kind]) => resource(kind));
  const registry = new Map(cases.map(([, kind, type, fields]) => [kind, (node, ctx) => {
    const pick = node.ownerDocument.createElement('button');
    pick.textContent = 'Select';
    if (type) pick.onclick = () => ctx.setSelection(selection(type, fields));
    node.append(pick);
  }]));
  const f = fixture(t, () => ({ resources: [...entries, resource('pdf', 'Foreign paper', foreign)], surfaceRegistry: registry }));
  const slots = [...f.host.querySelectorAll('[data-athena-slot]')].map(el => el.dataset.athenaSlot);
  assert.deepEqual(slots, ['activity-bar', 'project-explorer', 'workspace-center', 'inspector', 'execution-panel', 'status-bar']);
  for (const [activity, kind, type, fields] of cases) {
    f.act('activity', 'athenaActivity', activity);
    assert.equal(f.component('project-tree').dataset.athenaProjectId, projectId);
    assert.doesNotMatch(f.component('resource-list').textContent, /Foreign paper/);
    f.act('open-resource', 'athenaKind', kind);
    await f.shell.whenReady(kind);
    const view = f.view(kind);
    assert.equal(view.dataset.athenaState, 'ready');
    if (!type) continue;
    view.querySelector('button').click();
    f.action('send-to-agent').click();
    f.action('send-to-tool').click();
    assert.deepEqual(json(f.agent.at(-1)), selection(type, fields));
    assert.deepEqual(json(f.tool.at(-1)), selection(type, fields));
  }
  assert.equal(f.agent.length, 5);
});

test('strict wire validation rejects malformed selections and mixed naming without delivering them', async t => {
  const { shell, open, chat, agent, tool } = fixture(t);
  await open(chat);
  const good = selection('signal_interval', { range: [-2, 1], channels: ['ECG'] });
  for (const patch of [{ project_id: foreign }, { sourceKind: 'unknown' }, { artifactVersion: '2' },
    { artifactVersion: 0 }, { sha256: sha256.toUpperCase() }, { range: [3, 1] }, { range: [0, Infinity] },
    { channels: null }, { channels: [' '] }, { slice: -1 }, { range: null },
    { sourceKind: 'research_graph_node' }, { sourceKind: 'signal_channels', channels: [] },
    { provenance: { ...good.provenance, seed: -1 } }, { provenance: { ...good.provenance, ignored: false } },
    { provenance: { ...good.provenance, digest: 'unverified' } }]) {
    assert.throws(() => shell.sendToAgent({ ...good, ...patch }));
    assert.throws(() => shell.sendToTool({ ...good, ...patch }));
  }
  assert.equal(agent.length + tool.length, 0);
  shell.setSelection(good);
  good.range[0] = 0;
  good.provenance.sourceId = 'changed';
  shell.sendToAgent();
  agent[0].range[1] = 5;
  shell.sendToTool();
  assert.deepEqual(json(tool[0].range), [-2, 1]);
  assert.equal(tool[0].provenance.sourceId, 'paper/v2');
});

test('shell mounts and disposes a real SDK surface and ignores late resource resolution', async t => {
  const descriptor = { surfaceId: 'results', kind: 'json', placement: 'workspace', pluginId: 'biosignal-stats',
    artifact: { projectId, artifactId: 'paper', version: 2, sha256, sizeBytes: 12, mediaType: 'application/json',
      verificationLevel: 'published' } };
  const dir = path.resolve(__dirname, '../../../examples/plugins/biosignal-stats');
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'plugin.json')));
  const entry = { ...resource('plugin_surface'), surfaceRef: descriptor, data: { run: 1 },
    plugin: { manifest, html: fs.readFileSync(path.join(dir, manifest.surfaces[0].entry), 'utf8') } };
  let binding, handle, finish, resolverSignal, disposals = 0;
  const f = fixture(t, ({ window }) => {
    const sdk = window.AthenaSurfaceSdk;
    window.AthenaSurfaceSdk = { mount(node, options) {
      binding = options;
      handle = sdk.mount(node, options);
      return { dispose() { disposals++; handle.dispose(); } };
    } };
    return { getGrants: () => manifest.required_permissions.map(capability => ({ projectId, capability })),
      readArtifact: () => new Uint8Array(), resolveResource(tab, { signal }) {
      resolverSignal = signal;
      return new Promise(resolve => { finish = resolve; });
    } };
  });
  const view = await f.open(entry);
  assert.ok(view.querySelector('iframe'));
  assert.equal(binding.placement, 'workspace');
  assert.equal(binding.surfaceId, descriptor.surfaceId);
  assert.deepEqual(json(binding.artifactRef), descriptor.artifact);
  assert.equal(binding.data, entry.data);
  assert.equal(binding.getProjectId(), projectId);
  assert.equal(binding.readArtifact, f.options.readArtifact);
  assert.throws(() => binding.onSelection(selection('experiment_result', { artifactVersion: 1 })), /edition/);
  handle.selection({ channels: ['ECG'] });
  f.shell.sendToTool();
  assert.equal(f.tool[0].sourceKind, 'experiment_result');
  assert.equal(f.tool[0].provenance.sourceId, 'biosignal-stats/results');
  assert.throws(() => f.shell.openTab({ ...entry, surfaceRef: { ...descriptor,
    artifact: { ...descriptor.artifact, projectId: foreign } } }), /foreign/);
  f.shell.switchProject(foreign);
  assert.equal(disposals, 1);
  assert.equal(view.querySelector('iframe'), null);
  assert.equal(binding.getProjectId(), null);
  f.shell.switchProject(projectId);
  const pending = f.shell.whenReady(entry.tabId);
  f.shell.closeTab(entry.tabId);
  assert.equal(resolverSignal.aborted, true);
  finish(entry);
  await pending;
  assert.equal(f.view(entry.tabId), undefined);
});
