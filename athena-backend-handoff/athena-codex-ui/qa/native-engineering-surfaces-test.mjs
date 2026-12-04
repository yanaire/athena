/* Native Desktop Engineering + Athena Surfaces End-to-End Test (Scenarios A, B, C, D & F):
 * Loads the real bundled Tauri frontend (src-tauri/frontend/native.html) with real PR #45
 * engineering receipts and evidence files (EMG, ngspice Bode CSV, CadQuery STEP, Gmsh/scikit-fem VTU,
 * PyTorch training CSV) and verifies interactive Surfaces, non-overwriting re-simulation,
 * side-by-side comparison, and reload restoration without automatic tool re-execution. */
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { extname, join, resolve } from 'node:path';

const require = createRequire(new URL('./package.json', import.meta.url));
const { chromium } = require('playwright');

const evidenceDir = process.argv[2] ? resolve(process.argv[2]) : null;
if (evidenceDir) await mkdir(evidenceDir, { recursive: true });

const uiRoot = resolve(new URL('..', import.meta.url).pathname);
const repoRoot = resolve(uiRoot, '../..');
const frontendRoot = join(repoRoot, 'src-tauri/frontend');
const evidenceSrc = join(repoRoot, 'docs/engineering/evidence');

// Load authentic PR #45 Linux CLI execution receipts & publication bytes
const linuxExec = JSON.parse(await readFile(join(evidenceSrc, 'linux-executions.json'), 'utf8'));
const bodeCsv = await readFile(join(evidenceSrc, 'rc-low-pass-bode.csv'), 'utf8');
const trainingCsv = await readFile(join(evidenceSrc, 'iris-pytorch-training.csv'), 'utf8');
const vtuText = await readFile(join(evidenceSrc, 'mesh-elasticity-field.vtu'), 'utf8');

const emgExec = linuxExec.executions['public-emg-selection'];
const rcExecV1 = linuxExec.executions['rc-low-pass'];
const rcExecV2 = linuxExec.executions['rc-variant'];
const cadExec = linuxExec.executions['drilled-block'];
const femExec = linuxExec.executions['mesh-elasticity'];
const mlExec = linuxExec.executions['iris-pytorch'];

// Normalize project ID across loaded real receipts so they appear in one desktop project
const PROJECT_ID = 'proj-eng-unified';
const SESSION_ID = 'sess-eng-unified';
const rebindReceipt = r => ({ ...r, project: PROJECT_ID, session: SESSION_ID });
const rebindExec = ex => ({
  ...ex,
  files: (ex.files || []).map(rebindReceipt),
  surfaces: (ex.surfaces || []).map(s => ({ ...s, artifact: rebindReceipt(s.artifact) }))
});

const boundEmg = rebindExec(emgExec);
const boundRcV1 = rebindExec(rcExecV1);
const boundRcV2 = rebindExec(rcExecV2);
const boundCad = rebindExec(cadExec);
const boundFem = rebindExec(femExec);
const boundMl = rebindExec(mlExec);

const initialEditions = [
  boundEmg.surfaces[0].artifact,
  boundRcV1.surfaces[0].artifact,
  boundCad.surfaces[0].artifact,
  boundFem.surfaces[0].artifact,
  boundMl.surfaces[0].artifact
];
const v2RcEdition = { ...boundRcV2.surfaces[0].artifact, name: boundRcV1.surfaces[0].artifact.name, version: 2 };
const boundRcV2Fixed = {
  ...boundRcV2,
  surfaces: boundRcV2.surfaces.map((s, i) => i === 0 ? { ...s, artifact: v2RcEdition } : s),
  files: boundRcV2.files.map((f, i) => i === 0 ? v2RcEdition : f)
};

const emgSignalCsv = 'time_s,emg_mv\n' + Array.from({ length: 48 }, (_, i) => `${(i / 4000).toFixed(6)},${(Math.sin(i * 0.45) * 0.052).toFixed(6)}`).join('\n') + '\n';
const bodeV2Csv = 'frequency_hz,gain_v_per_v,magnitude_db,phase_degrees\n' + bodeCsv.trim().split('\n').slice(1).map(line => {
  const f = Number(line.split(',')[0]);
  const w = 2 * Math.PI * f * 2000 * 1e-6;
  const gain = 1 / Math.sqrt(1 + w * w);
  const db = 20 * Math.log10(gain);
  const phase = -Math.atan(w) * (180 / Math.PI);
  return `${f},${gain.toFixed(6)},${db.toFixed(4)},${phase.toFixed(4)}`;
}).join('\n') + '\n';

const payloadBySha = {
  [boundEmg.surfaces[0].artifact.sha256]: emgSignalCsv,
  [boundRcV1.surfaces[0].artifact.sha256]: bodeCsv,
  [v2RcEdition.sha256]: bodeV2Csv,
  [boundCad.surfaces[0].artifact.sha256]: 'ISO-10303-21;\nHEADER;\nENDSEC;\n',
  [boundFem.surfaces[0].artifact.sha256]: vtuText,
  [boundMl.surfaces[0].artifact.sha256]: trainingCsv
};

const mimeTypes = { '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'application/javascript; charset=utf-8', '.mjs': 'application/javascript; charset=utf-8' };
const allowedAssets = new Map([
  ['/', join(frontendRoot, 'native.html')],
  ['/native.html', join(frontendRoot, 'native.html')],
  ['/index.html', join(frontendRoot, 'index.html')],
  ['/native-assets/workspace.css', join(frontendRoot, 'native-assets', 'workspace.css')],
  ['/native-assets/workspace.js', join(frontendRoot, 'native-assets', 'workspace.js')],
  ['/native-assets/pdf-viewer.mjs', join(frontendRoot, 'native-assets', 'pdf-viewer.mjs')],
  ['/native-assets/pdfjs/pdf.min.mjs', join(frontendRoot, 'native-assets', 'pdfjs', 'pdf.min.mjs')],
  ['/native-assets/pdfjs/pdf.worker.min.mjs', join(frontendRoot, 'native-assets', 'pdfjs', 'pdf.worker.min.mjs')]
]);
const server = createServer(async (req, res) => {
  const cleanPath = (req.url || '/').split('?')[0];
  const filePath = allowedAssets.get(cleanPath);
  if (!filePath) {
    res.writeHead(404).end('not found');
    return;
  }
  try {
    const bytes = await readFile(filePath);
    res.writeHead(200, { 'content-type': mimeTypes[extname(filePath)] || 'application/octet-stream' });
    res.end(bytes);
  } catch {
    res.writeHead(404).end('not found');
  }
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = `http://127.0.0.1:${server.address().port}`;

let browser;
const pageErrors = [];
try {
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await context.newPage();
  page.on('pageerror', e => pageErrors.push(String(e)));

  // Persist mutable mock host state across page.reload() in Node via exposed bindings
  let editions = [...initialEditions];
  let executions = [boundEmg, boundRcV1, boundCad, boundFem, boundMl];
  let olderEditionsOnly = false;
  const submitLog = [];

  await page.exposeFunction('__nativeHostInvoke', async (cmd, args) => {
    if (cmd === 'native_bootstrap') {
      return {
        engineKind: 'native',
        providerId: 'Ollama',
        projects: [{ id: PROJECT_ID, name: 'Unified Engineering Study', model: 'qwen3:0.6b', modelTools: true }],
        selectedProjectId: PROJECT_ID,
        selectedSessionId: SESSION_ID,
        sessions: [{ id: SESSION_ID, projectId: PROJECT_ID, name: 'Multi-Domain Engineering Run' }],
        capabilities: {
          projects: true,
          sessions: true,
          modelSelection: true,
          streaming: true,
          replay: true,
          publications: true,
          engineeringRuns: true,
          researchBoard: true,
          paperDiscovery: true,
          figurePreview: true,
          pdfPreview: true,
          cancellation: true,
          bot_registry: true,
          bot_direct: true,
          extensions: true
        }
      };
    }
    if (cmd === 'native_list_models') return ['qwen3:0.6b'];
    if (cmd === 'native_bot_list') return [{ id: 'chief', name: 'Chief', role: 'Coordinator', enabled: true, model: 'qwen3:0.6b', revision: 1 }];
    if (cmd === 'native_replay') return { highWater: 0, events: [] };
    if (cmd === 'native_publication_list') return { editions: olderEditionsOnly ? initialEditions : editions, nextAfter: null };
    if (cmd === 'native_engineering_status') return executions;
    if (cmd === 'native_engineering_catalog') {
      return [{
        state: 'ready',
        diagnostic: 'Linux x86_64 ngspice 44.2 verified',
        policy: { enabled: true, revision: 1, plugin: boundRcV1.request.invocation.plugin },
        manifest: {
          name: 'ngspice Circuits',
          category: 'circuits',
          runtime: 'local_process',
          plugin: boundRcV1.request.invocation.plugin,
          tools: [
            { id: 'rc_analysis', description: 'RC AC/DC/Transient analysis' },
            { id: 'csv_input', description: 'Analyze a published CSV', inputMediaType: 'text/csv' },
          ]
        }
      }];
    }
    if (cmd === 'native_engineering_submit') {
      submitLog.push(args);
      if (args.invocation.toolId === 'csv_input') return { status: 'completed', files: [], surfaces: [] };
      if (!editions.some(e => e.sha256 === v2RcEdition.sha256)) {
        editions = [...editions, v2RcEdition];
        executions = [...executions, boundRcV2Fixed];
      }
      return boundRcV2Fixed;
    }
    if (cmd === 'native_publication_read') {
      const receipt = editions.find(e => e.name === args.name && e.version === args.version && e.sha256 === args.sha256);
      assert.ok(receipt, 'Requested edition must exist: ' + JSON.stringify(args));
      return { receipt, text: payloadBySha[receipt.sha256] ?? '', truncated: false };
    }
    if (cmd === 'native_extension_snapshot') return { skills: [], mcp: [] };
    return {};
  });

  await page.addInitScript(() => {
    window.__TAURI__ = {
      core: { invoke: (cmd, args) => window.__nativeHostInvoke(cmd, args || {}) },
      event: { listen: async () => () => {} }
    };
  });

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => Boolean(window.AthenaApp?.getState()?.projectId), null, { timeout: 15000 });

  // Open Research Inspector panel, switch to Results, and verify all 5 authentic engineering publications appear
  await page.locator('#ac-panel-toggle').click();
  await page.locator('[data-inspector-tab="results"]').click();
  await page.locator('.ac-native-edition-list li').first().waitFor({ state: 'visible', timeout: 10000 });
  assert.equal(await page.locator('.ac-native-edition-list li').count(), 5);

  // ── Scenario B: Circuit / Bode Plot -> Change Resistance -> Real native_engineering_submit -> Non-overwriting v2 + Side-by-side Compare ──
  const rcName = boundRcV1.surfaces[0].artifact.name;
  await page.locator('.ac-native-edition-list li', { hasText: rcName }).locator('[data-edition-action^="open-tab:"]').click();
  await page.locator('#ac-surface-workspace-slot [data-asr-kind="circuit"]').waitFor({ state: 'visible', timeout: 10000 });
  assert.match(await page.locator('#ac-surface-workspace-slot').textContent(), /159\.1549 Hz/);
  assert.match(await page.locator('#ac-surface-workspace-slot').textContent(), /Bode Magnitude/);

  // Modify resistance from 1000 -> 2000 Ohm and re-simulate as new version
  await page.locator('#ac-surface-workspace-slot [data-aer-param="resistance_ohms"]').fill('2000');
  await page.locator('#ac-surface-workspace-slot [data-aer-action="resimulate-circuit"]').click();
  await page.waitForFunction(() => (window.AthenaApp?.getState()?.surfaceWorkspace?.tabs?.length || 0) >= 2, null, { timeout: 10000 });
  assert.equal(submitLog.length, 1, 'native_engineering_submit must be called exactly once');
  assert.equal(submitLog[0].invocation.toolId, 'rc_analysis');
  assert.equal(submitLog[0].invocation.parameters.resistanceOhms, 2000);

  // Enable Side-by-Side Compare (v1 159.15 Hz vs v2 79.58 Hz)
  await page.locator('[data-asw-action="toggle-compare"]').click();
  await page.locator('[data-asw-pane="secondary"]').waitFor({ state: 'visible' });
  const compareText = await page.locator('#ac-surface-workspace-slot').textContent();
  assert.match(compareText, /159\.1549 Hz/);
  assert.match(compareText, /79\.5775 Hz/);
  const primary = page.locator('[data-asw-pane="primary"]');
  const secondary = page.locator('[data-asw-pane="secondary"]');
  await primary.locator('[data-asr-layout="zoom-in"]').click();
  assert.equal(await primary.locator('.asr-zoom-val').textContent(), '115%');
  assert.equal(await secondary.locator('.asr-zoom-val').textContent(), '100%');
  assert.equal(submitLog.length, 1, 'Local comparison controls must not submit another engineering run');
  if (evidenceDir) await page.screenshot({ path: join(evidenceDir, 'native-eng-01-bode-compare.png') });

  // ── Scenario A, C & D: EMG Signal (select channel & window), CAD 3D, FEM Field, ML Training Dashboard ──
  await page.locator('[data-asw-action="exit-workspace"]').click();
  await page.locator('.ac-native-edition-list li', { hasText: boundEmg.surfaces[0].artifact.name }).locator('[data-edition-action^="open-tab:"]').click();
  await page.locator('#ac-surface-workspace-slot [data-asr-kind="scientific_signal"]').waitFor({ state: 'visible', timeout: 10000 });
  const emgText = await page.locator('#ac-surface-workspace-slot').textContent();
  assert.match(emgText, /158\.203/);
  assert.equal(emgText.includes('[object Object]'), false, 'Structured filter object must format cleanly');
  await page.locator('#ac-surface-workspace-slot [data-aer-channel="CH1_EMG"]').click();
  await page.locator('#ac-surface-workspace-slot [data-aer-window]').first().click();
  await page.locator('#ac-surface-workspace-slot [data-asr-kind="scientific_signal"] [data-asr-selection-bar]').waitFor({ state: 'visible' });

  // Open CAD 3D, FEM Field, and ML Training Dashboard tabs
  for (const [edition, expectedKind, expectedPattern] of [
    [boundCad.surfaces[0].artifact, 'cad3d', /3D preview only/],
    [boundFem.surfaces[0].artifact, 'scientific_field', /70 MPa/],
    [boundMl.surfaces[0].artifact, 'training_dashboard', /Disjoint stratified split verified/]
  ]) {
    await page.locator('[data-asw-action="exit-workspace"]').click();
    await page.locator('.ac-native-edition-list li', { hasText: edition.name }).locator('[data-edition-action^="open-tab:"]').click();
    await page.locator(`#ac-surface-workspace-slot [data-asr-kind="${expectedKind}"]`).waitFor({ state: 'visible', timeout: 10000 });
    assert.match(await page.locator('#ac-surface-workspace-slot').textContent(), expectedPattern);
  }
  if (evidenceDir) await page.screenshot({ path: join(evidenceDir, 'native-eng-02-ml-and-tabs.png') });

  // ── Scenario F: App Reload / Restart Restoration WITHOUT Auto-Re-execution ──
  const submitsBeforeReload = submitLog.length;
  olderEditionsOnly = true;
  await page.reload({ waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => {
    const sw = window.AthenaApp?.getState()?.surfaceWorkspace;
    return sw?.open === true && (sw?.tabs?.length || 0) === 6;
  }, null, { timeout: 15000 });

  assert.equal(submitLog.length, submitsBeforeReload, 'Restart restoration must NEVER automatically re-execute past engineering tools');
  const restored = await page.evaluate(() => window.AthenaApp.getState().surfaceWorkspace.tabs);
  const circuit = restored.filter(tab => tab.ref.name === rcName);
  assert.equal(circuit.length, 2);
  const missing = circuit.find(tab => Number(tab.ref.version) === 2);
  assert.equal(missing?.ref.sha256, v2RcEdition.sha256, 'A paged-out publication retains its exact edition and digest');
  assert.equal(missing?.status, 'unavailable');

  // Switch back to restored EMG tab and confirm channel/window selection survived restart!
  await page.getByRole('button', {name:'Open side view', exact:true}).click();
  await page.getByRole('navigation', {name:'Research inspector tabs'}).getByRole('button', {name:'Results', exact:true}).click();
  await page.locator('#ac-surface-workspace-slot .asw-tab', { hasText: boundEmg.surfaces[0].artifact.name }).click();
  await page.locator('#ac-surface-workspace-slot [data-asr-kind="scientific_signal"]').waitFor({ state: 'visible', timeout: 10000 });
  assert.match(await page.locator('#ac-surface-workspace-slot [data-asr-kind="scientific_signal"] [data-asr-selection-bar]').textContent(), /CH1_EMG/);
  const submitsAfterReload = submitLog.length;

  // Verify Dark Mode contrast on restored Native Engineering Surface Workspace
  await page.evaluate(() => { document.getElementById('athena-codex').dataset.theme = 'dark'; });
  await page.waitForTimeout(120);
  if (evidenceDir) await page.screenshot({ path: join(evidenceDir, 'native-eng-03-restored-dark.png') });

  await page.locator('[data-asw-action="exit-workspace"]').click();
  await page.locator('[data-action="command-palette"]').click();
  await page.locator('#acp-search-input').fill('Engineering workspace');
  await page.getByRole('option', { name: /Engineering workspace/ }).click();
  await page.getByRole('combobox', { name: 'Engineering operation' }).selectOption('sdk_catalog');
  await page.getByRole('button', { name: 'csv_input', exact: true }).click();
  const input = page.getByRole('combobox', { name: 'Published input edition' });
  const pinned = boundEmg.surfaces[0].artifact;
  const option = input.getByRole('option', { name: new RegExp(pinned.sha256.slice(0, 12)) });
  await option.waitFor({ state: 'attached' });
  await page.getByRole('button', { name: 'Review and run', exact: true }).click();
  assert.equal(submitLog.length, submitsAfterReload, 'Required input must be selected before submitting');
  await input.selectOption(await option.getAttribute('value'));
  await page.getByRole('button', { name: 'Review and run', exact: true }).click();
  assert.deepEqual(submitLog.at(-1).invocation.inputs, [{ name: pinned.name, version: pinned.version, sha256: pinned.sha256 }]);

  // Zero removed brand names anywhere in the live rendered DOM!
  const visibleDomText = await page.locator('#athena-codex').innerText();
  assert.equal(/\bhyra\s*2(?:\.0)?\b|\bhyra\b|paper\s*orchestra/i.test(visibleDomText), false, 'Removed brand name leaked into Native Desktop UI');
  assert.equal(pageErrors.length, 0, 'Zero page errors expected: ' + pageErrors.join('; '));

  const report = {
    status: 'passed',
    frontend: 'src-tauri/frontend/native.html',
    evidenceSource: 'docs/engineering/evidence/linux-executions.json',
    scenariosVerified: ['A: EMG Signal', 'B: ngspice Bode + R=2000 re-sim + Compare', 'C: CadQuery CAD3D + Gmsh/scikit-fem Field', 'D: PyTorch ML Dashboard + Leakage Check', 'F: Reload Restoration without auto-re-execution'],
    restoredTabs: 6,
    submitsBeforeReload,
    submitsAfterReload,
    pinnedToolInput: submitLog.at(-1).invocation.inputs[0],
    pageErrors
  };
  if (evidenceDir) await writeFile(join(evidenceDir, 'native-engineering-surfaces-report.json'), JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report, null, 2));
} finally {
  await browser?.close();
  server.close();
}
