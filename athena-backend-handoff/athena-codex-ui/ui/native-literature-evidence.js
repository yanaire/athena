// The host mounts one panel per selected project and disposes it on navigation.
(() => {
  'use strict';
  const providers = [
    ['crossref', 'Crossref'], ['openalex', 'OpenAlex'], ['pubmed', 'PubMed'],
    ['europe-pmc', 'Europe PMC'], ['semantic-scholar', 'Semantic Scholar'],
    ['unpaywall', 'Unpaywall'], ['arxiv', 'arXiv']
  ];

  async function extractPage(bytes, number) {
    const pdfjs = await import('/native-assets/pdfjs/pdf.min.mjs');
    pdfjs.GlobalWorkerOptions.workerSrc = '/native-assets/pdfjs/pdf.worker.min.mjs';
    const task = pdfjs.getDocument({data: new Uint8Array(bytes), isEvalSupported: false, useWasm: false, useWorkerFetch: false});
    try {
      const pdf = await task.promise;
      const page = await pdf.getPage(number);
      const reader = page.streamTextContent().getReader();
      let text = '';
      try {
        while (true) {
          const chunk = await reader.read();
          if (chunk.done) break;
          for (const item of chunk.value.items) {
            if (typeof item.str === 'string') text += item.str + (item.hasEOL ? '\n' : '');
          }
          if (text.length > 262144) throw new Error('This page exceeds the transcript limit.');
        }
      } finally { reader.releaseLock(); }
      return text;
    } finally { await task.destroy(); }
  }

  function mount(root, {projectId, invoke, getEditions, askBot, openEdition, readPage = extractPage}) {
    const doc = root.ownerDocument;
    const editions = () => getEditions().filter(item => window.AthenaNativeResults.validEdition(item, projectId));
    const saved = new Map();
    const editionKey = receipt => JSON.stringify([receipt.name, receipt.version]);
    const el = (tag, value) => {
      const node = doc.createElement(tag);
      if (value !== undefined) node.textContent = value;
      return node;
    };
    const button = (label, handler) => {
      const b = el('button', label);
      b.type = 'button';
      b.className = 'ac-text-button cursor-interaction';
      b.addEventListener('click', handler);
      return b;
    };
    const call = (operation, fields) => invoke('paper_search', {
      projectId, literature: {operation, ...fields}
    });
    const source = el('select');
    source.className = 'ac-select';
    source.setAttribute('aria-label', 'Literature provider');
    for (const [id, label] of providers) {
      const option = el('option', label);
      option.value = id;
      source.append(option);
    }
    const term = el('input');
    term.className = 'ac-select';
    term.type = 'search';
    term.placeholder = 'Search terms';
    source.addEventListener('change', () => { term.placeholder = source.value === 'unpaywall' ? 'DOI' : 'Search terms'; });
    term.setAttribute('aria-label', 'Search terms or DOI');
    term.required = true;
    const form = el('form');
    const submit = el('button', 'Search literature');
    submit.className = 'ac-button';
    submit.type = 'submit';
    const status = el('p');
    status.setAttribute('role', 'status');
    const results = el('ul');
    const details = el('section');
    details.setAttribute('aria-label', 'Paper and passage evidence');
    let generation = 0, active = null, disposed = false;
    const current = version => !disposed && version === generation;
    const forgetSearch = () => {
      if (active) void call('cancel', {request_id: active}).catch(() => {});
      active = null;
    };
    const errorMessage = error => error?.message || (typeof error === 'string' ? error : 'The literature operation failed.');
    const showError = (error, version) => {
      if (current(version)) status.textContent = errorMessage(error);
    };
    const operation = (label, fn) => button(label, async () => {
      if (disposed) return;
      const version = ++generation;
      status.textContent = '';
      try { await fn(version); } catch (error) { showError(error, version); }
    });

    function ask(paper, record, passage) {
      const context = [
        record.title, record.doi || record.id,
        'Project ' + projectId + ' · ' + paper.page.name + ' v' + paper.page.version +
          ' · SHA-256 ' + paper.page.sha256 + ' · record index ' + paper.index
      ];
      if (passage) context.push(
        passage.pdf.name + ' v' + passage.pdf.version + ' · SHA-256 ' + passage.pdf.sha256 +
          ' · page ' + passage.page_number + ' · UTF-8 bytes [' + passage.start_byte + ', ' + passage.end_byte + ')',
        'Passage SHA-256 ' + passage.quote_sha256, passage.quote
      );
      return askBot((passage ? 'What does this passage support?' : 'What can we learn from this paper’s metadata?') +
        '\n\n' + context.join('\n'));
    }

    function localEvidenceSection() {
      const section = el('section');
      const heading = 'Local Evidence Index (FTS5)';
      section.setAttribute('aria-label', heading);
      const searchForm = el('form');
      const queryInput = el('input');
      queryInput.type = 'search';
      queryInput.className = 'ac-select';
      queryInput.placeholder = 'Search indexed claims';
      queryInput.setAttribute('aria-label', 'Search local evidence index');
      const feedback = el('p');
      feedback.setAttribute('role', 'status');
      const list = el('ol');
      let localGeneration = 0;
      async function searchLocal(event) {
        event.preventDefault();
        if (disposed) return;
        const version = ++localGeneration;
        const isCurrent = () => !disposed && version === localGeneration;
        const query = queryInput.value.trim();
        list.replaceChildren();
        if (!query) {
          feedback.textContent = 'Enter a local evidence search term.';
          return;
        }
        feedback.textContent = 'Searching local evidence…';
        try {
          const {hits} = await call('search_evidence', {query, limit: 20});
          if (!isCurrent()) return;
          feedback.textContent = hits.length + (hits.length === 1 ? ' indexed claim' : ' indexed claims');
          for (const {citation, title, claim, rank} of hits) {
            const provenance = [citation, 'Claim ' + claim.key, claim.locator, 'SHA-256 ' + claim.source_sha256, 'BM25 rank ' + rank];
            const item = el('li');
            item.append(el('h4', title), el('blockquote', claim.text), ...provenance.map(line => el('p', line)),
              button('Ask Research Bot about claim', async () => {
                if (!isCurrent()) return;
                try {
                  await askBot(['What does this claim support?', '', 'Project ' + projectId, title, ...provenance, claim.text].join('\n'));
                } catch (error) { if (isCurrent()) feedback.textContent = errorMessage(error); }
              }));
            list.append(item);
          }
        } catch (error) { if (isCurrent()) feedback.textContent = errorMessage(error); }
      }
      const searchButton = button('Search local evidence', searchLocal);
      searchButton.type = 'submit';
      searchButton.className = 'ac-button';
      searchForm.addEventListener('submit', searchLocal);
      searchForm.append(queryInput, searchButton);
      section.append(el('h3', heading), searchForm, feedback, list);
      return section;
    }

    const graphButton = operation('Citation graph', async version => {
      const pins = new Map(editions().filter(item => item.media_type === 'application/json' &&
        providers.some(([id]) => item.name === 'discovery-' + id + '.json')).map(item => [editionKey(item), item]));
      for (const [key, receipt] of saved) pins.set(key, receipt);
      if (!pins.size) throw new Error('Add a paper to the project or select a Results page with saved papers.');
      const graph = await call('citation_graph', {editions: [...pins.values()]});
      if (!current(version)) return;
      details.replaceChildren(el('h3', 'Citation graph'), el('p', pins.size + (pins.size === 1 ? ' saved edition' : ' saved editions')));
      if (!graph.edges.length) details.append(el('p', 'No citation links in these editions.'));
      for (const edge of graph.edges) details.append(el('p', edge.citing + ' → ' + edge.cited));
    });

    function showPaper(paper, record) {
      ++generation;
      const output = el('div');
      const actions = el('div');
      details.replaceChildren(el('h3', record.title), actions, output);
      function field(label, key, render) {
        actions.append(operation(label, async version => {
          const data = await call(key, {paper});
          if (current(version)) { output.replaceChildren(); render(data); }
        }));
      }
      field('Paper details', 'paper_details', data => {
        output.append(el('p', (data.authors || []).join(', ')), el('p', [data.year, data.doi || data.id].filter(Boolean).join(' · ')));
      });
      field('Open access', 'oa_status', data => {
        output.append(el('p', ({open: 'Open access', restricted: 'Restricted access', metadata_only: 'Metadata only'})[data.access]));
        if (data.url) output.append(el('p', data.url));
      });
      field('Export citation', 'export_citation', data => {
        output.append(el('h4', 'BibTeX'), el('pre', data.bibtex), el('h4', 'CSL-JSON'), el('pre', JSON.stringify(data.csl_json, null, 2)));
        for (const [name, type, content] of [
          ['citation.bib', 'application/x-bibtex', data.bibtex],
          ['citation.json', 'application/json', JSON.stringify(data.csl_json, null, 2)]
        ]) {
          const link = el('a', 'Download ' + name);
          link.download = name;
          link.href = 'data:' + type + ';charset=utf-8,' + encodeURIComponent(content);
          output.append(link);
        }
      });
      const add = operation('Add to project', async version => {
        add.disabled = true;
        let receipt;
        try { receipt = await call('add_to_project', {paper}); }
        catch (error) { add.disabled = false; throw error; }
        if (disposed) return;
        saved.set(editionKey(receipt), receipt);
        add.textContent = 'Added to project';
        if (current(version)) output.replaceChildren(el('p', 'Saved ' + receipt.name + ' · edition ' + receipt.version),
          button('Open published edition', () => openEdition(receipt)));
      });
      actions.append(add);
      actions.append(operation('Ask Research Bot', () => ask(paper, record)));
      const pdfs = editions().filter(item => item.media_type === 'application/pdf');
      actions.append(el('h4', 'Evidence viewer'));
      if (!pdfs.length) {
        actions.append(el('p', 'Open Literature from a Results page containing the project PDF to inspect a passage.'));
        return;
      }
      const pdfChoice = el('select');
      pdfChoice.setAttribute('aria-label', 'Project PDF edition');
      pdfs.forEach((item, index) => {
        const option = el('option', item.name + ' · v' + item.version);
        option.value = String(index);
        pdfChoice.append(option);
      });
      const number = el('input');
      number.type = 'number';
      number.value = '1';
      number.min = '1';
      number.setAttribute('aria-label', 'PDF page number');
      actions.append(el('p', 'Choose the project PDF and page that belong to this paper.'), pdfChoice, number,
        operation('Open PDF page text', async version => {
          const pdf = pdfs[Number(pdfChoice.value)];
          const pageNumber = Number(number.value);
          if (!Number.isSafeInteger(pageNumber) || pageNumber < 1) throw new Error('Enter a positive page number.');
          const bytes = await invoke('publication_pdf', {projectId, name: pdf.name, version: pdf.version, sha256: pdf.sha256});
          if (!current(version)) return;
          const text = (await readPage(bytes, pageNumber)).replace(/\r\n?/g, '\n');
          if (!current(version)) return;
          const transcript = await call('save_pdf_page', {page: {paper, pdf, page_number: pageNumber, text}});
          if (!current(version)) return;
          const page = await call('evidence_viewer', {transcript});
          if (!current(version)) return;
          const selection = el('textarea');
          selection.readOnly = true;
          selection.setAttribute('aria-label', 'Select a passage from page ' + page.page_number);
          selection.value = page.text;
          const evidence = el('div');
          output.replaceChildren(el('h4', pdf.name + ' · page ' + page.page_number), selection,
            operation('Show selected passage', async passVersion => {
              const {selectionStart: start, selectionEnd: end} = selection;
              if (start === end) throw new Error('Select a passage from the page text.');
              const encoder = new TextEncoder();
              const passage = await call('source_passage', {transcript,
                start_byte: encoder.encode(page.text.slice(0, start)).length,
                end_byte: encoder.encode(page.text.slice(0, end)).length});
              if (!current(passVersion)) return;
              evidence.replaceChildren(el('blockquote', passage.quote),
                el('p', 'Page ' + passage.page_number + ' · UTF-8 bytes [' + passage.start_byte + ', ' + passage.end_byte + ')'),
                el('p', 'PDF SHA-256 ' + passage.pdf.sha256), el('p', 'Passage SHA-256 ' + passage.quote_sha256),
                operation('Ask Research Bot about passage', () => ask(paper, record, passage)),
                el('p', 'Indexing this passage replaces the indexed claims for this citation.'),
                operation('Index passage in local FTS5', async indexVersion => {
                  const {pdf, page_number, start_byte, end_byte} = passage;
                  const claim = {
                    key: pdf.sha256 + ':' + page_number + ':' + start_byte + '-' + end_byte,
                    text: passage.quote,
                    locator: pdf.name + ' v' + pdf.version + ' p.' + page_number + ' [' + start_byte + ',' + end_byte + ')',
                    source_sha256: passage.quote_sha256
                  };
                  await call('index_evidence', {papers: [{citation: record.doi || record.id, title: record.title, claims: [claim]}]});
                  if (current(indexVersion)) status.textContent = 'Passage indexed in local evidence.';
                }));
            }), evidence);
        }));
    }

    async function search(input) {
      const version = ++generation;
      forgetSearch();
      graphButton.disabled = true;
      results.replaceChildren();
      details.replaceChildren();
      status.textContent = 'Searching…';
      try {
        active = crypto.randomUUID();
        const data = await call('search', {input, request_id: active});
        if (!current(version)) return;
        if (data.status === 'PendingCredentials') {
          status.textContent = 'Pending credentials · configure ' + data.required + ' on the host.';
          return;
        }
        if (data.status !== 'Ready' || !window.AthenaNativeResults.validEdition(data.receipt, projectId) ||
            data.page?.search?.provider !== input.provider || !Array.isArray(data.page.search.papers)) {
          throw new Error('The host returned an invalid literature page.');
        }
        const rows = data.page.search.papers;
        status.textContent = rows.length + (rows.length === 1 ? ' result' : ' results') + (data.cached ? ' · project cache' : '');
        rows.forEach((row, index) => {
          const li = el('li');
          li.append(button(row.title, () => showPaper({page: data.receipt, index}, row)));
          results.append(li);
        });
        if (data.page.next) {
          const li = el('li');
          li.append(button('Next page', () => search({...input, cursor: data.page.next})));
          results.append(li);
        }
      } catch (error) { showError(error, version); }
      finally { if (current(version)) { active = null; graphButton.disabled = false; } }
    }
    form.addEventListener('submit', event => {
      event.preventDefault();
      if (term.value.trim()) void search({provider: source.value, query: term.value.trim(), limit: 10, cursor: null});
    });
    form.append(source, term, submit);
    root.replaceChildren(form, status, results, graphButton, details, localEvidenceSection());
    return {dispose() { disposed = true; ++generation; forgetSearch(); root.replaceChildren(); }};
  }
  window.AthenaNativeLiteratureEvidence = Object.freeze({mount});
})();
