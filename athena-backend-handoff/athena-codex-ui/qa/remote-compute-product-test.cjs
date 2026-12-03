'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { createHash, webcrypto } = require('node:crypto');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML, EventTarget, CustomEvent } = require('linkedom');

const projectId = 'study';
const jobId = 'sample';
const targetId = 'batch';
const endpoint = { host: 'lab.example', user: 'research', port: 2222, remoteRoot: '/lab/work' };
const registration = { targetId, kind: 'SlurmCluster', fixture: true, endpoint: null };
const fixture = { projectId, registration, origin: 'SimulatedFixture', connection: 'Unprobed', fingerprint: null };
const running = { projectId, jobId, targetId, origin: fixture.origin, state: 'Running', resultSha256: null, resultBytes: null };
const sampleCount = 8000;
const csv = 'sample,elapsed_ns\r\n' + Array.from({ length: sampleCount }, (_, i) => i + ',' + i * 100 + '\r\n').join('');
const chunkSize = 64 * 1024;
const size = Buffer.byteLength(csv);
const sha256 = createHash('sha256').update(csv).digest('hex');
const completed = { ...running, state: 'Completed', resultBytes: size, resultSha256: sha256 };
const receipt = { project: projectId, name: 'compute-fixture.csv', version: 1, size, sha256, media_type: 'text/csv' };

async function desktop(t, targets = []) {
  const { document, window: dom } = parseHTML('<html><body><aside id="devices"></aside><aside id="settings"></aside><aside id="execution"></aside><main></main></body></html>');
  // LinkeDOM implements only the getter for select.value.
  const proto = dom.HTMLSelectElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, 'value');
  Object.defineProperty(proto, 'value', { configurable: true,
    get() { return (this.querySelector('option[selected]') || this.options[0])?.value ?? ''; },
    set(value) { for (const o of this.options) o.toggleAttribute('selected', o.value === value); }
  });
  t.after(() => Object.defineProperty(proto, 'value', descriptor));
  const window = new EventTarget();
  const storage = new Map();
  window.localStorage = { getItem: k => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };
  const timers = new Map();
  let timerId = 0;
  const context = vm.createContext({ window, document, MutationObserver: dom.MutationObserver, AbortController,
    CustomEvent, structuredClone, crypto: webcrypto, TextEncoder, TextDecoder,
    setTimeout(fn) { timers.set(++timerId, fn); return timerId; }, clearTimeout(id) { timers.delete(id); } });
  for (const script of ['surfaces-contract', 'surface-renderer', 'engineering-renderers', 'native-results',
    'workspace-shell', 'native-workspace-bridge', 'native-compute']) {
    vm.runInContext(readFileSync(path.join(__dirname, '../ui', script + '.js'), 'utf8'), context, { filename: script + '.js' });
  }

  let selected = projectId;
  const steps = [], errors = [];
  function expect(command, args, reply) {
    steps.push({ command, args, reply });
  }
  async function invoke(command, args) {
    // UI actions catch IPC errors. Record assertion failures outside the action as well.
    const step = steps.shift();
    try {
      assert.equal(command, step?.command);
      assert.deepEqual(structuredClone(args), step.args);
    } catch (e) {
      errors.push(e);
      throw e;
    }
    if (step.reply instanceof Error) throw step.reply;
    return structuredClone(await step.reply);
  }
  t.after(() => {
    if (errors.length) throw errors[0];
    assert.deepEqual(steps.map(s => s.command), []);
  });
  const snapshot = () => ({ engineKind: 'native', selectedProjectId: selected, projects: [
    { id: projectId, name: 'Study' }, { id: 'other', name: 'Other' }], sessions: [], selectedSessionId: null });
  const bridge = window.AthenaNativeWorkspaceBridge.mount(document.querySelector('main'), {
    snapshot: snapshot(), usePyramid: false,
    invoke(command, args) {
      if (command === 'select_project') { selected = args.projectId; return snapshot(); }
      return invoke(command, args);
    }
  });
  t.after(() => bridge.destroy());
  await bridge.ready;
  const hosts = Object.fromEntries(['devices', 'settings', 'execution'].map(id => [id, document.getElementById(id)]));
  function ipc(name, args, reply) {
    expect('native_compute_' + name, { projectId: selected, ...args }, reply);
  }
  async function mount(rows) {
    ipc('list_targets', {}, rows);
    const workspace = bridge.project;
    const panel = window.AthenaNativeCompute.mount(hosts, { projectId: selected, signal: workspace.signal, invoke, workspace });
    t.after(() => panel.destroy());
    await panel.ready;
    return panel;
  }
  const panel = await mount(targets);
  const field = name => document.querySelector('aside [name="' + name + '"]');
  const button = name => document.querySelector('[data-compute-action="' + name + '"]');
  return { bridge, panel, mount, expect, ipc, hosts, field, button, document,
    act: name => button(name).onclick(),
    status: () => hosts.execution.querySelector('output').textContent,
    message: () => hosts.execution.querySelector('[role=status]').textContent,
    connection: () => hosts.devices.querySelector('output').textContent,
    async poll() {
      assert.equal(timers.size, 1);
      const [[id, fn]] = timers;
      timers.delete(id);
      fn();
      await new Promise(resolve => setImmediate(resolve));
    }
  };
}

const logs = (job, stdout, stderr = 'Clock: monotonic_ns') => ({ job, stdout, stderr });
function observe(d, command, job, stdout) {
  d.ipc(command, { jobId }, job);
  d.ipc('job_logs', { jobId }, logs(job, stdout));
}
function submit(d) {
  d.field('jobId').value = jobId;
  d.field('samples').value = String(sampleCount);
  d.ipc('submit_job', { request: { jobId, targetId, samples: sampleCount, intervalMs: 0 } }, running);
}

test('register fixture and cluster, reject unapproved SSH and approve the reviewed fingerprint', async t => {
  const d = await desktop(t);
  const kind = d.field('kind');
  kind.value = 'Fixture';
  kind.onchange();
  d.field('targetId').value = targetId;
  d.ipc('register_target', { registration }, fixture);
  d.ipc('list_targets', {}, [fixture]);
  await d.act('register');
  assert.match(d.connection(), /Simulated Slurm fixture/);

  kind.value = 'SlurmCluster';
  kind.onchange();
  d.field('targetId').value = 'hpc';
  for (const [name, value] of Object.entries(endpoint)) d.field(name).value = String(value);
  const remote = { targetId: 'hpc', kind: 'SlurmCluster', fixture: false, endpoint };
  const target = { projectId, registration: remote, origin: 'RealSlurmCluster', connection: 'ApprovalRequired', fingerprint: null };
  d.ipc('register_target', { registration: remote }, target);
  d.ipc('list_targets', {}, [fixture, target]);
  await d.act('register');
  assert.match(d.connection(), /Real Slurm cluster · execution pending · ApprovalRequired/);
  d.ipc('discover_environment', { targetId: 'hpc' }, Error('Approve the SSH host key first.'));
  d.ipc('list_targets', {}, [fixture, target]);
  await d.act('discover');
  assert.match(d.message(), /Approve the SSH host key first/);

  const key = Buffer.concat([
    Buffer.from([0, 0, 0, 11]),
    Buffer.from('ssh-ed25519'),
    Buffer.from([0, 0, 0, 32]),
    Uint8Array.from({ length: 32 }, (_, index) => index),
  ]).toString('base64');
  const knownHosts = '[lab.example]:2222 ssh-ed25519 ' + key;
  const fingerprint = 'SHA256:' + createHash('sha256').update(Buffer.from(key, 'base64')).digest('base64').replace(/=+$/, '');
  d.field('knownHosts').value = knownHosts;
  d.field('fingerprint').value = 'SHA256:wrong';
  d.ipc('approve_host_key', { targetId: 'hpc', knownHosts, fingerprint: 'SHA256:wrong' }, Error('Fingerprint mismatch.'));
  await d.act('approve');
  assert.match(d.message(), /Fingerprint mismatch/);
  assert.match(d.connection(), /ApprovalRequired/);
  d.field('fingerprint').value = fingerprint;
  const pinned = { ...target, fingerprint, connection: 'Pinned' };
  d.ipc('approve_host_key', { targetId: 'hpc', knownHosts, fingerprint }, pinned);
  d.ipc('list_targets', {}, [fixture, pinned]);
  await d.act('approve');
  assert.equal(d.connection(), 'Real Slurm cluster · execution pending · Pinned · ' + fingerprint);
  d.field('jobId').value = jobId;
  d.ipc('submit_job', { request: { jobId, targetId: 'hpc', samples: 1000, intervalMs: 0 } }, Error('Real lab execution is pending acceptance.'));
  await d.act('submit');
  assert.match(d.message(), /pending acceptance/);
  assert.equal(d.status(), '');
});

test('submit, poll progress and logs, verify chunk receipt, then open the pinned Workspace edition', async t => {
  const d = await desktop(t, [fixture]);
  submit(d);
  observe(d, 'job_status', running, '800/8000');
  await d.act('submit');
  assert.match(d.status(), /Simulated Slurm fixture · Running/);
  assert.deepEqual([...d.hosts.execution.querySelectorAll('pre')].map(n => n.textContent), ['800/8000', 'Clock: monotonic_ns']);
  observe(d, 'job_status', completed, '8000/8000');
  await d.poll();
  assert.match(d.status(), /Completed/);
  assert.match(d.hosts.execution.textContent, /8000\/8000/);
  d.field('approvedBytes').value = String(size - 1);
  await d.act('download');
  assert.match(d.message(), /approved byte limit/);
  d.field('approvedBytes').value = String(size);
  const args = { jobId, sha256, approvedBytes: size };
  const part = { projectId, jobId, offset: chunkSize, receipt: null };
  let finish;
  const final = new Promise(resolve => { finish = resolve; });
  d.ipc('download_result', args, part);
  d.ipc('download_result', args, final);
  const download = d.act('download');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(d.message(), 'Downloaded ' + chunkSize + ' of ' + size + ' bytes');
  assert.equal(d.button('open').hidden, true);
  finish({ ...part, offset: size, receipt: { ...receipt, sha256: '0'.repeat(64) } });
  await download;
  assert.match(d.message(), /receipt mismatch/i);
  assert.equal(d.button('open').hidden, true);

  d.ipc('download_result', args, { ...part, offset: size, receipt });
  await d.act('download');
  assert.equal(d.button('open').hidden, false);
  d.expect('publication_read', { projectId, name: receipt.name, version: 1, sha256 }, { receipt, text: csv.slice(0, chunkSize), truncated: true });
  await d.act('open');
  const [tab] = d.bridge.project.getLayout().tabs;
  await d.bridge.project.whenReady(tab.tabId);
  const view = [...d.document.querySelectorAll('[role=tabpanel]')].find(node => node.dataset.athenaTabId === tab.tabId);
  assert.equal(view.dataset.athenaState, 'ready', view.textContent);
  assert.match(view.textContent, /compute-fixture\.csv/);
  assert.equal(d.bridge.project.getSelection().sha256, sha256);
});

test('cancel an active job and reconnect to its saved ID after remount', async t => {
  const d = await desktop(t, [fixture]);
  submit(d);
  observe(d, 'job_status', running, '800/8000');
  await d.act('submit');
  const cancelled = { ...running, state: 'Cancelled' };
  observe(d, 'cancel_job', cancelled, '800/8000');
  await d.act('cancel');
  assert.match(d.status(), /Cancelled/);
  d.panel.destroy();
  await d.mount([fixture]);
  assert.equal(d.field('jobId').value, jobId);
  observe(d, 'reconnect', cancelled, '800/8000');
  await d.act('reconnect');
  assert.match(d.status(), /Cancelled/);
  assert.equal(d.button('open').hidden, true);
});

test('switch project while downloading and discard the late publication receipt', async t => {
  const d = await desktop(t, [fixture]);
  submit(d);
  observe(d, 'job_status', completed, '8000/8000');
  await d.act('submit');
  let finish;
  const final = new Promise(resolve => { finish = resolve; });
  d.ipc('download_result', { jobId, approvedBytes: 1048576, sha256 }, final);
  const staleOpen = d.button('open');
  const download = d.act('download');
  await d.bridge.switchProject('other');
  assert.equal(d.hosts.execution.children.length, 0);
  await d.mount([]);
  finish({ projectId, jobId, offset: size, receipt });
  await download;
  await staleOpen.onclick();
  assert.equal(staleOpen.hidden, true);
  assert.equal(d.button('open').hidden, true);
  assert.notEqual(d.field('jobId').value, jobId);
  assert.equal(d.connection(), 'No target registered');
  assert.equal(d.status(), '');
  assert.equal(d.bridge.project.getLayout().tabs.length, 0);
});
