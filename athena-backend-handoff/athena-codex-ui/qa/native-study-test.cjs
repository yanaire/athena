'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve } = require('node:path');
const { runInNewContext } = require('node:vm');
const { parseHTML } = require('linkedom');

const goal = '표면 근전도 기반 동작 분류의 일반화 성능에 대해 연구해줘. 공개 데이터 또는 적절한 합성 데이터를 사용하고 현재 환경에서 실행 가능한 실험을 수행해줘.';
const chat = '표면 근전도 기반 동작 분류의 일반화 성능이 무엇인지 설명해줘.';
const scope = { projectId: 'study', sessionId: 'research' };
const edition = {
  project: scope.projectId, name: 'paper-source.json', version: 1,
  sha256: 'a'.repeat(64), media_type: 'application/json', size: 2,
};
const metadataEdition = { ...edition, name: 'paper-metadata.json', sha256: 'b'.repeat(64) };
const abstractEdition = { ...edition, name: 'paper-abstract.json', sha256: 'c'.repeat(64) };
const discovery = {
  stage: 'discovery', attempt: 1, artifacts: [], output: { records: [
    { title: 'Metadata record', coverage: 'metadata_only', edition: metadataEdition },
    { title: 'Abstract record', coverage: 'abstract', edition: abstractEdition },
    { title: 'Full text record', coverage: 'open_full_text', edition },
    { title: 'Unpinned record', coverage: 'metadata_only' },
  ] },
};
const failedBaseline = {
  stage: 'baseline', attempt: 1, artifacts: [],
  output: { failure: { message: 'Local Python is unavailable.' } },
};

function checkpoint(status, { live = false, pause_requested = false, active = [], tasks = [], reason = null } = {}) {
  return { live, pause_requested, study: {
    status, goal, model: 'Local fixture', active, tasks, reason,
    tokens_used: 12, experiments_used: 0, limits: { tokens: 100, experiments: 2 },
  } };
}

function renderer() {
  const { window, document } = parseHTML('<html><body><main></main></body></html>');
  runInNewContext(readFileSync(resolve(__dirname, '../ui/native-study.js'), 'utf8'), { window, document });
  const root = document.querySelector('main');
  const select = root.querySelector.bind(root);
  // Linkedom has no focus state.
  root.querySelector = selector => selector === ':focus' ? null : select(selector);
  return { study: window.AthenaNativeStudy, root };
}

test('research intent distinguishes the Korean experiment request from an explanatory chat', () => {
  const { study } = renderer();
  for (const prompt of [goal, '이 EMG 데이터를 활용해서 근활성도 변화와 동작 분류 성능에 관한 연구를 진행해줘.', '  /research subject  ', 'Please investigate transfer accuracy.']) {
    assert.equal(study.wantsStudy(prompt), true, prompt);
  }
  for (const prompt of [chat, '표면 근전도 연구 계획을 요약해줘.', 'What did the research find?', '/researcher']) {
    assert.equal(study.wantsStudy(prompt), false, prompt);
  }
});

test('Live research shows checkpoint evidence and controls without manufacturing experiment results', async () => {
  const { study, root } = renderer();
  let view = null;
  let following = false;
  const actions = [];
  const opened = [];
  const panel = study.mount(root, {
    context: () => ({ session: scope.sessionId, view }),
    following: () => following,
    setFollow: value => { following = value; },
    open: receipt => opened.push(receipt),
    failure: error => error.message,
    async action(action) {
      actions.push(action);
      if (action === 'pause') view = checkpoint('paused', { tasks: [discovery] });
      if (action === 'resume') view = checkpoint('running', { live: true, active: ['baseline'], tasks: [discovery] });
      if (action === 'cancel') view = checkpoint('cancelled', { tasks: [discovery, failedBaseline] });
    },
  });
  const setView = next => { view = next; panel.render(); };
  const status = () => root.querySelector('[role=status]').textContent;
  const button = key => root.querySelector(`[data-study-action="${key}"]`);
  const noResults = () => {
    assert.equal(root.querySelector('[data-study-stage^="verify"], [data-study-stage^="report"]'), null);
    assert.doesNotMatch(root.textContent, /Balanced accuracy|Independent replay/);
  };

  panel.render();
  assert.equal(root.hidden, true);
  setView(checkpoint('running', { live: true, active: ['baseline'], tasks: [discovery] }));
  assert.equal(status(), 'Running');
  assert.match(root.textContent, /12\/100 tokens · 0\/2 experiment runs · local inference/);
  assert.equal(root.querySelector('[aria-label="Active research tasks"] li').textContent, 'Baseline experiment');
  assert.equal(root.querySelectorAll('[data-study-stage]').length, 1);
  assert.match(root.textContent, /Metadata record · metadata only/);
  assert.match(root.textContent, /Abstract record · abstract/);
  assert.match(root.textContent, /Full text record · open full text/);
  const evidence = [...root.querySelectorAll('button')].filter(control => control.textContent === 'Open evidence');
  assert.equal(evidence.length, 3);
  for (const control of evidence) control.click();
  assert.deepEqual(opened, [metadataEdition, abstractEdition, edition]);
  noResults();

  assert.equal(button('follow').getAttribute('aria-pressed'), 'false');
  button('follow').click();
  assert.equal(button('follow').getAttribute('aria-pressed'), 'true');
  button('follow').click();
  assert.equal(button('follow').getAttribute('aria-pressed'), 'false');

  setView(checkpoint('running', { live: true, pause_requested: true, active: ['baseline'], tasks: [discovery] }));
  assert.equal(status(), 'Running · Pausing after this task');
  assert.equal(button('pause').disabled, true);
  setView(checkpoint('running', { live: true, active: ['baseline'], tasks: [discovery] }));
  await button('pause').onclick();
  assert.equal(status(), 'Paused');
  await button('resume').onclick();
  assert.equal(status(), 'Running');
  setView(checkpoint('running', { active: ['baseline'], tasks: [discovery] }));
  assert.equal(status(), 'Interrupted during dispatch');
  assert.match(root.textContent, /last task has no confirmed outcome/);
  assert.equal(button('resume').textContent, 'Retry interrupted task');
  await button('cancel').onclick();
  assert.equal(status(), 'Cancelled');
  assert.equal(button('cancel'), null);
  assert.match(root.textContent, /Baseline experiment · Failed/);
  assert.match(root.textContent, /Local Python is unavailable/);
  assert.deepEqual(actions, ['pause', 'resume', 'cancel']);
  noResults();

  setView(checkpoint('blocked', { tasks: [discovery, failedBaseline], reason: 'The experiment budget is unavailable.' }));
  assert.equal(status(), 'Blocked');
  assert.match(root.textContent, /experiment budget is unavailable/);
  assert.ok(button('resume'));
  noResults();

  const bundle = { ...edition, name: `study-${'d'.repeat(64)}-project.athena`, media_type: 'application/x-athena-bundle' };
  setView(checkpoint('completed', { tasks: [discovery, {
    stage: 'verify', attempt: 1, artifacts: [], output: {
      reproduced: true, supported: false, baseline_balanced_accuracy: 0.58, proposed_balanced_accuracy: 0.60,
    },
  }, { stage: 'report', attempt: 1, artifacts: [bundle], output: {} }] }));
  assert.equal(status(), 'Completed');
  assert.match(root.textContent, /Independent Python replay matched/);
  assert.match(root.textContent, /0\.5800 → 0\.6000 · Threshold not met/);
  assert.equal(button('cancel'), null);
  const save = root.querySelector('[data-study-stage="report:1"] button');
  assert.equal(save.textContent, 'Save project.athena');
  save.click();
  assert.equal(opened.at(-1), bundle);
});

// ATHENA_STUDY_BROWSER=1 node --test native-study-test.cjs
test('packaged Live research sends scoped desktop commands and fits desktop viewports', {
  skip: !process.env.ATHENA_STUDY_BROWSER, timeout: 40_000,
}, async t => {
  const { chromium } = require('playwright');
  const browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM
    ? { executablePath: process.env.ATHENA_TEST_CHROMIUM } : {});
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(5_000);
  const frontend = resolve(__dirname, '../../../src-tauri/frontend');
  const origin = 'http://localhost';
  const { app } = JSON.parse(readFileSync(resolve(frontend, '../tauri.conf.json'), 'utf8'));
  const assets = new Map([
    ['/native.html', 'text/html'], ['/native-assets/workspace.js', 'text/javascript'], ['/native-assets/workspace.css', 'text/css'],
  ].map(([path, contentType]) => [path, { path: frontend + path, contentType, headers: { 'Content-Security-Policy': app.security.csp } }]));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    const asset = url.origin === origin && assets.get(url.pathname);
    return asset ? route.fulfill(asset) : route.abort();
  });
  const errors = [];
  page.on('pageerror', error => errors.push(error.stack || error.message));
  const commands = [];
  const chatEvents = [];
  let view = null;
  let studyAvailable = true;
  const running = () => checkpoint('running', { live: true, active: ['baseline'], tasks: [discovery] });
  await page.exposeFunction('fixtureInvoke', (command, args) => {
    commands.push([command, args]);
    switch (command) {
      case 'native_bootstrap': return {
        engineKind: 'native', providerId: 'ollama', selectedProjectId: scope.projectId, selectedSessionId: scope.sessionId,
        capabilities: { autonomousStudy: studyAvailable, streaming: true, modelSelection: true, replay: true, workspaceShell: true },
        projects: [{ id: scope.projectId, name: 'Fixture project', model: 'Local fixture' }],
        sessions: [{ id: scope.sessionId, projectId: scope.projectId, name: 'Fixture chat' }],
      };
      case 'native_list_models': return ['Local fixture'];
      case 'native_replay': return { highWater: chatEvents.length, events: chatEvents.slice(args.after) };
      case 'native_send':
        for (const [kind, payload] of [['run.started', { message: { role: 'user', content: args.prompt } }], ['run.completed', {}]]) {
          chatEvents.push({ version: 1, session_id: scope.sessionId, run_id: 'chat', task_id: 'chat', bot_id: 'chief', seq: chatEvents.length + 1, kind, payload });
        }
        return { runId: 'chat' };
      case 'native_study_status': return view;
      case 'native_study_start': return view = running();
      case 'native_study_pause': return view = checkpoint('paused', { tasks: [discovery] });
      case 'native_study_resume': return view = running();
      case 'native_study_cancel': return view = checkpoint('cancelled', { tasks: [discovery, failedBaseline] });
      case 'native_publication_read': return { receipt: metadataEdition, text: '{}' };
      case 'native_blob_list': case 'native_notebook_list': case 'native_compute_list_targets': return [];
      case 'native_workspace_state_load': case 'native_workspace_state_save': return null;
      default: throw Error(`No fixture for ${command}`);
    }
  });
  await page.addInitScript(() => {
    window.__TAURI__ = { core: { invoke: window.fixtureInvoke }, event: { listen: async () => () => {} } };
  });
  await page.goto(origin + '/native.html');
  const shell = page.locator('#athena-codex');
  await page.waitForFunction(() => document.querySelector('#athena-codex').dataset.desktopView === 'conversation')
    .catch(error => assert.fail(errors.join('\n') || error.message));
  const settings = page.getByRole('button', { name: 'Settings', exact: true });
  await settings.click();
  const appearance = page.getByRole('tab', { name: 'Appearance', exact: true });
  const models = page.getByRole('tab', { name: 'Models & Providers', exact: true });
  assert.equal(await appearance.getAttribute('aria-selected'), 'true');
  assert.equal(await page.locator('#ast-panel-models').isVisible(), false);
  await models.click();
  assert.equal(await models.getAttribute('aria-selected'), 'true');
  assert.equal(await page.locator('#ast-panel-appearance').isVisible(), false);
  await page.keyboard.press('Escape');
  assert.ok(await settings.evaluate(node => document.activeElement === node));

  const prompt = page.getByRole('textbox', { name: 'Research question or task' });
  const send = page.getByRole('button', { name: 'Send message' });
  const mode = page.getByRole('combobox', { name: 'Execution mode' });
  assert.equal(await mode.inputValue(), 'auto');
  assert.equal(await page.getByRole('button', { name: 'Research progress' }).count(), 0);
  await prompt.fill(chat);
  await send.click();
  await page.getByText(chat, { exact: true }).waitFor();
  assert.deepEqual(commands.filter(([command]) => command === 'native_send'), [['native_send', { ...scope, prompt: chat }]]);
  assert.equal(commands.some(([command]) => command === 'native_study_start'), false);
  await prompt.fill(goal);
  await send.click();
  const panel = page.locator('#ac-research-panel .ac-live-study');
  const status = value => panel.getByRole('status').getByText(value, { exact: true }).waitFor();
  await status('Running');
  assert.deepEqual(commands.filter(([command]) => command === 'native_study_start'), [['native_study_start', { ...scope, goal }]]);
  assert.equal(await panel.locator('[data-study-stage]').count(), 1);
  const draft = '다음 질문 초안';
  await prompt.fill(draft);
  for (const [width, height] of [[1024, 684], [1280, 800], [1440, 900], [1536, 989], [1920, 1080]]) {
    await page.setViewportSize({ width, height });
    for (const theme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: theme });
      await page.waitForFunction(value => document.querySelector('#athena-codex').dataset.theme === value, theme);
      await status('Running');
      assert.equal(await shell.getAttribute('data-chat-panel'), 'workflow');
      assert.equal(await prompt.inputValue(), draft);
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), `${width}×${height} ${theme} overflows`);
    }
  }

  await panel.getByRole('button', { name: 'Pause after current task' }).click();
  await status('Paused');
  await panel.getByRole('button', { name: 'Resume research' }).click();
  await status('Running');
  await panel.getByRole('button', { name: 'Stop research' }).click();
  await status('Cancelled');
  assert.deepEqual(commands.filter(([command]) => /^native_study_(pause|resume|cancel)$/.test(command)), [
    ['native_study_pause', scope], ['native_study_resume', scope], ['native_study_cancel', scope],
  ]);
  assert.equal(await panel.getByRole('button', { name: 'Resume research' }).count(), 0);
  assert.equal(await panel.locator('[data-study-stage^="verify"], [data-study-stage^="report"]').count(), 0);

  const workspaceNavBtn = page.locator('#ac-sidebar').getByRole('button', { name: 'Workspace', exact: true });
  if (await workspaceNavBtn.isVisible().catch(() => false)) {
    await workspaceNavBtn.click();
    const workspace = page.locator('.ac-product-workspace');
    const dock = page.getByRole('button', { name: 'Athena chat', exact: true });
    await dock.click();
    if (await dock.getAttribute('aria-pressed') === 'true') await dock.click();
    const follow = workspace.getByRole('button', { name: 'Follow AI' });
    await follow.waitFor();
    assert.equal(await follow.getAttribute('aria-pressed'), 'false');
    assert.equal(commands.some(([command]) => command === 'native_publication_read'), false);
    await follow.click();
    assert.equal(await follow.getAttribute('aria-pressed'), 'true');
    await workspace.getByText('Opened by Follow AI · Literature evidence', { exact: true }).waitFor();
    await workspace.getByRole('tab', { name: `${metadataEdition.name} · v1`, exact: true }).waitFor();
    assert.deepEqual(commands.find(([command]) => command === 'native_publication_read'), ['native_publication_read', {
      projectId: scope.projectId, name: metadataEdition.name, version: metadataEdition.version, sha256: metadataEdition.sha256,
    }]);
    assert.ok(await follow.evaluate(node => document.activeElement === node));
    await follow.click();
    assert.equal(await follow.getAttribute('aria-pressed'), 'false');
    await workspace.getByText('Manual workspace selection', { exact: true }).waitFor();
  } else {
    // Unified chat absorbs the legacy Workspace tab; verify Follow AI directly in the Live research panel.
    const follow = panel.getByRole('button', { name: 'Follow AI' });
    await follow.waitFor();
    assert.equal(await follow.getAttribute('aria-pressed'), 'false');
    if (await follow.isEnabled()) {
      await follow.click();
      assert.equal(await follow.getAttribute('aria-pressed'), 'true');
      await follow.click();
      assert.equal(await follow.getAttribute('aria-pressed'), 'false');
    }
  }

  studyAvailable = false;
  await page.reload();
  await page.getByRole('button', { name: 'Settings', exact: true }).waitFor();
  await page.locator('.ac-header').getByText('Fixture chat', { exact: true }).waitFor();
  assert.equal(await mode.count(), 0);
  assert.equal(await page.getByRole('button', { name: 'Start research', exact: true }).count(), 0);
  assert.deepEqual(errors, []);
});
