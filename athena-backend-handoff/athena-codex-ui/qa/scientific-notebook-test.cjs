'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const vm = require('node:vm');
const { spawn, spawnSync } = require('node:child_process');
const { createInterface } = require('node:readline');
const { createHash } = require('node:crypto');
const { setTimeout: delay } = require('node:timers/promises');
const { parseHTML } = require('linkedom');

const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const worker = path.resolve(__dirname, '../../../crates/athena-tooling/src/notebook/python_worker.py');
const cellTimeoutMs = 30000; // Native notebook default when the cell has no timeout override.
async function until(predicate, stage = 'notebook UI') {
  const end = Date.now() + 15000;
  while (!predicate()) {
    assert.ok(Date.now() < end, 'Timed out waiting for ' + stage);
    await delay(10);
  }
}
function cell(id, kind, source) {
  return { cell_id: id, kind, source, cell_version: 1, execution_count: null, outputs: [], artifact_refs: [] };
}
function notebook(cells) {
  return { project_id: 'lab', notebook_id: 'trial', schema_version: 1, version: 1,
    cells, dataset_refs: [], reproducibility: {}, history: [] };
}
function edition(doc) {
  return { document: doc, notebookRef: { projectId: doc.project_id, notebookId: doc.notebook_id,
    version: doc.version, sha256: sha(JSON.stringify(doc)) } };
}
function revise(doc, id, edit) {
  const next = structuredClone(doc);
  const { history, ...previous } = doc;
  next.history = [...history, previous];
  next.version++;
  edit(next.cells.find(c => c.cell_id === id));
  return next;
}
function fixture(t, cells, kernel = {}) {
  const { window, document } = parseHTML('<main></main>');
  const ctx = vm.createContext({ window, document, AbortController, MutationObserver: window.MutationObserver });
  for (const name of ['workspace-shell', 'markdown', 'surface-notebook']) {
    vm.runInContext(fs.readFileSync(path.join(__dirname, '../ui', name + '.js'), 'utf8'), ctx);
  }
  const doc = notebook(cells);
  const entry = { projectId: 'lab', kind: 'plugin_surface', title: 'Scientific notebook',
    resourceRef: 'trial', ...edition(doc), kernel };
  const host = document.querySelector('main');
  let handle;
  const shell = window.AthenaWorkspaceShell.mount(host, { projectId: 'lab', resources: [entry],
    surfaceRegistry: { plugin_surface: (node, ctx) => (handle = window.AthenaNotebookSurface.mount(node, ctx)) } });
  t.after(() => shell.destroy());
  const tab = shell.openTab(entry);
  const panel = host.querySelector('[role=tabpanel]');
  const button = name => [...panel.querySelectorAll('button')].find(b => (b.getAttribute('aria-label') || b.textContent) === name);
  return { doc, panel, button, shell, window, handle, ready: shell.whenReady(tab) };
}

function findPython(root, env) {
  const configured = process.env.PYTHON3;
  const candidates = configured ? [configured] : ['/usr/bin/python3', 'python3'];
  for (const candidate of candidates) {
    const probe = spawnSync(candidate, ['-I', '-B', '-c',
      'import importlib.util, sys\n' +
      'if sys.version_info < (3, 11) or any(importlib.util.find_spec(name) is None for name in ("matplotlib", "pandas")): sys.exit(3)\n' +
      'import matplotlib, pandas\nprint(sys.executable)'], {
      cwd: root, env, encoding: 'utf8', timeout: 15000,
    });
    if (!configured && (probe.error?.code === 'ENOENT' || probe.status === 3)) continue;
    const detail = probe.error?.message || probe.stderr?.trim() || probe.signal || 'requires Python 3.11 or newer with matplotlib and pandas';
    assert.equal(probe.status, 0, `Python probe failed for ${candidate}: ${detail}`);
    assert.ok(probe.stdout.trim(), `Python probe returned no executable for ${candidate}`);
    return probe.stdout.trim();
  }
}

function workerDeadline(stage, milliseconds) {
  let timer;
  const deadline = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`Python worker timed out after ${milliseconds}ms while ${stage}`)), milliseconds);
  });
  return { wait: pending => Promise.race([pending, deadline]), clear: () => clearTimeout(timer) };
}

async function liveFrames(t, python, root, env) {
  const child = spawn(python, ['-s', '-P', '-B', '-u', worker, String(1024**3), '1729'], {
    cwd: root, env, stdio: ['pipe', 'pipe', 'inherit']
  });
  const closed = new Promise(resolve => child.once('close', (code, signal) => resolve(signal || 'exit ' + code)));
  let writeError;
  child.stdin.on('error', error => { writeError = error; });
  t.after(async () => { child.kill(); await closed; });
  const spawned = new Promise((resolve, reject) => { child.once('spawn', resolve); child.once('error', reject); });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  async function frame(stage) {
    const line = await lines.next();
    if (line.done) throw new Error(`Python worker exited while ${stage} (${await closed})`, { cause: writeError });
    let next;
    try { next = JSON.parse(line.value); }
    catch (error) { throw new Error(`Invalid Python worker frame while ${stage}`, { cause: error }); }
    if (next.event === 'error') throw new Error(`Python worker failed while ${stage}: ${next.name}: ${next.message}`);
    return next;
  }
  const startup = workerDeadline('starting', 15000);
  try {
    await startup.wait(spawned);
    assert.equal((await startup.wait(frame('starting'))).event, 'ready');
  } finally { startup.clear(); }
  return async function* (cell) {
    const stage = 'executing notebook cell ' + cell.cell_id;
    const deadline = workerDeadline(stage, cellTimeoutMs);
    try {
      child.stdin.write(JSON.stringify({ op: 'execute', source: cell.source }) + '\n');
      for (;;) {
        const next = await deadline.wait(frame(stage));
        yield next;
        if (next.event === 'done') return;
      }
    } finally { deadline.clear(); }
  };
}

function fixtureFrames(streamObserved) {
  // A 14x14 Agg rendering of the same two-point line, with PNG metadata stripped.
  const png = 'iVBORw0KGgoAAAANSUhEUgAAAA4AAAAOCAYAAAAfSC3RAAAACXBIWXMAAAsTAAALEwEAmpwYAAAAYklEQVR4nJ3LORWAMBBAwUUSdrCAC2zQIwIBSYeCxEHQ8Ol4HDl2M/0MAGLg4ynzdohg4EJiXHZcSKjjMwG6+E2qmEvNWErVWEvF2ErZqEm/qE2vaEl3tCYA6UkAMq3enAAuLCm+3DnW/JsAAAAASUVORK5CYII=';
  let count = 0;
  return async function* (cell) {
    if (cell.cell_id === 'plot') {
      yield { event: 'stream', stream: 'stdout', text: 'drawing now\n' };
      await streamObserved;
      yield { event: 'png', data: png };
    } else {
      assert.equal(cell.cell_id, 'group');
      yield { event: 'table', table: { columns: ['mean'], index: ['trial A'], data: [[2.5]] } };
    }
    yield { event: 'done', execution_count: ++count };
  };
}

test('workspace mounts Markdown and Code, streams output, renders Agg PNG and DataFrame, runs all and restarts', async t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'athena-notebook-ui-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const env = { PATH: process.env.PATH, MPLBACKEND: 'Agg', MPLCONFIGDIR: root, HOME: root,
    OPENBLAS_NUM_THREADS: '1', OMP_NUM_THREADS: '1' };
  if (process.env.SystemRoot) env.SystemRoot = process.env.SystemRoot;
  const python = findPython(root, env);
  let streamObserved;
  const observed = new Promise(resolve => { streamObserved = resolve; });
  const firstStdout = Promise.withResolvers();
  const frames = python ? await liveFrames(t, python, root, env) : fixtureFrames(observed);
  t.diagnostic(python ? 'Live Python worker: ' + python : 'Deterministic notebook fixture');
  let doc, runs = [], restarts = 0, executionError;
  const executions = [];
  const waitForUi = (predicate, stage) => until(() => {
    if (executionError) throw executionError;
    return predicate();
  }, stage);
  async function waitForExecution(index, name) {
    await waitForUi(() => executions[index], 'execution to start for ' + name);
    await executions[index];
  }
  function observeExecution(executeCell) {
    return (req, onText) => {
      const execution = executeCell(req, onText);
      executions.push(execution);
      void execution.catch(error => { executionError = error; });
      return execution;
    };
  }
  const kernel = {
    executeCell: observeExecution(async (req, onText) => {
      assert.equal(req.projectId, 'lab');
      assert.equal(req.version, doc.version);
      const c = doc.cells.find(c => c.cell_id === req.cellId);
      runs.push(c.cell_id);
      const outputs = [];
      for await (const f of frames(c)) {
        switch (f.event) {
          case 'stream':
            onText(f.stream, f.text);
            if (f.stream === 'stdout') firstStdout.resolve();
            outputs.push({ kind: 'text', stream: f.stream, text: f.text, sha256: sha(f.text) });
            break;
          case 'table':
            outputs.push({ kind: 'table_json', table: f.table, sha256: sha(JSON.stringify(f.table)) });
            break;
          case 'png':
            outputs.push({ kind: 'image_png_base64', data: f.data, sha256: sha(Buffer.from(f.data, 'base64')) });
            break;
          case 'done':
            doc = revise(doc, c.cell_id, dest => Object.assign(dest, { execution_count: f.execution_count, outputs }));
            return edition(doc);
          default: assert.fail(JSON.stringify(f));
        }
      }
      assert.fail('Missing execution count');
    }),
    restart(req) { assert.equal(req.projectId, 'lab'); restarts++; }
  };
  const f = fixture(t, [
    cell('notes', 'markdown', '# Measured signal'),
    cell('plot', 'code', "import time\nprint('drawing now')\ntime.sleep(0.25)\nimport matplotlib.pyplot as plt\nplt.plot([0,1]); plt.show()"),
    cell('group', 'code', "import pandas as pd\npd.DataFrame({'mean':[2.5]}, index=['trial A'])")
  ], kernel);
  doc = f.doc;
  await f.ready;
  assert.equal(f.panel.querySelector('h1').textContent, 'Measured signal');
  assert.equal(f.button('Run Cell').disabled, true);
  f.handle.select('plot');
  f.button('Run Cell').click();
  await waitForUi(() => executions[0], 'plot execution to start');
  await Promise.race([firstStdout.promise, executions[0]]);
  await waitForUi(() => f.panel.querySelector('[data-stream=stdout]')?.textContent.includes('drawing now'), 'notebook stdout');
  assert.equal(f.button('Run All').disabled, true);
  streamObserved();
  await executions[0];
  await until(() => f.panel.querySelector('img'), 'PNG in the notebook UI');
  const image = f.panel.querySelector('img');
  const bytes = Buffer.from(image.src.split(',')[1], 'base64');
  assert.equal(bytes.subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
  assert.equal(image.dataset.sha256, sha(bytes));
  f.button('Run All').click();
  await waitForExecution(1, 'plot');
  await waitForExecution(2, 'group');
  await until(() => f.panel.querySelector('table'), 'DataFrame in the notebook UI');
  assert.deepEqual(runs, ['plot', 'plot', 'group']);
  assert.equal(f.panel.querySelector('tbody th').textContent, 'trial A');
  assert.equal(f.panel.querySelector('td').textContent, '2.5');
  const selection = f.handle.select('group');
  assert.equal(selection.sha256, edition(doc).notebookRef.sha256);
  assert.equal(selection.projectId, 'lab');
  assert.equal(selection.artifactId, 'trial');
  assert.deepEqual(JSON.parse(selection.provenance.sourceId), ['trial', 4, 'group', 1]);
  f.button('Restart').click();
  await until(() => restarts === 1 && f.panel.textContent.includes('Kernel restarted.'));
});

test('agent preview, explicit apply and historical snapshot selection', async t => {
  let doc;
  const kernel = {
    proposePatch: req => ({ ...req, source: 'x = 2' }),
    applyPatch(req) {
      assert.equal(req.cellVersion, 1);
      doc = revise(doc, req.cellId, c => Object.assign(c, { source: req.source, cell_version: 2 }));
      return edition(doc);
    }
  };
  const f = fixture(t, [cell('a', 'code', 'x = 1')], kernel);
  doc = f.doc;
  await f.ready;
  assert.throws(() => f.handle.previewPatch({ projectId: 'other' }), /foreign/);
  f.button('Request code patch').click();
  await until(() => f.button('Apply patch'));
  assert.equal(doc.cells[0].source, 'x = 1');
  assert.ok(f.panel.textContent.includes('Proposed codex = 2'));
  f.button('Apply patch').click();
  await until(() => doc.version === 2 && !f.button('Apply patch'));
  assert.equal(doc.cells[0].source, 'x = 2');
  const select = f.panel.querySelector('select');
  select.querySelector('option[value="1"]').selected = true;
  select.dispatchEvent(new f.window.Event('change'));
  assert.equal(f.panel.querySelector('section pre').textContent, 'x = 1');
  assert.equal(f.button('Request code patch').disabled, true);
  assert.deepEqual(JSON.parse(f.shell.getSelection().provenance.sourceId), ['trial', 1, 'a', 1]);
});

test('interrupt ends Run All before the next code cell', async t => {
  const calls = [];
  let reject;
  const kernel = {
    executeCell(req) { calls.push(req.cellId); return new Promise((_, r) => { reject = r; }); },
    interrupt(req) { calls.push(req.projectId); reject(new Error('Cell interrupted')); }
  };
  const f = fixture(t, [cell('a', 'code', 'a()'), cell('b', 'code', 'b()')], kernel);
  await f.ready;
  f.button('Run All').click();
  await until(() => reject);
  f.button('Interrupt').click();
  await until(() => !f.button('Run All').disabled);
  assert.deepEqual(calls, ['a', 'lab']);
  assert.match(f.panel.textContent, /Cell interrupted/);
});

test('project switch aborts the mounted tab and rejects late stream, results, and selections', async t => {
  let pending;
  const f = fixture(t, [cell('a', 'code', '1')], { executeCell(req, onText) {
    return new Promise(resolve => { pending = { req, onText, resolve }; });
  } });
  await f.ready;
  f.button('Run Cell').click();
  await until(() => pending);
  f.shell.switchProject('foreign', []);
  assert.ok(pending.req.signal.aborted);
  pending.onText('stdout', 'stale');
  pending.resolve(edition(revise(f.doc, 'a', () => {})));
  await delay(0);
  assert.throws(() => f.handle.select('a'), /active project/);
  assert.equal(f.shell.getSelection(), null);
  assert.equal(f.panel.textContent, '');
});
