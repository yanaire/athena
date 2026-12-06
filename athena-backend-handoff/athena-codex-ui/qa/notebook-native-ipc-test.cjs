'use strict';
const { test, before } = require('node:test');
const assert = require('node:assert/strict');
const { spawn, execFile } = require('node:child_process');
const { createHash, webcrypto } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { createInterface } = require('node:readline');
const { setTimeout: delay } = require('node:timers/promises');
const { promisify } = require('node:util');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const root = path.resolve(__dirname, '../../..');
const contract = 'native::notebook::tests::renderer_ipc_contract';
let executable;
before(async () => {
  const { stdout } = await promisify(execFile)('cargo', ['test', '--manifest-path', 'src-tauri/Cargo.toml',
    '--bin', 'athena-desktop', '--no-run', '--message-format=json'], { cwd: root, maxBuffer: 16 * 1024 * 1024 });
  executable = stdout.trim().split('\n').map(line => JSON.parse(line))
    .find(msg => msg.target?.name === 'athena-desktop' && msg.profile?.test && msg.executable)?.executable;
  assert.ok(executable, 'Cargo did not produce the desktop test binary');
});

async function until(predicate, label) {
  const end = Date.now() + 30000;
  while (!predicate()) {
    assert.ok(Date.now() < end, 'Timed out waiting for ' + label);
    await delay(10);
  }
}

async function fixture(t, listDatasets) {
  const child = spawn(executable, ['--exact', contract, '--nocapture'], {
    cwd: root, env: { ...process.env, ATHENA_NOTEBOOK_RENDERER_TEST: '1' }, stdio: ['pipe', 'pipe', 'inherit']
  });
  const pending = new Map(), listeners = new Set(), commands = new Set();
  const ready = Promise.withResolvers();
  let next = 0, streamHook, replyHook, activeProject = 'study';
  const exited = new Promise(resolve => child.on('close', code => {
    const error = new Error('Rust notebook transport exited with ' + code);
    ready.reject(error);
    for (const task of pending.values()) task.reject(error);
    resolve(code);
  }));
  child.once('error', ready.reject);
  createInterface({ input: child.stdout }).on('line', line => {
    const offset = line.indexOf('NOTEBOOK ');
    if (offset < 0) return;
    const msg = JSON.parse(line.slice(offset + 9));
    if (msg.ready) ready.resolve();
    else if (msg.event) {
      assert.equal(msg.event, 'athena-notebook-stream');
      for (const listener of listeners) listener({ payload: msg.payload });
      streamHook?.(msg.payload);
    } else {
      const task = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) task.reject(Object.assign(new Error(msg.error.message), { code: msg.error.code }));
      else task.resolve(msg.value);
    }
  });
  async function invoke(command, args) {
    commands.add(command);
    if (command === 'native_blob_list' && listDatasets) return listDatasets(args);
    const id = ++next, task = Promise.withResolvers();
    pending.set(id, task);
    child.stdin.write(JSON.stringify({ id, command, args }) + '\n');
    const reply = await task.promise;
    await replyHook?.(command, reply);
    return reply;
  }
  const { window, document } = parseHTML('<main></main>');
  // linkedom exposes window as a global proxy. Give this VM its own Tauri window.
  const browser = { Event: window.Event, crypto: webcrypto, __TAURI__: { core: { invoke },
    event: { async listen(event, fn, options) {
      assert.equal(event, 'athena-notebook-stream');
      assert.equal(options.target.kind, 'WebviewWindow');
      assert.equal(options.target.label, 'native');
      listeners.add(fn);
      return () => listeners.delete(fn);
    } } } };
  let download;
  const urls = { createObjectURL(blob) { download = blob; return 'blob:test'; }, revokeObjectURL() {} };
  const ctx = vm.createContext({ window: browser, document, AbortController, Blob, URL: urls, setTimeout,
    MutationObserver: window.MutationObserver });
  for (const name of ['workspace-shell', 'markdown', 'surface-notebook', 'native-notebook']) {
    vm.runInContext(fs.readFileSync(path.join(__dirname, '../ui', name + '.js'), 'utf8'), ctx, { filename: name });
  }
  let api;
  const shell = browser.AthenaWorkspaceShell.mount(document.querySelector('main'), { projectId: activeProject,
    surfaceRegistry: { plugin_surface: (node, context) => api.mount(node, context),
      engineering_artifact: (node, context) => api.mountArtifact(node, context) } });
  const connect = () => browser.AthenaNativeNotebook.connect({ projectId: activeProject, workspace: shell });
  api = connect();
  t.after(async () => {
    shell.destroy();
    child.stdin.end();
    const timer = setTimeout(() => child.kill(), 5000);
    try { assert.equal(await exited, 0); } finally { clearTimeout(timer); }
  });
  await ready.promise;
  return { get api() { return api; }, shell, document, window, commands, listeners, invoke,
    onStream(fn) { streamHook = fn; }, onReply(fn) { replyHook = fn; }, download: () => download,
    async mount(edition) {
      const tab = api.openTab(edition);
      await shell.whenReady(tab);
      const panel = [...document.querySelectorAll('[role=tabpanel]')].find(p => p.dataset.athenaTabId === tab);
      assert.equal(panel.dataset.athenaState, 'ready', panel.textContent);
      return panel;
    },
    async switchProject(id) {
      await invoke('select_test_project', { projectId: id });
      activeProject = id;
      shell.switchProject(id, []);
      api = connect();
    }
  };
}
const button = (panel, name) => [...panel.querySelectorAll('button')].find(b => (b.getAttribute('aria-label') || b.textContent) === name);
const code = (cellId, source) => ({ cellId, kind: 'code', source });
const book = 'signals';

test('selects a registered dataset edition and attaches it through the native notebook service',
  { skip: process.platform === 'win32' }, async t => {
    let entry;
    const f = await fixture(t, args => {
      assert.equal(args.projectId, 'study');
      return [entry, { ...entry, blob: { ...entry.blob, project_id: 'other' } }];
    });
    entry = await f.invoke('register_test_notebook_dataset', { projectId: 'study' });
    const panel = await f.mount(await f.api.create([], book));
    await button(panel, 'Find datasets').onclick();
    const select = panel.querySelector('[aria-label="Registered dataset edition"]');
    assert.equal(select.options.length, 1);
    select.options[0].selected = true;
    await button(panel, 'Attach dataset').onclick();
    const status = panel.querySelector('output[role=status]');
    assert.match(status.textContent, /inputs\/dataset-observations-v1\.csv/);
    assert.ok(f.commands.has('native_notebook_attach_dataset'));
    await button(panel, 'Attach dataset').onclick();
    assert.match(status.textContent, /already present/);
  });

test('create, list and open notebooks, import a Jupyter file, download and reimport its edition', async t => {
  const f = await fixture(t);
  const edition = await f.api.create([{ cellId: 'intro', kind: 'markdown', source: '# Signals' }], book);
  assert.deepEqual(await f.api.list(), [edition.notebookRef]);
  assert.deepEqual(await f.api.open(book), edition);
  const panel = await f.mount(edition);
  assert.equal(panel.querySelector('.ac-notebook-cells h1').textContent, 'Signals');
  const ipynb = { nbformat: 4, nbformat_minor: 2, metadata: {}, cells: [
    { cell_type: 'code', metadata: {}, source: ['x = 1\n', 'x + 2'], execution_count: null, outputs: [] }
  ] };
  const picker = panel.querySelector('input[type=file]');
  Object.defineProperty(picker, 'files', { value: [new File([JSON.stringify(ipynb)], 'trial.ipynb')] });
  await picker.onchange();
  const pins = await f.api.list();
  assert.equal(pins.length, 2);
  const imported = await f.api.open(pins.find(p => p.notebookId !== book).notebookId);
  assert.equal(imported.document.cells[0].source, 'x = 1\nx + 2');
  const tab = await f.mount(imported);
  await button(tab, 'Export .ipynb').onclick();
  const saved = JSON.parse(await f.download().text());
  assert.equal(saved.nbformat, 4);
  assert.equal(saved.metadata.athena.notebook_id, imported.notebookRef.notebookId);
  assert.deepEqual(await f.api.importIpynb(JSON.stringify(saved)), imported);
  assert.equal(f.commands.has('native_notebook_kernel_start'), false);
});

test('live local Python streams into a cell, renders PNG and DataFrame, publishes a tab and restores history',
  { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t);
    const initial = await f.api.create([code('measure', [
      'import os', 'os.write(1,b"measuring")', 'os.write(2,b"sampling")',
      'import pandas as pd', 'import matplotlib.pyplot as plt',
      'df = pd.DataFrame({"mean": [2.5]}, index=["trial A"])', 'plt.plot([0,1])', 'df'
    ].join('\n')), code('loop', "import os\nos.write(1,b'loop ready')\nwhile True: pass")], book);
    const panel = await f.mount(initial);
    const kernelMenu = [...panel.querySelectorAll('details')].find(node => node.querySelector('summary')?.textContent === 'Select kernel');
    kernelMenu.open = true;
    await button(panel, 'Find kernels').onclick();
    const choices = panel.querySelector('[aria-label="Local Python interpreter"]');
    let started;
    f.onReply((command, env) => { if (command === 'native_notebook_kernel_start') started = env; });
    for (const opt of choices.children) {
      opt.selected = true;
      await button(panel, 'Start local Python').onclick();
      if (started?.package_versions.pandas && started.package_versions.matplotlib) break;
      await f.api.shutdown(book);
      started = null;
    }
    assert.ok(started?.package_versions.pandas && started.package_versions.matplotlib, 'Live science kernel required');
    const observed = new Map();
    f.onStream(chunk => {
      const nodes = panel.querySelectorAll('span[data-stream=' + chunk.stream + ']');
      if (nodes.length) observed.set(chunk.stream, nodes[nodes.length - 1].textContent);
    });
    await button(panel, 'Run Cell').onclick();
    assert.equal(observed.get('stdout'), 'measuring');
    assert.equal(observed.get('stderr'), 'sampling');
    assert.equal(f.listeners.size, 0);
    const image = panel.querySelector('img'), table = panel.querySelector('table');
    const png = Buffer.from(image.src.split(',')[1], 'base64');
    assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
    assert.equal(createHash('sha256').update(png).digest('hex'), image.dataset.sha256);
    assert.equal(table.querySelector('tbody th').textContent, 'trial A');
    assert.equal(table.querySelector('td').textContent, '2.5');
    const current = await f.api.history(book);
    assert.deepEqual(current.document.history.map(h => h.version), [1]);
    const cell = current.document.cells[0];
    assert.equal(cell.execution_count, 1);
    await button(panel, 'Variables').onclick();
    assert.match(panel.textContent, /df · DataFrame/);
    const index = cell.outputs.findIndex(o => o.kind === 'image_png_base64');
    await button(panel, 'Publish output ' + (index + 1)).onclick();
    const artifact = f.shell.getLayout().tabs.find(tab => tab.kind === 'engineering_artifact');
    assert.ok(artifact);
    await f.shell.whenReady(artifact.tabId);
    const published = f.document.querySelector('[data-athena-kind=engineering_artifact][role=tabpanel]');
    assert.equal(published.dataset.athenaState, 'ready', published.textContent);
    assert.equal(published.querySelector('img').src, image.src);
    assert.deepEqual(JSON.parse(artifact.resourceRef), ['nb-signals-measure-' + index + '.png', 1, image.dataset.sha256]);

    f.shell.activateTab(f.shell.getLayout().tabs.find(t => t.kind === 'plugin_surface').tabId);
    await button(panel.querySelector('[data-cell-id=loop]'), 'Code [ ]').onclick();
    const running = button(panel, 'Run Cell').onclick();
    await until(() => observed.get('stdout') === 'loop ready', 'loop stream');
    await button(panel, 'Interrupt').onclick();
    await running;
    assert.match(panel.textContent, /cancelled/i);
    assert.deepEqual((await f.api.open(book)).notebookRef, current.notebookRef);
    await button(panel, 'Restart').onclick();
    assert.deepEqual(await f.api.variables(book), []);
    await button(panel, 'Shut down kernel').onclick();
    await assert.rejects(f.api.variables(book), { code: 'kernel_not_started' });
    const versions = panel.querySelector('[aria-label="Notebook version history"]');
    versions.querySelector('option[value="1"]').selected = true;
    versions.onchange();
    await button(panel, 'Restore version').onclick();
    const restored = await f.api.history(book);
    assert.equal(restored.document.version, 3);
    assert.deepEqual(restored.document.cells, initial.document.cells);
    assert.equal(panel.querySelector('img'), null);
    t.diagnostic('Python ' + started.python_version + ', pandas ' + started.package_versions.pandas +
      ', PNG ' + png.length + ' bytes, SHA-256 ' + image.dataset.sha256);
  });

test('switching projects rejects late execution, streams, old pins and foreign publications', async t => {
  const f = await fixture(t);
  const old = f.api, first = await old.create([code('run', '41+1')], book);
  const panel = await f.mount(first);
  let running, release, staleListener, chunk;
  if (process.platform !== 'win32') {
    const [kernel] = await old.kernels();
    assert.ok(kernel, 'Live Python required');
    await old.start(book, { kernelId: kernel.kernelId, trustBoundary: 'local_host_python',
      approveLocalHost: true, seed: 1729 });
    const held = Promise.withResolvers(), finished = Promise.withResolvers();
    release = held.resolve;
    f.onReply(async command => {
      if (command === 'native_notebook_execute_cell') { finished.resolve(); await held.promise; }
    });
    f.onStream(payload => { chunk = payload; [staleListener] = f.listeners; });
    running = button(panel, 'Run Cell').onclick();
    await finished.promise;
    assert.equal(panel.querySelector('span[data-stream=result]').textContent, '42');
    for (const key of ['projectId', 'notebookId', 'cellId', 'requestId']) {
      staleListener({ payload: { ...chunk, [key]: 'foreign', text: 'wrong scope' } });
    }
    assert.doesNotMatch(panel.textContent, /wrong scope/);
  }
  await f.switchProject('other');
  assert.equal(f.listeners.size, 0);
  if (running) {
    staleListener({ payload: { ...chunk, text: 'late output' } });
    release();
    await running;
  }
  assert.equal(panel.textContent, '');
  assert.equal(f.shell.getSelection(), null);
  assert.deepEqual(await f.api.list(), []);
  await assert.rejects(old.open(book), /outside the active project/);
  await assert.rejects(f.invoke('native_notebook_open', { projectId: 'study', notebookId: book }));
  const second = await f.api.create([code('run', '0')], book);
  await f.mount(second);
  await assert.rejects(f.api.history(book, { pin: first.notebookRef, version: 1 }), { code: 'stale_notebook' });
  await assert.rejects(f.invoke('native_notebook_publish_artifact', { projectId: 'other', notebookId: book,
    artifact: { pin: first.notebookRef, cellId: 'run', outputIndex: 0, sha256: '0'.repeat(64) } }),
  { code: 'stale_notebook' });
  assert.equal(f.shell.getLayout().tabs.length, 1);
});
