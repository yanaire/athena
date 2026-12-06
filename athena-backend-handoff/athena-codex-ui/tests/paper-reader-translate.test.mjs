import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { test } from 'node:test';

const require = createRequire(new URL('../qa/package.json', import.meta.url));
const { chromium } = require('playwright');
const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const csp = JSON.parse(read('../../../src-tauri/tauri.conf.json')).app.security.csp.replace(" 'unsafe-inline'", '');
const projectId = 'reader-project', sessionId = 'reader-session';
const receipt = { project: projectId, name: 'discovery-crossref.json', version: 1, sha256: 'ab'.repeat(32), size: 300, media_type: 'application/json' };
const pdfBytes = [37, 80, 68, 70, 45, 49, 46, 55];
const pdf = { project: projectId, name: `literature-crossref-${receipt.sha256.slice(0, 12)}-0.pdf`, version: 1, sha256: createHash('sha256').update(Buffer.from(pdfBytes)).digest('hex'), size: pdfBytes.length, media_type: 'application/pdf' };

async function fixture(t, assetRequests = []) {
  const browser = await chromium.launch({ executablePath: process.env.ATHENA_TEST_CHROMIUM,
    args: process.platform === 'darwin' ? ['--single-process'] : [] });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(2500);
  const errors = [], violations = [], unexpected = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.exposeFunction('reportReaderViolation', value => violations.push(value));
  await page.addInitScript(() => document.addEventListener('securitypolicyviolation', event =>
    window.reportReaderViolation([event.effectiveDirective, event.blockedURI])));
  const origin = 'http://tauri.localhost';
  const assets = new Map([
    ['/', ['text/html; charset=utf-8', '<!doctype html><html><head><link rel="stylesheet" href="/reader.css"><script defer src="/reader.js"></script></head><body><main id="host"></main></body></html>']],
    ['/reader.js', ['text/javascript; charset=utf-8', read('../ui/paper-reader-translate.js')]],
    ['/reader.css', ['text/css; charset=utf-8', read('../ui/paper-reader-translate.css')]],
    ...['pdf-viewer.mjs', 'pdfjs/pdf.min.mjs', 'pdfjs/pdf.worker.min.mjs'].map(name => [
      '/native-assets/' + name, ['text/javascript; charset=utf-8', read('../../../src-tauri/frontend/native-assets/' + name)]
    ])
  ]);
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    const asset = url.origin === origin && assets.get(url.pathname);
    if (asset) assetRequests.push(url.pathname);
    if (asset) return route.fulfill({ headers: { 'content-type': asset[0], 'content-security-policy': csp }, body: asset[1] });
    unexpected.push(url.href);
    return route.abort();
  });
  t.after(() => {
    assert.deepEqual(errors, []);
    assert.deepEqual(violations, []);
    assert.deepEqual(unexpected, []);
  });
  await page.goto(origin);
  return page;
}

const markdown = `# Example paper

## Introduction

Part [1] with $x$.

$$
x=y
$$

Figure 1. Caption.

| A | B |
| --- | --- |
| y | z |

## References

[1] Smith.`;

test('parser keeps sections, math, captions, tables and references in order', async t => {
  const page = await fixture(t);
  const paper = await page.evaluate(markdown => window.AthenaPaperReader.parsePaper(markdown, {
    format: 'markdown', paperId: 'paper-1'
  }), markdown);
  assert.equal(paper.paperId, 'paper-1');
  assert.equal(paper.title, 'Example paper');
  const section = paper.sections.find(item => item.title === 'Introduction');
  assert.ok(section);
  assert.deepEqual(section.blocks.map(block => block.type), ['paragraph', 'math', 'caption', 'table']);
  assert.match(section.blocks[0].text, /Part \[1\] with \$x\$/);
  assert.match(section.blocks[1].text, /\$\$[\s\S]*x=y[\s\S]*\$\$/);
  assert.equal(section.blocks[2].kind, 'figure');
  assert.deepEqual(section.blocks[3].rows, [['A', 'B'], ['y', 'z']]);
  assert.equal(section.blocks[3].headerRows, 1);
  assert.equal(paper.references[0].number, 1);
  assert.match(paper.references[0].text, /Smith/);
  assert.equal(new Set(section.blocks.map(block => block.id)).size, section.blocks.length);
});

test('translation protects inline math and citations, checks account, and reopens cache', async t => {
  const page = await fixture(t);
  const result = await page.evaluate(async markdown => {
    const api = window.AthenaPaperReader;
    const paper = api.parsePaper(markdown, { format: 'markdown', paperId: 'cached-paper' });
    const calls = [];
    const storage = window.localStorage;
    const invoke = async (command, args) => {
      calls.push([command, args]);
      if (command === 'chatgpt_oauth_status') return { installed: true, logged_in: true, account_mode: 'chatgpt',
        default_model: 'gpt-6.2-astra', models: ['gpt-6.2-astra'], reasoning_efforts: ['low'] };
      if (command === 'chatgpt_oauth_chat_turn') {
        const input = JSON.parse(args.prompt.split('\n').at(-1));
        return { exit_code: 0, reply: JSON.stringify({ texts: input.texts.map(text => '번역 ' + text) }) };
      }
      throw new Error('Unexpected command: ' + command);
    };
    const translator = api.createPaperTranslator(invoke, storage);
    const translated = await translator.translate(paper, 'ko', { model: 'gpt-6.2-astra', reasoningEffort: 'low' });
    const cached = await api.createPaperTranslator(invoke, storage).getCached(paper, 'ko');
    return { calls, translated, cached };
  }, markdown);
  assert.equal(result.calls[0][0], 'chatgpt_oauth_status');
  const turns = result.calls.filter(([name]) => name === 'chatgpt_oauth_chat_turn');
  assert.ok(turns.length > 0);
  assert.ok(turns.every(([, args]) => args.model === 'gpt-6.2-astra' && args.reasoningEffort === 'low'));
  const sent = turns.map(([, args]) => args.prompt.split('\n').at(-1)).join('\n');
  assert.doesNotMatch(sent, /\$x\$|\[1\]|x=y/);
  assert.match(sent, /\[\[EQ_0\]\]/);
  const output = JSON.stringify(result.translated);
  assert.match(output, /\$x\$/);
  assert.match(output, /\[1\]/);
  assert.deepEqual(result.cached, result.translated);
});

test('translation rejects unavailable accounts and malformed or token-damaging replies', async t => {
  const page = await fixture(t);
  const results = await page.evaluate(async markdown => {
    const api = window.AthenaPaperReader;
    const paper = api.parsePaper(markdown, { format: 'markdown', paperId: 'bad-output' });
    const valid = { installed: true, logged_in: true, account_mode: 'chatgpt', default_model: 'gpt-6.2-astra',
      models: ['gpt-6.2-astra'], reasoning_efforts: ['low'] };
    const checks = [];
    for (const scenario of ['logged-out', 'wrong-mode', 'malformed', 'lost-token']) {
      let turns = 0;
      const translator = api.createPaperTranslator(async (command, args) => {
        if (command === 'chatgpt_oauth_status') return scenario === 'logged-out' ? { ...valid, logged_in: false }
          : scenario === 'wrong-mode' ? { ...valid, account_mode: 'api' } : valid;
        turns++;
        if (scenario === 'malformed') return { exit_code: 0, reply: 'not JSON' };
        const texts = JSON.parse(args.prompt.split('\n').at(-1)).texts;
        return { exit_code: 0, reply: JSON.stringify({ texts: texts.map(() => '손상된 번역') }) };
      }, window.localStorage);
      try { await translator.translate(paper, 'ko', { model: 'gpt-6.2-astra', reasoningEffort: 'low' }); checks.push({ scenario, accepted: true, turns }); }
      catch { checks.push({ scenario, accepted: false, turns }); }
    }
    return checks;
  }, markdown);
  assert.deepEqual(results.map(result => result.accepted), [false, false, false, false]);
  assert.equal(results[0].turns, 0);
  assert.equal(results[1].turns, 0);
});

test('search and full-text acquisition route saved editions through native IPC', async t => {
  const page = await fixture(t);
  const searchPage = { ...receipt, name: 'literature-page-test.json' };
  await page.evaluate(({ projectId, sessionId, searchPage, receipt, pdf, pdfBytes, markdown }) => {
    window.calls = [];
    const invoke = async (command, args) => {
      window.calls.push([command, args]);
      if (command === 'native_paper_search' && args.literature.operation === 'search') return {
        receipt: searchPage, page: { search: { provider: 'europe-pmc', papers: [{ id: 'paper-1', title: 'Example paper',
          year: 2024, doi: '10.1000/test', pdf_available: true }] } }
      };
      if (command === 'native_paper_search' && args.literature.operation === 'add_to_project') return receipt;
      if (command === 'native_browser_references') return [{ index: 0, title: 'Example paper', doi: '10.1000/test', pdf_available: true }];
      if (command === 'native_browser_acquire_pdf') return { files: [pdf, { project: projectId, name: pdf.name.replace(/\.pdf$/, '-source.json'), version: 1, sha256: 'ef'.repeat(32), size: 100, media_type: 'application/json' }] };
      if (command === 'native_publication_pdf') return pdfBytes;
      if (command === 'native_study_status') return { study: { tasks: [] } };
      throw new Error('Unexpected command ' + command);
    };
    window.reader = window.AthenaPaperReader.mount(document.querySelector('#host'), {
      projectId, sessionId, invoke, readPdf: async () => markdown
    });
  }, { projectId, sessionId, searchPage, receipt, pdf, pdfBytes, markdown });
  await page.evaluate(() => window.reader.search('example query'));
  const searchCall = (await page.evaluate(() => window.calls)).find(([name, args]) => name === 'native_paper_search' && args.literature.operation === 'search');
  assert.equal(searchCall[1].projectId, projectId);
  assert.deepEqual(searchCall[1].literature.input, { provider: 'europe-pmc', query: 'example query', limit: 10, cursor: null });
  assert.ok(searchCall[1].literature.request_id);
  await page.getByRole('button', { name: 'Example paper' }).click();
  await page.getByRole('button', { name: 'Load full text' }).click();
  await page.getByText('Part [1] with $x$.', { exact: true }).waitFor();
  const calls = await page.evaluate(() => window.calls);
  assert.deepEqual(calls.find(([name, args]) => name === 'native_paper_search' && args.literature.operation === 'add_to_project'),
    ['native_paper_search', { projectId, literature: { operation: 'add_to_project', paper: { page: searchPage, index: 0 } } }]);
  assert.deepEqual(calls.find(([name]) => name === 'native_browser_references'), ['native_browser_references', {
    projectId, name: receipt.name, version: receipt.version, sha256: receipt.sha256
  }]);
  assert.deepEqual(calls.find(([name]) => name === 'native_browser_acquire_pdf'), ['native_browser_acquire_pdf', {
    projectId, sessionId, name: receipt.name, version: receipt.version, sha256: receipt.sha256, index: 0
  }]);
  assert.deepEqual(calls.find(([name]) => name === 'native_publication_pdf'), ['native_publication_pdf', {
    projectId, name: pdf.name, version: pdf.version, sha256: pdf.sha256
  }]);
});

test('reader modes preserve block alignment and render paper content as text', async t => {
  const page = await fixture(t);
  await page.evaluate(async markdown => {
    const api = window.AthenaPaperReader;
    window.reader = api.mount(document.querySelector('#host'), {
      projectId: 'reader-project', sessionId: 'reader-session', invoke: async () => { throw new Error('Unexpected IPC'); }
    });
    await window.reader.open(api.parsePaper(markdown + '\n\n<script>window.injected = true</script>', { format: 'markdown', paperId: 'safe-paper' }));
  }, markdown);
  for (const mode of ['original', 'translated', 'side-by-side']) {
    await page.evaluate(mode => window.reader.setMode(mode), mode);
    assert.equal(await page.locator('.apr-reader').getAttribute('data-mode'), mode);
  }
  const pairs = await page.locator('[data-side][data-block-id]').evaluateAll(nodes => nodes.map(node => ({
    side: node.dataset.side, id: node.dataset.blockId
  })));
  const original = pairs.filter(pair => pair.side === 'original').map(pair => pair.id);
  const translated = pairs.filter(pair => pair.side === 'translated').map(pair => pair.id);
  assert.ok(original.length > 0);
  assert.deepEqual(translated, original);
  assert.equal(await page.evaluate(() => window.injected), undefined);
  assert.equal(await page.locator('#host script').count(), 0);
  const citation = page.locator('[data-side=original] .apr-citation').first();
  await citation.click();
  assert.match(await page.evaluate(() => location.hash), /-original-ref-1$/);
  assert.equal(await page.locator(decodeURIComponent(await page.evaluate(() => location.hash))).count(), 1);
  await page.evaluate(() => window.reader.dispose());
});

test('fallback runs only when the native search command is explicitly missing', async t => {
  const page = await fixture(t);
  const outcomes = await page.evaluate(async ({ projectId, sessionId, receipt }) => {
    const all = [];
    for (const failure of ['Command native_paper_search not found', 'network unavailable']) {
      const calls = [];
      const reader = window.AthenaPaperReader.mount(document.querySelector('#host'), {
        projectId, sessionId, invoke: async (command, args) => {
          calls.push([command, args]);
          if (command === 'native_paper_search') throw new Error(failure);
          if (command === 'native_literature_search') return { receipt: { ...receipt, name: 'literature-page-test.json' },
            page: { search: { provider: 'europe-pmc', papers: [] } } };
          throw new Error('Unexpected ' + command);
        }
      });
      await reader.search('keyword');
      all.push(calls);
      reader.dispose();
    }
    return all;
  }, { projectId, sessionId, receipt });
  assert.deepEqual(outcomes[0].map(call => call[0]), ['native_paper_search', 'native_literature_search']);
  assert.deepEqual(outcomes[1].map(call => call[0]), ['native_paper_search']);
});

test('JATS preserves structured metadata, formula, citation and table', async t => {
  const page = await fixture(t);
  const paper = await page.evaluate(() => window.AthenaPaperReader.parsePaper(`<?xml version="1.0"?>
    <article><front><article-meta><title-group><article-title>JATS Example</article-title></title-group>
    <article-id pub-id-type="doi">10.1000/jats</article-id></article-meta></front>
    <body><sec><title>Methods</title><p>Measured <inline-formula><tex-math>x=y</tex-math></inline-formula> <xref ref-type="bibr" rid="r1">[1]</xref>.</p>
    <table-wrap><label>Table 1</label><caption><p>Observations</p></caption><table><thead><tr><th>Group</th><th>Value</th></tr></thead><tbody><tr><td>A</td><td>2</td></tr></tbody></table></table-wrap></sec></body>
    <back><ref-list><ref id="r1"><label>1</label><mixed-citation>Smith 2024.</mixed-citation></ref></ref-list></back></article>`,
    {format: 'jats', paperId: 'jats-paper'}));
  assert.equal(paper.title, 'JATS Example');
  assert.equal(paper.doi, '10.1000/jats');
  const section = paper.sections.find(item => item.title === 'Methods');
  assert.match(section.blocks[0].text, /x=y/);
  assert.match(section.blocks[0].text, /\[1\]/);
  const table = section.blocks.find(item => item.type === 'table');
  assert.deepEqual(table.rows, [['Group', 'Value'], ['A', '2']]);
  assert.equal(table.headerRows, 1);
  assert.equal(paper.references[0].number, 1);
});

test('a late translation cannot replace a newly opened paper', async t => {
  const page = await fixture(t);
  await page.evaluate(async () => {
    const api = window.AthenaPaperReader;
    window.calls = [];
    const invoke = async (command, args) => {
      window.calls.push([command, args]);
      if (command === 'native_study_status') return { study: { tasks: [] } };
      if (command === 'chatgpt_oauth_status') return { installed: true, logged_in: true, account_mode: 'chatgpt',
        default_model: 'gpt-6.2-astra', models: ['gpt-6.2-astra'], reasoning_efforts: ['low'] };
      if (command === 'chatgpt_oauth_chat_turn') return new Promise(resolve => { window.finishTranslation = () => {
        const { texts } = JSON.parse(args.prompt.split('\n').at(-1));
        resolve({ exit_code: 0, reply: JSON.stringify({ texts: texts.map(text => '번역 ' + text) }) });
      }; });
      throw new Error('Unexpected ' + command);
    };
    window.reader = api.mount(document.querySelector('#host'), { projectId: 'reader-project', sessionId: 'reader-session', invoke });
    await window.reader.open({ paperId: 'one', title: 'First paper', text: 'Introduction\n\nFirst paper content.' });
    window.pending = window.reader.translate();
  });
  await page.waitForFunction(() => typeof window.finishTranslation === 'function');
  await page.evaluate(async () => {
    await window.reader.open({ paperId: 'two', title: 'Second paper', text: 'Introduction\n\nSecond paper content.' });
    window.finishTranslation();
    await window.pending;
  });
  assert.match(await page.locator('.apr-article').innerText(), /Second paper content/);
  assert.doesNotMatch(await page.locator('.apr-article').innerText(), /First paper content|번역 First/);
});

test('cached translation reopens in aligned view without a second model call', async t => {
  const page = await fixture(t);
  const outcome = await page.evaluate(async () => {
    const api = window.AthenaPaperReader, record = { paperId: 'reopen', title: 'Reopen paper', text: 'Introduction\n\nOriginal body.' };
    let turns = 0;
    const invoke = async (command, args) => {
      if (command === 'native_study_status') return { study: { tasks: [] } };
      if (command === 'chatgpt_oauth_status') return { installed: true, logged_in: true, account_mode: 'chatgpt', default_model: 'gpt-6.2-astra', models: ['gpt-6.2-astra'], reasoning_efforts: ['low'] };
      if (command === 'chatgpt_oauth_chat_turn') {
        turns++;
        const { texts } = JSON.parse(args.prompt.split('\n').at(-1));
        return { exit_code: 0, reply: JSON.stringify({ texts: texts.map(text => '번역 ' + text) }) };
      }
      throw new Error('Unexpected ' + command);
    };
    const reader = api.mount(document.querySelector('#host'), { projectId: 'reader-project', sessionId: 'reader-session', invoke });
    await reader.open(record);
    await reader.translate();
    const before = turns;
    await reader.open(record);
    return { before, turns, mode: reader.root.dataset.mode, text: reader.root.innerText };
  });
  assert.ok(outcome.before > 0);
  assert.equal(outcome.turns, outcome.before);
  assert.equal(outcome.mode, 'side-by-side');
  assert.match(outcome.text, /Saved Korean translation loaded/);
  assert.match(outcome.text, /번역 Original body/);
});

test('cache rejects changed paper text and corrupted stored fields', async t => {
  const page = await fixture(t);
  const outcome = await page.evaluate(async () => {
    const api = window.AthenaPaperReader, invoke = async (command, args) => {
      if (command === 'chatgpt_oauth_status') return { installed: true, logged_in: true, account_mode: 'chatgpt', default_model: 'gpt-6.2-astra', models: ['gpt-6.2-astra'], reasoning_efforts: ['low'] };
      const { texts } = JSON.parse(args.prompt.split('\n').at(-1));
      return { exit_code: 0, reply: JSON.stringify({ texts }) };
    };
    const translator = api.createPaperTranslator(invoke, localStorage);
    const paper = api.parsePaper('# Title\n\n## Intro\n\nText $x$.', { paperId: 'cache-check', format: 'markdown' });
    await translator.translate(paper, 'ko');
    const changed = api.parsePaper('# Title\n\n## Intro\n\nChanged $x$.', { paperId: 'cache-check', format: 'markdown' });
    const stale = translator.getCached(changed, 'ko');
    const key = Object.keys(localStorage).find(key => key.includes('cache-check'));
    const data = JSON.parse(localStorage.getItem(key));
    data.output[0] = ['corrupted'];
    localStorage.setItem(key, JSON.stringify(data));
    return { stale, corrupted: translator.getCached(paper, 'ko') };
  });
  assert.equal(outcome.stale, null);
  assert.equal(outcome.corrupted, null);
});

test('PDF bytes with a mismatched digest are rejected before extraction', async t => {
  const page = await fixture(t);
  const outcome = await page.evaluate(async ({pdf, pdfBytes}) => {
    let extracted = false;
    const reader = window.AthenaPaperReader.mount(document.querySelector('#host'), {
      projectId: 'reader-project', sessionId: 'reader-session',
      invoke: async command => command === 'native_publication_pdf' ? [...pdfBytes.slice(0, -1), 56] : { study: { tasks: [] } },
      readPdf: async () => { extracted = true; return 'unsafe'; }
    });
    await reader.open({paperId:'invalid-pdf', title:'Invalid PDF', pdfEdition:pdf});
    return { extracted, text: reader.root.innerText };
  }, {pdf, pdfBytes});
  assert.equal(outcome.extracted, false);
  assert.match(outcome.text, /do not match|does not match/i);
});

test('scoped global open event mounts in the side-view canvas and ignores foreign projects', async t => {
  const page = await fixture(t);
  await page.evaluate(() => {
    const root = document.createElement('div'); root.id = 'athena-codex';
    root.dataset.projectId = 'reader-project'; root.dataset.sessionId = 'reader-session';
    const stage = document.createElement('div'); stage.id = 'sv-canvas'; root.append(stage); document.body.append(root);
    window.openedTabs = [];
    window.AthenaSideView = { open: tab => window.openedTabs.push(tab) };
    window.__TAURI__ = { core: { invoke: async () => ({ study: {tasks: []} }) } };
    window.dispatchEvent(new CustomEvent('athena:open-paper-reader', { detail: {
      projectId:'foreign', paper:{paperId:'foreign-paper', title:'Foreign paper', text:'Foreign content'}
    } }));
  });
  assert.deepEqual(await page.evaluate(() => window.openedTabs), []);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('athena:open-paper-reader', { detail: {
    projectId:'reader-project', sessionId:'reader-session', paper:{paperId:'local-paper', title:'Local paper', text:'Local content'}
  } })));
  await page.locator('#sv-canvas').getByText('Local content').waitFor();
  assert.deepEqual(await page.evaluate(() => window.openedTabs), ['canvas']);
  assert.equal(await page.locator('#sv-canvas .apr-reader').count(), 1);
  assert.equal(await page.getByText('Foreign content').count(), 0);
});

test('pinned manuscript opens packaged PDF.js canvas and extracts original page text', async t => {
  const requests = [];
  const page = await fixture(t, requests);
  const bytes = readFileSync(new URL('../../../docs/native-engine/evidence/synthetic-emg/manuscript.pdf', import.meta.url));
  const pin = { project: projectId, name: 'manuscript.pdf', version: 1,
    sha256: createHash('sha256').update(bytes).digest('hex'), size: bytes.length, media_type: 'application/pdf' };
  await page.evaluate(async ({ projectId, sessionId, pin, bytes }) => {
    window.pdfCalls = [];
    const invoke = async (command, args) => {
      window.pdfCalls.push([command, args]);
      if (command === 'native_publication_pdf') return bytes;
      if (command === 'native_study_status') return { study: { tasks: [] } };
      throw new Error('Unexpected ' + command);
    };
    window.reader = window.AthenaPaperReader.mount(document.querySelector('#host'), { projectId, sessionId, invoke });
    await window.reader.open({ paperId: 'synthetic-emg', title: 'Synthetic EMG', pdfEdition: pin });
  }, { projectId, sessionId, pin, bytes: [...bytes] });
  assert.match(await page.locator('.apr-article').innerText(), /Synthetic EMG calibration/);
  const pages = page.getByText('Original PDF pages', { exact: true });
  await pages.click();
  await page.getByText('PDF page 1 of 3', { exact: true }).waitFor({ timeout: 15000 });
  const canvas = page.getByLabel('Rendered manuscript page');
  const ink = await canvas.evaluate(canvas => {
    const pixels = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
    let count = 0;
    for (let i = 0; i < pixels.length; i += 4) if (pixels[i + 3] && pixels[i] < 128 && pixels[i + 1] < 128 && pixels[i + 2] < 128) count++;
    return count;
  });
  assert.ok(ink > 1000, 'The packaged renderer painted the manuscript');
  await page.getByRole('button', { name: 'Read page text' }).click();
  const text = page.getByRole('region', { name: 'Embedded text for PDF page 1' });
  await text.getByText('Page 1 text', { exact: true }).waitFor();
  assert.match(await text.locator('pre').textContent(), /Synthetic EMG calibration/);
  assert.ok(requests.includes('/native-assets/pdf-viewer.mjs'));
  assert.ok(requests.includes('/native-assets/pdfjs/pdf.min.mjs'));
  assert.ok(requests.includes('/native-assets/pdfjs/pdf.worker.min.mjs'));
  assert.deepEqual((await page.evaluate(() => window.pdfCalls)).filter(([name]) => name === 'native_publication_pdf')[0],
    ['native_publication_pdf', { projectId, name: pin.name, version: pin.version, sha256: pin.sha256 }]);
});

test('display equation label renders alongside the original unchanged math', async t => {
  const page = await fixture(t);
  await page.evaluate(async () => {
    const reader = window.AthenaPaperReader.mount(document.querySelector('#host'), {
      projectId: 'reader-project', sessionId: 'reader-session', invoke: async () => ({ study: { tasks: [] } })
    });
    await reader.open({ paperId: 'equation-label', title: 'Equation', sections: [{ title: 'Theory', blocks: [
      { type: 'math', text: '$$E = mc^2$$', label: '(1)' }
    ] }] });
  });
  const math = page.locator('[data-side="original"]').filter({ hasText: '$$E = mc^2$$' });
  assert.match(await math.innerText(), /\$\$E = mc\^2\$\$/);
  assert.match(await math.innerText(), /\(1\)/);
});

test('study evidence opens complete truncated XML blocks and discovery leaves the selection intact', async t => {
  const page = await fixture(t);
  const edition = { project: projectId, name: 'fulltext.xml', version: 2, sha256: '12'.repeat(32), size: 90000, media_type: 'application/xml' };
  const xml = `<?xml version="1.0"?><article><front><article-meta><title-group><article-title>Study article</article-title></title-group></article-meta></front>
    <body><sec><title>Results</title><p>Complete measured paragraph.</p><p>Unfinished paragraph must not appear`;
  await page.evaluate(({ projectId, sessionId, edition, xml }) => {
    const root = document.createElement('div'); root.id = 'athena-codex';
    root.dataset.projectId = projectId; root.dataset.sessionId = sessionId;
    const stage = document.createElement('div'); stage.id = 'sv-canvas'; root.append(stage); document.body.append(root);
    window.AthenaSideView = { open() {} };
    window.calls = [];
    window.__TAURI__ = { core: { invoke: async (command, args) => {
      window.calls.push([command, args]);
      if (command === 'native_study_status') return { study: { tasks: [], evidence_register: { records: [
        { id: 'study-paper', title: 'Study article', fulltextEdition: edition }
      ] } } };
      if (command === 'native_publication_read') return { receipt: edition, text: xml, truncated: true };
      throw new Error('Unexpected ' + command);
    } } };
    window.dispatchEvent(new CustomEvent('athena:open-paper-reader', { detail: { projectId, sessionId } }));
  }, {projectId, sessionId, edition, xml});
  await page.getByText('Complete measured paragraph.', { exact: true }).waitFor();
  assert.equal(await page.getByText('Unfinished paragraph must not appear', { exact: false }).count(), 0);
  const notice = page.getByText(/Partial article · complete blocks/);
  assert.equal(await notice.isVisible(), true);
  await page.getByRole('button', { name: /나란히 보기/ }).click();
  assert.equal(await notice.isVisible(), true);
  await page.evaluate(({projectId, sessionId}) => window.dispatchEvent(new CustomEvent('athena:paper-discovered', {detail: {
    projectId, sessionId, paper: { paperId: 'new-paper', title: 'New discovery', text: 'Different content' }
  }})), {projectId, sessionId});
  await page.locator('summary').filter({hasText: 'Discovered papers'}).click();
  assert.equal(await page.getByRole('button', {name: 'New discovery', exact: true}).isVisible(), true);
  assert.equal(await page.getByRole('button', {name: 'Study article', exact: true}).getAttribute('aria-current'), 'true');
  assert.match(await page.locator('.apr-article').innerText(), /Complete measured paragraph/);
  assert.equal(await page.getByText('Different content').count(), 0);
  const calls = await page.evaluate(() => window.calls);
  assert.deepEqual(calls.find(([name]) => name === 'native_study_status'), ['native_study_status', {projectId, sessionId}]);
  assert.deepEqual(calls.find(([name]) => name === 'native_publication_read'), ['native_publication_read', {
    projectId, name: edition.name, version: edition.version, sha256: edition.sha256
  }]);
});

test('DOI search retains exact matches from Crossref and arXiv IDs select the arXiv provider', async t => {
  const page = await fixture(t);
  const result = await page.evaluate(async ({projectId, sessionId, receipt}) => {
    const calls = [];
    const invoke = async (command, {literature}) => {
      if (command !== 'native_paper_search') throw new Error('Unexpected command ' + command);
      const {provider, query} = literature.input;
      calls.push([provider, query]);
      const papers = provider === 'crossref' ? [
        {title:'Exact article', doi:'10.1234/exact'},
        {title:'Related article', doi:'10.1234/other'}
      ] : [];
      return {status:'Ready', receipt:{...receipt, name:'literature-page-fixture.json'}, page:{search:{provider, papers}}};
    };
    const reader = window.AthenaPaperReader.mount(document.querySelector('#host'), {projectId, sessionId, invoke});
    const rows = await reader.search('https://doi.org/10.1234/Exact');
    await reader.search('arXiv:2401.12345v2');
    return {calls, titles:rows.map(row => row.title)};
  }, {projectId, sessionId, receipt});
  assert.deepEqual(result.calls, [['europe-pmc', 'DOI:"10.1234/exact"'], ['crossref', '10.1234/exact'], ['arxiv', '2401.12345v2']]);
  assert.deepEqual(result.titles, ['Exact article']);
});
