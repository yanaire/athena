'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const frontend = path.resolve(__dirname, '../../../src-tauri/frontend');
const shell = readFileSync(path.join(frontend, 'native.html'), 'utf8');
const bundle = readFileSync(path.join(frontend, 'native-assets/workspace.js'), 'utf8');
const scope = { projectId: 'rc-lab', sessionId: 'filter-design' };
const missionId = '09b106ba-24e7-4a3d-ae29-396f12efb65c';
const runId = '282e34e1-291f-4272-822b-3ed1de842458';
const taskId = '28d60c7b-6590-4adb-b345-ec017bacc789';
const missionScope = { ...scope, missionId };
const models = ['General', 'Planner', 'Explorer'];
const bounds = { resistance_ohm: { min: 2000, max: 8000 }, capacitance_f: { min: 2e-8, max: 9e-8 } };
const narrowed = { resistance_ohm: { min: 3000, max: 5000 }, capacitance_f: { min: 3e-8, max: 6e-8 } };
const objective = 'Tune the half-power frequency to 800 Hz.';
const expectedInput = {
  objective, chiefModel: 'Planner', workerModel: 'Explorer', moonshot: true, bounds,
  targetHz: 800, toleranceHz: 0.5, maxIterations: 4, budgetLimit: 24, timeLimitMs: 90000,
};

function proposal(role, resistance, cutoff) {
  return { role, parameters: { resistance_ohm: resistance, capacitance_f: 1 / (2 * Math.PI * resistance * cutoff) },
    measurement: null, verified: null };
}

function measurementArtifact(round, candidate, cutoff, parameters) {
  const trace = `frequency_hz,power_gain\n${cutoff / 2},0.8\n${cutoff},0.5\n${cutoff * 2},0.2\n`;
  const text = JSON.stringify({ method: 'Ideal RC half-power frequency sweep', parameters,
    cutoff_hz: cutoff, trace_csv: trace, execution: { tool_id: 'ideal-rc-response', exit_code: 0 } });
  const edition = { project: scope.projectId, session: scope.sessionId, run: runId,
    name: `rc-${missionId}-${round}-${candidate}.json`, version: 1, media_type: 'application/json',
    size: Buffer.byteLength(text), sha256: createHash('sha256').update(text).digest('hex') };
  return { iteration: round, candidate, winner: false, edition, text };
}

// Only the host boundary is simulated. The bundled shell owns mode changes,
// form submission, mission polling, the inspector, and publication reads.
async function desktop(t, availableModels = models) {
  const { window, document } = parseHTML(shell);
  // LinkeDOM has a getter-only select.value and no browser Option constructor.
  const selectPrototype = window.HTMLSelectElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(selectPrototype, 'value');
  Object.defineProperty(selectPrototype, 'value', { ...descriptor, set(value) {
    for (const option of this.options) option.toggleAttribute('selected', option.value === value);
  } });
  t.after(() => Object.defineProperty(selectPrototype, 'value', descriptor));
  function Option(label, value) {
    const option = document.createElement('option');
    option.textContent = label;
    option.value = value;
    return option;
  }
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const frame = callback => setTimeout(() => callback(performance.now()), 16);
  const storage = new Map();
  Object.assign(window, {
    localStorage: { getItem: key => storage.get(key) ?? null, setItem: (k, v) => storage.set(k, v),
      removeItem: key => storage.delete(key) },
    matchMedia: query => ({ matches: query.includes('reduced-motion'), addEventListener() {} }),
    requestAnimationFrame: frame,
  });
  const calls = [], unexpected = [];
  const host = { rounds: [], artifacts: [], status: null, corruptPin: false };
  window.__TAURI__ = {
    event: { listen: async () => () => {} },
    core: { async invoke(command, args) {
      calls.push([command, structuredClone(args)]);
      let result;
      switch (command) {
        case 'native_bootstrap': return {
          engineKind: 'native', capabilities: { projects: true, sessions: true, replay: true,
            modelSelection: true, team_mode: true, optimize: true },
          projects: [{ id: scope.projectId, name: 'RC lab', model: models[0], modelTools: true }],
          sessions: [{ id: scope.sessionId, projectId: scope.projectId, name: 'Filter design' }],
          selectedProjectId: scope.projectId, selectedSessionId: scope.sessionId,
        };
        case 'native_migration_detect': return { detected: false };
        case 'native_list_models': return availableModels;
        case 'native_replay': return { events: [], highWater: 0 };
        case 'native_mission_create':
          host.status = { missionId, status: 'draft', objective: args.input.objective, bounds: args.input.bounds,
            iterationsCompleted: 0, unitsSpent: 0, budgetLimit: args.input.budgetLimit, winner: null, reason: null };
          break;
        case 'native_mission_start': host.status.status = 'running'; break;
        case 'native_mission_pause':
          host.status.status = 'paused';
          host.rounds.at(-1).steering.push({ Pause: { note: 'Paused by operator' } });
          break;
        case 'native_mission_steer':
          host.status.bounds = args.bounds;
          host.rounds.at(-1).steering.push({ NarrowBounds: { bounds: args.bounds, note: args.note } });
          break;
        case 'native_mission_resume':
          host.status.status = 'running';
          host.rounds.at(-1).steering.push({ Resume: { note: 'Resumed by operator' } });
          break;
        case 'native_mission_status': break;
        case 'native_mission_iterations': result = host.rounds; break;
        case 'native_mission_artifacts': result = host.artifacts.map(({ text, ...item }) => item); break;
        case 'native_publication_read': {
          const item = host.artifacts.find(item => item.edition.name === args.name);
          const receipt = { ...item.edition };
          if (host.corruptPin) receipt.version++;
          result = { receipt, text: item.text, truncated: false };
          break;
        }
        case 'chatgpt_oauth_status': result = { installed: false, logged_in: false, account_mode: 'none', models: [], reasoning_efforts: [] }; break;
        case 'antigravity_environment_status': result = { agy_cli_found: false, python_sdk_found: false, gemini_api_key_set: false, recommended_mode: null, summary: '' }; break;
        case 'native_list_all_project_sessions': result = {}; break;
        default: unexpected.push(command); throw Error(command);
      }
      return structuredClone(result ?? host.status);
    } },
  };
  // Also check commands rejected inside a UI catch block.
  t.after(() => assert.deepEqual(unexpected, []));
  vm.runInNewContext(bundle, {
    window, globalThis: window, document, navigator: {}, Option, performance, AbortController, TextDecoder, TextEncoder,
    setTimeout, clearTimeout, requestAnimationFrame: frame, cancelAnimationFrame: clearTimeout,
    getComputedStyle: () => ({ getPropertyValue: () => '' }),
    matchMedia: window.matchMedia, CustomEvent: window.CustomEvent, Element: window.Element,
  }, { filename: 'native-assets/workspace.js', displayErrors: false });

  const root = document.querySelector('#athena-codex');
  const chat = root.querySelector('.ac-conversation-inner .ac-optimize');
  const inspector = root.querySelector('.ac-inspector-slot .ac-optimize');
  const setup = chat.querySelector('form');
  const steer = inspector.querySelector('form');
  function privateLabels() {
    const uuid = /[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}/i;
    // Include hidden panels so moving a leaked label to another tab cannot mask it.
    assert.doesNotMatch(root.textContent, uuid, 'raw internal UUID in workspace text');
    for (const attr of ['aria-label', 'aria-description', 'title', 'alt', 'placeholder', 'data-morph-tooltip']) {
      for (const el of root.querySelectorAll('[' + attr + ']')) assert.doesNotMatch(el.getAttribute(attr), uuid, attr);
    }
    for (const el of root.querySelectorAll('input:not([type=hidden]), textarea')) {
      assert.doesNotMatch(String(el.value), uuid, 'raw internal UUID in displayed form value');
    }
  }
  async function advance(ms = 16) {
    await new Promise(resolve => setImmediate(resolve));
    t.mock.timers.tick(ms);
    await new Promise(resolve => setImmediate(resolve));
    privateLabels();
  }
  function button(parent, label) {
    const el = [...parent.querySelectorAll('button')].find(el => el.textContent === label);
    assert.ok(el && !el.closest('[hidden]') && !el.disabled, 'available button: ' + label);
    return el;
  }
  function submit(form) {
    assert.ok(!form.closest('[hidden]'), 'visible form');
    form.dispatchEvent(new window.Event('submit', { bubbles: true, cancelable: true }));
  }
  async function mode(value) {
    const select = root.querySelector('#ac-mode-select');
    select.value = value;
    select.dispatchEvent(new window.Event('change', { bubbles: true }));
    await advance();
    assert.equal(root.dataset.researchMode, value);
    assert.equal(chat.hidden, value !== 'optimize');
    assert.equal(root.querySelector('#ac-composer-slot').hidden, value === 'optimize');
  }
  const callsTo = command => calls.filter(([name]) => name === command).map(([, args]) => args);
  await advance();
  return { root, setup, chat, inspector, steer, host, calls, callsTo, mode, button, submit, advance };
}

function fill(form, values) {
  for (const [name, value] of Object.entries(values)) {
    const input = form.querySelector('[name="' + name + '"]');
    assert.ok(input, name);
    if (input.type === 'checkbox') input.checked = value;
    else input.value = String(value);
  }
}

function setBounds(form, limits) {
  for (const [component, { min, max }] of Object.entries(limits)) {
    fill(form, { [component + '_min']: min, [component + '_max']: max });
  }
}

test('Optimize requires a loaded provider model', async t => {
  const ui = await desktop(t, []);
  await ui.mode('optimize');
  assert.equal(ui.setup.querySelector('[type=submit]').disabled, true);
  assert.match(ui.chat.textContent, /Load a provider model to start/);
  ui.submit(ui.setup);
  await ui.advance();
  assert.deepEqual(ui.callsTo('native_mission_create'), []);
});

test('Single, Team and Optimize switch through the native shell and invalid RC inputs stay local', async t => {
  const ui = await desktop(t);
  assert.equal(ui.root.dataset.researchMode, 'single');
  assert.deepEqual([...ui.root.querySelectorAll('#ac-mode-select option')].map(el => el.textContent),
    ['Single', 'Team', 'Optimize']);
  await ui.mode('team');
  await ui.mode('optimize');
  await ui.mode('single');
  await ui.mode('optimize');
  for (const role of ['Chief model', 'Worker model']) {
    const label = [...ui.setup.querySelectorAll('label')].find(el => el.firstChild.textContent === role);
    assert.deepEqual([...label.querySelector('select').options].map(option => option.textContent), models);
    assert.equal(label.querySelector('select').value, models[0]);
  }
  // Dispatch the form event directly to exercise the JS guard as well as HTML input limits.
  for (const [name, invalid] of Object.entries({ objective: '  ', resistance_ohm_min: 20000,
    capacitance_f_min: 0, target: 0, tolerance: -1, iterations: 33, budget: 0, seconds: 0.5 })) {
    const input = ui.setup.querySelector('[name="' + name + '"]');
    const original = input.value;
    fill(ui.setup, { [name]: invalid });
    ui.submit(ui.setup);
    assert.match(ui.chat.querySelector('[role=status]').textContent, /positive ordered bounds and valid stopping criteria/, name);
    fill(ui.setup, { [name]: original });
  }
  assert.deepEqual(ui.callsTo('native_mission_create'), []);
});

test('RC mission progresses from a Chief plan to a pinned, verified measurement', async t => {
  const ui = await desktop(t);
  const { host, inspector, setup } = ui;
  await ui.mode('optimize');
  setBounds(setup, bounds);
  fill(setup, { objective: '  ' + objective + '  ', chief: 'Planner', worker: 'Explorer', moonshot: true,
    target: 800, tolerance: 0.5, iterations: 4, budget: 24, seconds: 90 });
  ui.button(setup, 'Start optimization');
  ui.submit(setup);
  await ui.advance();
  const missionCalls = () => ui.calls.filter(([name]) => name.startsWith('native_mission_'));
  assert.deepEqual(missionCalls().slice(0, 2), [
    ['native_mission_create', { ...scope, input: expectedInput }], ['native_mission_start', missionScope],
  ]);
  assert.equal(setup.hidden, true);
  ui.button(ui.chat, 'Open Optimize inspector').click();
  await ui.advance();
  assert.equal(inspector.closest('[hidden]'), null);
  assert.match(inspector.textContent, /Running · 0 iterations completed · 0 \/ 24 units/);
  assert.match(inspector.textContent, /Waiting for the first recorded iteration/);

  // Advance the host journal independently of the UI. Only the production poll reads it.
  async function poll() {
    const before = missionCalls().length;
    await ui.advance(1200);
    assert.deepEqual(missionCalls().slice(before), ['status', 'iterations', 'artifacts'].map(
      name => ['native_mission_' + name, missionScope]));
  }
  const first = { number: 1, plan: 'Measure a baseline for task ' + taskId, candidates: [], steering: [] };
  host.rounds.push(first);
  await poll();
  assert.match(inspector.textContent, /Iteration 1Chief plan recorded/);
  const branches = () => [...inspector.querySelectorAll('.ac-optimize-dag li')].map(el => el.textContent);
  assert.deepEqual(branches(), []);
  const worker = proposal('Worker', 4000, 820);
  const moonshot = proposal('Moonshot', 5000, 803);
  first.candidates.push(worker, moonshot);
  await poll();
  assert.deepEqual(branches(), ['Chief plan → Worker proposal', 'Chief plan → Moonshot proposal']);

  worker.measurement = { cutoff_hz: 820, absolute_error_hz: 20 };
  moonshot.measurement = { cutoff_hz: 803, absolute_error_hz: 3 };
  host.artifacts.push(measurementArtifact(1, 1, 820, worker.parameters), measurementArtifact(1, 2, 803, moonshot.parameters));
  await poll();
  assert.deepEqual(branches(), ['Chief plan → Worker proposal → RC sweep 820 Hz', 'Chief plan → Moonshot proposal → RC sweep 803 Hz']);
  assert.equal(inspector.querySelector('svg[role=img]'), null);
  assert.equal(inspector.querySelectorAll('a').length, 2);

  worker.verified = true;
  moonshot.verified = false;
  host.status.iterationsCompleted = 1;
  host.status.unitsSpent = 6;
  await poll();
  assert.deepEqual(branches(), ['Chief plan → Worker proposal → RC sweep 820 Hz → Verifier accepted',
    'Chief plan → Moonshot proposal → RC sweep 803 Hz → Verifier rejected']);
  assert.match(inspector.textContent, /Iteration 1 · 20 Hz/); // The lower, rejected error cannot win.
  const second = { number: 2, plan: 'Refine the cutoff', candidates: [], steering: [] };
  host.rounds.push(second);
  await poll();
  assert.deepEqual([...inspector.querySelectorAll('ol > li > strong')].map(el => el.textContent), ['Iteration 1', 'Iteration 2']);

  ui.button(inspector, 'Pause').click();
  await ui.advance();
  assert.match(inspector.textContent, /Paused · 1 iterations completed · 6 \/ 24 units/);
  assert.match(inspector.textContent, /Paused by operator/);
  const reads = ui.callsTo('native_mission_status').length;
  await ui.advance(2400);
  assert.equal(ui.callsTo('native_mission_status').length, reads, 'pause stops polling');
  ui.button(inspector, 'Steering').click();
  assert.equal(ui.steer.querySelector('[name=resistance_ohm_max]').value, String(bounds.resistance_ohm.max));
  fill(ui.steer, { resistance_ohm_max: 9000, note: '  Refine around the baseline.  ' });
  ui.submit(ui.steer);
  assert.match(inspector.textContent, /Keep the new bounds inside the current constraints/);
  assert.deepEqual(ui.callsTo('native_mission_steer'), []);
  setBounds(ui.steer, narrowed);
  ui.submit(ui.steer);
  await ui.advance();
  assert.deepEqual(ui.callsTo('native_mission_steer'), [{ ...missionScope, bounds: narrowed, note: 'Refine around the baseline.' }]);
  assert.match(inspector.textContent, /Component bounds narrowed/);
  assert.equal(ui.steer.hidden, true);
  ui.button(inspector, 'Resume').click();
  await ui.advance();
  assert.match(inspector.textContent, /Running · 1 iterations completed/);
  assert.match(inspector.textContent, /Resumed by operator/);

  const winner = proposal('Worker', 4000, 800.25);
  winner.measurement = { cutoff_hz: 800.25, absolute_error_hz: 0.25 };
  winner.verified = true;
  second.candidates.push(winner);
  const best = measurementArtifact(2, 1, 800.25, winner.parameters);
  best.winner = true;
  host.artifacts.push(best);
  Object.assign(host.status, { status: 'stopped', reason: 'ToleranceMet', iterationsCompleted: 2,
    unitsSpent: 10, winner: [winner.parameters, winner.measurement] });
  await poll();
  assert.match(inspector.textContent, /Stopped · Target tolerance reached · 2 iterations completed · 10 \/ 24 units/);
  assert.match(inspector.textContent, /Best verified result800.25 Hz · absolute error 0.25 Hz/);
  assert.ok(inspector.textContent.includes('4000 Ω · ' + Number(winner.parameters.capacitance_f.toPrecision(7)) + ' F'));
  assert.match(inspector.textContent, /Iteration 1 · 20 Hz \/ Iteration 2 · 0.25 Hz/);
  assert.equal(inspector.querySelectorAll('svg[aria-label="Absolute cutoff error by iteration"] circle').length, 2);
  const link = [...inspector.querySelectorAll('a')].find(el => el.textContent === 'Iteration 2 · candidate 1 · best verified');
  assert.equal(link.getAttribute('href'), '#ac-optimize-trace');
  const trace = inspector.querySelector('#ac-optimize-trace');
  host.corruptPin = true;
  link.click();
  await ui.advance();
  assert.match(trace.textContent, /measurement edition could not be opened/);
  assert.equal(trace.querySelector('table'), null);
  host.corruptPin = false;
  link.click();
  await ui.advance();
  const pin = { projectId: scope.projectId, name: best.edition.name, version: 1, sha256: best.edition.sha256 };
  assert.deepEqual(ui.callsTo('native_publication_read'), [pin, pin]);
  assert.deepEqual([...trace.querySelectorAll('tr')].map(row => [...row.children].map(cell => cell.textContent)),
    [['Frequency (Hz)', 'Power gain'], ['400.125', '0.8'], ['800.25', '0.5'], ['1600.5', '0.2']]);
  assert.deepEqual(missionCalls().filter(([name]) => !['native_mission_status','native_mission_iterations','native_mission_artifacts'].includes(name)),
    [['native_mission_create', { ...scope, input: expectedInput }], ['native_mission_start', missionScope],
      ['native_mission_pause', missionScope], ['native_mission_steer', { ...missionScope, bounds: narrowed, note: 'Refine around the baseline.' }],
      ['native_mission_resume', missionScope]]);
});
