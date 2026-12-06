import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';

const requireQa = createRequire(new URL('../qa/package.json', import.meta.url));
const { chromium } = requireQa('playwright');
const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const csp = JSON.parse(read('../../../src-tauri/tauri.conf.json')).app.security.csp;
const scope = { projectId: 'research-lab', sessionId: 'signal-study' };
const otherScope = { ...scope, sessionId: 'new-conversation' };
const goal = 'Compare held-out synthetic sEMG movement classifiers';
const stageTitles = [
  'Literature Discovery',
  'Gap & Hypothesis',
  'Experiment DAG',
  'Independent Verification',
  'Paper & Research Bundle',
];
const unsafe = '<img src="https://unexpected.invalid/x" onerror="window.fixtureExecuted=1"><script>window.fixtureExecuted=1</script>';
const prefix = 'study-' + 'a'.repeat(64);

function edition(file, body = '{}', media_type = 'application/json', project = scope.projectId) {
  return {
    project, name: prefix + '-' + file, version: 3,
    sha256: createHash('sha256').update(body).digest('hex'),
    size: Buffer.byteLength(body), media_type,
  };
}

const metadata = edition('literature-crossref.json', '{"provider":"crossref"}');
const articleText = '<article>Stored full text</article>' + unsafe;
const article = edition('literature-full-text.xml', articleText, 'application/jats+xml');
const paperText = '# Exact manuscript\n';
const paper = edition('manuscript.md', paperText, 'text/markdown');
const bundle = edition('project.athena', 'serialized research bundle', 'application/x-athena-bundle');
const foreign = edition('other-project.json', '{"project":"foreign"}', 'application/json', 'foreign-project');
const discovery = {
  stage: 'discovery', attempt: 1, artifacts: [], output: {
    records: [
      { title: 'Imported Crossref record', doi: '10.1234/research', coverage: 'metadata_only', edition: metadata },
      { title: unsafe, coverage: 'open_full_text', edition: article },
      { title: 'Record without a stored edition', coverage: 'abstract', edition: null },
      { title: 'Wrong project edition', coverage: 'abstract', edition: foreign },
    ],
    searches: [{ provider: 'crossref', query: 'surface electromyography', page: metadata, cached: false, records: 1,
      endpoint: 'https://api.crossref.org/works', error_code: null }],
  },
};
const review = {
  stage: 'review', attempt: 1, artifacts: [], output: {
    selected: 'candidate-a',
    candidates: [{ id: 'candidate-a', title: 'Generalization gap', question: 'Will averaging help?',
      gap: 'Prevent subject leakage', feasibility: 'Frozen synthetic groups', evidence_ids: ['crossref:10.1234/research'] }],
    claims: [],
  },
};
const experiment = (attempt, baseline, proposed, verification) => [
  { stage: 'design', attempt, artifacts: [], output: { hypothesis: 'Frozen hypothesis ' + attempt,
    dataset: 'signal', seed: 41 + attempt, groups: 12, samples_per_group: 20, minimum_improvement: 0.05 } },
  { stage: 'baseline', attempt, artifacts: [], output: {
    method: 'First reading nearest centroid', metrics: { balanced_accuracy: baseline }, python_version: '3.12.8', failure: null } },
  { stage: 'proposed', attempt, artifacts: [], output: {
    method: 'Mean of 24 readings nearest centroid', metrics: { balanced_accuracy: proposed }, python_version: '3.12.8', failure: null } },
  ...(verification ? [{ stage: 'verify', attempt, artifacts: [], output: {
    baseline_balanced_accuracy: baseline, proposed_balanced_accuracy: proposed, minimum_improvement: 0.05,
    replay_python_version: '3.12.8', ...verification,
  } }] : []),
];
const weak = experiment(1, 0.6, 0.64, { reproduced: true, supported: false });
const improved = experiment(2, 0.61, 0.78, { reproduced: true, supported: true });
const report = { stage: 'report', attempt: 2, output: { files: 3 }, artifacts: [paper, bundle, foreign] };

function checkpoint(status, tasks = [], options = {}) {
  const { live = status === 'running', active = [], reason = null, selection = null, ...study } = options;
  return {
    live, pause_requested: false,
    study: {
      goal, model: 'fixture-local', status, active, reason, selection,
      limits: { tokens: 1200, experiments: 4, seconds: 90 }, tokens_used: 12, experiments_used: 0,
      remaining_seconds: 72, attempt: Math.max(1, ...tasks.map(task => task.attempt)), tasks, ...study,
    },
  };
}

const nativeEvent = (kind, payload, eventScope = scope) => ({
  schemaVersion: 1, kind, ...eventScope, executionId: 'run-1', workerId: 'research-engine',
  timestampUnixMs: 1740000000000, artifact: null, followAiTarget: null, payload,
});
const start = checkpoint('running', [], { active: ['discovery'] });
const finished = checkpoint('completed', [discovery, review, ...weak, ...improved, report]);
const tool = {
  name: 'study_python_classification', category: 'python_notebook', shortDescription: 'Run the frozen Python protocol',
  availability: { kind: 'unavailable', reason: 'Python interpreter is not configured.' },
  costClass: 'local_zero_cost', requiresApproval: true, timeoutSeconds: 90, resultKind: 'experiment_receipt',
};
const pins = ({ name, version, sha256 }) => ({ projectId: scope.projectId, name, version, sha256 });

async function fixture(t, options = {}) {
  const browser = await chromium.launch({
    executablePath: process.env.ATHENA_TEST_CHROMIUM,
    args: process.platform === 'darwin' ? ['--single-process'] : [],
  });
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(3500);
  const pageErrors = [];
  const external = [];
  page.on('pageerror', error => pageErrors.push(error.message));
  t.after(async () => {
    try {
      assert.deepEqual(pageErrors, []);
      assert.deepEqual(external, []);
      assert.deepEqual(await page.evaluate(() => window.loopFixture?.violations ?? []), []);
    } finally {
      await browser.close();
    }
  });
  const sources = ['side-view-workbench', 'hyra-workspace', 'paper-studio', 'autonomous-research-loop'];
  const origin = 'http://tauri.localhost';
  const assets = new Map([['/', ['text/html', `<!doctype html><html lang="en"><head>
    <meta charset="utf-8"><link rel="icon" href="data:,">
    ${sources.map(name => `<link rel="stylesheet" href="/${name}.css"><script src="/${name}.js" defer></script>`).join('')}
    </head><body><main id="athena-codex" data-native-desktop="true">
    <button id="ac-panel-toggle">Open Side View</button>
    <div class="ac-composer-dock"><textarea id="ac-prompt-input" aria-label="Conversation draft"></textarea></div>
    </main></body></html>`]]]);
  for (const name of sources) {
    assets.set('/' + name + '.js', ['text/javascript', read('../ui/' + name + '.js')]);
    assets.set('/' + name + '.css', ['text/css', read('../ui/' + name + '.css')]);
  }
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    const asset = url.origin === origin && assets.get(url.pathname);
    if (asset) {
      return route.fulfill({ headers: { 'content-type': asset[0], 'content-security-policy': csp }, body: asset[1] });
    }
    external.push(url.href);
    return route.abort();
  });

  const calls = [];
  const responses = {
    view: options.view ?? null, events: options.events ?? [], afterStart: start,
    afterCancel: checkpoint('cancelled', [discovery, review]), fallback: options.fallback ?? false,
    ...options.responses,
  };
  await page.exposeFunction('fixtureInvoke', async (command, args) => {
    calls.push([command, args]);
    if (responses.intercept) {
      const override = responses.intercept(command, args);
      if (override !== undefined) return override;
    }
    switch (command) {
      case 'native_study_get':
      case 'native_study_list':
        if (responses.fallback) throw new Error('Unknown command: ' + command);
        return command.endsWith('_get') ? responses.view : responses.view ? [responses.view] : [];
      case 'native_study_status': return responses.view;
      case 'native_study_events': return responses.events;
      case 'native_study_start': return responses.view = {
        ...responses.afterStart, study: { ...responses.afterStart.study, goal: args.goal },
      };
      case 'native_study_cancel': return responses.view = responses.afterCancel;
      case 'native_study_discover_tools': return [tool];
      case 'native_study_inspect_tool': return { summary: tool, definition: {
        name: tool.name, description: tool.shortDescription, parameters: { type: 'object', properties: {} },
      }, projectPermissions: ['artifact.publish'], codeModeContractHash: null };
      case 'native_publication_read': {
        const receipt = [metadata, article, paper, bundle].find(item => item.name === args.name);
        if (!receipt) throw new Error('Edition missing');
        const text = new Map([[metadata, '{"provider":"crossref"}'], [article, articleText], [paper, paperText]]);
        return { receipt, text: text.get(receipt) };
      }
      case 'native_publication_save': return true;
      default: throw new Error('Unexpected fixture command: ' + command);
    }
  });
  await page.addInitScript(({ activeScope, available, offline }) => {
    window.loopFixture = { scope: activeScope, available, listeners: {}, opened: [], violations: [] };
    const fixture = window.loopFixture;
    document.addEventListener('securitypolicyviolation', event => fixture.violations.push(event.effectiveDirective));
    window.AthenaApp = {
      getState: () => ({ ...fixture.scope, capabilities: { autonomousStudy: fixture.available } }),
      openSurfaceTab(ref, options) {
        fixture.opened.push([ref, options]);
        return 'recorded-edition';
      },
    };
    if (!offline) window.__TAURI__ = {
      core: { invoke: window.fixtureInvoke },
      event: { async listen(name, callback) {
        (fixture.listeners[name] ||= []).push(callback);
        return () => fixture.listeners[name].splice(fixture.listeners[name].indexOf(callback), 1);
      } },
    };
    window.emitLoopFixtureEvent = (event, payload) => {
      for (const callback of fixture.listeners[event] ?? []) callback({ payload });
    };
  }, { activeScope: options.scope || scope, available: options.available ?? true, offline: options.offline ?? false });
  await page.goto(origin);
  await page.evaluate(() => window.AthenaSideView.mount(document.querySelector('main')));
  const entry = () => page.locator('.ac-composer-dock').getByRole('button', { name: 'Autonomous Research', exact: true });
  const workflow = page.locator('#sv-workflow');
  const canvas = page.locator('#sv-canvas');
  const project = view => page.evaluate(({ view, projectId }) => window.AthenaAutonomousLoop.project(view, projectId),
    { view, projectId: scope.projectId });
  const notify = (eventScope = scope) => page.evaluate(value => window.emitLoopFixtureEvent('athena-native-study', value), eventScope);
  return { page, entry, workflow, canvas, calls, responses, project, notify };
}

test('the composer opens the real Workflow and starts one scoped native study', async t => {
  const { page, entry, workflow, calls, responses, notify } = await fixture(t);
  await entry().click();
  assert.equal(await page.getByRole('tab', { name: 'Workflow', exact: true }).getAttribute('aria-selected'), 'true');
  const goalField = workflow.locator('[name=goal]');
  const metric = workflow.locator('[name=targetMetric]');
  const constraints = workflow.locator('[name=constraints]');
  const launch = workflow.getByRole('button', { name: 'Start Autonomous Research', exact: true });
  await goalField.waitFor();
  assert.equal(await metric.inputValue(), 'Balanced accuracy');
  await goalField.fill('  ' + goal + '  ');
  await metric.fill('  Held-out balanced accuracy  ');
  await constraints.fill(' Preserve the split. Do not use paid inference. ');
  await launch.click();
  await workflow.getByRole('button', { name: 'Cancel', exact: true }).waitFor();
  assert.deepEqual(calls.filter(([command]) => command === 'native_study_start'), [
    ['native_study_start', { ...scope, goal: goal + '\n\nTarget metric: Held-out balanced accuracy\nConstraints: Preserve the split. Do not use paid inference.' }],
  ]);
  for (const command of ['native_study_get', 'native_study_list']) {
    assert.ok(calls.some(([name, args]) => name === command && args.projectId === scope.projectId
      && args.sessionId === scope.sessionId && Object.keys(args).length === 2), command);
  }
  assert.ok(calls.some(([name, args]) => name === 'native_study_events' && args.projectId === scope.projectId
    && args.sessionId === scope.sessionId && args.afterSeq === 0));
  for (const title of stageTitles) await workflow.getByText(title, { exact: true }).first().waitFor();
  assert.doesNotMatch(await workflow.textContent(), /NEW CHAMPION|DISCARD|Open Bundle|Open Paper/);

  responses.view = checkpoint('running', [discovery, review], { active: ['design'] });
  await notify(otherScope);
  assert.equal(await workflow.getByText('Imported Crossref record', { exact: true }).count(), 0);
  await notify();
  await workflow.getByText('Imported Crossref record', { exact: true }).first().waitFor();
  await workflow.getByRole('button', { name: 'Cancel', exact: true }).click();
  await workflow.getByText(/Cancelled/i).first().waitFor();
  await workflow.getByText('Imported Crossref record', { exact: true }).first().waitFor();
  assert.deepEqual(calls.filter(([command]) => command === 'native_study_cancel'), [['native_study_cancel', scope]]);
});

test('projection reaches a champion only through reproduced native verification for the same attempt', async t => {
  const { project } = await fixture(t);
  const lower = experiment(3, 0.63, 0.75, { reproduced: true, supported: true });
  const tie = experiment(4, 0.72, 0.78, { reproduced: true, supported: true });
  const negative = experiment(5, 0.82, 0.80, { reproduced: true, supported: false });
  const next = experiment(6, 0.68, 0.84, { reproduced: true, supported: true });
  const view = checkpoint('completed', [discovery, review, ...weak, ...improved, report, ...lower, ...tie, ...negative, ...next]);
  const result = await project(view);
  assert.deepEqual(result.stages.map(stage => stage.title), stageTitles);
  assert.deepEqual(result.iterations.map(iteration => iteration.attempt), [1, 2, 3, 4, 5, 6]);
  assert.deepEqual(result.iterations.map(iteration => iteration.score), [0.64, 0.78, 0.75, 0.78, 0.8, 0.84]);
  assert.deepEqual(result.iterations.map(iteration => iteration.decision), ['discard', 'keep', 'discard', 'discard', 'discard', 'keep']);
  const deltas = [0.04, 0.17, 0.12, 0.06, -0.02, 0.16];
  for (const [index, iteration] of result.iterations.entries()) {
    assert.ok(Math.abs(iteration.delta - deltas[index]) < 1e-12, 'attempt ' + iteration.attempt);
    assert.equal(iteration.hypothesis, 'Frozen hypothesis ' + iteration.attempt);
  }
  assert.equal(result.iterations[0].paper, null);
  assert.equal(result.iterations[0].bundle, null);
  assert.deepEqual(result.iterations[1].paper, paper);
  assert.deepEqual(result.iterations[1].bundle, bundle);
  assert.equal(result.iterations.at(-1).paper, null);

  const early = await project(checkpoint('running', [discovery]));
  assert.deepEqual(early.iterations, []);
  assert.deepEqual(early.papers.map(row => row.edition), [metadata, article, null, null]);
});

test('missing, failed, malformed, and RMS receipts cannot create classification points', async t => {
  const { project } = await fixture(t);
  const incomplete = experiment(1, 0.62, 0.89);
  const replayMismatch = experiment(2, 0.63, 0.93, { reproduced: false, supported: true });
  const malformed = experiment(3, 0.64, 1.1, { reproduced: true, supported: true });
  const unreportedVerdict = experiment(4, 0.65, 0.96, { reproduced: true });
  const failed = {
    stage: 'baseline', attempt: 5, artifacts: [],
    output: { failure: { message: 'Python interpreter was unavailable' } },
  };
  const unknownBaseline = experiment(6, null, 0.98, { reproduced: true, supported: true });
  const typedScores = experiment(7, 0.7, '0.99', { reproduced: true, supported: true });
  const result = await project(checkpoint('blocked', [
    ...incomplete, ...replayMismatch, ...malformed, ...unreportedVerdict, failed, ...unknownBaseline, ...typedScores,
  ]));
  assert.deepEqual(result.iterations.map(row => row.attempt), [1, 2, 3, 4, 5, 6, 7]);
  for (const { score, delta, decision } of result.iterations) {
    assert.equal(score, null);
    assert.equal(delta, null);
    assert.equal(decision, null);
  }

  const selection = { projectId: scope.projectId, artifactId: 'live-signals', artifactVersion: 2,
    sha256: 'f'.repeat(64), range: [0, 2], channels: ['CH1'], sourceKind: 'signal_interval',
    provenance: { sourceId: 'live-signals' } };
  const signal = { range_seconds: [0, 2], rows: [{ channel: 'CH1', rms: 0.25, unit: 'mV', samples: 2000 }],
    classification: 'unavailable_no_ground_truth_labels' };
  const measured = await project(checkpoint('completed', [
    { stage: 'baseline', attempt: 1, output: signal, artifacts: [] },
    { stage: 'proposed', attempt: 1, output: { classification: 'unavailable',
      reason: 'No ground-truth class labels are attached to this recording edition.' }, artifacts: [] },
    { stage: 'verify', attempt: 1, output: { reproduced: true, method: 'exact_edition_replay', signal }, artifacts: [] },
  ], { selection }));
  assert.equal(measured.iterations.length, 1);
  assert.equal(measured.iterations[0].score, null);
  assert.equal(measured.iterations[0].delta, null);
  assert.equal(measured.iterations[0].decision, null);
});

test('Canvas shows the recorded iterations and opens exact paper and bundle editions under native CSP', async t => {
  const { page, canvas, calls } = await fixture(t, {
    view: finished, events: [nativeEvent('research.completed', { note: unsafe })],
  });
  await page.evaluate(() => window.AthenaSideView.open('canvas'));
  await canvas.getByRole('button', { name: 'Autonomous Research', exact: true }).click();
  await canvas.getByText('KEEP (NEW CHAMPION ↑)', { exact: true }).waitFor();
  await canvas.getByText('DISCARD', { exact: true }).first().waitFor();
  const opened = canvas.getByRole('button', { name: 'Open Paper', exact: true });
  const exportBundle = canvas.getByRole('button', { name: 'Open Bundle', exact: true });
  await opened.click();
  await canvas.getByText(/Exact manuscript/).first().waitFor();
  await exportBundle.click();
  await canvas.getByText('Bundle saved.', { exact: true }).waitFor();
  assert.deepEqual(calls.filter(([command]) => command.startsWith('native_publication_')), [
    ['native_publication_read', pins(paper)], ['native_publication_save', pins(bundle)],
  ]);
  assert.equal(await page.evaluate(() => window.fixtureExecuted), undefined);
  assert.equal(await page.locator('[onerror], iframe, object, embed, foreignObject').count(), 0);
});

test('the native scope fallback uses status and keeps blocked content inert', async t => {
  const reason = 'Approval declined: ' + unsafe;
  const { page, entry, workflow, calls } = await fixture(t, {
    fallback: true, view: checkpoint('blocked', [discovery, review], { reason }),
  });
  await entry().click();
  await workflow.getByText(reason, { exact: true }).first().waitFor();
  assert.ok(calls.some(([command]) => command === 'native_study_get'));
  assert.ok(calls.some(([command]) => command === 'native_study_list'));
  assert.deepEqual(calls.filter(([command]) => command === 'native_study_status'), [['native_study_status', scope]]);
  assert.equal(await workflow.locator('img, script, iframe, object, embed, foreignObject, [onerror]').count(), 0);
  assert.equal(await page.evaluate(() => window.fixtureExecuted), undefined);
  assert.doesNotMatch(await workflow.textContent(), /NEW CHAMPION|DISCARD|Open Bundle/);
});

test('shipped Tauri ACL denials for optional commands fall back to scoped study status', async t => {
  const optional = ['native_study_get', 'native_study_list'];
  const { page, workflow, calls } = await fixture(t, {
    view: checkpoint('running', [discovery], { active: ['review'] }),
    responses: { intercept(command) {
      if (optional.includes(command)) return Promise.reject('Command ' + command + ' not allowed by ACL');
    } },
  });
  await page.evaluate(() => window.AthenaAutonomousLoop.open());
  await workflow.getByText('Imported Crossref record', { exact: true }).waitFor();
  assert.deepEqual(calls.filter(([command]) => optional.includes(command)), optional.map(command => [command, scope]));
  assert.deepEqual(calls.filter(([command]) => command === 'native_study_status'), [['native_study_status', scope]]);
  assert.doesNotMatch(await workflow.textContent(), /not allowed by ACL|Checkpoint unavailable/);

  const refreshFrom = calls.length;
  await page.evaluate(() => window.AthenaAutonomousLoop.refresh());
  const refresh = calls.slice(refreshFrom);
  assert.deepEqual(refresh.filter(([command]) => command === 'native_study_status'), [['native_study_status', scope]]);
  assert.ok(refresh.every(([command]) => ['native_study_status', 'native_study_events', 'native_study_discover_tools'].includes(command)));
});

test('reopening the loop cannot dispatch a second study while a start is pending', { timeout: 12000 }, async t => {
  const admission = Promise.withResolvers();
  const started = Promise.withResolvers();
  let awaitingFirstStart = true;
  const { page, entry, workflow, calls } = await fixture(t, {
    responses: { intercept(command) {
      if (command === 'native_study_start' && awaitingFirstStart) {
        awaitingFirstStart = false;
        started.resolve();
        return admission.promise;
      }
    } },
  });
  const form = workflow.locator('form');
  const launch = form.getByRole('button', { name: 'Start Autonomous Research', exact: true });
  const starts = () => calls.filter(([command]) => command === 'native_study_start');
  await entry().click();
  await form.locator('[name=goal]').fill(goal);
  await launch.click();
  await started.promise;
  try {
    await workflow.getByRole('button', { name: 'Close loop', exact: true }).click();
    await form.waitFor({ state: 'detached' });
    await entry().click();
    await form.waitFor({ state: 'attached' });
    await form.evaluate(node => {
      node.elements.namedItem('goal').value = 'Try the same conversation twice';
      node.requestSubmit();
    });
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.equal(await form.locator('button[type=submit]').isDisabled(), true);
    assert.deepEqual(starts(), [['native_study_start', { ...scope, goal: goal + '\n\nTarget metric: Balanced accuracy' }]]);
  } finally {
    admission.reject(new Error('Native approval was declined.'));
  }
  await form.locator('[name=goal]').fill('Retry after approval settled');
  await launch.click();
  await workflow.getByRole('button', { name: 'Cancel', exact: true }).waitFor();
  assert.deepEqual(starts(), [
    ['native_study_start', { ...scope, goal: goal + '\n\nTarget metric: Balanced accuracy' }],
    ['native_study_start', { ...scope, goal: 'Retry after approval settled\n\nTarget metric: Balanced accuracy' }],
  ]);
});

test('checkpoint stages distinguish partial, interrupted, paused, blocked, failed, and completed work', async t => {
  const { project } = await fixture(t);
  const statuses = async (status, tasks, options) => (await project(checkpoint(status, tasks, options))).stages.map(stage => stage.status);
  assert.deepEqual(await statuses('running', [], { active: ['discovery'] }), ['Running', 'Pending', 'Pending', 'Pending', 'Pending']);
  const active = ['baseline', 'proposed'];
  const partial = [discovery, review, weak[0], weak[1]];
  for (const [status, expected] of [['running', 'Interrupted'], ['paused', 'Paused'], ['blocked', 'Blocked']]) {
    assert.deepEqual(await statuses(status, partial, { live: false, active }), ['Completed', 'Completed', expected, 'Pending', 'Pending']);
  }
  assert.deepEqual(await statuses('ready', partial, {}), ['Completed', 'Completed', 'Partial', 'Pending', 'Pending']);
  const failed = { ...weak[1], output: { failure: { message: 'Python was unavailable' } } };
  assert.equal((await statuses('blocked', [discovery, review, weak[0], failed], {}))[2], 'Failed');
  assert.deepEqual((await project(finished)).stages.map(stage => stage.status),
    ['Completed', 'Completed', 'Completed', 'Completed', 'Completed']);
});

test('the Canvas graph maps verified points to the numeric axis and skips unverified trials', async t => {
  const pending = experiment(3, 0.51, 0.92);
  const { page, canvas } = await fixture(t, {
    view: checkpoint('running', [discovery, review, ...weak, ...improved, ...pending], { active: ['verify'] }),
  });
  await page.evaluate(() => window.AthenaAutonomousLoop.open('canvas'));
  const graph = canvas.getByRole('img', { name: /Verified balanced accuracy by iteration/ });
  await graph.waitFor();
  const drawn = await graph.evaluate(svg => ({
    y: [...svg.querySelectorAll('line')].map(line => Number(line.getAttribute('y1'))),
    points: [...svg.querySelectorAll('circle')].map(dot => ({
      label: dot.textContent, x: Number(dot.getAttribute('cx')), y: Number(dot.getAttribute('cy')),
    })),
  }));
  assert.equal(drawn.points.length, 2);
  assert.ok(drawn.points[0].x < drawn.points[1].x);
  for (const [point, accuracy, decision] of [[drawn.points[0], 0.64, 'DISCARD'], [drawn.points[1], 0.78, 'KEEP (NEW CHAMPION ↑)']]) {
    const [zero, , one] = drawn.y;
    assert.ok(Math.abs((zero - point.y) / (zero - one) - accuracy) < 1e-12);
    assert.ok(point.label.includes(decision));
  }
});

test('a delayed response for an old conversation cannot restore its checkpoint or editions', { timeout: 12000 }, async t => {
  const stale = Promise.withResolvers();
  const requested = Promise.withResolvers();
  const newGoal = 'Scope changed to the current conversation';
  const { page, entry, workflow, calls } = await fixture(t, {
    responses: { intercept(command, args) {
      if (command !== 'native_study_get') return;
      if (args.sessionId === scope.sessionId) { requested.resolve(); return stale.promise; }
      if (args.sessionId === otherScope.sessionId) return checkpoint('running', [], { goal: newGoal, active: ['discovery'] });
    } },
  });
  await entry().click();
  await requested.promise;
  try {
    await page.evaluate(next => {
      window.loopFixture.scope = next;
      Object.assign(document.querySelector('main').dataset, next);
    }, otherScope);
    await workflow.getByText(newGoal, { exact: true }).filter({ visible: true }).waitFor();
  } finally {
    stale.resolve(finished);
  }
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await workflow.getByText(newGoal, { exact: true }).filter({ visible: true }).isVisible(), true);
  assert.equal(await workflow.getByText('Imported Crossref record', { exact: true }).count(), 0);
  assert.ok(calls.some(([command, args]) => command === 'native_study_get' && args.sessionId === otherScope.sessionId));
});

test('a response with different edition metadata cannot display supplied manuscript text', async t => {
  const forged = 'Forged edition: ' + unsafe;
  const { page, canvas, calls } = await fixture(t, {
    view: finished, responses: { intercept(command) {
      if (command === 'native_publication_read') return { receipt: { ...paper, version: paper.version + 1 }, text: forged };
    } },
  });
  await page.evaluate(() => window.AthenaAutonomousLoop.open('canvas'));
  await canvas.getByRole('button', { name: 'Open Paper', exact: true }).click();
  await canvas.getByRole('alert').getByText('Edition verification failed.', { exact: true }).waitFor();
  assert.deepEqual(calls.filter(([command]) => command === 'native_publication_read'), [['native_publication_read', pins(paper)]]);
  assert.equal(await canvas.getByText(forged, { exact: true }).count(), 0);
  assert.equal(await page.evaluate(() => window.fixtureExecuted), undefined);
});

test('the reader translates the exact imported source as text and preserves its edition pin', async t => {
  const { page, entry, workflow, calls } = await fixture(t, { view: finished });
  await page.evaluate(() => {
    window.translationFixture = [];
    window.Translator = {
      async availability() { return 'available'; },
      async create(pair) { return {
        async translate(text) {
          window.translationFixture.push({ pair, text });
          return '<img onerror="window.fixtureExecuted=1">Translated edition';
        },
        destroy() {},
      }; },
    };
  });
  await entry().click();
  const imported = workflow.getByRole('button', { name: /Open in Paper Reader/ });
  await imported.last().click();
  await workflow.getByText(articleText, { exact: true }).waitFor();
  await workflow.getByRole('button', { name: 'Translate passage', exact: true }).click();
  await workflow.getByText('<img onerror="window.fixtureExecuted=1">Translated edition', { exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => window.translationFixture), [
    { pair: { sourceLanguage: 'en', targetLanguage: 'ko' }, text: articleText },
  ]);
  assert.deepEqual(calls.filter(([command]) => command === 'native_publication_read'), [['native_publication_read', pins(article)]]);
  assert.equal(await workflow.locator('[onerror], script, iframe, object, embed, foreignObject').count(), 0);
});

test('tool discovery failure stays independent of the completed stage and verified results', async t => {
  const { entry, workflow, calls } = await fixture(t, {
    view: finished, responses: { intercept(command) {
      if (command === 'native_study_discover_tools') return Promise.reject(new Error('Tool catalog temporarily unavailable.'));
    } },
  });
  await entry().click();
  await workflow.getByText('Discovered tools', { exact: true }).click();
  await workflow.getByText(/Tool catalog temporarily unavailable/).waitFor();
  await workflow.getByText('KEEP (NEW CHAMPION ↑)', { exact: true }).waitFor();
  assert.deepEqual(calls.filter(([command]) => command === 'native_study_discover_tools'),
    [['native_study_discover_tools', { ...scope, goal }]]);
});

test('without a native bridge or active scope the launcher cannot dispatch a study', async t => {
  for (const options of [{ offline: true }, { scope: { projectId: null, sessionId: null } }]) {
    const { page, workflow, calls } = await fixture(t, options);
    await page.evaluate(() => window.AthenaAutonomousLoop.open());
    const launch = workflow.getByRole('button', { name: 'Start Autonomous Research', exact: true });
    assert.equal(await launch.isEnabled(), false);
    assert.equal(await workflow.getByRole('button', { name: 'Cancel', exact: true }).count(), 0);
    assert.deepEqual(calls, []);
  }
});

test('a native cancellation request stays pending until the engine records cancellation', async t => {
  const running = checkpoint('running', [discovery, review], { active: ['design'] });
  const { entry, workflow, calls, responses, notify } = await fixture(t, {
    view: running, responses: { afterCancel: running },
  });
  await entry().click();
  const cancel = workflow.getByRole('button', { name: 'Cancel', exact: true });
  await cancel.click();
  await workflow.getByText('Cancellation requested', { exact: true }).waitFor();
  assert.equal(await cancel.isEnabled(), false);
  assert.equal(await workflow.getByText('Cancelled', { exact: true }).count(), 0);
  responses.view = checkpoint('cancelled', [discovery, review]);
  await notify();
  await workflow.getByText('Cancelled', { exact: true }).first().waitFor();
  assert.equal(await cancel.count(), 0);
  assert.deepEqual(calls.filter(([command]) => command === 'native_study_cancel'), [['native_study_cancel', scope]]);
});

test('session history shows pinned verification metrics without manufacturing trial scores', async t => {
  const verified = (executionId, name, payload, verificationState = 'independently_verified') => ({
    ...nativeEvent('verification.completed', payload), executionId,
    artifact: { name, version: 2, sha256: 'e'.repeat(64), mediaType: 'application/json',
      surface: 'browser', verificationState },
  });
  const emg = verified('emg-verification-1', 'emg_verification_report.json', {
    reproduced_seeds: [17, 42], mean_baseline: 0.66, mean_proposed: 0.8, mean_improvement: 0.14, mcnemar_p: 0.03,
  });
  const rc = verified('rc-verification-1', 'rc_bode.svg', {
    verified: true, cutoff_relative_error: 0.002, tau_relative_error: 0.003, max_transient_voltage_relative_error: 0.004,
  });
  rc.artifact = { ...rc.artifact, mediaType: 'image/svg+xml', surface: 'signal_viewer' };
  const { page, workflow } = await fixture(t, {
    view: checkpoint('completed', [discovery, review]),
    events: [
      emg, rc,
      { ...emg, projectId: 'another-project', payload: { mcnemar_p: 0.12 } },
      { ...emg, sessionId: otherScope.sessionId, payload: { mcnemar_p: 0.13 } },
      { ...emg, artifact: null, payload: { mcnemar_p: 0.14 } },
      { ...emg, artifact: { ...emg.artifact, version: 0 }, payload: { mcnemar_p: 0.15 } },
      { ...emg, artifact: { ...emg.artifact, sha256: 'malformed' }, payload: { mcnemar_p: 0.16 } },
      verified('published-only', 'published.json', { mcnemar_p: 0.17 }, 'published'),
      { ...rc, payload: { verified: false, cutoff_relative_error: 0.018 } },
      { ...rc, executionId: 'rc-rejected', artifact: { ...rc.artifact, verificationState: 'rejected' },
        payload: { verified: false, cutoff_relative_error: 0.019 } },
    ],
  });
  await page.evaluate(() => window.AthenaAutonomousLoop.open());
  await workflow.getByText('McNemar exact p · 0.03', { exact: true }).waitFor();
  await workflow.getByText('Cutoff relative error · 0.002', { exact: true }).waitFor();
  await workflow.getByText('Independent verification rejected this edition.', { exact: true }).waitFor();
  assert.match(await workflow.textContent(), /emg-verification-1/);
  assert.match(await workflow.textContent(), /rc-verification-1/);
  assert.doesNotMatch(await workflow.textContent(), /McNemar exact p · 0\.1[2-7]|Cutoff relative error · 0\.01[89]/);
  assert.equal(await workflow.getByRole('img', { name: /Verified balanced accuracy/ }).count(), 0);
  assert.doesNotMatch(await workflow.textContent(), /NEW CHAMPION|DISCARD/);
});

test('a native engine reporting autonomousStudy false cannot launch a run', async t => {
  const { page, workflow, calls } = await fixture(t, { available: false });
  await page.evaluate(() => window.AthenaAutonomousLoop.open());
  const startButton = workflow.getByRole('button', { name: 'Start Autonomous Research', exact: true });
  assert.equal(await startButton.isEnabled(), false);
  await workflow.locator('[name=goal]').fill(goal);
  await workflow.locator('form').evaluate(form => form.requestSubmit());
  assert.equal(calls.some(([command]) => command === 'native_study_start'), false);
});

test('the translation fallback drafts attributed source text without sending or replacing a chat draft', async t => {
  const { page, entry, workflow, calls } = await fixture(t, { view: finished });
  const composer = page.getByRole('textbox', { name: 'Conversation draft' });
  const existing = 'My unfinished question';
  await composer.fill(existing);
  await page.evaluate(() => {
    window.Translator = { async availability() { return 'unavailable'; } };
    window.draftInputEvents = 0;
    document.querySelector('#ac-prompt-input').addEventListener('input', () => window.draftInputEvents++);
  });
  await entry().click();
  await workflow.getByRole('button', { name: 'Open in Paper Reader', exact: true }).last().click();
  await workflow.getByRole('button', { name: 'Translate passage', exact: true }).click();
  await workflow.getByText(/On-device translation is unavailable/).waitFor();
  assert.equal(await composer.inputValue(), existing);
  await workflow.getByRole('button', { name: 'Draft translation in chat', exact: true }).click();
  const expected = existing + '\n\nTranslate the following passage from en to ko.\n'
    + article.name + ' · v' + article.version + ' · SHA-256 ' + article.sha256 + '\n\n' + articleText;
  assert.equal(await composer.inputValue(), expected);
  assert.equal(await composer.evaluate(el => el === document.activeElement), true);
  assert.equal(await page.evaluate(() => window.draftInputEvents), 1);
  assert.equal(calls.some(([command]) => command === 'native_send'), false);
});
