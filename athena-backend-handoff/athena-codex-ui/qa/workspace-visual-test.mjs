// Capture the assembled legacy entry using its actual host and normal navigation.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { createFixture, inputs, prompts } from './chat-browser-fixture.mjs';

const directory = resolve(process.env.ATHENA_VISUAL_EVIDENCE ?? 'qa/browser-evidence/surfaces');
const root = fileURLToPath(new URL('../../..', import.meta.url));
const digest = data => createHash('sha256').update(data).digest('hex');
const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
const fixture = await createFixture();
let browser;
try {
  await mkdir(directory, { recursive: true });
  const { sessionId, projectId } = await fixture.createConversation();
  const staged = await fixture.rpc('stageFiles', [sessionId, inputs.map(input =>
    ({ name: input.name, mimeType: input.mimeType, data: input.buffer.toString('base64') }))]);
  await fixture.rpc('pi', [sessionId, { type: 'prompt', id: randomUUID(), message: prompts.compare, fileReferences: staged.fileReferences }]);
  const snapshot = await fixture.waitSnapshot(state => ['succeeded', 'failed', 'cancelled'].includes(state.run.status));
  assert.equal(snapshot.run.status, 'succeeded');
  assert.ok(snapshot.artifacts.length >= 2);
  const statistics = snapshot.artifacts.find(row => row.file?.name === 'statistics.json');
  assert.ok(statistics, 'Expected measured CSV artifact');
  const args = { projectId, sessionId };
  const source = await fixture.rpc('addPaperSource', [{ ...args, artifactId: statistics.id }]);
  const evidence = [{ sourceId: source.sourceId, version: source.version }];
  const title = 'Voltage measurements';
  const paper = await fixture.rpc('createPaper', [{ ...args, title, goal: 'Describe the fixture measurements.', evidence }]);
  const edition = await fixture.rpc('saveDocument', [{ ...args, title, documentId: paper.id, evidence, expectedCurrentVersion: null,
    text: '## Measurement summary\n\nThe synthetic measurement run produced the attached statistics. This is a manually saved QA draft.' }]);
  browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM ? { executablePath: process.env.ATHENA_TEST_CHROMIUM } : {});
  const preview = await readFile(new URL('../athena-preview.html', import.meta.url));
  const screenshots = [], failures = [], unavailable = [];
  const viewports = [[1366, 768], [1440, 900], [1920, 1080], [760, 900]];
  for (const [width, height] of viewports) {
    for (const theme of ['light', 'dark']) {
      const context = await browser.newContext({ viewport: { width, height }, colorScheme: theme, reducedMotion: 'reduce' });
      const page = await context.newPage();
      try {
        page.setDefaultTimeout(8000);
        page.on('pageerror', e => failures.push(e.message));
        await page.goto(fixture.origin);
        await page.locator('#ac-pi-transcript').getByText(/Both calculations completed/).first().waitFor();
        const ui = (method, value) => page.evaluate(([method, value]) => window.AthenaApp[method](value), [method, value]);
        await ui('openSettings', 'appearance');
        await page.locator('[data-ast-theme="' + theme + '"]').click();
        await ui('closeSettings');
        assert.equal(await page.locator('#athena-codex').getAttribute('data-theme'), theme);
        async function shot(screen, selector) {
          await page.locator(selector).first().waitFor({ state: 'visible' });
          if (screen === 'conversation') {
            const column = await page.locator('#ac-pi-transcript').boundingBox();
            assert.ok(column.width >= 220, 'Chat content collapsed at ' + width);
          }
          await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
          const metrics = await page.evaluate(() => ({
            width: window.innerWidth,
            content: document.documentElement.scrollWidth
          }));
          assert.ok(metrics.content <= metrics.width + 1, 'Page overflow on ' + screen + ' at ' + width);
          const file = [theme, width + 'x' + height, screen].join('-') + '.png';
          const bytes = await page.screenshot({ path: join(directory, file), animations: 'disabled' });
          screenshots.push({ file, width, height, theme, screen, sha256: digest(bytes) });
        }
        await ui('closePanel'); await shot('conversation', '#ac-pi-transcript');
        for (const tab of ['team', 'flow', 'results', 'tools']) {
          await ui('openInspectorTab', tab); await shot(tab, '#ac-research-panel');
        }
        for (const tab of ['plan', 'experiments', 'verification', 'books']) {
          await ui('openInspectorTab', 'flow');
          const route = page.locator('[data-context-action="' + tab + '"]');
          if (await route.isVisible()) {
            await route.click(); await shot('research-' + tab, '#ac-inspector-hyra-slot');
          } else {
            unavailable.push({ screen: 'research-' + tab, width, height, theme, reason: 'No corresponding research receipt in this CSV/RC session' });
          }
        }
        await page.evaluate(([documentId, version]) => window.AthenaApp.openWorkspace('manuscript', { documentId, version }), [paper.id, edition.version]);
        await page.locator('[data-aps-action="toggle-studio"]').waitFor({ state: 'visible' });
        await shot('manuscript', '#ac-view-manuscript');
        const expand = page.locator('[data-aps-action="toggle-studio"]');
        await expand.click(); await shot('manuscript-expanded', '#ac-view-manuscript');
        await ui('closePanel');
        await ui('openSurface', 'device'); await shot('engineering', '#ac-surface-slot');
        await ui('closePanel');
        for (const [section, screen] of [['models', 'provider-settings'], ['tools', 'marketplace'], ['execution', 'scheduler']]) {
          await ui('openSettings', section); await shot(screen, '#ast-panel-' + section); await ui('closeSettings');
        }
        await ui('openCommandPalette'); await shot('command-palette', '#acp-search-input');
        const retiredNames = ['Hyra', 'PaperOrchestra', '3-Pane Studio', 'Autonomous Research'];
        const navLabels = await page.locator('nav:visible button:visible').allTextContents();
        for (const name of retiredNames) {
          assert.ok(navLabels.every(label => !label.toLowerCase().includes(name.toLowerCase())));
          await page.locator('#acp-search-input').fill(name);
          assert.equal(await page.getByRole('dialog', { name: 'Command palette' }).getByRole('option').count(), 0);
        }
      } catch (error) {
        console.error('Visual check failed', { width, height, theme }, await page.locator('#athena-codex').evaluate(root => ({ ...root.dataset })));
        await page.screenshot({ path: join(directory, 'failed-' + theme + '-' + width + '.png') });
        throw error;
      } finally { await context.close(); }
    }
  }
  // Import an original through the Knowledge UI in a conversation without research entries.
  const reader = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  try {
    await reader.goto(fixture.origin);
    await reader.locator('#ac-pi-transcript').getByText(/Both calculations completed/).first().waitFor();
    await reader.locator('#ac-command-palette-trigger').click();
    await reader.getByRole('combobox').fill('Open Research Knowledge');
    await reader.getByRole('option', { name: /Open Research Knowledge/ }).click();
    const knowledge = reader.locator('#ac-knowledge-slot');
    const filename = 'Calibration & units.csv';
    await knowledge.getByLabel('Choose local reference files').setInputFiles({
      name: filename, mimeType: 'text/csv', buffer: Buffer.from('condition,unit\nactive,mV\n')
    });
    await knowledge.getByRole('heading', { name: filename, exact: true }).waitFor();
    await reader.getByRole('button', { name:'Flow', exact:true }).click();
    await reader.locator('[data-context-action="books"]').click();
    const books = reader.locator('#ac-inspector-hyra-slot');
    await books.getByRole('heading', { name: 'Project sources', exact: true }).waitFor();
    const source = books.getByRole('article').filter({ hasText: filename });
    assert.match(await source.innerText(), /CSV.*This session/);
    assert.doesNotMatch(await source.innerText(), /verified|replicated/i);
    await source.getByRole('button', { name: 'Read source ' + filename }).click();
    await knowledge.getByRole('heading', { name: filename, exact: true }).waitFor();
    assert.match(await knowledge.locator('.akn-detail').innerText(), /active,mV/);
  } finally { await reader.close(); }
  assert.deepEqual(failures, []);
  assert.deepEqual(fixture.failures, []);
  const report = {
    checkout: git('rev-parse', 'HEAD'), tree: git('rev-parse', 'HEAD^{tree}'), trackedChanges: git('diff', '--name-only', 'HEAD', '--').split('\n').filter(Boolean),
    browser: browser.version(), environment: process.platform + '-' + process.arch, previewSha256: digest(preview),
    entry: 'athena-preview.html', host: 'real Node/Pi host, controlled local model, generated CSV/RC results',
    capture: 'Playwright Chromium', screenshots, unavailable
  };
  await writeFile(join(directory, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  console.log('Captured ' + screenshots.length + ' verified browser surfaces in ' + directory);
} finally {
  try { await browser?.close(); } finally { await fixture.close(); }
}
