// Opens the packaged Tauri entry with a controlled invoke/listen boundary.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { chromium } from 'playwright';

const frontend = new URL('../../../src-tauri/frontend/', import.meta.url);
const { app } = JSON.parse(await readFile(new URL('../tauri.conf.json', frontend), 'utf8'));
const assets = new Map(await Promise.all([
  ['native.html', 'text/html'], ['native-assets/plugin-surface-guest.js', 'text/javascript'], ['native-assets/workspace.js', 'text/javascript'], ['native-assets/workspace.css', 'text/css'],
  ...['pdf-viewer.mjs','pdfjs/pdf.min.mjs','pdfjs/pdf.worker.min.mjs'].map(name=>['native-assets/'+name,'text/javascript'])
].map(async ([name, type]) => ['/' + name, { type, bytes: await readFile(new URL(name, frontend)) }])));
const server = createServer((req,res)=>{
  const asset=assets.get(new URL(req.url,'http://localhost').pathname);
  if (!asset) {res.writeHead(404).end();return;}
  res.writeHead(200,{'Content-Type':asset.type,'Content-Security-Policy':app.security.csp});
  res.end(asset.bytes);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const entry = 'http://127.0.0.1:' + server.address().port + '/native.html';
const evidence = process.env.ATHENA_NATIVE_BROWSER_EVIDENCE;
const captures = [];
const browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM ? { executablePath: process.env.ATHENA_TEST_CHROMIUM } : {});
const researchEvidence = new URL('../../../docs/native-engine/evidence/synthetic-emg/',import.meta.url);
const replayEvidence = new URL('../../../docs/integration/evidence/',import.meta.url);
const accepted = JSON.parse(await readFile(new URL('acceptance.json',researchEvidence),'utf8'));
const archivedEditions = new Map();
async function loadEdition(pin, url) {
  const bytes = await readFile(url);
  assert.equal(createHash('sha256').update(bytes).digest('hex'),pin.sha256,pin.name);
  assert.equal(bytes.length,pin.size);
  archivedEditions.set(pin.name,{receipt:pin,bytes,text:pin.media_type==='application/pdf'?null:bytes.toString('utf8')});
  return bytes;
}
const publishedPaper = JSON.parse(await loadEdition(accepted.writing.receipt,new URL('native-manuscript-receipt.json',replayEvidence)));
await loadEdition(publishedPaper.latest_draft,new URL('model-draft.txt',researchEvidence));
await loadEdition(accepted.analysis_receipts.metrics,new URL('experimental_results/emg-metrics.json',researchEvidence));
await loadEdition(accepted.results_publication.compiled_pdf,new URL('native-published-manuscript.pdf',replayEvidence));

const archivedResearch = JSON.parse(await readFile(new URL('native-emg-research.json',replayEvidence),'utf8'));
for (const {receipt,text} of archivedResearch.editions) {
  assert.equal(createHash('sha256').update(text).digest('hex'),receipt.sha256);
  assert.equal(Buffer.byteLength(text),receipt.size);
  archivedEditions.set(receipt.name,{receipt,text});
}

async function capture(page, name, target = null) {
  if (target) await target.waitFor({state:'visible'});
  if (!evidence) return;
  await mkdir(evidence, { recursive: true });
  const originalViewport = page.viewportSize();
  const originalTheme = await page.locator('#athena-codex').getAttribute('data-theme');
  try {
    for (const [width,height] of [[1366,768],[1440,900],[1920,1080],[760,900]]) {
      await page.setViewportSize({width,height});
      for (const theme of ['light','dark']) {
        await page.emulateMedia({colorScheme:theme,reducedMotion:'reduce'});
        await page.waitForFunction(value=>document.querySelector('#athena-codex').dataset.theme===value,theme);
        if (target) await target.scrollIntoViewIfNeeded();
        await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
        assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth <= window.innerWidth+1),name+' overflows at '+width);
        const file = [theme,width+'x'+height,name].join('-')+'.png';
        const bytes = await page.screenshot({path:join(evidence,file),animations:'disabled'});
        captures.push({file,screen:name,theme,width,height,sha256:createHash('sha256').update(bytes).digest('hex')});
      }
    }
  } finally {
    await page.setViewportSize(originalViewport);
    await page.emulateMedia({colorScheme:originalTheme,reducedMotion:'reduce'});
  }
}
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(6500);
  const failures = [];
  const commands = [];
  const projects = [];
  const sessions = [];
  const botProfiles = [];
  const publications = [];
  const reminders = [];
  const notebooks = new Map();
  const measurements = [], measurementReceipts = [];
  let rejectMeasurementPin = false;
  const extensionStates = new Map();
  function extensionState(projectId) {
    if (!extensionStates.has(projectId)) extensionStates.set(projectId, {
      schemaVersion: 1, projectId, revision: 0, skillUses: [], plugins: [{
        id: 'athena-research-skills', name: 'Athena research skills', version: '0.1.0', revision: 'builtin',
        description: 'Research procedures', enabled: true, builtin: true, servers: [], skills: [{
          id: 'athena-data-quality', name: '데이터 품질 검사', version: '0.1.0', roles: ['parent', 'child'],
          description: 'Review the evidence', requiredCapabilities: ['read'], pluginId: 'athena-research-skills',
          enabled: true, configuredEnabled: true, automaticEligible: true,
        }],
      }],
    });
    return extensionStates.get(projectId);
  }
  const extensionView = projectId => {
    const state = extensionState(projectId);
    return { ...state, skills: state.plugins.flatMap(item => item.skills.map(skill => ({ ...skill, enabled: item.enabled && skill.configuredEnabled }))) };
  };
  const journals = new Map();
  const archives = new Map();
  let selectedProjectId = null, selectedSessionId = null, active = null, runCount = 0, denyCancelOnce = false;
  let eventCallbackCount = 0, rejectBoardPin = false;
  let consentToBrowser = false;
  let citationRequests = 0, startCitation;
  const nextCitation = () => new Promise(resolve => { startCitation = resolve; });
  let startSearch;
  const nextSearch = () => new Promise(resolve => { startSearch = resolve; });
  const paperTitle = 'Measurement <method> & reproducibility';
  const caps = { projects: true, sessions: true, modelSelection: true, streaming: true, replay: true, cancellation: true, descriptiveStats: true,
    bot_registry: true, bot_direct: true, mention_routing: true, publications: true, reminderManagement: true, extensions: true, team_mode: true,
    paperDiscovery: true, researchBoard: true, system_web_links: true, citationVerification: true, measurementScheduling: true };
  const publishEdition = (project, name, version, text, meta = {}) => {
    const receipt = { project, name, version, media_type: 'text/plain', session: null, run: null,
      sha256: createHash('sha256').update(text).digest('hex'), size: Buffer.byteLength(text), ...meta };
    publications.push({ text, receipt });
    return receipt;
  };
  const snapshot = () => ({
    engineKind: 'native', capabilities: caps, projects, sessions: sessions.filter(item => item.projectId === selectedProjectId),
    selectedProjectId, selectedSessionId
  });
  function sessionFor(projectId, sessionId) {
    const session = sessions.find(item => item.id === sessionId && item.projectId === projectId);
    assert.ok(session, 'Source invoked an out-of-scope operation');
    return session;
  }
  const publish = (projectId, event) => page.evaluate(({ projectId, event }) => window.testNativeEvent({ projectId, event }), { projectId, event });
  const append = (kind, payload, scope = active) => {
    const events = journals.get(scope.sessionId);
    const event = { version: 1, run_id: scope.runId, task_id: scope.taskId ?? scope.runId, bot_id: scope.botId ?? 'chief', session_id: scope.sessionId, seq: events.length + 1, kind, payload };
    events.push(event);
    return event;
  };
  const emit = (kind, payload, scope = active) => {
    if (kind === 'skill.loaded') extensionState(scope.projectId).skillUses.push(payload);
    return publish(scope.projectId, append(kind, payload, scope));
  };
  await page.exposeFunction('testNativeListen', (event, options) => {
    assert.equal(event, 'athena-native-event');
    assert.deepEqual(options, { target: { kind: 'WebviewWindow', label: 'native' } });
    eventCallbackCount++;
  });
  await page.exposeFunction('testNativeCommand', async (command, args) => {
    commands.push([command, args]);
    switch (command) {
      case 'native_knowledge_read':
      case 'native_knowledge_write': {
        assert.equal(args.projectId,selectedProjectId); assert.equal(args.sessionId,selectedSessionId);
        const key = JSON.stringify([args.projectId,args.botId]);
        if (!notebooks.has(key)) notebooks.set(key,{projectId:args.projectId,botId:args.botId,memory:'',notes:[]});
        const notebook = notebooks.get(key);
        const op = args.change;
        if (op?.kind === 'memory') {assert.equal(op.expected,notebook.memory);notebook.memory=op.body;}
        if (op?.kind === 'add') notebook.notes.push({id:7,requestId:op.requestId,title:op.title,body:op.body,source:op.source,pinned:false,
          revision:1,createdAt:1796027800,sessionId:args.sessionId,sessionName:sessionFor(args.projectId,args.sessionId).name});
        if (op?.kind === 'pin') {
          const note = notebook.notes.find(item=>item.id===op.id);assert.equal(op.revision,note.revision);
          note.revision++;note.pinned=op.pinned;
        }
        return notebook;
      }
      case 'native_bootstrap': return snapshot();
      case 'native_list_models': return ['Athena Stats', 'Athena Text'];
      case 'native_create_project': {
        const item = { id: 'project-' + (projects.length + 1), name: args.name, model: null, modelTools: false };
        projects.push(item);
        selectedProjectId = item.id;
        selectedSessionId = null;
        return snapshot();
      }
      case 'native_select_project':
        assert.ok(projects.some(item => item.id === args.projectId));
        selectedProjectId = args.projectId;
        selectedSessionId = sessions.filter(item => item.projectId === selectedProjectId).at(-1)?.id ?? null;
        return snapshot();
      case 'native_create_session': {
        assert.equal(args.projectId, selectedProjectId);
        const item = { id: 'session-' + (sessions.length + 1), projectId: args.projectId, name: args.name };
        sessions.push(item);
        journals.set(item.id, []);
        selectedSessionId = item.id;
        return snapshot();
      }
      case 'native_rename_session':
        sessionFor(args.projectId, args.sessionId).name = args.name;
        return snapshot();
      case 'native_select_session':
        assert.equal(args.projectId, selectedProjectId);
        sessionFor(args.projectId, args.sessionId);
        selectedSessionId = args.sessionId;
        return snapshot();
      case 'native_select_model': {
        assert.equal(args.projectId, selectedProjectId);
        const project = projects.find(item => item.id === args.projectId);
        project.model = args.model;
        project.modelTools = args.model === 'Athena Stats';
        return snapshot();
      }
      case 'native_replay': {
        sessionFor(args.projectId, args.sessionId);
        const saved = archives.get(args.sessionId);
        if (saved) {
          const highWater = saved.entries.length;
          assert.ok(args.after <= highWater);
          if (args.through !== undefined) assert.equal(args.through, highWater);
          return { events: [], highWater, archive: { ...saved, highWater,
            entries: saved.entries.slice(args.after, args.after + 128) } };
        }
        const events = journals.get(args.sessionId);
        const highWater = args.through ?? events.length;
        assert.ok(args.after <= highWater && highWater <= events.length);
        return { highWater, events: events.slice(args.after, Math.min(highWater, args.after + 128)) };
      }
      case 'native_publication_list': {
        assert.equal(args.projectId, selectedProjectId);
        const entries = publications.map(item => item.receipt).filter(item => item.project === args.projectId)
          .sort((a, b) => a.name.localeCompare(b.name) || a.version - b.version);
        const start = args.after ? entries.findIndex(item => item.name === args.after.name && item.version === args.after.version) + 1 : 0;
        const size = selectedProjectId === accepted.dataset.project ? 32 : 1;
        const editions = entries.slice(start, start + size);
        const nextAfter = start + size < entries.length ? { name: editions.at(-1).name, version: editions.at(-1).version } : null;
        return { editions, nextAfter };
      }
      case 'native_publication_pdf': {
        const item = archivedEditions.get(args.name);
        assert.deepEqual(args,{projectId:selectedProjectId,name:item.receipt.name,version:item.receipt.version,sha256:item.receipt.sha256});
        assert.equal(item.receipt.project,selectedProjectId);
        return [...item.bytes];
      }
      case 'native_publication_read':
      case 'native_publication_save': {
        assert.equal(args.projectId, selectedProjectId);
        const edition = publications.find(({ receipt }) => receipt.project === args.projectId && receipt.name === args.name && receipt.version === args.version);
        assert.ok(edition && edition.receipt.sha256 === args.sha256);
        if (command === 'native_publication_save') return true;
        return { receipt: edition.receipt, text: edition.text, truncated: false };
      }
      case 'native_paper_search': {
        assert.equal(args.projectId, selectedProjectId);
        assert.equal(args.source, 'pubmed');
        if (args.query === 'unavailable service') throw new Error('Literature service was unreachable.');
        assert.equal(args.query, 'signal reproducibility');
        await new Promise(resolve => startSearch(resolve));
        const papers = [{ id: 'reported-id', title: paperTitle, year: 2024, doi: '10.1234/fixture' }];
        const name = 'discovery-pubmed.json';
        const version = publications.filter(({ receipt }) => receipt.project === args.projectId && receipt.name === name).length + 1;
        const receipt = publishEdition(args.projectId, name, version, JSON.stringify({ provider: args.source, query: args.query, papers }),
          { media_type: 'application/json' });
        return { receipt, papers };
      }
      case 'native_research_board': {
        if (args.projectId === accepted.dataset.project) {
          assert.deepEqual(args,{projectId:selectedProjectId,version:archivedResearch.board.plan.version,sha256:archivedResearch.board.plan.sha256});
          return archivedResearch.board;
        }
        assert.equal(args.projectId, selectedProjectId);
        const edition = publications.find(({ receipt }) => receipt.project === args.projectId && receipt.name === 'experiment-plan.json' && receipt.version === args.version);
        assert.ok(edition && edition.receipt.sha256 === args.sha256);
        const plan = rejectBoardPin ? { ...edition.receipt, sha256: '0'.repeat(64) } : edition.receipt;
        return { plan, goal: 'Does the control mean match the registered target?', units: 'V', expected_mean: 5, tolerance: 0.1,
          tasks: [{ session: 'worker-session', task: 'worker-task', depends_on: null,
            attempt: { bot_id: 'measure', bot_revision: 1, project: args.projectId, role: 'worker', run_id: 'worker-run',
              session: 'worker-session', state: 'run.completed', task_id: 'worker-task' } },
          { session: 'review-session', task: 'review-task', depends_on: 'worker-task', attempt: null }],
          books: [{ level: 'observation', note: 'Operator recorded a measurement.', evidence: { worker: { result: { mean: 5.2 } } } }] };
      }
      case 'native_browser_references':
      case 'native_browser_open': {
        assert.equal(args.projectId, selectedProjectId);
        if (args.target?.kind === 'typed') throw new Error('Enter a public DOI or scholarly address without credentials.');
        const pin = args.target || args;
        const edition = publications.find(({ receipt }) => receipt.project === args.projectId && receipt.name === pin.name && receipt.version === pin.version);
        assert.ok(edition && edition.receipt.sha256 === pin.sha256);
        if (command === 'native_browser_open') { assert.equal(pin.index, 0); return consentToBrowser; }
        return JSON.parse(edition.text).papers.map((paper, index) => ({ ...paper, index, authors: ['A. Researcher'], address: 'https://doi.org/' + paper.doi }));
      }
      case 'native_verify_citation': {
        assert.equal(args.projectId, selectedProjectId);
        const edition = publications.find(({ receipt }) => receipt.project === args.projectId && receipt.name === args.name && receipt.version === args.version);
        assert.ok(edition && edition.receipt.sha256 === args.sha256);
        assert.equal(args.doi, JSON.parse(edition.text).papers[0].doi);
        const version = ++citationRequests;
        if (version === 1) throw new Error('Crossref is temporarily unavailable.');
        await new Promise(resolve => startCitation(resolve));
        const status = 'metadata_difference';
        const report = { schema_version: 1, source: edition.receipt, authority: 'Crossref', doi: args.doi,
          comparison: { status, fields: { title: true, year: false, ordered_author_names: null }, claim_support_assessed: false } };
        const receipt = publishEdition(args.projectId, 'citation-verification.json', version, JSON.stringify(report), { media_type: 'application/json' });
        return { receipt, status };
      }
      case 'native_extension_snapshot':
        assert.equal(args.projectId, selectedProjectId);
        return extensionView(args.projectId);
      case 'native_extension_change': {
        assert.equal(args.projectId, selectedProjectId);
        const state = extensionState(args.projectId), change = args.change;
        assert.equal(args.expectedRevision, state.revision++);
        if (change.action === 'install') {
          const item = change.manifest;
          state.plugins.push({ ...item, enabled: false, builtin: false, servers: [],
            skills: item.skills.map(skill => ({ ...skill, id: item.id + '/' + skill.id, pluginId: item.id, configuredEnabled: true })) });
        } else if (change.action === 'pluginEnabled') {
          state.plugins.find(item => item.id === change.pluginId).enabled = change.enabled;
        } else if (change.action === 'skillEnabled') {
          state.plugins.flatMap(item => item.skills).find(item => item.id === change.skillId).configuredEnabled = change.enabled;
        } else if (change.action === 'remove') {
          state.plugins = state.plugins.filter(item => item.id !== change.pluginId);
        } else assert.fail('Unexpected extension mutation');
        return extensionView(args.projectId);
      }
      case 'native_reminder_schedules':
        assert.equal(args.projectId, selectedProjectId);
        return reminders.filter(item => item.projectId === args.projectId);
      case 'native_reminder_create': {
        assert.equal(args.projectId, selectedProjectId);
        const item = { id: 'reminder-' + (reminders.length + 1), ...args, nextDueAt: 1796027800, enabled: true };
        reminders.push(item);
        return item;
      }
      case 'native_reminder_stop': {
        assert.equal(args.projectId, selectedProjectId);
        const item = reminders.find(item => item.id === args.scheduleId && item.projectId === args.projectId && item.enabled);
        if (!item) return false;
        item.enabled = false;
        return true;
      }
      case 'native_measurement_snapshot':
      case 'native_measurement_create':
      case 'native_measurement_stop': {
        assert.equal(args.projectId, selectedProjectId);
        const edition = publications.find(({ receipt }) => receipt.project === args.projectId && receipt.name === 'experiment-plan.json' && receipt.version === args.version);
        assert.ok(edition && edition.receipt.sha256 === args.sha256);
        const scope = { projectId: args.projectId, planVersion: args.version, planSha256: args.sha256 };
        const scoped = record => Object.entries(scope).every(([key, value]) => record[key] === value);
        if (command === 'native_measurement_snapshot') {
          const plan = rejectMeasurementPin ? { ...edition.receipt, sha256: '0'.repeat(64) } : edition.receipt;
          return { plan, values: [2, 5, 8], units: 'V', goal: 'Measure the stored samples', synthetic: true,
            schedules: measurements.filter(scoped), receipts: measurementReceipts.filter(scoped), nextScheduleAfter: null, nextReceiptAfter: null };
        }
        if (command === 'native_measurement_create') {
          assert.equal(args.intervalSeconds, 15);
          const item = { id: 'measurement-' + (measurements.length + 1), ...scope, nextDueAt: 1796027800, intervalSeconds: args.intervalSeconds, enabled: true };
          measurements.push(item);
          return item;
        }
        const item = measurements.find(record => scoped(record) && record.id === args.scheduleId);
        assert.ok(item && item.enabled);
        item.enabled = false;
        return true;
      }
      case 'native_bot_list':
        return botProfiles.filter(bot => bot.project === args.projectId);
      case 'native_bot_create': {
        assert.equal(args.projectId, selectedProjectId);
        const bot = { id: 'native-bot-' + (botProfiles.length + 1), project: args.projectId,
          revision: 1, ...args.draft, modelTools: args.draft.model === 'Athena Stats' };
        botProfiles.push(bot);
        return bot;
      }
      case 'native_bot_configure': {
        const bot = botProfiles.find(bot => bot.id === args.botId && bot.project === args.projectId);
        assert.equal(bot.revision, args.revision);
        const model = args.draft.model ?? bot.model;
        Object.assign(bot, args.draft, { model, modelTools: model === 'Athena Stats', revision: bot.revision + 1 });
        return bot;
      }
      case 'native_bot_open_session': {
        const bot = botProfiles.find(item => item.project === args.projectId && item.id === args.botId);
        assert.equal(bot?.revision, args.revision);
        let session = sessions.find(item => item.projectId === args.projectId && item.botId === bot.id);
        if (!session) {
          session = { id: 'direct-' + bot.id, name: 'Chat with ' + bot.name, projectId: args.projectId, botId: bot.id };
          sessions.push(session);
          journals.set(session.id, []);
        }
        selectedSessionId = session.id;
        return snapshot();
      }
      case 'native_conversation_send': {
        sessionFor(args.projectId, args.sessionId);
        const lead = args.scope.lead;
        const bot = botProfiles.find(item => item.project === args.projectId && item.id === lead?.botId);
        if (lead) assert.equal(bot?.revision, lead.revision);
        assert.ok(args.scope.members.every(member => member.botId !== lead?.botId));
        active = { ...args, runId: 'scoped-run-' + ++runCount, botId: bot?.id || 'chief', taskId: 'scoped-task-' + runCount };
        await emit('run.started', { message: { role: 'user', content: args.prompt } });
        await emit('model.requested', { round: 1, provider: 'ollama', model: bot?.model || 'Athena Stats' });
        return { runId: active.runId };
      }
      case 'native_send':
      case 'native_bot_send':
      case 'native_team_send': {
        sessionFor(args.projectId, args.sessionId);
        assert.equal(args.projectId, selectedProjectId);
        assert.equal(args.sessionId, selectedSessionId);
        if (args.prompt === 'Retain this unsent draft') throw new Error('Controlled admission failure');
        active = { ...args, runId: 'run-' + ++runCount };
        const project = projects.find(item => item.id === selectedProjectId);
        const bot = command === 'native_bot_send' ? botProfiles.find(item => item.id === args.botId && item.project === selectedProjectId) : null;
        const team = command === 'native_team_send';
        if (command === 'native_bot_send') {
          assert.ok(bot?.enabled && bot.model && bot.revision === args.revision);
          active.taskId = 'bot-task-' + runCount;
        }
        if (team) {
          assert.equal(project.modelTools, true);
          assert.ok(args.members.length >= 1 && args.members.length <= 4);
          assert.equal(new Set(args.members.map(member => member.botId)).size, args.members.length);
          assert.ok(args.members.every(pin => botProfiles.some(member => member.project === args.projectId && member.id === pin.botId &&
            member.revision === pin.revision && member.enabled && (!member.model || member.model === project.model))));
        }
        await emit('run.started', { message: { role: 'user', content: args.prompt } });
        await emit('model.requested', { round: 1, provider: 'ollama', model: bot?.model || project.model, context_policy: team ? 'team-v1' : 'conversation-v1' });
        return { runId: active.runId };
      }
      case 'native_cancel':
        assert.deepEqual(args, { projectId: active.projectId, sessionId: active.sessionId, runId: active.runId });
        if (denyCancelOnce) { denyCancelOnce = false; return false; }
        await emit('run.cancelled', { code: 'cancelled' });
        return true;
      default: throw new Error('Unexpected command ' + command);
    }
  });
  await page.addInitScript(() => {
    Object.defineProperty(window, '__TAURI__', { value: {
      core: { invoke: window.testNativeCommand },
      event: {
        async listen(name, callback, options) {
          await window.testNativeListen(name, options);
          window.testNativeEvent = payload => callback({ payload });
          return () => { delete window.testNativeEvent; };
        }
      }
    } });
  });
  page.on('pageerror', error => failures.push(error.message));
  page.on('console', message => { if (message.type() === 'error' && /Content Security Policy/.test(message.text())) failures.push(message.text()); });
  page.on('request', request => { if (!request.url().startsWith(new URL(entry).origin + '/')) failures.push('External request: ' + request.url()); });
  const prompt = page.getByRole('textbox', { name: 'Research question or task' });
  const send = page.getByRole('button', { name: 'Send message' });
  const cancel = page.getByRole('button', { name: 'Stop response' });
  const inspector = page.getByRole('navigation', { name: 'Research inspector tabs' });
  const transcript = page.locator('#ac-pi-transcript');
  const status = page.locator('#ac-pi-session-status');
  const openInspector = () => page.getByRole('button', { name: 'Open side view' }).click();
  const waitFor = async (check, expected) => { await page.waitForFunction(check, expected, { timeout: 6500 }); };
  const runStatus = value => waitFor(value => document.querySelector('#athena-codex').dataset.runStatus === value, value);
  const waitText = (locator, text) => locator.getByText(text, { exact: false }).first().waitFor({ state: 'visible', timeout: 6500 });
  const create = async (kind, name) => {
    await page.getByRole('button', { name: kind === 'Project' ? 'Add project' : 'New chat' }).click();
    if (kind === 'Conversation') {
      await page.getByRole('button', {name:'Rename conversation', exact:true}).click();
      await page.getByRole('textbox', {name:'Conversation name'}).fill(name);
      await page.getByRole('button', {name:'Save', exact:true}).click();
      await page.getByRole('dialog').waitFor({state:'hidden'});
      return;
    }
    await page.getByRole('textbox', { name: kind + ' name' }).fill(name);
    await page.getByRole('button', { name: 'Create', exact: true }).click();
    await page.getByRole('dialog').waitFor({ state: 'hidden' });
  };
  const doSend = async value => { await prompt.fill(value); await send.click(); };

  await page.goto(entry);
  await page.getByRole('button', { name:'Research projects', exact:true }).click();
  await waitText(page.locator('#ac-live-projects'), 'No projects yet.');
  assert.equal(await page.locator('#ac-example-projects').count(), 0);
  assert.equal(await page.getByRole('button', { name: 'Mention a research bot' }).isVisible(), false);
  const paperSearch = page.getByRole('button', { name: 'Literature', exact: true });
  assert.equal(await paperSearch.isVisible(), false);
  await create('Project', 'Signal lab');
  await openInspector();
  await inspector.getByRole('button', {name:'Team', exact:true}).click();
  await page.getByRole('button', { name: 'Create or configure research bot' }).waitFor({ state: 'visible' });
  await inspector.getByRole('button', {name:'Tools', exact:true}).click();
  await page.getByRole('button', { name: 'Reminders', exact: true }).click();
  const remindersDialog = page.getByRole('dialog', { name: 'Project reminders' });
  await waitText(remindersDialog, 'No reminders scheduled.');
  await remindersDialog.getByLabel('Reminder message').fill('Recheck calibration');
  await remindersDialog.getByLabel('Repeat every (minutes)').fill('15');
  await remindersDialog.getByRole('button', { name: 'Schedule reminder' }).click();
  await waitText(remindersDialog, 'Every 15 min');
  await capture(page, 'reminders');
  assert.equal(reminders[0].intervalSeconds, 900);
  await remindersDialog.getByRole('button', { name: 'Stop Recheck calibration' }).click();
  await waitText(remindersDialog, 'Stopped');
  assert.equal(reminders[0].enabled, false);
  await remindersDialog.getByRole('button', { name: 'Close', exact: true }).last().click();
  await page.getByRole('button', {name:'Close side view', exact:true}).click();
  await create('Conversation', 'Baseline');
  const model = page.getByRole('button', {name:'Select model', exact:true});
  await model.click();
  await page.waitForFunction(() => document.querySelector('#native-model-trigger').getAttribute('aria-expanded') === 'true');
  await page.getByRole('searchbox', {name:'Search models'}).fill('Stats');
  assert.equal(await page.getByRole('button', {name:'Athena Text', exact:true}).count(), 0);
  await page.getByRole('button', {name:'Athena Stats', exact:true}).click();
  await waitFor(() => document.querySelector('#ac-native-model').value === 'Athena Stats');

  await openInspector();
  assert.equal(await page.getByRole('navigation', { name: 'Research workspace views' }).count(), 0);
  assert.deepEqual(await inspector.getByRole('button').allTextContents(), ['Team','Flow','Results','Tools']);
  await inspector.getByRole('button', { name: 'Tools', exact: true }).click();
  assert.match(await page.locator('#ac-inspector-tools-slot').textContent(), /Descriptive statisticsReady/);
  const toolNavigation = page.locator('#ac-inspector-tools-slot [data-art-tool-nav]:not([disabled])');
  assert.deepEqual(await toolNavigation.evaluateAll(items => items.map(item => item.dataset.artToolNav)), ['surface:browser','literature','extensions']);
  await toolNavigation.filter({ hasText: 'Browser' }).click();
  await page.getByRole('textbox', { name: 'DOI or public reference URL' }).waitFor();
  await page.getByRole('button', { name: 'Back to inspector' }).click();
  assert.equal(await page.locator('#ac-mode-select option[value="team"]').isDisabled(), false);
  assert.deepEqual(await page.locator('#ac-mode-select option').allTextContents(), ['This bot only', 'Allow team delegation']);
  assert.equal(await page.locator('#ac-mode-select').inputValue(), 'single');
  await inspector.getByRole('button', { name: 'Tools', exact: true }).click();
  await page.locator('[data-art-tool-nav="extensions"]').click();
  const extensions = page.locator('.ac-native-extensions');
  await extensions.getByRole('heading', { name: '데이터 품질 검사' }).waitFor();
  const builtinSkill = extensions.locator('[data-aex-skill="athena-data-quality"]');
  await builtinSkill.getByRole('button', { name: 'Add to request' }).click();
  assert.equal(await prompt.inputValue(), '$athena-data-quality ');
  await builtinSkill.getByLabel('Use').uncheck();
  await waitFor(() => document.querySelector('[data-aex-skill="athena-data-quality"] [data-aex-action="use-skill"]').disabled);
  await builtinSkill.getByLabel('Use').check();
  await waitFor(() => !document.querySelector('[data-aex-skill="athena-data-quality"] [data-aex-action="use-skill"]').disabled);
  assert.equal(await extensions.getByRole('button', { name: 'Install GitHub plugin' }).isVisible(), false);
  await extensions.getByText('Import or update a plugin', { exact: true }).click();
  await extensions.getByLabel('Package JSON').fill(JSON.stringify({ schemaVersion: 1, id: 'lab', name: 'Lab methods', version: '1.0.0',
    description: 'Lab methods', skills: [{ id: 'check', name: 'Check a sample', description: 'Worker checks a sample', body: 'fixture',
      version: '1.0.0', roles: ['child'], requiredCapabilities: [] }] }));
  await extensions.getByRole('button', { name: 'Import package', exact: true }).click();
  const lab = extensions.locator('[data-aex-plugin="lab"]');
  await waitText(lab, 'Installed · Disabled');
  await lab.getByRole('button', { name: 'Enable', exact: true }).click();
  await waitText(lab, 'Enabled');
  assert.equal(await extensions.locator('[data-aex-skill="lab/check"]').getByRole('button', { name: 'Add to request' }).isDisabled(), true);
  await lab.getByRole('button', { name: 'Remove', exact: true }).click();
  await lab.waitFor({ state: 'detached' });
  await inspector.getByRole('button', { name: 'Team', exact: true }).click();
  await waitText(page.locator('#ac-sidebar-team'), 'Chief');
  assert.equal(await page.locator('#ac-inspector-team-slot [data-art-bot="data-analyst"]').count(), 0);

  await doSend('Retain this unsent draft');
  await waitText(page.locator('#ac-pi-statuses'), 'Controlled admission failure');
  assert.equal(await prompt.inputValue(), 'Retain this unsent draft');
  await doSend('Calculate the example statistics $athena-data-quality');
  await runStatus('running');
  await waitFor(() => document.querySelector('#ac-prompt-input').value === '');
  await emit('skill.loaded', { id: 'test-skill-use', projectId: active.projectId, sessionId: active.sessionId,
    runId: active.runId, taskId: active.taskId ?? active.runId, skillId: 'athena-data-quality',
    skillVersion: '0.1.0', status: 'limited', missingCapabilities: ['read'], loadedAt: 1796027800000,
  });
  await prompt.focus();
  await emit('model.text_delta', { round: 1, text: 'Public <ThI' });
  await waitText(transcript, 'Public');
  assert.equal(await prompt.evaluate(node => node === document.activeElement), true, 'streaming does not steal composer focus');
  append('model.text_delta', { round: 1, text: 'nK style=">">hidden clue' });
  await emit('model.text_delta', { round: 1, text: '</think >**interim**.' });
  await waitText(transcript, 'interim');
  assert.doesNotMatch(await transcript.textContent(), /hidden clue|<ThI/);

  await emit('tool.started', { round: 1, id: 'call-a', name: 'descriptive_stats' });
  append('tool.completed', { round: 1, id: 'call-a', name: 'descriptive_stats', result: { count: 3, min: 10, max: 14, mean: 12 } });
  await emit('model.turn_completed', { round: 1, tool_calls: 1, usage: { input_tokens: 40, output_tokens: 10 } });
  await inspector.getByRole('button', { name: 'Flow', exact: true }).click();
  await waitText(page.locator('#ac-workbench-slot'), 'Descriptive statistics · Completed');
  await page.getByRole('button', { name: 'Descriptive statistics · Completed' }).click();
  await waitText(transcript, 'Count 3 · Minimum 10 · Maximum 14 · Mean 12');
  await capture(page, 'native-tool-result');

  append('model.requested', { round: 2, provider: 'ollama', model: 'Athena Stats' });
  append('model.text_delta', { round: 2, text: 'Final' });
  for (let i = 0; i < 130; i++) append('model.text_delta', { round: 2, text: ' ' });
  await emit('model.text_delta', { round: 2, text: 'answer. [External](https://example.invalid/) ![Remote image](https://example.invalid/image.png)' });
  await waitText(transcript, 'answer.');
  assert.equal(await transcript.locator('a, img').count(), 0);
  const terminal = append('run.completed', { round: 2, tool_calls: 0, usage: { input_tokens: 80, output_tokens: 22 } });
  await runStatus('succeeded');
  await publish(active.projectId, terminal);
  await waitText(page.locator('#ac-workbench-slot'), 'Input tokens 120 · Output tokens 32');
  assert.ok(commands.some(([name, args]) => name === 'native_replay' && args.through !== undefined));
  assert.equal(await transcript.locator('[data-role="user"]').count(), 1);
  await inspector.getByRole('button', { name: 'Tools', exact: true }).click();
  await page.locator('[data-art-tool-nav="extensions"]').click();
  await waitText(extensions, 'Limited capabilities');
  await inspector.getByRole('button', { name: 'Results', exact: true }).click();
  const results = page.locator('#ac-workbench-slot');
  await waitText(results, 'No published artifacts in this project.');
  publishEdition(selectedProjectId, 'measurement.txt', 1, 'Saved measurement 5.0');
  publishEdition(selectedProjectId, 'measurement.txt', 2, 'Saved measurement 8.0');
  publishEdition('foreign-project', 'foreign.txt', 1, 'Foreign edition');
  await results.getByRole('button', { name: 'Refresh', exact: true }).click();
  await results.getByRole('button', { name: 'Read measurement.txt · v1' }).click();
  await waitText(results, 'Saved measurement 5.0');
  await waitText(results, 'Verified SHA-256');
  await results.getByRole('button', { name: 'Next page' }).click();
  await results.getByRole('button', { name: 'Save measurement.txt · v2' }).click();
  await waitText(results, 'measurement.txt · v2 saved.');
  await results.getByRole('button', { name: 'Previous page' }).click();
  await results.getByRole('button', { name: 'Read measurement.txt · v1' }).waitFor({ state: 'visible' });
  assert.doesNotMatch(await results.textContent(), /foreign\.txt/);

  await create('Conversation', 'Follow-up');
  await doSend('Cancel this partial answer');
  await emit('model.text_delta', { round: 1, text: 'Partial answer remains visible.' });
  await emit('tool.started', { round: 1, id: 'call-a', name: 'descriptive_stats' });
  await waitText(transcript, 'Partial answer remains visible.');
  denyCancelOnce = true;
  await cancel.click();
  await waitText(page.locator('#ac-pi-statuses'), 'no active worker');
  await cancel.click();
  await runStatus('cancelled');
  assert.equal((await transcript.locator('[data-role="assistant"]').first().getAttribute('data-partial')), 'true');
  await inspector.getByRole('button', { name: 'Flow', exact: true }).click();
  await page.getByRole('button', { name: 'Descriptive statistics · Cancelled' }).click();
  await waitText(transcript, 'No completion receipt was recorded.');

  await prompt.fill('draft in follow-up');
  await page.getByRole('button', { name: 'Baseline', exact: true }).click();
  await waitText(transcript, 'Calculate the example statistics');
  assert.doesNotMatch(await transcript.textContent(), /Partial answer/);
  await page.getByRole('button', { name: 'Follow-up', exact: true }).click();
  await waitText(transcript, 'Partial answer remains visible.');
  assert.equal(await prompt.inputValue(), 'draft in follow-up');

  await create('Project', 'Control lab');
  await inspector.getByRole('button', {name:'Tools', exact:true}).click();
  await page.getByRole('button', { name: 'Reminders', exact: true }).click();
  await waitText(remindersDialog, 'No reminders scheduled.');
  await remindersDialog.getByRole('button', { name: 'Close', exact: true }).last().click();
  await create('Conversation', 'Controls');
  await model.click();
  await page.getByRole('button', {name:'Athena Text', exact:true}).click();
  await waitFor(() => document.querySelector('#ac-native-model').value === 'Athena Text');
  await inspector.getByRole('button', { name: 'Tools', exact: true }).click();
  assert.match(await page.locator('#ac-inspector-tools-slot').textContent(), /Descriptive statisticsUnavailable/);
  assert.doesNotMatch(await transcript.textContent(), /Partial answer|Final answer/);
  await publish('wrong-project', { version: 1, session_id: selectedSessionId, run_id: 'fake', task_id: 'fake', bot_id: 'chief', seq: 1, kind: 'run.started', payload: { message: 'Wrong scope' } });
  await page.getByRole('heading', {name:'What are we researching?', exact:true}).waitFor();
  assert.doesNotMatch(await transcript.textContent(), /Wrong scope/);
  const plan = publishEdition(selectedProjectId, 'experiment-plan.json', 1,
    JSON.stringify({ input: { goal: 'Does the control mean match the registered target?', units: 'V', expected_mean: 5, tolerance: 0.1, synthetic: true } }),
    { media_type: 'application/json' });
  const paperId = 'paper-8c97a6ce-557d-4fac-857a-22dca7c9f61e';
  publishEdition(selectedProjectId, paperId + '-receipt.json', 1, JSON.stringify({
    id: paperId, status: 'rejected', reason: 'reviewer_rejected', draft_claims_verified: false,
    frozen_inputs: { ...plan, name: paperId + '-inputs.json' }, evidence: { ...plan, name: paperId + '-evidence.json' },
    stages: [{ stage: 'outline', error: 'stage_incomplete' }]
  }), { media_type: 'application/json' });
  publishEdition(selectedProjectId, 'verification.json', 1, JSON.stringify({
    input: plan, reproduced: true, hypothesis_supported: false,
    worker: { result: { mean: 6 } }, reviewer: { run: 'verified-run', session: 'verified-session', result: { mean: 6 } }
  }), { media_type: 'application/json', run: 'verified-run', session: 'verified-session' });
  await inspector.getByRole('button', { name: 'Results', exact: true }).click();
  await results.getByRole('button', { name: 'Read experiment-plan.json · v1' }).click();
  await waitText(results, 'Registered experiment');
  await waitText(results, 'Expected mean · 5 V');
  const boardButton = results.getByRole('button', { name: 'Research Plan for experiment-plan.json · v1' });
  rejectBoardPin = true;
  await boardButton.click();
  await waitText(results.getByRole('alert'), 'invalid edition receipt');
  assert.equal(await results.getByRole('heading', { name: 'Research Plan' }).count(), 0);
  rejectBoardPin = false;
  await boardButton.click();
  const board = results.locator('.ac-native-edition-preview');
  await waitText(board, 'Research Plan');
  await waitText(board, 'Worker');
  await waitText(board, 'Completed');
  await waitText(board, 'No attempt recorded.');
  await waitText(board, 'Has a registered prerequisite.');
  await waitText(board, 'Observed mean · 5.2 V');
  await waitText(board, 'Operator recorded a measurement.');
  assert.deepEqual(commands.filter(([command]) => command === 'native_research_board').at(-1),
    ['native_research_board', { projectId: selectedProjectId, version: plan.version, sha256: plan.sha256 }]);
  await results.getByRole('button', { name: 'Next page' }).click();
  await results.getByRole('button', { name: 'Read ' + paperId + '-receipt.json · v1' }).click();
  await waitText(results, 'Manuscript Progress');
  await waitText(results, 'Status · Rejected');
  await waitText(results, 'Draft claims are unverified.');
  await results.getByRole('button', { name: 'Next page' }).click();
  await results.getByRole('button', { name: 'Read verification.json · v1' }).click();
  await waitText(results, 'Verification');
  await waitText(results, 'Hypothesis supported · No');

  await results.getByRole('button', { name: 'Refresh', exact: true }).click();
  await results.getByRole('button', { name: 'Research Plan for experiment-plan.json · v1' }).click();
  await results.locator('.ac-native-edition-preview').getByRole('button', { name: 'Measurement schedules', exact: true }).click();
  const measurementDialog = page.getByRole('dialog', { name: 'Measurement schedules' });
  const approveMeasurement = measurementDialog.getByRole('button', { name: 'Approve recurring measurement' });
  const measurementInterval = measurementDialog.getByLabel('Repeat every (seconds)');
  await waitText(measurementDialog, 'Units · V');
  await waitText(measurementDialog, 'Synthetic inputs · 2, 5, 8');
  await waitText(measurementDialog, 'while the app is open');
  assert.equal(await measurementInterval.inputValue(), '3600');
  await measurementInterval.fill('15');
  await approveMeasurement.dispatchEvent('click');
  assert.equal(measurements.length, 0);
  await approveMeasurement.click();
  await waitText(measurementDialog, 'Approved every 15 sec.');
  await waitText(measurementDialog, 'Every 15 sec');
  await waitText(measurementDialog, 'No measurement receipts on this page.');
  const measurement = measurements[0];
  const measurementArgs = { projectId: selectedProjectId, version: plan.version, sha256: plan.sha256 };
  assert.deepEqual(commands.filter(([command]) => command === 'native_measurement_create').at(-1), ['native_measurement_create', { ...measurementArgs, intervalSeconds: 15 }]);
  const publishMeasurement = publishEdition(selectedProjectId, 'scheduled-statistics-' + measurement.id + '-' + measurement.nextDueAt + '.json', 1, JSON.stringify({
    schema_version: 1, classification: 'deterministic_analysis', independent_verification: false, method: 'descriptive_stats',
    plan, units: 'V', statistics: { count: 3, min: 2, max: 8, mean: 5 }
  }), { media_type: 'application/json' });
  measurementReceipts.push({ seq: 1, projectId: selectedProjectId, scheduleId: measurement.id, dueAt: measurement.nextDueAt, recordedAt: measurement.nextDueAt,
    planVersion: plan.version, planSha256: plan.sha256, outcome: { state: 'published', publication: publishMeasurement } });
  measurementReceipts.push({ ...measurementReceipts[0], seq: 2, outcome: { state: 'failed', code: 'measurement_source_mismatch' } });
  await measurementDialog.getByRole('button', { name: 'Refresh schedules and receipts' }).click();
  await waitText(measurementDialog, 'Measurement failed · measurement_source_mismatch');
  assert.equal(await measurementDialog.getByRole('button', { name: 'Open measurement result' }).count(), 1);
  await measurementDialog.getByRole('button', { name: 'Stop measurement' }).click();
  await waitText(measurementDialog, 'Measurement schedule stopped.');
  assert.equal(measurement.enabled, false);
  assert.deepEqual(commands.filter(([command]) => command === 'native_measurement_stop').at(-1), ['native_measurement_stop', { ...measurementArgs, scheduleId: measurement.id }]);
  await measurementDialog.getByRole('button', { name: 'Open measurement result' }).click();
  await waitText(results, 'Scheduled descriptive statistics');
  await waitText(results, 'Mean · 5 V');
  assert.deepEqual(commands.filter(([command]) => command === 'native_publication_read').at(-1), ['native_publication_read', {
    projectId: selectedProjectId, name: publishMeasurement.name, version: publishMeasurement.version, sha256: publishMeasurement.sha256 }]);
  rejectMeasurementPin = true;
  await results.getByRole('button', { name: 'Measurement schedules for experiment-plan.json · v1' }).click();
  await waitText(measurementDialog, 'invalid measurement plan or history');
  assert.equal(await approveMeasurement.isEnabled(), false);
  await measurementDialog.getByRole('button', { name: 'Close', exact: true }).last().click();
  rejectMeasurementPin = false;

  await inspector.getByRole('button', { name: 'Results', exact: true }).click();
  await paperSearch.click();
  const paperDialog = page.getByRole('dialog', { name: 'Literature' });
  const paperIndex = paperDialog.getByLabel('Literature index');
  const paperQuery = paperDialog.getByRole('searchbox', { name: 'Search query' });
  const search = paperDialog.getByRole('button', { name: 'Search', exact: true });
  await paperIndex.selectOption('pubmed');
  await paperQuery.fill('unavailable service');
  await search.click();
  await waitText(paperDialog.getByRole('alert'), 'Literature service was unreachable.');
  await paperQuery.fill('signal reproducibility');
  const pendingSearch = nextSearch();
  await search.click();
  const finishSearch = await pendingSearch;
  await waitText(paperDialog, 'Searching PubMed…');
  assert.equal(await search.isEnabled(), false);
  finishSearch();
  await waitText(paperDialog, '1 paper found.');
  await paperDialog.getByText(paperTitle, { exact: true }).waitFor();
  assert.equal(await paperDialog.locator('method').count(), 0);
  await paperDialog.getByRole('button', { name: 'Open published edition' }).click();
  const paperPreview = results.locator('.ac-native-edition-preview');
  await waitText(paperPreview, 'discovery-pubmed.json · v1');
  await waitText(paperPreview, 'Verified SHA-256');
  await capture(page, 'literature-result');
  const paperReceipt = publications.find(({ receipt }) => receipt.name === 'discovery-pubmed.json').receipt;
  const paperPin = { projectId: selectedProjectId, name: paperReceipt.name, version: paperReceipt.version, sha256: paperReceipt.sha256 };
  assert.deepEqual(commands.filter(([command]) => command === 'native_publication_read').at(-1), ['native_publication_read', paperPin]);
  await paperPreview.getByRole('button', { name: 'Save open edition…' }).click();
  await waitText(results, 'discovery-pubmed.json · v1 saved.');
  assert.deepEqual(commands.filter(([command]) => command === 'native_publication_save').at(-1), ['native_publication_save', paperPin]);

  await paperPreview.getByRole('button', { name: 'Browse open edition references' }).click();
  const browserPanel = page.locator('#ac-surface-slot');
  await waitText(browserPanel, 'A. Researcher');
  await waitText(browserPanel, 'https://doi.org/10.1234/fixture');
  assert.equal(await browserPanel.locator('method').count(), 0);
  assert.deepEqual(commands.filter(([command]) => command === 'native_browser_references').at(-1), ['native_browser_references', paperPin]);
  const openSaved = browserPanel.getByRole('button', { name: 'Open reference ' + paperTitle });
  await openSaved.dispatchEvent('click');
  assert.equal(commands.some(([command]) => command === 'native_browser_open'), false);
  await openSaved.click();
  await waitText(browserPanel, 'Opening cancelled.');
  consentToBrowser = true;
  await openSaved.click();
  await waitText(browserPanel, 'Opened in system browser.');
  const { projectId: browserProject, ...savedPin } = paperPin;
  assert.deepEqual(commands.filter(([command]) => command === 'native_browser_open').at(-1),
    ['native_browser_open', { projectId: browserProject, target: { kind: 'saved', ...savedPin, index: 0 } }]);
  await browserPanel.getByRole('button', { name: 'Save metadata edition…' }).click();
  await waitText(browserPanel, 'Metadata edition saved.');
  assert.deepEqual(commands.filter(([command]) => command === 'native_publication_save').at(-1), ['native_publication_save', paperPin]);
  const checkCitation = browserPanel.getByRole('button', { name: 'Check DOI metadata with Crossref for ' + paperTitle });
  await checkCitation.dispatchEvent('click');
  assert.equal(citationRequests, 0);
  await checkCitation.click();
  await waitText(browserPanel, 'Crossref is temporarily unavailable.');
  assert.equal(await browserPanel.getByRole('button', { name: 'Open citation report' }).count(), 0);
  const citationPending = nextCitation();
  await checkCitation.click();
  const finishCitation = await citationPending;
  await waitText(browserPanel, 'Checking DOI metadata with Crossref…');
  assert.equal(await checkCitation.isEnabled(), false);
  finishCitation();
  await waitText(browserPanel, 'Metadata differences · Bibliographic metadata only');
  assert.deepEqual(commands.filter(([command]) => command === 'native_verify_citation').at(-1),
    ['native_verify_citation', { ...paperPin, doi: '10.1234/fixture' }]);
  await browserPanel.getByRole('button', { name: 'Open citation report' }).click();
  await waitText(paperPreview, 'Citation metadata verification');
  await waitText(paperPreview, 'Crossref · Metadata differences');
  await waitText(paperPreview, 'Year · Differs');
  await waitText(paperPreview, 'Ordered author names · Unavailable');
  await waitText(paperPreview, 'Scope · Bibliographic metadata only');
  const reportReceipt = publications.find(({ receipt }) => receipt.name === 'citation-verification.json').receipt;
  assert.deepEqual(commands.filter(([command]) => command === 'native_publication_read').at(-1),
    ['native_publication_read', { projectId: selectedProjectId, name: reportReceipt.name, version: reportReceipt.version, sha256: reportReceipt.sha256 }]);
  await results.getByRole('button', { name: 'Next page' }).click();
  await results.getByRole('button', { name: 'Browse references from discovery-pubmed.json · v1' }).click();
  const browserAddress = browserPanel.getByRole('textbox', { name: 'DOI or public reference URL' });
  await browserAddress.fill('file:///private/record');
  await browserPanel.getByRole('button', { name: 'Open in system browser' }).click();
  await waitText(browserPanel, 'Enter a public DOI');
  const abandonedCitation = nextCitation();
  await checkCitation.click();
  const finishAbandonedCitation = await abandonedCitation;
  await page.getByRole('button', { name: 'Signal lab', exact: true }).click();
  await waitText(transcript, 'Partial answer remains visible.');
  finishAbandonedCitation();
  assert.equal(await browserAddress.inputValue(), '');
  assert.equal(await openSaved.count(), 0);
  assert.equal(await browserPanel.getByRole('button', { name: 'Open citation report' }).count(), 0);
  await page.getByRole('button', { name: 'Control lab', exact: true }).click();
  await waitFor(() => document.querySelector('#ac-native-model').value === 'Athena Text');
  await browserPanel.getByRole('button', { name: 'Back to inspector' }).click();

  const bot = { projectId: selectedProjectId, sessionId: selectedSessionId, botId: 'native.reviewer',
    taskId: '3c8961c1-8a37-4189-80d2-4fd30a2ae164', runId: '2446aa95-1525-4566-8e10-6d12638838e6' };
  append('run.started', { message: { role: 'user', content: 'Stored bot delivery' } }, bot);
  append('model.requested', { round: 1, provider: 'ollama', model: 'Athena Text' }, bot);
  append('model.text_delta', { round: 1, text: 'Stored bot response' }, bot);
  await emit('run.completed', { round: 1, tool_calls: 0 }, bot);
  await waitText(transcript, 'Stored bot response');
  await waitText(transcript, 'Research bot');
  assert.doesNotMatch(await transcript.textContent(), /native\.reviewer/);

  await inspector.getByRole('button', {name:'Team', exact:true}).click();
  await page.getByRole('button', { name: 'Create or configure research bot' }).click();
  await page.getByRole('textbox', { name: 'Bot name' }).fill('Stats reviewer');
  await page.getByLabel('Bot role').selectOption('reviewer');
  await page.getByLabel('Bot model').selectOption('Athena Stats');
  await page.getByRole('textbox', { name: 'Bot instructions' }).fill('Check the receipt.');
  await page.getByRole('button', { name: 'Create bot', exact: true }).click();
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
  const reviewer = page.locator('#ac-sidebar-team').getByRole('button', { name: /Stats reviewer/ });
  await reviewer.click();
  await waitText(page.locator('#ac-bot-direct-banner'), 'Messages go to Stats reviewer · Athena Stats');
  await page.getByRole('button', { name: 'Configure role' }).click();
  await page.getByRole('textbox', { name: 'Bot name' }).fill('Measurement <reviewer> & readings');
  await capture(page, 'bot-studio');
  assert.equal(await page.getByLabel('Bot model').inputValue(), 'Athena Stats');
  await page.getByRole('button', { name: 'Save changes' }).click();
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
  await waitText(page.locator('#ac-bot-direct-banner'), 'Measurement <reviewer> & readings');
  await doSend('Review current measurements');
  await waitText(transcript, 'Review current measurements');
  await emit('model.text_delta', { round: 1, text: 'Verified directed response.' });
  await emit('run.completed', { round: 1, tool_calls: 0 });
  await waitText(transcript, 'Verified directed response.');
  await capture(page, 'direct-bot');
  await waitText(transcript, 'Measurement <reviewer> & readings');
  const [botSend] = commands.filter(([name]) => name === 'native_bot_send');
  assert.deepEqual(botSend[1],
    { projectId: selectedProjectId, sessionId: selectedSessionId, prompt: 'Review current measurements', botId: botProfiles[0].id, revision: 2 });
  await page.getByRole('button', { name: 'Back to Chief' }).click();
  await doSend('A literal @Measurement <reviewer> & readings stays text.');
  await waitText(transcript, 'A literal @Measurement <reviewer> & readings stays text.');
  await emit('model.text_delta', { round: 1, text: 'Chief handled the literal.' });
  await emit('run.completed', { round: 1, tool_calls: 0 });
  await runStatus('succeeded');
  assert.equal(commands.filter(([name]) => name === 'native_bot_send').length, 1);
  await prompt.fill('@Measure');
  await page.getByRole('dialog', { name: 'Choose a research bot' }).waitFor({ state: 'visible' });
  await prompt.press('Enter');
  const chip = page.locator('.acm-context-chip').getByText('@Measurement <reviewer> & readings', { exact: true });
  await chip.waitFor({ state: 'visible' });
  assert.equal(await page.locator('.acm-context-chip reviewer').count(), 0);
  assert.equal(await prompt.inputValue(), '');
  await doSend('Review from the pinned chip.');
  await waitText(transcript, 'Review from the pinned chip.');
  const [, chipSend] = commands.filter(([name]) => name === 'native_bot_send');
  assert.deepEqual(chipSend[1],
    { projectId: selectedProjectId, sessionId: selectedSessionId, prompt: 'Review from the pinned chip.', botId: botProfiles[0].id, revision: 2 });
  await emit('model.text_delta', { round: 1, text: 'Verified chip response.' });
  await emit('run.completed', { round: 1, tool_calls: 0 });
  await chip.waitFor({ state: 'hidden' });
  await waitText(transcript, 'Verified chip response.');
  await page.reload();
  await waitText(transcript, 'Verified directed response.');
  await waitText(transcript, 'Measurement <reviewer> & readings');
  await openInspector();
  await inspector.getByRole('button', {name:'Team', exact:true}).click();
  await waitText(page.locator('#ac-sidebar-team'), 'Measurement <reviewer> & readings');

  const addMember = async (name, tag) => {
    await page.getByRole('button', { name: 'Create or configure research bot' }).click();
    await page.getByRole('textbox', { name: 'Bot name' }).fill(name);
    await page.getByLabel('Bot model').selectOption(tag);
    await page.getByRole('button', { name: 'Create bot', exact: true }).click();
    await page.getByRole('dialog').waitFor({ state: 'hidden' });
  };
  await model.click();
  await page.getByRole('button', {name:'Athena Stats', exact:true}).click();
  await waitFor(() => document.querySelector('#ac-native-model').value === 'Athena Stats');
  await addMember('Methods teammate', 'Athena Stats');
  await addMember('Different model teammate', 'Athena Text');
  await page.getByLabel('Delegation scope').selectOption('team');
  const members = page.getByRole('group', { name: 'Team members' });
  await members.waitFor({ state: 'visible' });
  assert.equal(await members.getByRole('checkbox', { name: /Different model teammate/ }).isDisabled(), true);
  assert.equal(await page.getByRole('button', { name: 'Mention a research bot' }).isVisible(), false);
  await prompt.fill('Combine these two research reviews.');
  assert.equal(await send.isDisabled(), true);
  await members.getByRole('checkbox', { name: /Measurement <reviewer> & readings/ }).check();
  await members.getByRole('checkbox', { name: 'Methods teammate' }).check();
  await send.click();
  await waitText(transcript, 'Combine these two research reviews.');
  const teamCommand = commands.find(([name]) => name === 'native_team_send');
  const expectedMembers = botProfiles.slice(0, 2).map(bot => ({ botId: bot.id, revision: bot.revision }));
  assert.deepEqual(teamCommand[1], { projectId: selectedProjectId, sessionId: selectedSessionId,
    prompt: 'Combine these two research reviews.', members: expectedMembers });
  const children = expectedMembers.map(({ botId, revision }, i) => ({
    bot_id: botId, bot_revision: revision, session_id: 'team-child-session-' + i,
    task_id: 'team-child-task-' + i, run_id: 'team-child-run-' + i
  }));
  await emit('tool.started', { round: 1, id: 'team-call', name: 'delegate_team', team: { children, depth: 1, max_parallel: 2 } });
  const teamInspector = page.locator('#ac-inspector-team-slot');
  await waitText(teamInspector.locator('.art-team-result'), 'Measurement <reviewer> & readings · Delegated');
  await emit('tool.completed', { round: 1, id: 'team-call', name: 'delegate_team', result: { children: [
    { ...children[0], state: 'run.completed', result: { text: 'A recorded Team member response.' } },
    { ...children[1], state: 'run.failed', result: { code: 'provider_timeout' } }
  ] } });
  await emit('model.turn_completed', { round: 1, tool_calls: 1 });
  await emit('model.requested', { round: 2, provider: 'ollama', model: 'Athena Stats', context_policy: 'team-v1' });
  await emit('model.text_delta', { round: 2, text: 'One available review informed the final response.' });
  await emit('run.completed', { round: 2, tool_calls: 0 });
  await waitText(teamInspector, 'A recorded Team member response.');
  const attributedReviews = transcript.locator('[data-role="assistant"][data-bot-id]').filter({hasText:'A recorded Team member response.'});
  assert.equal(await attributedReviews.count(), 1);
  await waitText(attributedReviews, 'Measurement <reviewer> & readings');
  await waitText(teamInspector, 'Methods teammate · Failed');
  await waitText(teamInspector, 'provider_timeout');
  await capture(page, 'team-inspector');
  await page.getByRole('button',{name:'Close side view'}).click();
  await attributedReviews.waitFor({state:'visible'});

  await waitText(transcript, 'One available review informed the final response.');
  await page.reload();
  await waitText(transcript, 'One available review informed the final response.');
  assert.equal(await page.getByLabel('Delegation scope').inputValue(), 'single');
  assert.equal(await attributedReviews.count(), 1);
  await openInspector();
  await inspector.getByRole('button', { name: 'Team', exact: true }).click();
  await waitText(teamInspector, 'A recorded Team member response.');
  await waitText(teamInspector, 'Methods teammate · Failed');

  await inspector.getByRole('button', { name: 'Results', exact: true }).click();
  await paperSearch.click();
  await paperIndex.selectOption('pubmed');
  await paperQuery.fill('signal reproducibility');
  const abandonedSearch = nextSearch();
  await search.click();
  const finishAbandoned = await abandonedSearch;
  await waitText(paperDialog, 'Searching PubMed…');
  await paperDialog.getByRole('button', { name: 'Close', exact: true }).last().click();
  await page.getByRole('button', {name:'Research projects', exact:true}).click();
  await page.getByRole('button', { name: 'Signal lab', exact: true }).click();
  await waitText(transcript, 'Partial answer remains visible.');
  await inspector.getByRole('button', { name: 'Results', exact: true }).click();
  await paperSearch.click();
  finishAbandoned();
  await page.waitForFunction(() => document.querySelector('#ac-dialog-title').textContent === 'Literature');
  assert.doesNotMatch(await paperDialog.textContent(), /Measurement <method>|discovery-pubmed\.json/);
  await paperDialog.getByRole('button', { name: 'Close', exact: true }).last().click();
  assert.doesNotMatch(await page.locator('#ac-sidebar-team').textContent(), /Measurement <reviewer> & readings/);
  await page.setViewportSize({ width: 430, height: 820 });
  await page.reload();
  await waitText(transcript, 'Partial answer remains visible.');
  assert.match(await status.textContent(), /Run cancelled/);
  assert.equal(eventCallbackCount, 4);
  await openInspector();
  await inspector.getByRole('button', { name: 'Flow', exact: true }).click();
  await waitText(page.locator('#ac-workbench-slot'), 'Latest Chief run · Cancelled');
  await inspector.getByRole('button', { name: 'Tools', exact: true }).click();
  await page.locator('[data-art-tool-nav="extensions"]').click();
  await page.locator('.ac-native-extensions').getByRole('heading', { name: '데이터 품질 검사' }).waitFor();
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Open side view' }).waitFor({state:'visible'});
  await page.setViewportSize({ width: 1280, height: 900 });
  const digest = value => createHash('sha256').update(value).digest('hex');
  const archiveRecord = (role, text, stopReason = null) => ({ role, text, stopReason, timestamp: '2026-01-01T00:00:00.000Z' });
  const shared = Array.from({ length: 128 }, (_, index) => archiveRecord('user', 'Archived message ' + index));
  const activeSessionId = selectedSessionId;
  for (const [index, end] of [
    [archiveRecord('assistant', '<img src="https://no-load.invalid/"><script>legacyText()</script>', 'error')],
    [archiveRecord('assistant', '', 'aborted'), archiveRecord('user', 'Unanswered archive question')]
  ].entries()) {
    const ordinal = index + 1, name = 'Pi archive · branch ' + ordinal, sessionId = 'pi-archive-' + digest(name);
    const records = [...shared, ...end].map((entry, i) => ({ ...entry, seq: i + 1, sourceEntrySha256: digest(sessionId + ':' + i) }));
    sessions.push({ id: sessionId, projectId: selectedProjectId, name });
    archives.set(sessionId, { readOnly: true, sourceSessionSha256: digest('synthetic session'), sourceSha256: digest('synthetic source'),
      branch: { sessionId, ordinal, leafSha256: digest(name), messages: records.length }, entries: records });
  }
  await page.reload();
  await waitText(transcript, 'Partial answer remains visible.');
  await page.getByRole('button', { name: 'Pi archive · branch 1', exact: true }).click();
  await waitText(status, 'Read-only Pi archive');
  await waitText(transcript, 'Response error');
  assert.equal(await transcript.locator('[data-pi-archive]').count(), 129);
  assert.match(await transcript.getByText(/legacyText/).textContent(), /<script>legacyText[(][)]<[/]script>/);
  assert.equal(await transcript.locator('[data-pi-archive] img, [data-pi-archive] script, [data-pi-archive][data-run-id]').count(), 0);
  assert.equal(await page.locator('#ac-composer-slot').isVisible(), false);
  assert.equal(await page.locator('#athena-codex').getAttribute('data-run-status'), '');
  await page.getByRole('button', { name: 'Pi archive · branch 2', exact: true }).click();
  await waitText(transcript, 'Unanswered archive question');
  assert.equal(await transcript.locator('[data-pi-archive]').count(), 130);
  assert.equal(await transcript.getByText('Response aborted', { exact: false }).isVisible(), true);
  assert.equal(await transcript.getByText(/legacyText/).count(), 0);
  await page.reload();
  await waitText(transcript, 'Unanswered archive question');
  const activeSession = sessions.find(session => session.id === activeSessionId);
  await page.getByRole('button', { name: activeSession.name, exact: true }).click();
  await waitText(transcript, 'Partial answer remains visible.');
  assert.equal(await page.locator('#ac-composer-slot').isVisible(), true);
  assert.equal(await transcript.locator('[data-pi-archive]').count(), 0);
  // The upgraded host supplies its own versioned roster. A direct lead persists
  // through scope changes; only other members may appear as delegates.
  caps.scopedRouting = true;
  caps.researchKnowledge = true;
  for (const [id, name] of [['paper-explorer','Paper Explorer'],['data-analyst','Data Analyst'],
    ['engineering-bot','Engineering Bot'],['research-verifier','Research Verifier']]) {
    botProfiles.push({id,name,project:selectedProjectId,role:'worker',model:null,modelTools:false,enabled:true,revision:3});
  }
  await page.reload();
  await openInspector();
  await inspector.getByRole('button', {name:'Team', exact:true}).click();
  await waitText(page.locator('#ac-sidebar-team'), 'Data Analyst');
  const delegation = page.getByLabel('Delegation scope');
  assert.equal(await delegation.inputValue(),'team');
  await page.locator('#ac-sidebar-team [data-art-bot="data-analyst"]').click();
  await page.getByRole('button',{name:'Configure role'}).click();
  await page.getByRole('button',{name:'Open direct conversation'}).click();
  await waitText(page.locator('#ac-thread-title'),'Chat with Data Analyst');
  await page.getByRole('button',{name:'Add attachment or tool',exact:true}).click();
  await page.getByRole('button',{name:'Chat run limits',exact:true}).click();
  const limits = page.getByRole('dialog',{name:'Run limits'});
  await limits.getByLabel('Time limit (seconds)').fill('42');
  await limits.getByLabel('Reported token budget').fill('2048');
  await limits.getByRole('button',{name:'Apply',exact:true}).click();
  for (const [scope, allow] of [['single',false],['team',true]]) {
    await delegation.selectOption(scope);
    await doSend('Scoped question for ' + scope);
    await runStatus('running');
    const args = commands.filter(([name]) => name === 'native_conversation_send').at(-1)[1];
    assert.deepEqual(args.scope.lead,{botId:'data-analyst',revision:3});
    assert.equal(args.scope.allowDelegation,allow);
    assert.equal(args.scope.timeoutSeconds,42);
    assert.equal(args.scope.maxTokens,2048);
    assert.deepEqual(args.scope.members.map(member=>member.botId),allow ? ['paper-explorer','engineering-bot','research-verifier'] : []);
    await emit('model.text_delta',{round:1,text:'Direct answer for ' + scope});
    await emit('run.completed',{round:1,tool_calls:0});
    await waitText(transcript,'Direct answer for ' + scope);
  }
  await page.reload();
  await waitText(transcript,'Direct answer for team');
  assert.match(await page.locator('#ac-bot-direct-banner').textContent(),/Data Analyst/);
  await openInspector();
  await inspector.getByRole('button',{name:'Tools',exact:true}).click();
  const knowledgeButton = page.locator('[data-art-tool-nav="knowledge"]');
  await knowledgeButton.click();
  const knowledge = page.getByRole('dialog',{name:'Research Knowledge'});
  const notebook = knowledge.getByLabel('Notebook',{exact:true});
  assert.equal(await notebook.inputValue(),'data-analyst');
  await knowledge.getByLabel('Operator memory').fill('Calibrate in millivolts.');
  await knowledge.getByRole('button',{name:'Save memory'}).click();
  await waitText(knowledge,'Saved.');
  await notebook.selectOption('');
  await knowledge.getByLabel('Note title').fill('Baseline units');
  await knowledge.getByLabel('Note text').fill('Confirmed against the instrument.');
  await knowledge.getByRole('button',{name:'Load project editions'}).click();
  await knowledge.getByLabel('Source edition').selectOption({label:'measurement.txt · v1'});
  await knowledge.getByRole('button',{name:'Save note'}).click();
  await knowledge.getByLabel('Operator memory').fill('My unsaved project memory');
  notebooks.get(JSON.stringify([selectedProjectId,null])).memory='Concurrent operator update';
  await knowledge.getByRole('button',{name:'Pin note',exact:true}).click();
  await knowledge.getByText('Saved memory changed',{exact:true}).click();
  await waitText(knowledge,'Concurrent operator update');
  assert.equal(await knowledge.getByRole('button',{name:'Save memory'}).isDisabled(),true);
  assert.equal(await knowledge.getByLabel('Operator memory').inputValue(),'My unsaved project memory');
  await knowledge.getByRole('button',{name:'Pinned · Baseline units'}).waitFor();
  await capture(page,'research-knowledge');
  await notebook.selectOption('data-analyst');
  await knowledge.getByText('No notes in this notebook.').waitFor();
  assert.equal(await knowledge.getByLabel('Operator memory').inputValue(),'Calibrate in millivolts.');
  await notebook.selectOption('');
  await knowledge.getByText('Saved memory changed',{exact:true}).waitFor();
  assert.equal(await knowledge.getByRole('button',{name:'Save memory'}).isDisabled(),true);
  await knowledge.getByRole('button',{name:'Done',exact:true}).click();
  await knowledgeButton.click();
  await notebook.selectOption('');
  await knowledge.getByLabel('Search notes').fill('instrument');
  await knowledge.getByRole('button',{name:'Pinned · Baseline units'}).click();
  await knowledge.getByRole('button',{name:'Open measurement.txt · v1'}).click();
  await waitText(results,'Saved measurement 5.0');

  // A scope change, new edition listing, and live traffic must preserve the
  // researcher’s explicit document choice and the open Results panel.
  await delegation.selectOption('single');
  await delegation.selectOption('team');
  await waitText(results,'Saved measurement 5.0');
  publishEdition(selectedProjectId,'measurement.txt',3,'Later measurement 21.0');
  await doSend('Keep reading the selected edition');
  await runStatus('running');
  await emit('model.text_delta',{round:1,text:'Recorded separately from the open measurement.'});
  await emit('run.completed',{round:1,tool_calls:0});
  await waitText(transcript,'Recorded separately from the open measurement.');
  await results.getByRole('button',{name:'Refresh',exact:true}).click();
  await waitText(results,'Saved measurement 5.0');
  assert.doesNotMatch(await results.locator('.ac-native-edition-preview').textContent(),/Later measurement 21/);
  await page.getByRole('button',{name:/Open command palette/}).click();
  const palette = page.getByRole('dialog',{name:'Command palette'});
  for (const alias of ['Hyra','PaperOrchestra','3-Pane Studio','Autonomous Research']) {
    await palette.getByRole('combobox').fill(alias);
    assert.equal(await palette.getByRole('option').count(),0);
  }
  await page.keyboard.press('Escape');
  await waitText(results,'Saved measurement 5.0');
  // Reopen immutable editions from the recorded synthetic EMG run through the same UI.
  // Only the invoke/listen transport is simulated here; every scientific payload is digest-checked.
  const recordedProject = accepted.dataset.project;
  const archivedSession = 'evidence-session';
  caps.numericMission = true; caps.paperWriting = true; caps.engineeringRuns = true; caps.pdfPreview = true;
  projects.push({id:recordedProject,name:'Synthetic EMG study',model:'Athena Stats',modelTools:true});
  sessions.push({id:archivedSession,projectId:recordedProject,name:'Review recorded editions'});
  journals.set(archivedSession,[]);
  publications.push(...archivedEditions.values());
  await page.reload();
  await page.getByRole('button',{name:'Research projects',exact:true}).click();
  await page.getByRole('button',{name:'Synthetic EMG study',exact:true}).click();
  await waitText(page.locator('#ac-thread-title'),'Review recorded editions');
  await openInspector();
  await inspector.getByRole('button',{name:'Results',exact:true}).click();
  const readRecorded = pin => results.getByRole('button',{name:'Read '+pin.name+' · v'+pin.version,exact:true}).click();
  await results.getByRole('button',{name:'Research Plan for experiment-plan.json · v1'}).click();
  await waitText(results,'Observed mean');
  await capture(page,'research-board',results.getByRole('heading',{name:'Research Plan',exact:true}));
  await waitText(results,'Independent bot receipts on the fixed synthetic trial.');
  await capture(page,'research-books',results.getByRole('heading',{name:'Research Knowledge',exact:true}));
  await readRecorded(archivedEditions.get('verification.json').receipt);
  await waitText(results,'Hypothesis supported · Yes');
  await capture(page,'verification',results.getByRole('heading',{name:'Verification',exact:true}));
  await readRecorded(accepted.analysis_receipts.metrics);
  const experiments = results.getByRole('heading',{name:'Experiments',exact:true});
  await waitText(results,'Synthetic samples');
  assert.match(await results.locator('table').textContent(),/0\.75/);
  await capture(page,'experiments',experiments);
  await readRecorded(accepted.writing.receipt);
  const progress = results.getByRole('heading',{name:'Manuscript Progress',exact:true});
  await waitText(results,'Status · Rejected');
  await capture(page,'manuscript-progress',progress);
  await results.getByRole('button',{name:'Open Manuscript Editor',exact:true}).click();
  const editor = page.locator('dialog.aps-edition-dialog[open]');
  assert.deepEqual(await editor.getByRole('heading').allTextContents(),['Sources','Manuscript','Review']);
  assert.equal(await editor.locator('.aps-three-pane > section pre').textContent(),archivedEditions.get(publishedPaper.latest_draft.name).text);
  await waitText(editor,'rejected');
  await capture(page,'manuscript-editor',editor);
  await editor.getByRole('button',{name:'Close Manuscript Editor'}).click();
  await readRecorded(accepted.results_publication.compiled_pdf);
  await waitText(results,'PDF page 1 of 3');
  const renderedPage = results.locator('canvas[aria-label="Rendered manuscript page"]');
  await capture(page,'published-manuscript-pdf',renderedPage);
  await inspector.getByRole('button',{name:'Tools',exact:true}).click();
  await page.locator('[data-art-tool-nav="engineering"]').click();
  const engineering = page.getByRole('dialog',{name:'Engineering workspace'});
  await engineering.getByLabel('Engineering operation').selectOption('rc_low_pass');
  await capture(page,'engineering-workspace',engineering);
  await engineering.getByRole('button',{name:'Close',exact:true}).last().click();
  const publicJournal = JSON.parse(await readFile(new URL('bot-scoped-public-journal.json',replayEvidence),'utf8'));
  const realTeamRun = JSON.parse(await readFile(new URL('bot-scoped-ollama.json',replayEvidence),'utf8')).cases.find(item=>item.kind==='delegated');
  const recordedTerminal = publicJournal.events.find(e=>e.seq===realTeamRun.lastSeq);
  assert.equal(recordedTerminal.run_id,realTeamRun.runId);
  assert.equal(recordedTerminal.kind,'run.completed');
  assert.deepEqual(publicJournal.events.filter(e=>e.run_id===recordedTerminal.run_id && e.kind==='tool.completed').map(e=>e.payload),realTeamRun.delegations);
  projects.push(publicJournal.project); sessions.push(publicJournal.session);
  botProfiles.push(...publicJournal.bots);
  journals.set(publicJournal.session.id,publicJournal.events);
  await page.reload();
  await page.getByRole('button',{name:'Research projects',exact:true}).click();
  await page.getByRole('button',{name:publicJournal.project.name,exact:true}).click();
  const child = realTeamRun.delegations[0].result.children[0];
  const childRow = transcript.locator('[data-role="assistant"][data-bot-id="'+child.bot_id+'"]');
  await waitText(childRow,child.result.text.trim());
  await waitText(transcript,realTeamRun.output.answer.trim());
  await capture(page,'bot-collaboration',childRow);
  const taskProject = {id:'task-contract',name:'Operation receipts',model:'Athena Stats',modelTools:true};
  const taskSession = {id:'task-conversation',projectId:taskProject.id,name:'EMG and manuscript stages'};
  projects.push(taskProject);
  sessions.push(taskSession);
  journals.set(taskSession.id,[]);
  for (const [id,name,role] of [['data-analyst','Data Analyst','worker'],['research-verifier','Research Verifier','reviewer']]) {
    botProfiles.push({id,name,role,project:taskProject.id,model:null,modelTools:false,enabled:true,revision:3});
  }
  await page.reload();
  await page.getByRole('button',{name:'Research projects',exact:true}).click();
  await page.getByRole('button',{name:taskProject.name,exact:true}).click();
  await waitText(page.locator('#ac-thread-title'),taskSession.name);
  const study = {projectId:selectedProjectId,sessionId:selectedSessionId,runId:'emg-flow-contract'};
  const projectedSource = publishEdition(study.projectId,'test-source.csv',1,'condition,mv\nrest,0.25');
  const measured = publishEdition(study.projectId,'test-emg.json',1,'{"rms":0.25}',{media_type:'application/json'});
  const operation = {operation:'emg_analysis',delegated:true,taskId:'measured-task',botId:'data-analyst',botRevision:3,runId:'measured-run',sessionId:'measured-session'};
  await emit('run.started',{message:'Compare these EMG measurements.'},study);
  await emit('workflow.started',{stage:'emg_analysis',source:projectedSource},study);
  await emit('workflow.task_started',operation,study);
  const operationInChat = transcript.getByLabel('Research task').filter({hasText:'EMG analysis'});
  await waitText(operationInChat,'Chief → Data Analyst');
  await waitText(operationInChat,'Running');
  await openInspector();
  await inspector.getByRole('button',{name:'Flow',exact:true}).click();
  const operationInFlow = page.getByRole('list',{name:'Recorded research tasks'}).getByRole('listitem').filter({hasText:'EMG analysis'});
  await waitText(operationInFlow,'Chief → Data Analyst · Running');
  await emit('workflow.task_completed',{...operation,editions:[measured]},study);
  await waitText(operationInFlow,'Completed');
  await operationInFlow.getByRole('button',{name:'test-emg.json · v1'}).click();
  const pinned = results.locator('.ac-native-edition-preview').filter({hasText:'test-emg.json'});
  await waitText(pinned,'{"rms":0.25}');
  await emit('run.completed',{workflowReceipt:{editions:[measured]}},study);
  await waitText(operationInChat.filter({hasText:'Completed'}),'Completed');
  await waitText(pinned,'{"rms":0.25}');
  assert.equal(await transcript.getByRole('button',{name:'Open test-emg.json · v1'}).count(),1);
  assert.equal(await operationInChat.locator('[data-role="assistant"]').count(),0);
  const manuscript = {...study,runId:'manuscript-flow-contract'};
  const planForWriting = publishEdition(study.projectId,'experiment-plan.json',5,'{"input":{"goal":"Reproduce RMS"}}',{media_type:'application/json'});
  const outlineTask = {operation:'paper_outline',taskId:'outline-task',botId:'chief',botRevision:1,runId:'outline-run',sessionId:'outline-session',delegated:false};
  const reviewTask = {operation:'paper_review',taskId:'review-task',botId:'research-verifier',botRevision:3,runId:'review-run',sessionId:'review-session',delegated:true};
  const outlineFile = publishEdition(study.projectId,'outline.txt',1,'Outline from fixed study.',{session:outlineTask.sessionId,run:outlineTask.runId});
  const reviewFile = publishEdition(study.projectId,'review.txt',1,'Rejection from review.',{session:reviewTask.sessionId,run:reviewTask.runId});
  await emit('run.started',{message:'Draft a manuscript from these verified results.'},manuscript);
  await emit('workflow.started',{stage:'paper_writing',source:planForWriting},manuscript);
  await emit('workflow.task_started',{...outlineTask,inputEditions:[]},manuscript);
  await emit('workflow.task_completed',{...outlineTask,editions:[outlineFile]},manuscript);
  await emit('workflow.task_started',{...reviewTask,inputEditions:[outlineFile]},manuscript);
  await emit('workflow.task_completed',{...reviewTask,editions:[reviewFile],editorialStatus:'rejected'},manuscript);
  await emit('run.completed',{summary:'Review returned.',workflowReceipt:{editions:[reviewFile]}},manuscript);
  await waitText(pinned,'{"rms":0.25}');
  const reviewInChat = transcript.getByLabel('Research task').filter({hasText:'Manuscript review'});
  await waitText(reviewInChat,'Chief → Research Verifier');
  await waitText(reviewInChat,'Completed · Draft rejected');
  await inspector.getByRole('button',{name:'Flow',exact:true}).click();
  const reviewInFlow = page.getByRole('list',{name:'Recorded research tasks'}).getByRole('listitem').filter({hasText:'Manuscript review'});
  await waitText(reviewInFlow,'Inputs from Manuscript outline');
  await waitText(reviewInFlow,'Completed · Draft rejected');
  assert.deepEqual(failures, []);
  const labels = await page.locator('nav:visible button:visible').allTextContents();
  assert.doesNotMatch(labels.join(' '),/Hyra|PaperOrchestra|3-Pane Studio|Autonomous Research/i);

  const providerPage = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  const providerErrors = [];
  providerPage.on('pageerror', error => providerErrors.push(error.message));
  const fakeKey = 'fixture-key-do-not-display';
  const candidate = { id: 'fixture-model', supportsTools: true, supportsReasoningLevel: true, supportsStructuredOutput: false,
    supportsImageInput: false, contextWindow: 8192, reasoningLevels: ['low', 'high'] };
  const providerProject = { id: 'settings-project', name: 'Provider settings test', model: null, modelTools: false, reasoningLevel: null };
  let providerProfile = null, rejectKey = true, includeLocalProfile = false;
  const localProfile = { id:'local-profile', revision:1, displayName:'Local fixture', adapterId:'ollama',
    endpoint:'http://127.0.0.1:11434/', isActive:false, hasCredential:false, credentialStatus:'missing' };
  const providerSnapshot = () => ({ engineKind: 'native', capabilities: { modelSelection: true, nativeProviderSettings: true },
    providerId: providerProfile?.isActive ? providerProfile.adapterId : 'ollama',
    activeProviderProfileId: providerProfile?.isActive ? providerProfile.id : null,
    projects: [providerProject], selectedProjectId: providerProject.id, sessions: [], selectedSessionId: null });
  await providerPage.exposeFunction('testProviderCommand', (command, args) => {
    switch (command) {
      case 'native_bootstrap': return providerSnapshot();
      case 'native_list_models': return providerProfile?.isActive ? [candidate.id] : ['launcher-model'];
      case 'native_provider_catalog': return [{ adapterId: 'openai-responses', displayName: 'OpenAI Responses', endpointMode: 'fixed',
        defaultEndpoint: 'https://api.openai.com/v1/', apiKey: 'required', apiKeyEnvDefault: 'OPENAI_API_KEY',
        oauthNote: 'Use an OpenAI Platform API key. Native ChatGPT or Codex account sign-in is unavailable.' },
        { adapterId:'ollama', displayName:'Ollama', endpointMode:'loopback', defaultEndpoint:'http://127.0.0.1:11434/', apiKey:'none' }];
      case 'native_list_provider_profiles': return [...(providerProfile ? [providerProfile] : []), ...(includeLocalProfile ? [localProfile] : [])];
      case 'native_save_provider_profile': {
        const { profile } = args;
        assert.deepEqual(profile, { id: providerProfile?.id ?? null, revision: providerProfile?.revision ?? null,
          displayName: providerProfile ? 'Renamed provider' : 'Fixture provider', adapterId: 'openai-responses',
          endpoint: null, apiKeyOrigin: null, authMode: 'api_key', apiKeyEnv: null });
        providerProfile = { defaultModel: null, reasoningLevel: null, isActive: false, hasCredential: false, credentialStatus: 'missing',
          ...providerProfile, ...profile, id: 'provider-profile', revision: (profile.revision ?? 0) + 1 };
        return providerProfile;
      }
      case 'native_test_provider_connection':
      case 'native_discover_provider_models':
        if (args.profileId === null) {
          assert.equal(args.revision, null);
          assert.ok(!providerProfile?.isActive);
          return command === 'native_test_provider_connection' ? { modelCount: 0 } : [];
        }
        assert.deepEqual(args, { profileId: providerProfile.id, revision: providerProfile.revision });
        assert.ok(providerProfile.hasCredential);
        return command === 'native_test_provider_connection' ? { modelCount: 1 } : [candidate];
      case 'native_set_provider_key':
        assert.deepEqual(args, { profileId: providerProfile.id, revision: providerProfile.revision, apiKey: fakeKey, expiresAt: null });
        if (rejectKey) { rejectKey = false; throw new Error(fakeKey); }
        providerProfile.hasCredential = true;
        providerProfile.credentialStatus = 'configured';
        providerProfile.revision++;
        return { revision: providerProfile.revision, hasCredential: true, credentialStatus: 'configured' };
      case 'native_activate_provider_profile':
        assert.deepEqual(args, { profileId: providerProfile.id, revision: providerProfile.revision });
        providerProfile.isActive = true;
        providerProfile.reasoningLevel = 'low';
        providerProject.model = providerProfile.defaultModel = candidate.id;
        providerProfile.revision++;
        return providerSnapshot();
      case 'native_select_provider_model':
        assert.deepEqual(args, { profileId: providerProfile.id, revision: providerProfile.revision,
          projectId: providerProject.id, model: candidate.id, reasoningLevel: 'high' });
        providerProject.model = providerProfile.defaultModel = args.model;
        providerProject.modelTools = true;
        providerProject.reasoningLevel = args.reasoningLevel;
        providerProfile.revision++;
        return providerSnapshot();
      case 'native_revoke_provider_key':
        assert.deepEqual(args, { profileId: providerProfile.id, revision: providerProfile.revision });
        providerProfile.hasCredential = false;
        providerProfile.credentialStatus = 'revoked';
        providerProfile.revision++;
        throw { code: 'provider_credential_cleanup', message: 'Injected deletion failure after revocation.' };
      case 'native_remove_provider_profile':
        assert.deepEqual(args, { profileId: providerProfile.id, revision: providerProfile.revision });
        providerProfile = null;
        providerProject.model = null;
        providerProject.reasoningLevel = null;
        return providerSnapshot();
      default: throw new Error('Unexpected provider settings command ' + command);
    }
  });
  await providerPage.addInitScript(() => {
    window.__TAURI__ = { core: { invoke: window.testProviderCommand }, event: { listen: async () => () => {} } };
  });
  await providerPage.goto(entry);
  const providerTab = providerPage.getByRole('tab', { name: 'Models & Providers', exact: true });
  const settingsPicker = providerPage.getByRole('combobox', { name: 'Provider profile' });
  const keyInput = providerPage.locator('[data-anp-key]');
  const providerButton = name => providerPage.getByRole('button', { name, exact: true });
  const providerStatus = text => providerPage.locator('.anp [role="status"]').getByText(text, { exact: true }).waitFor();
  await providerButton('Settings').click();
  await providerTab.click();
  await providerPage.getByText('ollama · Active · No saved profiles', { exact: true }).waitFor();
  await providerButton('Test connection').click();
  await providerStatus('Connection succeeded. 0 models returned.');
  await providerButton('Discover models').click();
  await providerStatus('The provider returned no models.');
  await providerButton('New profile').click();
  await providerPage.getByText('Use an OpenAI Platform API key. Native ChatGPT or Codex account sign-in is unavailable.', { exact: true }).waitFor();
  assert.equal(await providerPage.getByLabel('API base URL').isVisible(), false);
  await providerPage.getByLabel('Profile name').fill('Fixture provider');
  await providerButton('Save profile').click();
  await providerStatus('Provider profile saved.');
  includeLocalProfile = true;
  await providerPage.keyboard.press('Escape');
  await providerButton('Select model').click();
  const pickerMenu = providerPage.getByRole('dialog', {name:'Select model'});
  await pickerMenu.getByText('Cloud · Fixture provider · Inactive', {exact:true}).waitFor();
  await pickerMenu.getByText('Local · Local fixture · Inactive', {exact:true}).waitFor();
  await pickerMenu.getByRole('heading', {name:'Local · ollama', exact:true}).waitFor();
  await providerPage.keyboard.press('Escape');
  await providerButton('Add attachment or tool').click();
  assert.equal(await providerPage.getByRole('button', {name:'Tools & plugins', exact:true}).count(), 1);
  await providerPage.keyboard.press('Escape');
  includeLocalProfile = false;
  await providerButton('Settings').click();
  await providerTab.click();
  assert.equal(await providerButton('Test connection').isDisabled(), true);
  assert.equal(await keyInput.getAttribute('type'), 'password');
  await keyInput.fill(fakeKey);
  await providerPage.getByRole('tab', { name: 'Appearance', exact: true }).click();
  await providerTab.click();
  assert.equal(await keyInput.inputValue(), '');
  await keyInput.fill(fakeKey);
  await providerButton('Save key').click();
  await providerPage.getByRole('alert').getByText(/could not save the key/).waitFor();
  assert.equal(await keyInput.inputValue(), '');
  assert.doesNotMatch(await providerPage.locator('#ast-provider-profiles-slot .anp').textContent(), new RegExp(fakeKey));
  await keyInput.fill(fakeKey);
  await providerButton('Save key').click();
  await providerStatus('API key saved.');
  assert.equal(await keyInput.inputValue(), '');
  assert.equal(await providerPage.evaluate(value => Object.values(localStorage).some(item => item.includes(value)), fakeKey), false);
  await providerButton('Edit profile').click();
  await providerPage.getByLabel('Profile name').fill('Renamed provider');
  await providerButton('Save profile').click();
  await providerStatus('Provider profile saved.');
  await providerButton('Test connection').click();
  await providerStatus('Connection succeeded. 1 model returned.');
  await providerButton('Discover models').click();
  await providerStatus('1 model discovered.');
  assert.equal(await providerButton('Use for this project').isDisabled(), true);
  await providerButton('Activate profile').click();
  await providerStatus('Provider profile activated.');
  await providerPage.keyboard.press('Escape');
  await providerButton('Select model').click();
  await pickerMenu.getByRole('heading', {name:'Cloud · Renamed provider', exact:true}).waitFor();
  await providerPage.keyboard.press('Escape');
  await providerButton('Settings').click();
  await providerTab.click();
  await settingsPicker.selectOption('');
  assert.equal(await providerButton('Discover models').isDisabled(), true);
  await settingsPicker.selectOption('provider-profile');
  await providerButton('Discover models').click();
  await providerStatus('1 model discovered.');
  const reasoning = providerPage.getByRole('combobox', { name: 'Reasoning level' });
  assert.deepEqual(await reasoning.locator('option').allTextContents(), ['Provider default', 'low', 'high']);
  assert.equal(await reasoning.inputValue(), '');
  await reasoning.press('h');
  assert.equal(await reasoning.inputValue(), 'high');
  await reasoning.press('Tab');
  assert.equal(await providerButton('Use for this project').evaluate(button => button === document.activeElement), true);
  await providerPage.keyboard.press('Enter');
  await providerStatus('Project model selected.');
  await providerButton('Discover models').click();
  await providerStatus('1 model discovered.');
  assert.equal(await reasoning.inputValue(), 'high');
  await capture(providerPage, 'provider-settings', providerPage.locator('#ast-provider-profiles-slot .anp'));
  await providerPage.setViewportSize({ width: 500, height: 800 });
  await providerPage.emulateMedia({ colorScheme: 'dark' });
  assert.ok(await providerPage.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
  await providerButton('Revoke saved key').click();
  assert.equal(providerProfile.hasCredential, true);
  assert.equal(await providerButton('Confirm revocation').evaluate(button => button === document.activeElement), true);
  await providerButton('Confirm revocation').click();
  await providerPage.getByText('The provider change was saved. Athena will retry removing the old key file on restart.', { exact: true }).waitFor();
  await providerPage.getByText('API key · Key revoked', { exact: true }).waitFor();
  await providerButton('Remove profile').click();
  await providerButton('Confirm removal').click();
  await providerStatus('Provider profile removed.');
  await providerPage.getByText('ollama · Active · No saved profiles', { exact: true }).waitFor();
  assert.deepEqual(providerErrors, []);
  await providerPage.close();

  const workspacePage = await browser.newPage();
  workspacePage.setDefaultTimeout(6500);
  const workspaceErrors = [];
  const workspaceCalls = new Set();
  const closeReplies = [];
  let refuseWorkspaceSave = false;
  const chatEvents = [];
  const pkg = new URL('../../../examples/plugins/rc-circuit-analyzer/', import.meta.url);
  const manifest = JSON.parse(await readFile(new URL('plugin.json', pkg), 'utf8'));
  const guestHtml = await readFile(new URL('surface.html', pkg), 'utf8');
  const pin = {pluginId: manifest.plugin_id, packageSha256:'7'.repeat(64)};
  const grants = manifest.required_permissions.map(capability => ({projectId:'study', grantId:capability.capabilityId,
    scopeDigest:'8'.repeat(64), capability}));
  const surfaceRequest = {pin, surfaceId:'results', placement:'workspace', invocationId:'checked-run'};
  let workspaceSaved, pluginEnabled = true;
  workspacePage.on('pageerror', err => workspaceErrors.push(err.message));
  await workspacePage.exposeFunction('workspaceInvoke', (command, args) => {
    workspaceCalls.add(command);
    if (command === 'native_bootstrap') return { engineKind: 'native', providerId: 'ollama',
      capabilities: { workspaceShell: true, pluginExecution: true, streaming: true, modelSelection: true, replay: true, attachmentImport:true }, selectedProjectId: 'study', selectedSessionId: 'research',
      projects: [{ id: 'study', name: 'Study', model: 'Local fixture' }],
      sessions: [{ id: 'research', projectId: 'study', name: 'Working conversation' }] };
    if (command === 'native_send') {
      assert.deepEqual(args, {projectId:'study', sessionId:'research', prompt:'Workspace test message'});
      for (const [kind, payload] of [['run.started', {message:{role:'user',content:args.prompt}}], ['run.completed', {}]]) {
        chatEvents.push({version:1, session_id:'research', run_id:'r1', task_id:'r1', bot_id:'chief', seq:chatEvents.length+1, kind, payload});
      }
      return {runId:'r1'};
    }
    if (command === 'native_replay') return {highWater:chatEvents.length, events:chatEvents.slice(args.after)};
    if (command === 'native_attachment_import') return {project:'study', name:'measurement.csv', version:1, sha256:'b'.repeat(64)};
    if (command === 'native_engineering_v2_capabilities') return [];
    if (command === 'native_engineering_v2_receipts') return [];
    if (command === 'native_notebook_create') {
      assert.equal(args.projectId, 'study');
      assert.equal(args.cells[0].source, 'print(42)');
      throw new Error('Notebook fixture is unavailable.');
    }
    if (['native_notebook_list','native_compute_list_targets','native_blob_list'].includes(command)) {
      assert.equal(args.projectId, 'study');
      return [];
    }
    if (command === 'native_plugin_sdk_discover') return [{manifest, packageSha256:pin.packageSha256,
      installed:{enabled:pluginEnabled, grants, latestInvocation:'checked-run'}}];
    if (command === 'native_plugin_sdk_surface_html') {
      assert.equal(args.projectId, 'study');
      assert.deepEqual(args.request, surfaceRequest);
      assert.ok(pluginEnabled);
      return {manifest, grants, html:guestHtml, packageSha256:pin.packageSha256,
        artifact:{project:'study', name:'plugin-result.json', version:1, sha256:'a'.repeat(64), size:16},
        data:{points:[{frequency_hz:1,gain_db:-3,phase_deg:-45}], cutoff_hz:1, time_constant_s:1, verification:{half_power_error:0}}};
    }
    if (command === 'native_plugin_sdk_set_enabled') {
      assert.deepEqual(args.request, {pin, enabled:false});
      pluginEnabled = false;
      return null;
    }
    if (command === 'native_workspace_state_load') return workspaceSaved || null;
    if (command === 'native_workspace_state_save') {
      assert.equal(args.projectId, 'study');
      if (refuseWorkspaceSave) {
        assert.equal(args.state.layout.split, 'vertical');
        throw new Error('Workspace storage is unavailable.');
      }
      workspaceSaved = args.state;
      return null;
    }
    if (command === 'native_workspace_state_flushed') {
      closeReplies.push(args);
      return true;
    }
    if (command === 'native_list_models') return ['Local fixture'];
    throw new Error('Unexpected workspace invocation: ' + command);
  });
  await workspacePage.addInitScript(() => {
    if (window !== window.top) return;
    const invoke = async (command, args) => {
      const value = await window.workspaceInvoke(command, args);
      if (command === 'native_workspace_state_flushed') window.lastCloseReply = args.requestId;
      return value;
    };
    window.__TAURI__ = { core: {invoke}, event: {listen: async () => () => {}} };
  });
  await workspacePage.goto(entry);
  const chatRoot = workspacePage.locator('#athena-codex');
  const primarySidebar = workspacePage.locator('#ac-sidebar');
  await workspacePage.waitForFunction(() => document.querySelector('#athena-codex').dataset.desktopView === 'conversation');
  assert.equal(await primarySidebar.isVisible(), true);
  for (const name of ['New chat', 'Search', 'Research projects', 'Workspace', 'Plugins & MCP', 'Settings']) {
    assert.equal(await primarySidebar.getByRole('button', {name, exact:true}).count(), 1, name);
  }
  const sidebarSearch = primarySidebar.getByRole('button', {name:'Search', exact:true});
  await sidebarSearch.click();
  const searchPalette = workspacePage.getByRole('dialog', {name:'Command palette'});
  await searchPalette.getByRole('combobox').fill('Working conversation');
  await searchPalette.getByText('Working conversation', {exact:false}).first().waitFor();
  await workspacePage.keyboard.press('Escape');
  assert.equal(await sidebarSearch.evaluate(node => node === document.activeElement), true);
  const chatInput = workspacePage.locator('#ac-prompt-input');
  await chatInput.fill('Unsent research draft');
  await workspacePage.getByRole('button', {name:'Add attachment or tool', exact:true}).click();
  await workspacePage.getByRole('button', {name:'Attach file', exact:true}).click();
  await workspacePage.locator('button').filter({hasText:'Replace measurement.csv'}).waitFor({state:'attached'});
  assert.ok(workspaceCalls.has('native_attachment_import'));
  await workspacePage.getByRole('button', {name:'Open side view', exact:true}).click();
  const chatTabs = workspacePage.getByRole('navigation', {name:'Research inspector tabs'});
  for (const [width, height] of [[1024,684], [1280,800], [1440,900], [1536,989], [1920,1080]]) {
    await workspacePage.setViewportSize({width, height});
    for (const theme of ['light', 'dark']) {
      await workspacePage.emulateMedia({colorScheme:theme});
      await workspacePage.waitForFunction(value => document.querySelector('#athena-codex').dataset.theme === value, theme);
      for (const [name, state] of [['Results', 'artifacts'], ['Flow', 'workflow']]) {
        await chatInput.focus();
        await chatTabs.getByRole('button', {name, exact:true}).click();
        assert.equal(await chatRoot.getAttribute('data-chat-panel'), state, `${width} ${theme}: ${state}`);
        assert.equal(await chatInput.inputValue(), 'Unsent research draft');
        assert.ok(await workspacePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), `${width} ${theme}: ${state} overflow`);
      }
    }
  }
  await workspacePage.setViewportSize({width:1280,height:900});
  await primarySidebar.getByRole('button', {name:'Workspace', exact:true}).click();
  assert.equal(await chatRoot.getAttribute('data-desktop-view'), 'workspace');
  assert.equal(await chatInput.inputValue(), 'Unsent research draft');
  await workspacePage.getByRole('button', {name:'Back to conversation', exact:true}).click();
  assert.equal(await chatInput.inputValue(), 'Unsent research draft');
  await workspacePage.getByRole('button', {name:'Add attachment or tool', exact:true}).click();
  await workspacePage.getByRole('button', {name:'Replace measurement.csv', exact:true}).waitFor();
  await workspacePage.keyboard.press('Escape');
  await primarySidebar.getByRole('button', {name:'Workspace', exact:true}).click();
  await workspacePage.locator('[data-athena-action="new-notebook"]').waitFor({state:'attached'});
  const product = workspacePage.locator('.ac-product-workspace');
  const shellInspector = product.locator('[data-athena-slot="inspector"]');
  const inspectorToggle = product.locator('[data-athena-action="toggle-panel"][data-athena-panel="inspector"]');
  assert.equal(await product.locator('[data-athena-component="split-pane"]:visible').count(), 1);
  for (const [width, height] of [[1024,684], [1280,800], [1440,900], [1536,989], [1920,1080]]) {
    await workspacePage.setViewportSize({width, height});
    for (const theme of ['light', 'dark']) {
      await workspacePage.emulateMedia({colorScheme: theme});
      await workspacePage.waitForFunction(value => document.querySelector('#athena-codex').dataset.theme === value, theme);
      assert.equal(await product.locator('[data-athena-slot="activity-bar"]:visible').count(), 1, `${width} ${theme}: activity rail`);
      assert.equal(await workspacePage.locator('#ac-sidebar').isVisible(), false, `${width} ${theme}: legacy sidebar`);
      assert.ok(await workspacePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), `${width} ${theme}: page overflow`);
      assert.ok(await product.evaluate(node => node.scrollWidth <= node.clientWidth + 1 && node.firstElementChild.scrollWidth <= node.firstElementChild.clientWidth + 1), `${width} ${theme}: workspace overflow`);
      const visible = await shellInspector.isVisible();
      await inspectorToggle.click();
      assert.equal(await shellInspector.isVisible(), !visible, `${width} ${theme}: inspector toggle`);
      await inspectorToggle.click();
      assert.equal(await shellInspector.isVisible(), visible, `${width} ${theme}: inspector restore`);
    }
  }
  await workspacePage.setViewportSize({width: 1280, height: 900});
  const wideInspectorVisible = await shellInspector.isVisible();
  await workspacePage.setViewportSize({width: 1024, height: 684});
  assert.equal(await shellInspector.isVisible(), false, 'narrow inspector starts closed');
  await inspectorToggle.click();
  assert.equal(await shellInspector.isVisible(), true, 'narrow inspector opens');
  await workspacePage.setViewportSize({width: 1280, height: 900});
  await workspacePage.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await shellInspector.isVisible(), wideInspectorVisible, 'narrow overlay preserves wide inspector preference');
  await product.getByText('Add notebook…', {exact: true}).click();
  await product.getByLabel('First notebook cell (Python)').fill('print(42)');
  await product.getByRole('button', {name: 'New notebook', exact: true}).click();
  await product.getByText('Notebook fixture is unavailable.', {exact: true}).waitFor();
  assert.ok(workspaceCalls.has('native_notebook_create'));
  await workspacePage.getByText('Compute jobs', {exact: true}).waitFor({state:'attached'});
  assert.equal(await workspacePage.locator('#athena-codex').getAttribute('data-desktop-view'), 'workspace');
  await workspacePage.getByRole('button', {name: 'Back to conversation', exact: true}).click();
  assert.equal(await workspacePage.locator('#athena-codex').getAttribute('data-desktop-view'), 'conversation');
  for (const [width, height] of [[1024,684], [1280,800], [1440,900], [1536,989], [1920,1080]]) {
    await workspacePage.setViewportSize({width, height});
    for (const theme of ['light', 'dark']) {
      await workspacePage.emulateMedia({colorScheme: theme});
      await workspacePage.waitForFunction(value => document.querySelector('#athena-codex').dataset.theme === value, theme);
      assert.equal(await primarySidebar.isVisible(), true, `${width} ${theme}: conversation sidebar`);
      assert.equal(await product.locator('[data-athena-slot="activity-bar"]:visible').count(), 0, `${width} ${theme}: conversation rail`);
      assert.ok(await workspacePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), `${width} ${theme}: conversation overflow`);
    }
  }
  await workspacePage.setViewportSize({width: 1280, height: 900});
  await primarySidebar.getByRole('button', {name: 'Workspace', exact: true}).click();
  assert.equal(await workspacePage.locator('#athena-codex').getAttribute('data-desktop-view'), 'workspace');
  await workspacePage.locator('[data-athena-action="new-notebook"]').waitFor({state:'attached'});
  await product.getByRole('button', {name: 'Datasets', exact: true}).click();
  await workspacePage.getByRole('button', {name:'Manage datasets'}).click();
  await workspacePage.getByRole('button', {name:'Import dataset…'}).waitFor();
  await workspacePage.locator('#ac-prompt-input').fill('Workspace test message');
  await workspacePage.getByRole('button', {name:'Workspace',exact:true}).click();
  await workspacePage.locator('.ac-product-workspace').getByRole('button', {name:'Conversations', exact:true}).click();
  await workspacePage.locator('.ac-product-workspace').getByRole('button', {name:'Working conversation', exact:true}).click();
  const dockedChat = workspacePage.locator('.ac-product-workspace');
  await dockedChat.getByLabel('Conversation draft').fill('Workspace test message');
  await dockedChat.getByRole('button', {name:'Send',exact:true}).click();
  await dockedChat.getByLabel('primary pane').getByText('Workspace test message', {exact:true}).waitFor();
  assert.equal(await dockedChat.getByLabel('Conversation draft').inputValue(), '');
  assert.equal(await workspacePage.locator('#ac-prompt-input').inputValue(), 'Workspace test message');
  const pluginDetails = dockedChat.locator('details').filter({has:workspacePage.locator('summary').filter({hasText:/^Plugins$/})});
  await dockedChat.getByRole('button', {name:'Plugins', exact:true}).click();
  await pluginDetails.getByRole('button', {name:'Open results in workspace'}).click();
  const pluginFrame = dockedChat.locator('[role=tabpanel] iframe[title="rc-circuit-analyzer / results"]');
  await pluginFrame.waitFor({state:'attached'});
  assert.equal(await pluginFrame.getAttribute('sandbox'), 'allow-scripts');
  const pluginTab = dockedChat.getByRole('tab', {name:'rc-circuit-analyzer · results', exact:true});
  await pluginTab.click({button:'right'});
  assert.deepEqual(workspaceErrors, []);
  const popup = dockedChat.locator('[data-athena-component="editor-menu"]');
  assert.equal(await dockedChat.locator('[data-athena-action="pin-tab"]').isVisible(), true,
    JSON.stringify(await popup.evaluate(node => ({html:node.outerHTML, open:node.matches(':popover-open'), display:getComputedStyle(node).display}))));
  await dockedChat.getByRole('button', {name:'Pin rc-circuit-analyzer · results',exact:true}).waitFor();
  await workspacePage.keyboard.press('Escape');
  await pluginTab.focus();
  await workspacePage.keyboard.press('Shift+F10');
  await dockedChat.getByRole('button', {name:'Pin rc-circuit-analyzer · results',exact:true}).waitFor();
  await workspacePage.keyboard.press('Escape');
  await dockedChat.getByRole('button', {name:'Tab actions',exact:true}).click();
  await dockedChat.getByRole('button', {name:'Pin rc-circuit-analyzer · results',exact:true}).click();
  const guest = pluginFrame.contentFrame();
  await guest.getByRole('button', {name:'Send selection to Agent'}).click();
  await workspacePage.waitForFunction(() => document.querySelector('#ac-prompt-input').value.includes('Bode response at 1 Hz'));
  const selection = JSON.parse((await workspacePage.locator('#ac-prompt-input').inputValue()).split('\n\n').at(-1));
  assert.equal(selection.projectId, 'study');
  assert.equal(selection.sha256, 'a'.repeat(64));
  assert.equal(selection.provenance.sourceId, 'rc-circuit-analyzer/results');
  assert.deepEqual(selection.range, [1,1]);
  await workspacePage.getByRole('button', {name:'Workspace',exact:true}).click();
  await dockedChat.getByRole('button', {name: 'Split view', exact:true}).click();
  await workspacePage.getByRole('button', {name: 'Split side by side'}).click();
  const divider = dockedChat.getByRole('separator', {name: 'Resize split editors'});
  assert.equal(await divider.getAttribute('aria-valuenow'), '50');
  await divider.focus();
  await divider.press('ArrowRight');
  assert.equal(await divider.getAttribute('aria-valuenow'), '55');
  await divider.press('Escape');
  assert.equal(await divider.getAttribute('aria-valuenow'), '50');
  refuseWorkspaceSave = true;
  await dockedChat.getByRole('button', {name: 'Split view', exact:true}).click();
  await workspacePage.getByRole('button', {name: 'Split top and bottom'}).click();
  const requestClose = requestId => workspacePage.evaluate(detail => {
    window.dispatchEvent(new CustomEvent('athena-workspace-flush', { detail }));
  }, requestId);
  await requestClose('failed-save');
  await workspacePage.getByText('Workspace storage is unavailable.', {exact: true}).waitFor();
  await workspacePage.waitForFunction(() => !document.querySelector('.ac-product-workspace').inert);
  assert.deepEqual(closeReplies, [{ requestId: 'failed-save', saved: false }]);
  refuseWorkspaceSave = false;
  await requestClose('retry-save');
  await workspacePage.getByText('Workspace storage is unavailable.', {exact: true}).waitFor({state: 'hidden'});
  await workspacePage.waitForFunction(() => window.lastCloseReply === 'retry-save');
  assert.deepEqual(closeReplies, [{ requestId: 'failed-save', saved: false }, { requestId: 'retry-save', saved: true }]);
  for (const cmd of ['native_notebook_list','native_compute_list_targets','native_blob_list']) assert.ok(workspaceCalls.has(cmd), cmd);
  await workspacePage.reload();
  await primarySidebar.getByRole('button', {name:'Workspace', exact:true}).click();
  await pluginFrame.waitFor({state:'attached'});
  await dockedChat.getByRole('button', {name:'Plugins', exact:true}).click();
  await pluginDetails.getByRole('button', {name:'Disable'}).click();
  await pluginFrame.waitFor({state:'detached'});
  assert.equal(await dockedChat.getByRole('tab', {name:'rc-circuit-analyzer · results',exact:true}).count(), 0);
  assert.ok(workspaceCalls.has('native_plugin_sdk_surface_html'));
  assert.deepEqual(workspaceErrors, []);
  await workspacePage.close();

  if (evidence) {
    await writeFile(join(evidence, 'report.json'), JSON.stringify({
      source: 'native.html', host: 'controlled invoke/listen boundary in Chromium', browser: browser.version(),
      editionHashes:Object.fromEntries([...archivedEditions.values()].map(({receipt})=>[receipt.name,receipt.sha256])),
      assetHashes: Object.fromEntries([...assets].map(([name, asset]) => [name, createHash('sha256').update(asset.bytes).digest('hex')])),
      captures
    }, null, 2) + '\n');
  }
  console.log('Native desktop browser verified provider settings, Team receipts, publications, research, measurement schedules, project skills, and read-only Pi archives.');
} finally {
  await browser.close();
  await new Promise(resolve=>server.close(resolve));
}
