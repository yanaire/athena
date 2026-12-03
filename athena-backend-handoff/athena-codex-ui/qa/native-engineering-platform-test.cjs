'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const source = readFileSync(path.join(__dirname, '../ui/native-engineering.js'), 'utf8');
const scope = { projectId: 'project', sessionId: 'session' };
const receipt = {
  program: '/usr/bin/ngspice', tool_id: 'rc_analysis', platform: 'linux',
  isolation_level: 'process_group', isolation_verification: 'verified', exit_code: null,
  timed_out: true, cancelled: false, duration_ms: 2000, stdout_bytes: 4, stderr_bytes: 0,
  stdout_sha256: 'a'.repeat(64), stderr_sha256: 'b'.repeat(64), streams_complete: false,
  policy_hash: 'c'.repeat(64)
};

function plugin(id, tool) {
  return {
    manifest: { name: id, plugin: { id, version: '1', sha256: 'd'.repeat(64) }, tools: [{ id: tool }] },
    state: 'ready', policy: { enabled: true, revision: 1 }
  };
}

function run(id, status, state) {
  return {
    executionId: id, status, state,
    request: { invocation: { plugin: { id: 'ngspice' }, toolId: 'rc_analysis' } }
  };
}

function openWorkspace(report, submitResult) {
  const { document, window } = parseHTML('<html><body></body></html>');
  function node(tag, text, cls) {
    const el = document.createElement(tag);
    if (text) el.textContent = text;
    if (cls) el.className = cls;
    return el;
  }
  // LinkeDOM needs an explicit initial selection and a browser Option constructor.
  function Option(text, value) {
    const option = node('option', text);
    option.value = value;
    option.selected = value === 'freecad_block';
    return option;
  }
  vm.runInNewContext(source, { window, Option, crypto: require('node:crypto').webcrypto });
  const calls = [];
  const invoke = async (command, args) => {
    calls.push({ command, args });
    assert.equal(args.projectId, scope.projectId);
    assert.equal(args.sessionId, scope.sessionId);
    switch (command) {
      case 'engineering_catalog': return [plugin('ngspice', 'rc_analysis'), plugin('kicad', 'erc')];
      case 'engineering_status': return report(args);
      case 'engineering_submit': return submitResult;
      default: throw new Error('Unexpected IPC ' + command);
    }
  };
  let submit;
  window.AthenaNativeEngineering.open({
    invoke, node, failure: err => err.message,
    getContext: () => ({ ...scope, capabilities: { engineeringRuns: true } }),
    openEditor(_title, elements, _label, save) { document.body.append(...elements); submit = save; }
  });
  const picker = document.querySelector('select');
  function choose(value) {
    picker.querySelector('option[value="' + value + '"]').selected = true;
    picker.dispatchEvent(new window.Event('change'));
  }
  choose('sdk_catalog');
  const button = label => [...document.querySelectorAll('button')].find(el => el.textContent === label);
  return { document, api: window.AthenaNativeEngineering, invoke, calls, button, submit, choose };
}

const rendered = () => new Promise(resolve => setImmediate(resolve));

test('host probes and persisted executions supply the nine state badges and exact receipt', async () => {
  const expired = { ...run('expired', 'timed_out', 'Failed'), errorCode: 'tool_timeout', executionReceipt: receipt };
  const e = openWorkspace(args => {
    assert.equal(args.platformDetails, true);
    return {
      supportMatrix: { host: 'linux', architecture: 'x86_64' },
      tools: [
        { name: 'ngspice', pluginId: 'ngspice', states: ['Installed', 'Verified', 'PermissionRequired'], diagnostic: 'live_probe_and_executable_digest' },
        { name: 'KiCad', pluginId: 'kicad', states: ['Unsupported'], diagnostic: 'engineering_dependency_probe' },
        { name: 'FreeCAD', pluginId: null, states: ['NotInstalled'], diagnostic: 'no_system_freecad_runtime' }
      ],
      executions: [expired, run('active', 'running', 'Running'), run('done', 'completed', 'Completed'),
        run('stopped', 'cancelled', 'Cancelled'), run('queued', 'queued', null)]
    };
  }, { ...run('latest', 'completed', undefined), executionReceipt: { ...receipt, timed_out: false, exit_code: 0 } });
  await rendered();
  const rows = [...e.document.querySelectorAll('li')];
  const badges = row => [...row.querySelectorAll('.art-status-pill')].map(el => el.textContent);
  assert.deepEqual(badges(rows[0]), ['Installed', 'Verified', 'Permission required']);
  assert.deepEqual(badges(rows[1]), ['Unsupported']);
  assert.match(rows[1].textContent, /engineering_dependency_probe/);
  assert.deepEqual(badges(rows[2]), ['Not installed']);
  assert.deepEqual(rows.slice(-5).map(badges), [['Failed'], ['Running'], ['Completed'], ['Cancelled'], []]);
  assert.match(rows.at(-5).textContent, /timed_out · tool_timeout/);
  assert.deepEqual(JSON.parse(rows.at(-5).querySelector('pre').textContent), receipt);
  assert.equal(rows.at(-3).querySelector('details'), null);
  assert.match(rows.at(-3).textContent, /No execution receipt recorded/);
  assert.equal(e.button('erc').disabled, true);
  assert.equal(e.button('rc_analysis').disabled, false);
  assert.equal(await e.submit(), false);
  e.button('rc_analysis').click();
  assert.equal(await e.submit(), true);
  assert.equal(e.calls.filter(call => call.command === 'engineering_submit').length, 1);
  assert.equal(JSON.parse(e.document.querySelector('pre').textContent).exit_code, 0);
});

test('history-only hosts preserve old runs without inventing platform evidence', async () => {
  const legacy = [run('old', 'completed', undefined)];
  const e = openWorkspace(() => legacy);
  await rendered();
  assert.match(e.document.body.textContent, /did not report platform tool status/);
  assert.match(e.document.body.textContent, /old · completed/);
  assert.equal(e.document.querySelectorAll('.art-status-pill, details').length, 0);
  assert.deepEqual(await e.api.listStatus({ invoke: e.invoke, ...scope }), legacy);
  assert.equal(e.calls.at(-1).args.platformDetails, undefined);
});

test('probe errors remain visible and a late report cannot overwrite another operation', async () => {
  let resolveReport;
  let attempts = 0;
  const e = openWorkspace(() => {
    if (++attempts === 1) throw new Error('probe unavailable');
    return new Promise(resolve => { resolveReport = resolve; });
  });
  await rendered();
  assert.match(e.document.body.textContent, /Host tool status unavailable. probe unavailable/);
  assert.equal(e.document.querySelectorAll('.art-status-pill').length, 0);
  e.choose('sdk_catalog');
  e.choose('rc_low_pass');
  resolveReport({ tools: [], executions: [run('late', 'running', 'Running')] });
  await rendered();
  assert.doesNotMatch(e.document.body.textContent, /late|Session executions|Host tools/);
  assert.ok(e.document.querySelector('input[name="resistanceOhms"]'));
});
