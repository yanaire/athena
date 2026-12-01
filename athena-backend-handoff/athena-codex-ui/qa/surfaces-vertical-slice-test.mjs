/* End-to-End Vertical Integration Slice for Athena Surfaces (Requirement #15):
 * Real CSV MCP execution -> Inline Surface -> Results Inspector (Explorer + Detail)
 * -> Expanded Multi-Tab Workspace -> Interactive Data Selection -> Bot Re-request
 * -> New Result Publication (v2, non-overwriting) -> Real Host Restart & Reload Restoration. */
import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';
import { createFixture, inputs, prompts } from './chat-browser-fixture.mjs';

const require = createRequire(new URL('./package.json', import.meta.url));
const { chromium } = require('playwright');

const evidenceDir = process.argv[2] ? resolve(process.argv[2]) : null;
if (evidenceDir) await mkdir(evidenceDir, { recursive: true });

let lastCsvFileId = null;
let rerunPromptSeen = null;

// Real controlled provider responder driving BOTH Turn 1 (CSV + RC MCP) and
// Turn 2 (selection-driven CSV MCP re-run publishing a brand-new artifact without overwriting v1).
async function surfacesResponder({ coordinator, input, outputs }) {
  if (coordinator && input.startsWith(prompts.compare)) {
    const files = [...input.matchAll(/\{"fileId":"([^"]+)","name":"([^"]+)"\}/g)]
      .map(m => ({ id: m[1], name: m[2] }));
    const csv = files.find(f => f.name === 'measurements.csv');
    const rc = files.find(f => f.name === 'circuit.json');
    assert.ok(csv && rc, 'Turn 1 must grant both measurements.csv and circuit.json');
    lastCsvFileId = csv.id;
    if (!outputs.length) {
      return { name: 'spawn_agent', args: { title: 'Summarize voltage measurements', prompt: 'Calculate the measurement_mV column from the granted CSV.', fileIds: [csv.id] } };
    }
    if (outputs.length === 1) {
      return { name: 'spawn_agent', args: { title: 'Calculate the RC response', prompt: 'Calculate the ideal RC step response from the granted circuit JSON.', fileIds: [rc.id] } };
    }
    if (outputs.length === 2) return { name: 'wait_for_agents', args: {} };
    return 'Both initial calculations completed. Voltage mean is 19 mV; RC time constant is 0.001 s.';
  }

  if (coordinator && input.startsWith('Re-run analysis on statistics.json')) {
    rerunPromptSeen = input;
    assert.ok(lastCsvFileId, 'Original CSV file grant must be available for non-overwriting re-run');
    if (!outputs.length) {
      return { name: 'spawn_agent', args: { title: 'Re-run measurement_mV (exclude missing)', prompt: 'Re-run calculate_csv on measurement_mV without overwriting v1.', fileIds: [lastCsvFileId] } };
    }
    if (outputs.length === 1) return { name: 'wait_for_agents', args: {} };
    return 'Re-run analysis completed and published a new statistics.json edition without overwriting the prior version.';
  }

  if (!coordinator) {
    const rc = input.includes('ideal RC step response');
    if (!outputs.length) {
      return { name: rc ? 'calculate_rc_response' : 'calculate_csv', args: rc ? {} : { column: 'measurement_mV' } };
    }
    const result = JSON.parse(outputs[0]);
    assert.ok(result.artifact?.id, 'Real MCP execution must publish an immutable artifact');
    return rc ? 'Saved RC step response (0.001 s).' : 'Saved CSV measurement statistics (mean 19 mV).';
  }

  return 'Acknowledged.';
}

const fixture = await createFixture(surfacesResponder);
await fixture.createConversation('Surfaces Vertical Slice');

const consoleErrors = [];
const pageErrors = [];
const checks = [];
let hostRestarting = false;

async function snap(page, name) {
  if (!evidenceDir) return;
  await page.waitForTimeout(160);
  await page.screenshot({ path: join(evidenceDir, name) });
}

let browser;
try {
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await context.newPage();
  page.on('pageerror', err => pageErrors.push(String(err)));
  page.on('console', msg => {
    if (msg.type() !== 'error') return;
    const text = msg.text();
    if (hostRestarting && /ERR_CONNECTION_REFUSED|Failed to load resource/i.test(text)) return;
    consoleErrors.push(text);
  });

  await page.goto(fixture.origin, { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => {
    const s = window.AthenaApp?.getState();
    return s?.piConnected && s.workspace?.mode === 'runtime' && s.workspace.taskManagerConnected && s.workspace.sessionBound !== false;
  });

  // ── 1. Real CSV + RC MCP Execution -> Inline Surface Cards ──
  await page.locator('.acm-file-input').setInputFiles(inputs);
  await page.locator('#ac-prompt-input').fill(prompts.compare);
  await page.getByRole('button', { name: 'Send message', exact: true }).click();
  await page.waitForFunction(() => {
    const s = window.AthenaApp?.getState();
    return s?.busy === false && (s.workspace?.artifacts?.length || 0) >= 2;
  }, null, { timeout: 30000 });

  await page.locator('.asr-inline-card').first().waitFor({ state: 'visible', timeout: 10000 });
  const inlineCount = await page.locator('.asr-inline-card').count();
  assert.ok(inlineCount >= 2, 'Expected Inline Surface cards for published CSV and RC artifacts, got ' + inlineCount);
  assert.match(await page.locator('.asr-inline-strip').first().textContent(), /Integrity Verified/);
  await snap(page, 'surfaces-01-inline-and-inspector.png');
  checks.push('Step 1 PASS: Real CSV + RC MCP execution rendered verified Inline Surface cards in chat');

  // Record initial v1 statistics artifact ID & SHA-256
  const initialArtifacts = await page.evaluate(() =>
    (window.AthenaApp.getState().workspace.artifacts || []).map(a => ({ id: a.id, name: a.file?.name || a.title, sha256: a.file?.sha256, version: a.version }))
  );
  const v1Stats = initialArtifacts.find(a => a.name === 'statistics.json');
  assert.ok(v1Stats?.id && v1Stats?.sha256, 'Initial statistics.json publication receipt must exist');

  // ── 2. Inline Surface -> Results Inspector (Detail + Explorer separation) ──
  await page.locator('.asr-inline-card', { hasText: 'statistics.json' }).locator('[data-asr-inline-action="inspect"]').click();
  await page.locator('[data-asr-kind="csv-statistics"]').waitFor({ state: 'visible', timeout: 10000 });
  await snap(page, 'surfaces-02-results-detail-interactive.png');

  // Switch to Explore results mode and verify both session artifacts are browsable
  await page.locator('[data-awv-action="results-view"][data-awv-value="explorer"]').click();
  await page.locator('[data-awv-explorer]').waitFor({ state: 'visible' });
  const explorerText = await page.locator('[data-awv-explorer]').textContent();
  assert.match(explorerText, /statistics\.json/);
  assert.match(explorerText, /rc-response\.json/);
  assert.match(explorerText, /Integrity Verified/);
  await snap(page, 'surfaces-03-results-explorer.png');
  checks.push('Step 2 PASS: Results Inspector cleanly separates Result Explorer list from Selected Result Detail');

  // ── 3. Open Multiple Surfaces Simultaneously in Expanded Multi-Tab Workspace ──
  await page.locator('[data-awv-explorer] .awv-explorer-row', { hasText: 'statistics.json' }).locator('[data-awv-explore-tab]').click();
  await page.locator('#ac-surface-workspace-slot .asw-shell').waitFor({ state: 'visible' });
  // Open second tab (rc-response.json) cleanly from Explorer
  await page.locator('[data-asw-action="exit-workspace"]').click();
  await page.locator('[data-awv-explorer] .awv-explorer-row', { hasText: 'rc-response.json' }).locator('[data-awv-explore-tab]').click();
  await page.locator('#ac-surface-workspace-slot .asw-tab').nth(1).waitFor({ state: 'visible' });
  assert.equal(await page.locator('#ac-surface-workspace-slot .asw-tab').count(), 2, 'Two Surface tabs must be open simultaneously');

  // Enable Side-by-Side Compare mode and verify independent local layout (zoom) with ZERO approval prompts
  await page.locator('[data-asw-action="toggle-compare"]').click();
  await page.locator('[data-asw-pane="secondary"]').waitFor({ state: 'visible' });
  await page.locator('[data-asw-pane="primary"] [data-asr-layout="zoom-in"]').click();
  const primaryZoom = await page.locator('[data-asw-pane="primary"] .asr-zoom-val').textContent();
  const secondaryZoom = await page.locator('[data-asw-pane="secondary"] .asr-zoom-val').textContent();
  assert.equal(primaryZoom, '115%');
  assert.equal(secondaryZoom, '100%', 'Per-view layout zoom in primary pane must not mutate secondary pane');
  assert.equal(await page.locator('[data-aw-approval-dialog]:not([hidden])').count(), 0, 'Local GUI zoom must never trigger approval dialogs');
  await snap(page, 'surfaces-04-expanded-multitab-compare.png');
  checks.push('Step 3 PASS: Multi-Tab Expanded Workspace opens 2 surfaces simultaneously with side-by-side compare & isolated local layout');

  // ── 4. Interactive Data Selection -> Bot Re-request -> New Non-Overwriting Publication ──
  // Click column bar measurement_mV & condition filter Exclude missing in the statistics pane
  const statsPane = page.locator('#ac-surface-workspace-slot [data-asr-kind="csv-statistics"]');
  await statsPane.locator('[data-asr-select-col="measurement_mV"]').first().click();
  await statsPane.locator('[data-asr-condition-val="exclude"]').click();
  await statsPane.locator('[data-asr-selection-bar]').waitFor({ state: 'visible' });
  assert.match(await statsPane.locator('[data-asr-selection-bar]').textContent(), /measurement_mV/);
  assert.match(await statsPane.locator('[data-asr-selection-bar]').textContent(), /missing_handling=exclude/);
  await snap(page, 'surfaces-05-selection-context-bar.png');

  // Trigger real Bot re-run with selected context
  await statsPane.locator('[data-asr-action="rerun-selection"]').click();
  await page.waitForFunction((prevCount) => {
    const s = window.AthenaApp?.getState();
    return s?.busy === false && (s.workspace?.artifacts?.length || 0) > prevCount;
  }, initialArtifacts.length, { timeout: 30000 });

  assert.ok(rerunPromptSeen, 'Real host must receive the selection-grounded re-run prompt');
  assert.match(rerunPromptSeen, /column\(s\): measurement_mV/);
  assert.match(rerunPromptSeen, /missing_handling=exclude/);
  assert.match(rerunPromptSeen, new RegExp(v1Stats.sha256.slice(0, 12)));

  const postRerunArtifacts = await page.evaluate(() =>
    (window.AthenaApp.getState().workspace.artifacts || []).map(a => ({ id: a.id, name: a.file?.name || a.title, sha256: a.file?.sha256 }))
  );
  const statsEditions = postRerunArtifacts.filter(a => a.name === 'statistics.json');
  assert.ok(statsEditions.length >= 2, 'Re-run must publish a brand-new statistics.json edition without overwriting v1');
  assert.ok(statsEditions.some(a => a.id === v1Stats.id && a.sha256 === v1Stats.sha256), 'Original v1 statistics.json artifact must remain intact');
  assert.ok(statsEditions.some(a => a.id !== v1Stats.id), 'New re-run artifact must have a distinct immutable artifact ID');
  checks.push('Step 4 PASS: Interactive selection dispatched real Bot re-run and published a new non-overwriting statistics.json edition');

  // Re-open Expanded Workspace with the new v2 statistics tab alongside v1 before testing restart!
  const v2Stats = statsEditions.find(a => a.id !== v1Stats.id);
  await page.locator('#ac-inspector-nav [data-inspector-tab="results"]').click();
  await page.locator('[data-awv-action="results-view"][data-awv-value="explorer"]').click();
  await page.locator(`[data-awv-explore-tab="${v2Stats.id}"]`).click();
  await page.locator('#ac-surface-workspace-slot .asw-tab').nth(2).waitFor({ state: 'visible' });
  assert.equal(await page.locator('#ac-surface-workspace-slot .asw-tab').count(), 3, '3 tabs (v1 stats, rc, v2 stats) open before restart');

  // ── 5. Real Host Restart + Browser Reload Restoration ──
  hostRestarting = true;
  await fixture.stopHost();
  await fixture.startHost();
  await page.reload({ waitUntil: 'domcontentloaded' });
  hostRestarting = false;
  await page.waitForFunction(() => {
    const s = window.AthenaApp?.getState();
    return s?.piConnected && s.workspace?.mode === 'runtime' && s.workspace.taskManagerConnected
      && (s.workspace.artifacts?.length || 0) >= 3 && s.surfaceWorkspace?.open === true;
  }, null, { timeout: 30000 });

  await page.locator('#ac-surface-workspace-slot .asw-shell').waitFor({ state: 'visible' });
  assert.equal(await page.locator('#ac-surface-workspace-slot .asw-tab').count(), 3, 'All 3 open Surface tabs must restore after real host restart + reload');
  await page.locator('#ac-surface-workspace-slot [data-asr-kind="csv-statistics"]').first().waitFor({ state: 'visible', timeout: 10000 });
  assert.match(await page.locator('#ac-surface-workspace-slot').textContent(), /measurement_mV/);
  await snap(page, 'surfaces-06-restored-after-restart.png');
  await page.evaluate(() => { document.getElementById('athena-codex').dataset.theme = 'dark'; });
  await snap(page, 'surfaces-07-dark-workspace.png');
  checks.push('Step 5 PASS: Real host restart + reload restored conversation, all non-overwritten publications, and all 3 Expanded Surface Workspace tabs (light & dark)');

  assert.equal(pageErrors.length, 0, 'Zero page errors expected: ' + pageErrors.join('; '));
  assert.equal(consoleErrors.length, 0, 'Zero console errors expected: ' + consoleErrors.join('; '));

  const report = {
    status: 'passed',
    host: 'runtime/server.ts',
    workers: ['athena-measurements', 'athena-circuits'],
    v1ArtifactId: v1Stats.id,
    v2ArtifactId: v2Stats.id,
    checks,
    pageErrors,
    consoleErrors
  };
  if (evidenceDir) await writeFile(join(evidenceDir, 'surfaces-vertical-slice-report.json'), JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report, null, 2));
} catch (err) {
  console.error('[surfaces-vertical-slice] FAILED:', err.message);
  console.error('[rerunPromptSeen]', rerunPromptSeen);
  console.error('[fixture.calls]', fixture.calls);
  console.error('[fixture.failures]', fixture.failures);
  try {
    const snapState = await browser?.contexts()[0]?.pages()[0]?.evaluate(() => {
      const s = window.AthenaApp?.getState();
      return {
        busy: s?.busy,
        draft: document.querySelector('#ac-prompt-input')?.value,
        artifactsCount: s?.workspace?.artifacts?.length,
        artifacts: (s?.workspace?.artifacts || []).map(a => ({ id: a.id, name: a.file?.name || a.title })),
        run: s?.workspace?.run,
        workspaceOpen: s?.surfaceWorkspace?.open
      };
    });
    console.error('[liveState]', JSON.stringify(snapState, null, 2));
  } catch {}
  if (pageErrors.length) console.error('[pageErrors]', pageErrors);
  if (consoleErrors.length) console.error('[consoleErrors]', consoleErrors);
  throw err;
} finally {
  await browser?.close();
  await fixture.close();
}
