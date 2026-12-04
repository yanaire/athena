'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { execFile, spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { createInterface } = require('node:readline');
const { setTimeout: delay } = require('node:timers/promises');
const { promisify } = require('node:util');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const projectId = 'engineering-lab';
const outputs = {
  RcRlcCircuit: ['ac.dat', 'bode.png', 'circuit.cir', 'transient.dat'],
  BiomedicalSignal: ['features.json', 'signal.csv', 'signal.png'],
  ParametricCadStl: ['box.stl'],
  ReproducibleMl: ['confusion.json', 'evidence.json', 'metrics.json']
};
const hash = text => createHash('sha256').update(text).digest('hex');
const quantity = (value, unit) => ({ value, unit });
const parameters = {
  RcRlcCircuit: { resistance: quantity(1000, 'Ohm'), capacitance: quantity(1e-6, 'Farad'),
    inductance: null, start_frequency: quantity(1, 'Hertz'), stop_frequency: quantity(100000, 'Hertz') },
  BiomedicalSignal: { sampling_rate: quantity(1000, 'Hertz'), duration: quantity(4, 'Second'),
    amplitude: quantity(0.001, 'Volt') },
  ParametricCadStl: { dimensions: [quantity(0.04, 'Meter'), quantity(25, 'Millimeter'), quantity(12, 'Millimeter')] },
  ReproducibleMl: { seed: 42 }
};

// Browser-only CI exercises the production panel and Workspace against fixed IPC fixtures.
// Store receipts on disk so remounting and restarting discard all in-memory host state.
function fixtureTransport(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'athena-engineering-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  let selected = projectId;
  const caps = [{ name: 'freecadcmd', status: 'NotInstalled', isolationStatus: 'fixture' }];
  const planFor = objective => {
    assert.equal(objective.projectId, selected);
    if (objective.task.workflow === 'ParametricCadStl' &&
        !objective.task.parameters.dimensions.every(q => ['Meter', 'Millimeter'].includes(q.unit))) {
      throw Error('Incompatible physical dimension.');
    }
    return { objective, capabilities: caps, planSha256: hash(JSON.stringify(objective)) };
  };
  return async (op, args, operatorApproved) => {
    const project = args.projectId;
    assert.ok([projectId, 'other'].includes(project));
    if (op === 'select_project' || op === 'restart') { selected = project; return; }
    if (project !== selected) throw Error('Project is not selected');
    const file = path.join(dir, project + '.json');
    const receipts = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : [];
    if (op === 'engineering_v2_capabilities') return caps;
    if (op === 'engineering_v2_receipts') return receipts;
    const plan = planFor(args.objective);
    if (op === 'engineering_v2_plan') return plan;
    assert.equal(op, 'engineering_v2_execute');
    assert.equal(args.approvedSha256, plan.planSha256);
    if (!operatorApproved) throw Error('Operator declined.');
    const receiptId = 'fixture-' + (receipts.length + 1);
    const artifacts = outputs[plan.objective.task.workflow].map(name => {
      const media = { csv: 'text/csv', json: 'application/json', png: 'image/png', stl: 'model/stl' };
      return { projectId: project, artifactId: receiptId + '/' + name, sha256: hash(name),
        sizeBytes: Buffer.byteLength(name), mediaType: media[path.extname(name).slice(1)] || 'text/plain',
        verificationLevel: 'integrity_verified' };
    });
    const editions = artifacts.map(a => ({ project, name: a.artifactId.replace('/', '-'), version: 1,
      size: a.sizeBytes, sha256: a.sha256, media_type: a.mediaType }));
    const run = { plan, artifacts, editions, receipt: { projectId: project, receiptId },
      verification: { status: 'Verified', detail: 'Fixture verification', metrics: {} } };
    fs.writeFileSync(file, JSON.stringify([run, ...receipts]));
    return run;
  };
}

// Opt in on a provisioned science workstation. A requested Rust run must actually succeed.
async function rustTransport(t) {
  const cwd = path.resolve(__dirname, '../../..');
  const { stdout } = await promisify(execFile)('cargo', ['test', '--manifest-path', 'src-tauri/Cargo.toml',
    '--bin', 'athena-desktop', '--no-run', '--message-format=json'], { cwd, maxBuffer: 32 << 20 });
  const binary = stdout.trim().split('\n').map(line => JSON.parse(line)).find(
    msg => msg.target?.name === 'athena-desktop' && msg.profile?.test && msg.executable);
  assert.ok(binary, 'Missing desktop test executable');
  const child = spawn(binary.executable, ['--exact', 'native::engineering_v2::tests::renderer_transport', '--nocapture'],
    { cwd, env: { ...process.env, ATHENA_ENGINEERING_RENDERER_TEST: '1' }, stdio: ['pipe', 'pipe', 'inherit'] });
  const pending = new Map();
  let id = 0;
  const ready = new Promise((resolve, reject) => pending.set('ready', { resolve, reject }));
  const closed = new Promise(resolve => child.on('close', code => {
    for (const task of pending.values()) task.reject(Error('Rust transport exited with ' + code));
    resolve(code);
  }));
  child.once('error', error => { for (const task of pending.values()) task.reject(error); });
  t.after(async () => { child.stdin.end(); assert.equal(await closed, 0); });
  createInterface({ input: child.stdout }).on('line', line => {
    const start = line.indexOf('ENGINEERING ');
    if (start < 0) return;
    const msg = JSON.parse(line.slice(start + 'ENGINEERING '.length));
    const key = msg.ready ? 'ready' : msg.id;
    const task = pending.get(key);
    pending.delete(key);
    if (msg.error) task.reject(Object.assign(Error(msg.error.message), { code: msg.error.code }));
    else task.resolve(msg.value);
  });
  await ready;
  return (command, args, operatorApproved) => new Promise((resolve, reject) => {
    pending.set(++id, { resolve, reject });
    child.stdin.write(JSON.stringify({ command, args, id, operatorApproved }) + '\n');
  });
}

function mount(transport, context, calls) {
  const { document, window } = parseHTML('<main><section id="panel"></section><aside></aside></main>');
  const browser = {};
  const vmContext = vm.createContext({ window: browser, document, AbortController });
  for (const name of ['surfaces-contract', 'native-results', 'surface-workspace', 'native-engineering-v2']) {
    const file = path.join(__dirname, '../ui', name + '.js');
    vm.runInContext(fs.readFileSync(file, 'utf8'), vmContext, { filename: file });
  }
  const workspace = browser.AthenaSurfaceWorkspace.mount(document.querySelector('main'), document.querySelector('aside'));
  const panel = document.querySelector('#panel');
  const ui = browser.AthenaNativeEngineeringV2.mount(panel, {
    getContext: () => context,
    invoke: async (op, args) => {
      const call = { op, args };
      calls.push(call);
      call.result = await transport(op, args, context.operatorApproved);
      return call.result;
    },
    openSurfaceTab: workspace.openTab
  });
  const fire = (node, event) => node.dispatchEvent(new window.Event(event, { bubbles: true, cancelable: true }));
  const button = title => [...panel.querySelectorAll('button')].find(b => b.textContent === title);
  const notice = () => panel.querySelector('[role=status]').textContent;
  async function idle() {
    const end = Date.now() + 90000;
    while (panel.querySelector('button[type=submit]').disabled) {
      assert.ok(Date.now() < end, notice());
      await delay(10);
    }
  }
  function select(workflow) {
    const selector = panel.querySelector('[name=workflow]');
    selector.querySelector('option[value="' + workflow + '"]').selected = true;
    fire(selector, 'change');
    panel.querySelector('textarea').value = 'Verify ' + workflow;
    fire(panel.querySelector('textarea'), 'input');
  }
  return { panel, workspace, ui, select, button, idle, notice, fire,
    async preview() { fire(panel.querySelector('form'), 'submit'); await idle(); },
    destroy() { ui.destroy(); workspace.destroy(); } };
}

async function exercise(t, transport) {
  const context = { projectId, sessionId: 'session-a', operatorApproved: false };
  const calls = [];
  const executions = () => calls.filter(c => c.op === 'engineering_v2_execute');
  let f = mount(transport, context, calls);
  t.after(() => f.destroy());
  await f.ui.ready;

  await t.test('rejects a time unit submitted for a CAD length', async () => {
    f.select('ParametricCadStl');
    const unit = f.panel.querySelector('[aria-label="Width unit"]');
    const invalid = unit.ownerDocument.createElement('option');
    invalid.value = 'Second';
    unit.append(invalid);
    invalid.selected = true;
    await f.preview();
    assert.equal(calls.at(-1).args.objective.task.parameters.dimensions[0].unit, 'Second');
    assert.match(f.notice(), /dimension/i);
    assert.equal(f.button('Approve and execute'), undefined);
    assert.equal(executions().length, 0);
  });

  await t.test('edits revoke a preview and declining the operator prompt creates no receipt', async () => {
    f.select('RcRlcCircuit');
    await f.preview();
    const stale = f.button('Approve and execute');
    assert.ok(stale, f.notice());
    const field = f.panel.querySelector('[name=resistance]');
    field.value = '2000';
    f.fire(field, 'input');
    stale.click();
    assert.equal(executions().length, 0);
    await f.preview();
    f.button('Approve and execute').click();
    await f.idle();
    assert.match(f.notice(), /declined/i);
    assert.equal(f.panel.querySelectorAll('article').length, 0);
    assert.deepEqual(await transport('engineering_v2_receipts', { projectId }), []);
  });

  context.operatorApproved = true;
  for (const [workflow, names] of Object.entries(outputs)) {
    await t.test(workflow + ' opens each published edition as a pinned Workspace surface', async () => {
      f.select(workflow);
      if (workflow === 'ParametricCadStl') {
        f.panel.querySelector('[name=x]').value = '0.04';
        f.panel.querySelector('[aria-label="Width unit"] option[value=Meter]').selected = true;
      }
      const before = executions().length;
      await f.preview();
      const plan = calls.at(-1).result;
      assert.equal(plan.objective.task.workflow, workflow);
      assert.deepEqual(structuredClone(plan.objective.task.parameters), parameters[workflow]);
      assert.equal(executions().length, before);
      const approve = f.button('Approve and execute');
      assert.ok(approve, f.notice());
      approve.click();
      await f.idle();
      assert.equal(executions().length, before + 1);
      const { args, result } = executions().at(-1);
      assert.equal(args.sessionId, context.sessionId);
      assert.equal(args.approvedSha256, plan.planSha256);
      assert.ok(result, f.notice());
      const card = f.panel.querySelector('article');
      assert.equal(card.querySelector('h4').textContent, 'Verify ' + workflow);
      assert.equal(card.querySelector('strong').dataset.state, 'Verified', f.notice());
      assert.deepEqual(result.artifacts.map(a => a.artifactId.split('/').pop()).sort(), names);
      assert.equal(result.editions.length, names.length);
      for (const [i, edition] of result.editions.entries()) {
        const title = result.artifacts[i].artifactId.split('/').pop();
        f.button('Open ' + title).click();
        const tab = f.workspace.getTabs().find(tab => tab.title === title);
        assert.ok(tab, title);
        assert.equal(tab.ref.kind, 'publication_ref');
        assert.equal(tab.ref.projectId, projectId);
        assert.equal(tab.ref.name, edition.name);
        assert.equal(tab.ref.version, String(edition.version));
        assert.equal(tab.ref.sha256, edition.sha256);
        assert.equal(tab.ref.bytes, edition.size);
        assert.equal(tab.ref.mediaType, edition.media_type);
        assert.equal(tab.ref.verificationState, result.artifacts[i].verificationLevel);
        assert.equal(tab.tabId, tab.ref.dataVersionKey);
        assert.ok(f.workspace.isOpen());
      }
    });
  }

  await t.test('restart restores editions and a project switch invalidates old controls', async () => {
    const before = await transport('engineering_v2_receipts', { projectId });
    assert.equal(before.length, 4);
    f.destroy();
    await transport('restart', { projectId });
    f = mount(transport, context, calls);
    await f.ui.ready;
    assert.deepEqual(calls.findLast(c => c.op === 'engineering_v2_receipts').result, before);
    assert.equal(f.panel.querySelectorAll('article').length, 4);
    const open = f.button('Open box.stl');
    open.click();
    assert.equal(f.workspace.getTabs()[0].ref.sha256,
      before.find(r => r.plan.objective.task.workflow === 'ParametricCadStl').editions[0].sha256);
    f.workspace.closeTab(f.workspace.getTabs()[0].tabId);
    const reproduce = f.button('Reproduce…');
    await transport('select_project', { projectId: 'other' });
    Object.assign(context, { projectId: 'other', sessionId: 'session-b' });
    await f.ui.update();
    assert.equal(f.panel.querySelectorAll('article').length, 0);
    assert.equal(f.panel.querySelector('textarea').value, '');
    const count = calls.length;
    open.click();
    reproduce.click();
    assert.equal(calls.length, count);
    assert.equal(f.workspace.getTabs().length, 0);
    await assert.rejects(transport('engineering_v2_receipts', { projectId }));
  });
}

test('engineering v2 renderer with portable IPC fixtures', async t => exercise(t, fixtureTransport(t)));
if (process.env.ATHENA_REQUIRE_RUST_QA_TRANSPORT === '1') {
  test('engineering v2 renderer with the Rust service', async t => exercise(t, await rustTransport(t)));
}
