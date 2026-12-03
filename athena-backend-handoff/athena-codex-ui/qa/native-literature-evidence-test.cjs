'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const { webcrypto } = require('node:crypto');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const projectId = 'study';
const receipt = (name, media_type = 'application/json') => ({
  project: projectId, name, media_type, version: 2, sha256: 'a'.repeat(64), size: 180, session: null, run: null
});
const page = receipt('literature-page-example.json');
const pdf = receipt('study.pdf', 'application/pdf');
const transcript = receipt('literature-transcript-example.json');
const discovery = receipt('discovery-crossref.json');
const paper = {page, index: 0};
const row = {id: '10.5555/study', doi: '10.5555/study', title: 'Accuracy <em>across</em> users', year: 2024, authors: ['Lee, Ada']};
const ready = (input, papers = [row], next = null) => ({
  status: 'Ready', receipt: page, cached: true, page: {search: {provider: input.provider, papers}, next}
});
const tick = () => new Promise(resolve => setImmediate(resolve));

function mount(handle, editions = []) {
  const { window } = parseHTML('<html><body><main></main></body></html>');
  const root = window.document.querySelector('main');
  const context = vm.createContext({window, crypto: webcrypto, TextEncoder});
  for (const name of ['native-results.js', 'native-literature-evidence.js']) {
    vm.runInContext(readFileSync(path.join(__dirname, '../ui', name), 'utf8'), context, {filename: name});
  }
  const calls = [], prompts = [], opened = [];
  const panel = window.AthenaNativeLiteratureEvidence.mount(root, {
    projectId,
    async invoke(command, args) {
      // Clone the actual wire payload into this realm, as the desktop IPC would.
      const payload = JSON.parse(JSON.stringify(args));
      calls.push({command, ...payload});
      assert.equal(payload.projectId, projectId);
      return handle(command, payload);
    },
    getEditions: () => editions,
    openEdition: edition => opened.push(edition),
    askBot: prompt => prompts.push(prompt),
    readPage: async (bytes, number) => {
      assert.deepEqual(bytes, [37, 80, 68, 70]);
      assert.equal(number, 2);
      return 'Évaluation 🧪.\r\nHeld-out users.';
    }
  });
  const findButton = label => [...root.querySelectorAll('button')].find(button => button.textContent === label);
  async function click(label) {
    const button = findButton(label);
    assert.ok(button, 'missing button: ' + label);
    button.click();
    await tick();
  }
  function submit(query, provider = 'crossref') {
    const select = root.querySelector('select');
    select.querySelectorAll('option').forEach(option => { option.selected = option.value === provider; });
    // linkedom does not mirror selectedIndex as the browser does.
    Object.defineProperty(select, 'value', {configurable: true, value: provider});
    root.querySelector('input[type=search]').value = query;
    root.querySelector('form').dispatchEvent(new window.Event('submit', {cancelable: true}));
  }
  return {root, calls, panel, prompts, opened, findButton, click, submit};
}

test('search, inspect and pin a paper, then inspect directed citations for the visible project editions', async () => {
  const other = {...discovery, project: 'other'};
  const previous = {...discovery, version: 1};
  const ui = mount((command, {literature: action}) => {
    assert.equal(command, 'paper_search');
    switch (action.operation) {
      case 'search':
        assert.match(action.request_id, /^[a-f0-9-]{36}$/);
        return ready(action.input, action.input.cursor ? [] : [row], action.input.cursor ? null : 'opaque +/=');
      case 'paper_details': case 'oa_status': case 'export_citation': case 'add_to_project':
        assert.deepEqual(action.paper, paper);
        return {paper_details: row, oa_status: {access: 'metadata_only'}, add_to_project: discovery,
          export_citation: {bibtex: '@article{study}', csl_json: [{DOI: row.doi}]}}[action.operation];
      case 'citation_graph':
        assert.deepEqual(action.editions, [previous, discovery]);
        return {edges: [{citing: 'doi:first', cited: 'doi:second'}]};
      default: throw Error('Unexpected operation: ' + action.operation);
    }
  }, [other, previous]);
  assert.deepEqual([...ui.root.querySelectorAll('select option')].map(o => o.value),
    ['crossref','openalex','pubmed','europe-pmc','semantic-scholar','unpaywall','arxiv']);
  ui.submit('  accuracy  ');
  await tick();
  assert.deepEqual(ui.calls[0].literature.input, {provider: 'crossref', query: 'accuracy', limit: 10, cursor: null});
  assert.match(ui.root.textContent, /1 result · project cache/);
  await ui.click(row.title);
  assert.equal(ui.root.querySelector('em'), null);
  await ui.click('Paper details');
  assert.match(ui.root.textContent, /Lee, Ada/);
  await ui.click('Open access');
  assert.match(ui.root.textContent, /Metadata only/);
  await ui.click('Export citation');
  assert.match(ui.root.textContent, /@article\{study\}/);
  await ui.click('Ask Research Bot');
  assert.ok(ui.prompts[0].includes(row.doi) && ui.prompts[0].includes(page.sha256));
  await ui.click('Add to project');
  await ui.click('Open published edition');
  assert.deepEqual(ui.opened, [discovery]);
  await ui.click('Citation graph');
  assert.match(ui.root.textContent, /doi:first → doi:second/);
  await ui.click('Next page');
  assert.deepEqual(ui.calls.at(-1).literature.input, {provider: 'crossref', query: 'accuracy', limit: 10, cursor: 'opaque +/='});
  assert.match(ui.root.textContent, /0 results/);
  assert.equal(ui.findButton('Next page'), undefined);
});

test('pin a PDF page, reopen its transcript, and pass the selected UTF-8 source span to the bot draft', async () => {
  const ui = mount((command, args) => {
    if (command === 'publication_pdf') {
      assert.deepEqual(args, {projectId, name: pdf.name, version: pdf.version, sha256: pdf.sha256});
      return [37,80,68,70];
    }
    const a = args.literature;
    switch (a.operation) {
      case 'search': return ready(a.input);
      case 'save_pdf_page':
        assert.deepEqual(a.page, {paper, pdf, page_number: 2, text: 'Évaluation 🧪.\nHeld-out users.'});
        return transcript;
      case 'evidence_viewer':
        assert.deepEqual(a.transcript, transcript);
        return {paper, pdf, page_number: 2, text: 'Évaluation 🧪.\nHeld-out users.'};
      case 'source_passage': {
        const start = Buffer.byteLength('Évaluation 🧪.\n');
        assert.deepEqual(a, {operation: 'source_passage', transcript, start_byte: start, end_byte: start + 8});
        return {...a, pdf, page_number: 2, quote: 'Held-out', quote_sha256: 'b'.repeat(64)};
      }
      default: throw Error('Unexpected operation: ' + a.operation);
    }
  }, [{...pdf, project: 'other', name: 'foreign.pdf'}, pdf]);
  ui.submit('accuracy');
  await tick();
  await ui.click(row.title);
  const choice = ui.root.querySelector('[aria-label="Project PDF edition"]');
  assert.equal(choice.children.length, 1);
  choice.firstElementChild.selected = true;
  ui.root.querySelector('input[type=number]').value = '2';
  await ui.click('Open PDF page text');
  const selection = ui.root.querySelector('textarea');
  assert.ok(selection?.readOnly, ui.root.textContent);
  selection.selectionStart = selection.selectionEnd = 0;
  await ui.click('Show selected passage');
  assert.match(ui.root.textContent, /Select a passage/);
  assert.equal(ui.calls.at(-1).literature.operation, 'evidence_viewer');
  selection.selectionStart = selection.value.indexOf('Held-out');
  selection.selectionEnd = selection.selectionStart + 8;
  await ui.click('Show selected passage');
  assert.equal(ui.root.querySelector('blockquote').textContent, 'Held-out');
  await ui.click('Ask Research Bot about passage');
  assert.ok(ui.prompts[0].includes('Held-out') && ui.prompts[0].includes(pdf.name) &&
    ui.prompts[0].includes('b'.repeat(64)) && ui.prompts[0].includes('page 2'));
});

test('credentials, transport errors and late responses stay scoped to the active search', async () => {
  let finish;
  const ui = mount((_, {literature: a}) => {
    if (a.operation === 'cancel') return {cancelled: true};
    if (a.input.query === 'slow') return new Promise(resolve => { finish = () => resolve(ready(a.input)); });
    if (a.input.query === 'key') return {status: 'PendingCredentials', required: 'OPENALEX_API_KEY'};
    if (a.input.query === 'foreign') return {...ready(a.input), receipt: {...page, project: 'other'}};
    throw Error('Literature service was unreachable.');
  });
  ui.submit('slow');
  ui.submit('key', 'openalex');
  await tick();
  assert.deepEqual(ui.calls[1].literature, {operation: 'cancel', request_id: ui.calls[0].literature.request_id});
  finish();
  await tick();
  assert.match(ui.root.textContent, /Pending credentials.*OPENALEX_API_KEY/);
  assert.equal(ui.findButton(row.title), undefined);
  ui.submit('foreign');
  await tick();
  assert.match(ui.root.textContent, /invalid literature page/);
  ui.submit('timeout');
  await tick();
  assert.match(ui.root.textContent, /unreachable/);
  ui.submit('slow');
  ui.panel.dispose();
  assert.equal(ui.calls.at(-1).literature.operation, 'cancel');
  finish();
  await tick();
  assert.equal(ui.root.childElementCount, 0);
});

test('index a verified passage, search ranked claims and draft with provenance while ignoring stale local searches', async () => {
  let indexed, finish;
  const record = {...row, id: 'provider-record-id'};
  const source = {...pdf, name: 'study<mark>source</mark>.pdf'};
  const digest = '0123456789abcdef'.repeat(4);
  const text = 'Évaluation 🧪.\nHeld-out users.';
  const start = Buffer.byteLength('Évaluation 🧪.\n');
  const locator = source.name + ' v2 p.2 [' + start + ',' + (start + 8) + ')';
  const claim = {key: source.sha256 + ':2:' + start + '-' + (start + 8), text: 'Held-out', locator, source_sha256: digest};
  const secondClaim = {...claim, key: 'span-2', text: '<img src=x onerror=alert(1)>'};
  const ui = mount((command, {literature: a}) => {
    if (command === 'publication_pdf') return [37, 80, 68, 70];
    assert.equal(command, 'paper_search');
    switch (a.operation) {
      case 'search': return ready(a.input, [record]);
      case 'save_pdf_page': return transcript;
      case 'evidence_viewer': return {paper, pdf: source, page_number: 2, text};
      case 'source_passage': {
        assert.deepEqual(a, {operation: 'source_passage', transcript, start_byte: start, end_byte: start + 8});
        return {...a, pdf: source, page_number: 2, quote: claim.text, quote_sha256: digest};
      }
      case 'index_evidence':
        [indexed] = a.papers;
        return {indexed_papers: 1, indexed_claims: 1};
      case 'search_evidence':
        if (a.query === 'slow') return new Promise(resolve => { finish = () => resolve({hits: []}); });
        return {hits: [
          {...indexed, claim: indexed.claims[0], rank: -2.5},
          {citation: 'other', title: 'Second hit', claim: secondClaim, rank: -0.25}
        ]};
      default: throw Error('Unexpected operation: ' + a.operation);
    }
  }, [source]);

  ui.submit('accuracy');
  await tick();
  await ui.click(record.title);
  ui.root.querySelector('[aria-label="Project PDF edition"]').firstElementChild.selected = true;
  ui.root.querySelector('input[type=number]').value = '2';
  await ui.click('Open PDF page text');
  assert.equal(ui.findButton('Index passage in local FTS5'), undefined);
  const selection = ui.root.querySelector('textarea');
  selection.selectionStart = text.indexOf(claim.text);
  selection.selectionEnd = selection.selectionStart + claim.text.length;
  await ui.click('Show selected passage');
  await ui.click('Index passage in local FTS5');
  assert.deepEqual(ui.calls.at(-1).literature, {
    operation: 'index_evidence', papers: [{citation: record.doi, title: record.title, claims: [claim]}]
  });

  const input = ui.root.querySelector('[aria-label="Search local evidence index"]');
  const local = input.closest('section');
  input.value = 'slow';
  await ui.click('Search local evidence');
  input.value = '  held-out  ';
  await ui.click('Search local evidence');
  assert.deepEqual(ui.calls.at(-1).literature, {operation: 'search_evidence', query: 'held-out', limit: 20});
  finish();
  await tick();
  const hits = [...local.querySelectorAll('ol li')];
  assert.equal(hits.length, 2);
  const provenance = [record.title, record.doi, claim.key, claim.text, locator, digest, 'BM25 rank -2.5'];
  for (const value of provenance) assert.ok(hits[0].textContent.includes(value), value);
  assert.ok(hits[1].textContent.includes(secondClaim.text));
  assert.equal(local.querySelector('em, mark, img'), null);
  await ui.click('Ask Research Bot about claim');
  for (const value of ['Project ' + projectId, ...provenance]) assert.ok(ui.prompts[0].includes(value), value);

  input.value = 'slow';
  await ui.click('Search local evidence');
  ui.panel.dispose();
  finish();
  await tick();
  assert.equal(ui.root.childElementCount, 0);
  assert.equal(local.querySelector('[role=status]').textContent, 'Searching local evidence…');
});
