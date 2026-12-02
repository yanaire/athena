/* UTF-8 CSV. Index logical records by byte offset, then decode only the visible pages. */
(() => {
  'use strict';
  const C = window.AthenaSurfaceContract;
  const pageSize = 32;
  const maxRecordBytes = 256 * 1024;
  const decoder = new TextDecoder('utf-8', { fatal: true });

  async function readText(read, start, end) {
    const buffer = new Uint8Array(end - start);
    for (let pos = start; pos < end; pos += C.rangeBytes) {
      buffer.set(await read(pos, Math.min(end - pos, C.rangeBytes)), pos - start);
    }
    return decoder.decode(buffer);
  }

  async function indexCsv(ref, read) {
    const offsets = [];
    let rows = 0, start = 0, quoted = false, content = false, header = null;
    function record(end) {
      if (content) {
        if (!header) header = [start, end];
        else {
          if (rows % pageSize === 0) offsets.push(start);
          rows++;
        }
      }
      start = end + 1;
      content = false;
    }
    for (let pos = 0; pos < ref.bytes; pos += C.rangeBytes) {
      const bytes = await read(pos, Math.min(C.rangeBytes, ref.bytes - pos));
      for (let i = 0; i < bytes.length; i++) {
        const b = bytes[i];
        if (pos + i - start > maxRecordBytes) throw new Error('CSV record exceeds 256 KiB.');
        if (b === 34) quoted = !quoted; // An escaped pair toggles twice, even across reads.
        if (!quoted && (b === 10 || b === 13)) record(pos + i);
        else if (b !== 32 && b !== 9) content = true;
      }
    }
    if (quoted) throw new Error('Unterminated quoted CSV field.');
    record(ref.bytes);
    if (!header) throw new Error('CSV header is missing.');
    const headerText = await readText(read, ...header);
    const parse = window.AthenaEngineeringRenderers.parseCsv;
    const columns = parse(headerText).headers;
    if (!columns.length || columns.some(c => !c) || new Set(columns).size !== columns.length) {
      throw new Error('CSV columns need unique, nonempty names.');
    }
    offsets.push(ref.bytes);
    return { rows, columns, async page(number) {
      if (!Number.isSafeInteger(number) || number < 0 || number >= offsets.length - 1) throw new RangeError('Invalid CSV page.');
      // Blank lines between logical records may span many chunks. Stream them too.
      const records = [];
      let pieces = [], size = 0, inQuotes = false;
      function append(bytes) {
        if (!bytes.length) return;
        size += bytes.length;
        if (size > maxRecordBytes) throw new Error('CSV record exceeds 256 KiB.');
        pieces.push(bytes);
      }
      function flush() {
        if (!size) return;
        const bytes = new Uint8Array(size);
        let offset = 0;
        for (const piece of pieces) { bytes.set(piece, offset); offset += piece.length; }
        const line = decoder.decode(bytes);
        if (line.trim()) records.push(line);
        pieces = [];
        size = 0;
      }
      for (let pos = offsets[number]; pos < offsets[number + 1]; pos += C.rangeBytes) {
        const bytes = await read(pos, Math.min(C.rangeBytes, offsets[number + 1] - pos));
        let from = 0;
        for (let i = 0; i < bytes.length; i++) {
          if (bytes[i] === 34) inQuotes = !inQuotes;
          if (!inQuotes && (bytes[i] === 13 || bytes[i] === 10)) {
            append(bytes.subarray(from, i));
            flush();
            from = i + 1;
          }
        }
        append(bytes.subarray(from));
      }
      flush();
      return parse(headerText + '\n' + records.join('\n'), pageSize).rows;
    } };
  }

  function stats(rows, column) {
    const values = rows.map(row => row[column]?.trim()).filter(Boolean).map(Number).filter(Number.isFinite);
    if (!values.length) return null;
    return { min: Math.min(...values), max: Math.max(...values),
      mean: values.reduce((sum, value) => sum + value / values.length, 0) };
  }

  function mount(host, options) {
    const { artifactRef: ref, store } = options;
    const source = C.openScientificSource(ref, options);
    let destroyed = false, index, revision = 0, first = -1, rows = [], rowScale = 24;
    const pages = new Map();
    async function read(offset, length) {
      if (destroyed) throw new Error('Viewer closed.');
      return source(offset, length);
    }
    host.innerHTML = '<h3>Large CSV viewer</h3><label>Columns <select multiple></select></label>' +
      '<label>First row <input type="range" min="0" value="0" step="1"></label><output></output>' +
      '<div class="csv-viewport" tabindex="0"><div class="csv-track"><table><thead></thead><tbody></tbody></table></div></div>' +
      '<p aria-live="polite"></p><button type="button">Ask Bot about selection</button>';
    const q = s => host.querySelector(s);
    const columns = q('select'), slider = q('input'), status = q('p'), button = q('button');
    const viewport = q('.csv-viewport'), track = q('.csv-track'), table = q('table');
    viewport.style.cssText = 'height:360px;overflow:auto;position:relative';
    track.style.position = 'relative';
    table.style.cssText = 'position:absolute;left:0;min-width:100%;white-space:nowrap';
    slider.disabled = true;
    button.disabled = true;
    const key = ref.dataVersionKey;
    const selection = () => store.getSelection(key) || {};
    function update(patch) { store.setSelection(key, { ...selection(), ...patch }); }
    function paint() {
      if (!index || destroyed || first < 0) return;
      const chosen = selection().selectedColumns || [];
      const visible = chosen.length ? chosen : index.columns.slice(0, 8);
      for (const option of columns.options) option.selected = chosen.includes(option.value);
      const head = document.createElement('tr');
      for (const title of ['Row', ...visible]) {
        const th = document.createElement('th'); th.textContent = title; head.append(th);
      }
      q('thead').replaceChildren(head);
      table.style.top = Math.floor(first * rowScale) + 'px';
      const selected = selection().selectedRows || [];
      q('tbody').replaceChildren(...rows.map((row, i) => {
        const id = first + i;
        const tr = document.createElement('tr');
        const pick = document.createElement('input');
        pick.type = 'checkbox';
        pick.setAttribute('aria-label', 'Select row ' + (id + 1));
        pick.checked = selected.includes(id);
        pick.onchange = () => update({ selectedRows: pick.checked ? [...selected, id] : selected.filter(r => r !== id) });
        const label = document.createElement('td');
        label.append(pick, String(id + 1)); tr.append(label);
        for (const c of visible) {
          const cell = document.createElement('td'); cell.textContent = row[c]; cell.style.cssText = 'max-width:32ch;overflow:hidden;text-overflow:ellipsis'; tr.append(cell);
        }
        return tr;
      }));
      q('output').textContent = rows.length ? 'Rows ' + (1 + first) + '–' + (first + rows.length) + ' of ' + index.rows : '0 rows';
      status.textContent = visible.flatMap(c => {
        const s = stats(rows, c);
        return s ? [c + ' min ' + s.min + ', mean ' + s.mean.toPrecision(5) + ', max ' + s.max] : [];
      }).map(s => 'Visible rows · ' + s).join(' | ');
      button.disabled = !options.onAskBot || (!selected.length && !chosen.length);
    }
    function loadPage(number) {
      if (!pages.has(number)) {
        const pending = index.page(number);
        pages.set(number, pending);
        pending.catch(() => { if (pages.get(number) === pending) pages.delete(number); });
        if (pages.size > 3) pages.delete(pages.keys().next().value);
      }
      return pages.get(number);
    }
    async function showWindow(row) {
      const request = ++revision;
      const number = Math.floor(row / pageSize), skip = row % pageSize;
      let result = index.rows ? (await loadPage(number)).slice(skip) : [];
      if (skip && result.length < pageSize && row + result.length < index.rows) {
        result = result.concat((await loadPage(number + 1)).slice(0, skip));
      }
      if (destroyed || revision !== request) return;
      rows = result; first = row; slider.value = String(row); paint();
    }
    function failed(err) { if (!destroyed) status.textContent = err.message; }
    function scrollToRow(row) {
      if (!index || !Number.isSafeInteger(row) || row < 0 || row >= Math.max(index.rows, 1)) throw new RangeError('Invalid CSV row.');
      viewport.scrollTop = Math.ceil(row * rowScale);
      return showWindow(row);
    }
    viewport.onscroll = () => {
      if (index?.rows) void showWindow(Math.min(index.rows - 1, Math.floor(viewport.scrollTop / rowScale))).catch(failed);
    };
    slider.oninput = () => { void scrollToRow(Number(slider.value)).catch(failed); };
    columns.onchange = () => update({ selectedColumns: Array.from(columns.options).filter(o => o.selected).map(o => o.value) });
    button.onclick = () => {
      C.scientificView(ref, options.view, options.getProjectId());
      options.onAskBot(ref, selection());
    };
    const off = store.subscribe(change => { if (change.dataVersionKey === key) paint(); });
    status.textContent = 'Indexing CSV rows…';
    const ready = (async () => {
      index = await indexCsv(ref, read);
      if (destroyed) return;
      for (const c of index.columns) {
        const o = document.createElement('option'); o.value = c; o.textContent = c; columns.append(o);
      }
      rowScale = Math.min(24, 8_000_000 / Math.max(1, index.rows));
      track.style.height = (Math.ceil((index.rows - 1) * rowScale) + 360) + 'px';
      slider.max = String(Math.max(0, index.rows - 1));
      slider.disabled = index.rows < 2;
      await showWindow(0);
    })();
    ready.catch(failed);
    return { ready, scrollToRow, destroy() { destroyed = true; off(); host.replaceChildren(); } };
  }

  window.AthenaCsvViewer = Object.freeze({ indexCsv, pageSize, stats, mount });
})();
