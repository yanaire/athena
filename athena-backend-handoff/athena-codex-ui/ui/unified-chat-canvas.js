/* Chat owns the conversation. Each preview owns only its DOM and local view state. */
(() => {
  'use strict';

  const kinds = new Set(['cad3d', 'mesh', 'matlab_plot', 'chart', 'scientific_signal', 'scientific_field', 'circuit', 'data_table', 'paper_preview']);
  const labels = {cad3d: 'CAD', mesh: 'Mesh', matlab_plot: 'MATLAB plot', chart: 'Chart',
    scientific_signal: 'Signal', scientific_field: 'Field', circuit: 'SPICE', data_table: 'Data table', paper_preview: 'Paper'};
  const cleanTitle = (name, text) => {
    const base = String(name || '')
      .replace(/^study-[a-f0-9]{16,64}-(?:live-\d+-)?/i, '')
      .replace(/^literature-page-[a-f0-9]{16,64}\.json$/i, 'literature-search-page.json');
    const repMatch = base.match(/^replication-(\d+)-(.+)$/i);
    const prefix = repMatch ? `Replication ${repMatch[1]} · ` : '';
    const core = repMatch ? repMatch[2] : base;
    if (/^manuscript\.md$/i.test(core)) {
      const h1 = typeof text === 'string' && text.match(/^#\s+(.+)$/m);
      return prefix + (h1 ? h1[1].trim() : 'Research Manuscript');
    }
    const friendlyMap = {
      'literature_review.md': 'Literature Review',
      'research_gap.md': 'Research Gap Analysis',
      'verification_report.json': 'Baseline vs. Proposed Verification',
      'study_python_verification.json': 'Fresh-Kernel Verification',
      'experiment_results.csv': 'Classification Results Table',
      'baseline.json': 'Baseline Experiment Metrics',
      'proposed.json': 'Proposed Method Metrics',
      'experiment_protocol.json': 'Preregistered Experiment Protocol',
      'hypothesis.json': 'Research Hypothesis',
      'research_plan.json': 'Research Plan',
      'references.bib': 'Bibliography (BibTeX)',
      'research_notebook.ipynb': 'Reproducible Python Notebook',
      'project.athena': 'Reproducible Study Bundle',
      'literature-search-page.json': 'Literature Search Results',
    };
    const mapped = friendlyMap[core.toLowerCase()];
    if (mapped) return prefix + mapped;
    return base;
  };
  const streams = new WeakMap(), homes = new WeakMap(), figures = new WeakMap();
  const SVG = 'http://www.w3.org/2000/svg';
  const MAX_POINTS = 4096, MAX_ROWS = 120, MAX_SERIES = 16;
  const palette = ['var(--auc-trace-1)', 'var(--auc-trace-2)', 'var(--auc-trace-3)', 'var(--auc-trace-4)'];
  const number = v => (typeof v === 'number' || typeof v === 'string' && v.trim()) && Number.isFinite(Number(v)) ? Number(v) : NaN;
  const fmt = n => Number(n.toPrecision(5)).toString();
  const scalar = v => ['string', 'number', 'boolean'].includes(typeof v);
  const list = v => Array.isArray(v) ? v : [];

  function el(tag, value, cls) {
    const node = document.createElement(tag);
    if (value != null) node.textContent = String(value);
    if (cls) node.className = cls;
    return node;
  }
  function svg(tag, attrs, value) {
    const node = document.createElementNS(SVG, tag);
    for (const [key, v] of Object.entries(attrs)) node.setAttribute(key, String(v));
    if (value != null) node.textContent = value;
    return node;
  }
  function button(parent, action, label, fn) {
    const b = el('button', label);
    b.type = 'button';
    b.dataset.aucAction = action;
    b.addEventListener('click', fn);
    parent.append(b);
    return b;
  }
  function kindOf(a) {
    if (!a || typeof a !== 'object') return null;
    const ref = a.ref || a.pubRef || a;
    const explicit = [a.kind, a.resultKind, a.surfaceKind, a.surface, ref.resultKind].find(k => kinds.has(k));
    if (explicit) return explicit;
    const name = String(ref.name || a.title || '').toLowerCase();
    if (/\.(obj|stl|step|stp)$/.test(name)) return 'cad3d';
    if (/\.(cir|sp|spice)$/.test(name)) return 'circuit';
    if (/\.msh$/.test(name)) return 'mesh';
    if (/\.vtu$/.test(name)) return 'scientific_field';
    if (/matlab|octave/.test(name) && name.endsWith('.csv')) return 'matlab_plot';
    const inferred = window.AthenaEngineeringRenderers?.inferSurfaceKind?.(ref, a.data, a.text);
    if (kinds.has(inferred)) return inferred;
    const media = ref.mediaType || ref.media_type;
    if (media === 'image/png' || media === 'image/svg+xml') return 'chart';
    if (media === 'text/csv' || name.endsWith('.csv')) return /bode/.test(name) ? 'circuit'
      : /matlab|octave/.test(name) ? 'matlab_plot' : /signal|emg|transient/.test(name) ? 'scientific_signal' : 'data_table';
    if ((media === 'application/json' || name.endsWith('.json'))
      && (/(verification_report|baseline|proposed|study_python_verification)\.json$/.test(name)
        || (a.data && (typeof a.data.baseline_balanced_accuracy === 'number' || typeof a.data.metrics?.balanced_accuracy === 'number')))) {
      return 'chart';
    }
    if ((media === 'text/markdown' || name.endsWith('.md')) && /(manuscript|literature_review|research_gap)\.md$/.test(name)) {
      return 'paper_preview';
    }
    return null;
  }

  function bounds(values) {
    let lo = Infinity, hi = -Infinity;
    for (const v of values) if (Number.isFinite(v)) { lo = Math.min(lo, v); hi = Math.max(hi, v); }
    return [lo, hi];
  }
  function fraction(v, lo, hi) {
    if (hi === lo) return 0.5;
    return Number.isFinite(hi-lo) ? (v-lo)/(hi-lo) : (v/2-lo/2)/(hi/2-lo/2);
  }
  function geom(data, text) {
    const source = data.geometry || data.mesh || data;
    let vertices = list(source.vertices).slice(0, MAX_POINTS);
    let faces = list(source.faces).slice(0, MAX_POINTS);
    let bounding = false;
    if (!vertices.length && typeof text === 'string') {
      vertices = []; faces = [];
      let facet = [];
      for (const line of text.slice(0, 1024 * 1024).split(/\r?\n/)) {
        const [cmd, ...args] = line.trim().split(/\s+/);
        if (cmd === 'v' || cmd === 'vertex') {
          if (vertices.length >= MAX_POINTS) break;
          vertices.push(args.slice(0, 3));
          if (cmd === 'vertex') facet.push(vertices.length - 1);
          if (facet.length === 3) { faces.push(facet); facet = []; }
        } else if (cmd === 'f' && faces.length < MAX_POINTS) {
          faces.push(args.slice(0, 128).map(s => {
            const index = Number(s.split('/')[0]);
            return index < 0 ? vertices.length + index : index - 1;
          }));
        }
      }
    }
    if (!vertices.length) {
      const summary = source.summary || source;
      const box = summary.bounds || summary.boundingBox || summary.bbox;
      const dims = summary.dimensionsMm || summary.dimensions;
      const lo = box?.min || [0, 0, 0];
      const hi = box?.max || (Array.isArray(dims) ? dims : dims && [dims.length ?? dims.lengthMm, dims.width ?? dims.widthMm, dims.height ?? dims.heightMm]);
      if (!Array.isArray(hi) || !Array.isArray(lo) || ![0, 1, 2].every(i => Number.isFinite(number(lo[i])) && number(hi[i]) >= number(lo[i]))) return null;
      vertices = Array.from({length: 8}, (_, n) => [0, 1, 2].map(i => (n & (1 << i) ? hi : lo)[i]));
      faces = [[0,1,3,2], [4,6,7,5], [0,4,5,1], [2,3,7,6], [0,2,6,4], [1,5,7,3]];
      bounding = true;
    }
    const xyz = vertices.map(p => [number(p?.[0] ?? p?.x), number(p?.[1] ?? p?.y), number(p?.[2] ?? p?.z)]);
    const valid = xyz.map(p => p.every(Number.isFinite));
    if (!valid.some(Boolean)) return null;
    const ranges = [0, 1, 2].map(i => bounds(xyz.filter((_, j) => valid[j]).map(p => p[i])));
    const span = Math.max(...ranges.map(([a, b]) => b - a)) || 1;
    if (!Number.isFinite(span)) return null;
    const points = xyz.map(p => p.map((v, i) => (v - ranges[i][0]) / span - (ranges[i][1] - ranges[i][0]) / span / 2));
    const polygons = faces.filter(f => Array.isArray(f) && f.length >= 3 && f.length <= 128 && f.every(i => Number.isInteger(i) && valid[i]));
    return {points, valid, polygons, bounding};
  }

  function cadPreview(stage, controls, model) {
    let x, y, zoom, solid;
    const picture = svg('svg', {viewBox: '0 0 400 200', role: 'img', 'aria-label': model.bounding ? 'Isometric bounding box' : 'Projected mesh geometry'});
    stage.append(picture);
    function draw() {
      const pts = model.points.map(([a,b,c]) => {
        const u = a * Math.cos(y) + b * Math.sin(y), v = -a * Math.sin(y) + b * Math.cos(y);
        return [200 + 112 * zoom * u, 100 - 112 * zoom * (c * Math.cos(x) - v * Math.sin(x)), c * Math.sin(x) + v * Math.cos(x)];
      });
      const faces = model.polygons.map(face => ({face, depth: face.reduce((sum, i) => sum + pts[i][2], 0) / face.length}));
      faces.sort((a,b) => a.depth - b.depth);
      const nodes = faces.map(({face}) => svg('polygon', {
        points: face.map(i => pts[i].slice(0,2).map(n => n.toFixed(2)).join(',')).join(' '),
        fill: solid ? 'var(--auc-solid)' : 'none', stroke: 'currentColor', 'stroke-width': 1.35
      }));
      if (!nodes.length) pts.forEach(([cx,cy], i) => { if (model.valid[i]) nodes.push(svg('circle', {cx, cy, r: 2, fill: 'currentColor'})); });
      picture.replaceChildren(...nodes);
      mode.setAttribute('aria-pressed', String(solid));
      zin.disabled = zoom >= 3;
      zout.disabled = zoom <= 0.4;
    }
    function reset() { x = Math.PI / 6; y = -Math.PI / 4; zoom = 1; solid = false; draw(); }
    button(controls, 'rotate-x', 'Rotate X', () => { x += Math.PI / 12; draw(); });
    button(controls, 'rotate-y', 'Rotate Y', () => { y += Math.PI / 12; draw(); });
    const zout = button(controls, 'zoom-out', 'Zoom −', () => { zoom = Math.max(0.4, zoom / 1.25); draw(); });
    const zin = button(controls, 'zoom-in', 'Zoom +', () => { zoom = Math.min(3, zoom * 1.25); draw(); });
    const mode = button(controls, 'mode', 'Solid', () => { solid = !solid; draw(); });
    mode.disabled = !model.polygons.length;
    button(controls, 'reset', 'Reset view', reset);
    if (model.bounding) stage.append(el('p', 'Bounding box from reported dimensions', 'auc-note'));
    reset();
  }

  function csvRows(text) {
    if (window.AthenaEngineeringRenderers?.parseCsv) return window.AthenaEngineeringRenderers.parseCsv(text, MAX_POINTS);
    const records = [];
    let row = [], cell = '', quoted = false;
    for (let i = 0; i < text.length && records.length <= MAX_POINTS; i++) {
      const ch = text[i];
      if (ch === '"') {
        if (quoted && text[i + 1] === '"') { cell += '"'; i++; } else quoted = !quoted;
      } else if (!quoted && ch === ',') { row.push(cell); cell = ''; }
      else if (!quoted && (ch === '\n' || ch === '\r')) {
        if (ch === '\r' && text[i + 1] === '\n') i++;
        if (row.length || cell) records.push([...row, cell]);
        row = []; cell = '';
      } else cell += ch;
    }
    if (row.length || cell) records.push([...row, cell]);
    return {headers: records.shift() || [], rows: records};
  }
  function tableData(data, text, ref) {
    if (text && (ref.mediaType === 'text/csv' || /\.csv$/i.test(ref.name))) return csvRows(text);
    const rows = list(data.rows);
    let headers = list(data.columns || data.headers).map(col => String(col?.name ?? col));
    if (!headers.length && rows[0] && !Array.isArray(rows[0])) headers = Object.keys(rows[0]);
    return {headers, rows};
  }
  const cellAt = (row, key, i) => Array.isArray(row) ? row[i] : row?.[key];
  function traces(data, table) {
    const raw = Array.isArray(data.series) ? data.series : Array.isArray(data.channels) ? data.channels
      : table.headers.length > 1 ? table.headers.slice(1, MAX_SERIES + 1).map((name, i) => ({
        name, x: table.rows.map(r => cellAt(r, table.headers[0], 0)), y: table.rows.map(r => cellAt(r, name, i + 1))
      })) : [data];
    return raw.slice(0, MAX_SERIES).map((s, i) => {
      s ||= {};
      const pairs = list(s.points || s.samples || (Array.isArray(s.data?.[0]) && s.data) || (Array.isArray(s[0]) && s));
      const ys = list(s.y || s.yData || s.values || s.data || (Array.isArray(s) && s));
      const xs = list(s.x || s.xData || data.x || data.time);
      const n = pairs.length || ys.length, count = Math.min(n, MAX_POINTS);
      const points = Array.from({length: count}, (_, k) => {
        const j = count === 1 ? 0 : Math.round(k * (n - 1) / (count - 1)), p = pairs[j];
        if (pairs.length && p != null && typeof p === 'object') return [number(p[0] ?? p.x ?? p.timeSeconds), number(p[1] ?? p.y ?? p.value ?? p.outputVolt)];
        return [xs.length ? number(xs[j]) : j, number(pairs.length ? p : ys[j])];
      });
      return {name: String(s.name || s.label || data.yLabel || 'Series ' + (i + 1)), points};
    }).filter(s => s.points.some(p => p.every(Number.isFinite)));
  }

  function copyMetrics(controls, status, lines) {
    button(controls, 'copy', 'Copy metrics', async () => {
      const value = lines.join('\n');
      try { await navigator.clipboard.writeText(value); status.textContent = 'Metrics copied.'; }
      catch { status.textContent = 'Clipboard unavailable. ' + lines.join(' · '); }
    });
  }
  function plot(stage, controls, series, data, metrics) {
    const shown = series.map(() => true);
    let log = false;
    const picture = svg('svg', {viewBox: '0 0 440 190', role: 'img', 'aria-label': 'Data series plot'});
    const status = el('p', '', 'auc-note');
    status.setAttribute('role', 'status');
    stage.append(picture, status);
    const toggles = series.map((s,i) => button(controls, 'series', s.name, () => { shown[i] = !shown[i]; draw(); }));
    const scale = button(controls, 'scale', 'Log Y', () => { log = !log; draw(); });
    const values = Object.entries(metrics).map(([k,v]) => k + ': ' + v);
    for (const s of series) {
      const [min,max] = bounds(s.points.filter(p => p.every(Number.isFinite)).map(p => p[1]));
      values.push(s.name + ' · preview min ' + fmt(min) + ', max ' + fmt(max));
    }
    copyMetrics(controls, status, values);
    function draw() {
      const ok = p => p.every(Number.isFinite) && (!log || p[1] > 0);
      const visible = series.flatMap((s,i) => shown[i] ? s.points.filter(ok) : []);
      toggles.forEach((b,i) => b.setAttribute('aria-pressed', String(shown[i])));
      scale.setAttribute('aria-pressed', String(log));
      picture.replaceChildren();
      status.textContent = !visible.length ? shown.some(Boolean) ? 'No values on this scale.' : 'Select a series to display.' : '';
      if (!visible.length) return;
      const [xl,xh] = bounds(visible.map(p => p[0])), [yl,yh] = bounds(visible.map(p => p[1]));
      const trans = log ? Math.log10 : v => v;
      picture.append(svg('path', {d:'M48 18V160H424', fill:'none', stroke:'currentColor', opacity:0.4}));
      for (const [x,y,label,anchor] of [[44,22,fmt(yh),'end'],[44,160,fmt(yl),'end'],[48,179,fmt(xl),'start'],[424,179,fmt(xh),'end'],
        [54,12,(log ? 'log Y · ' : '') + (data.yLabel || data.unit || ''),'start'],[236,179,data.xLabel || '','middle']]) {
        picture.append(svg('text', {x,y,'text-anchor':anchor}, label));
      }
      series.forEach((s,i) => {
        if (!shown[i]) return;
        let path = '', count = 0, point, pen = false;
        const color = palette[i % palette.length];
        for (const p of s.points) {
          if (!ok(p)) { pen = false; continue; }
          point = [48 + fraction(p[0], xl,xh)*376, 160 - fraction(trans(p[1]),trans(yl),trans(yh))*138];
          path += (pen ? 'L' : 'M') + point.map(v => v.toFixed(2)).join(' ') + ' ';
          count++; pen = true;
        }
        if (count === 1) picture.append(svg('circle', {cx:point[0],cy:point[1],r:3,fill:color,'data-auc-series':i}));
        if (count > 1) picture.append(svg('path', {d:path,fill:'none',stroke:color,'stroke-width':2,'data-auc-series':i}));
      });
    }
    draw();
  }

  function field(stage, controls, matrix, metrics) {
    const rows = matrix.slice(0, 64), cols = Math.min(96, Math.max(0, ...rows.map(r => list(r).length)));
    const cells = rows.flatMap((r, y) => list(r).slice(0,cols).map((v,x) => ({x,y,v:number(v)}))).filter(c => Number.isFinite(c.v));
    if (!cells.length) return false;
    const picture = svg('svg', {viewBox:'0 0 ' + cols + ' ' + rows.length, role:'img', 'aria-label':'Field heatmap'});
    const note = el('p', '', 'auc-note');
    note.setAttribute('role','status');
    stage.append(picture, note);
    let log = false;
    const scale = button(controls,'scale','Log color scale', () => { log = !log; draw(); });
    function draw() {
      const visible = log ? cells.filter(c => c.v > 0) : cells;
      const [lo,hi] = bounds(visible.map(c => c.v));
      const trans = log ? Math.log10 : v => v;
      scale.setAttribute('aria-pressed',String(log));
      picture.replaceChildren(...visible.map(({x,y,v}) => {
        const intensity = lo === hi ? 1 : fraction(trans(v),trans(lo),trans(hi));
        const rect = svg('rect', {x,y,width:1,height:1,fill:'var(--auc-trace-1)',opacity:0.12 + 0.88*intensity});
        rect.append(svg('title', {}, '[' + y + ', ' + x + '] ' + v));
        return rect;
      }));
      note.textContent = visible.length ? 'Field range ' + fmt(lo) + ' – ' + fmt(hi) + ' · ' + rows.length + ' × ' + cols + ' preview' : 'No positive field values.';
    }
    draw();
    copyMetrics(controls, note, [note.textContent, ...Object.entries(metrics).map(([k,v]) => k + ': ' + v)]);
    return true;
  }

  function showTable(stage, {headers, rows}) {
    const table = el('table'), head = el('tr'), body = el('tbody'), cols = headers.slice(0,32);
    for (const h of cols) { const th = el('th', h); th.scope = 'col'; head.append(th); }
    const thead = el('thead'); thead.append(head); table.append(thead);
    for (const row of rows.slice(0,MAX_ROWS)) {
      const tr = el('tr');
      cols.forEach((h,i) => tr.append(el('td', cellAt(row,h,i) ?? '')));
      body.append(tr);
    }
    table.append(body); stage.append(table);
    if (rows.length > MAX_ROWS || headers.length > cols.length) stage.append(el('p', 'Showing ' + Math.min(rows.length, MAX_ROWS) + ' rows and ' + cols.length + ' columns.', 'auc-note'));
  }

  function circuitNetlist(stage, text) {
    // Each row is a named two-terminal connection. Equal net labels denote the same node.
    const parts = text.split(/\r?\n/).map(line => line.trim().split(/\s+/))
      .filter(parts => /^[RCLVID][\w.-]+$/i.test(parts[0]) && parts.length >= 4).slice(0, 24);
    if (!parts.length) return false;
    const pic = svg('svg', {viewBox:'0 0 400 ' + (parts.length * 48 + 8), role:'img', 'aria-label':'SPICE net connections'});
    parts.forEach(([name, from, to, ...value],i) => {
      const y = 33 + i * 48;
      pic.append(svg('text', {x:8,y}, from), svg('text', {x:392,y,'text-anchor':'end'}, to),
        svg('path', {d:'M95 ' + y + 'h68m74 0h68',fill:'none',stroke:'currentColor'}),
        svg('rect', {x:163,y:y-8,width:74,height:16,rx:2,fill:'var(--auc-solid)',stroke:'currentColor'}),
        svg('text', {x:200,y:y+3,'text-anchor':'middle'}, name),
        svg('text', {x:200,y:y-12,'text-anchor':'middle'}, value.join(' ')));
    });
    stage.append(pic);
    return true;
  }

  function renderInlineArtifact(container, artifact, expanded = false) {
    const kind = kindOf(artifact);
    if (!kind || !container) return null;
    const source = artifact.ref || artifact.pubRef || artifact;
    const rawTitle = String(artifact.title || source.name || labels[kind]);
    const ref = {artifactId: source.artifactId || artifact.id, name: source.name || rawTitle, version: source.version,
      mediaType: source.mediaType || source.media_type, verificationState: source.verificationState, resultKind: kind};
    const data = artifact.data ?? artifact.payload ?? artifact.structuredContent ?? artifact.execution?.structuredContent ?? artifact;
    const text = String(artifact.text ?? data.netlist ?? (typeof data === 'string' ? data : '')).slice(0, 1024 * 1024);
    const title = cleanTitle(rawTitle, text) || labels[kind];
    const card = el('section', null, 'auc-card'), header = el('header'), stage = el('div', null, 'auc-preview');
    card.dataset.kind = kind;
    card.setAttribute('aria-label', title);
    const identity = el('div', null, 'auc-identity');
    const titleEl = el('h3', title);
    titleEl.title = rawTitle;
    identity.append(el('span', labels[kind] + (ref.version != null ? ' · v' + ref.version : ''), 'auc-type'), titleEl);
    header.append(identity);
    const targetTab = kind === 'paper_preview' ? 'paper' : 'canvas';
    if (!expanded) button(header, 'expand', '크게 보기', e => e.currentTarget.dispatchEvent(
      new CustomEvent('athena:open-side-view', {bubbles:true, detail:{tab:targetTab, artifact}})));
    const controls = el('div', null, 'auc-controls');
    controls.setAttribute('role', 'group');
    controls.setAttribute('aria-label', title + ' view controls');
    card.append(header, stage, controls);
    const table = tableData(data, text, ref);
    const metrics = Object.fromEntries(Object.entries(data.metrics || artifact.metrics || data).filter(([k,v]) =>
      scalar(v) && (data.metrics || artifact.metrics || typeof v === 'number') && !['version','bytes','size','schemaVersion'].includes(k)).slice(0,24));
    let handle, rendered = false;
    const engineering = window.AthenaEngineeringRenderers;
    function showFigure(target) {
      const img = el('img');
      img.alt = title; img.src = figures.get(artifact);
      target.replaceChildren(img);
    }
    const publishedFigure = kind === 'chart' && figures.has(artifact);
    const publishedTable = kind === 'data_table' && text && table.headers.length;
    const publishedCircuit = kind === 'circuit' && (data.cutoffHz != null || data.rulesPassed != null || table.headers.includes('frequency_hz'));
    if (engineering?.mountEngineeringSurface && (publishedTable || publishedCircuit || publishedFigure)) {
      try {
        handle = engineering.mountEngineeringSurface(stage, {pubRef:ref, data, text, execution:artifact.execution,
          loadBinaryFigure:publishedFigure ? (_,target) => showFigure(target) : undefined,
          store:publishedTable ? window.AthenaSurfaceContract?.createSurfaceStore?.() : undefined});
        rendered = !!stage.firstElementChild;
        // Chat exposes read-only previews. Only the host's execution flow can submit a rerun.
        for (const b of stage.querySelectorAll('.aer-param-bar, [data-asr-action="ask-selection"], [data-asr-action="rerun-selection"]')) b.hidden = true;
        const rc = artifact.execution?.request?.invocation?.parameters;
        if (kind === 'circuit' && !(number(rc?.resistanceOhms) > 0 && number(rc?.capacitanceFarads) > 0)) {
          for (const dt of stage.querySelectorAll('dt')) if (dt.textContent.startsWith('Analytic f_c')) dt.parentElement.hidden = true;
        }
      } catch { stage.replaceChildren(); }
    }
    if (!rendered && figures.has(artifact)) {
      showFigure(stage); rendered = true;
    }
    if (!rendered && kind === 'paper_preview' && text) {
      const box = el('div', null, 'auc-paper-preview');
      box.style.cssText = 'max-height:240px;overflow:auto;padding:10px 12px;font-size:12.5px;line-height:1.55;color:var(--ac-text);';
      if (window.AthenaMarkdown?.render) {
        box.innerHTML = window.AthenaMarkdown.render(text.slice(0, 4000));
      } else {
        box.textContent = text.slice(0, 1400);
      }
      stage.append(box);
      rendered = true;
    }
    if (!rendered && kind === 'chart' && data && (typeof data.baseline_balanced_accuracy === 'number' || typeof data.metrics?.balanced_accuracy === 'number')) {
      const bars = [];
      if (typeof data.baseline_balanced_accuracy === 'number') bars.push({ label: 'Baseline', value: data.baseline_balanced_accuracy, color: 'var(--auc-trace-1)' });
      if (typeof data.proposed_balanced_accuracy === 'number') bars.push({ label: 'Proposed', value: data.proposed_balanced_accuracy, color: 'var(--auc-trace-2)' });
      if (!bars.length && typeof data.metrics?.balanced_accuracy === 'number') {
        bars.push({ label: data.method_label || data.method || 'Model', value: data.metrics.balanced_accuracy, color: 'var(--auc-trace-1)' });
      }
      const h = bars.length * 42 + 28;
      const pic = svg('svg', { viewBox: '0 0 420 ' + h, role: 'img', 'aria-label': title + ' balanced accuracy bar chart' });
      bars.forEach((bar, i) => {
        const y = 16 + i * 42;
        const pct = Math.max(0, Math.min(1, bar.value));
        const w = Math.max(4, Math.round(pct * 220));
        pic.append(
          svg('text', { x: 8, y: y + 16, fill: 'currentColor', 'font-size': 11.5 }, bar.label.slice(0, 18)),
          svg('rect', { x: 120, y: y + 3, width: 220, height: 18, rx: 4, fill: 'var(--auc-grid, rgba(128,128,128,0.16))' }),
          svg('rect', { x: 120, y: y + 3, width: w, height: 18, rx: 4, fill: bar.color }),
          svg('text', { x: 348, y: y + 16, fill: 'currentColor', 'font-size': 11.5, 'font-family': 'var(--ac-mono, monospace)' }, (pct * 100).toFixed(1) + '%')
        );
      });
      if (typeof data.improvement === 'number') {
        const delta = (data.improvement >= 0 ? '+' : '') + (data.improvement * 100).toFixed(2) + '%p';
        const status = data.reproduced ? (data.supported ? 'Reproduced · Supported' : 'Reproduced · Below threshold') : 'Replay check';
        pic.append(svg('text', { x: 8, y: h - 6, fill: 'currentColor', opacity: 0.72, 'font-size': 10.5 }, 'Δ ' + delta + ' · ' + status));
      }
      stage.append(pic);
      const kpi = el('div', null, 'auc-kpi-footer');
      kpi.style.cssText = 'display:grid;grid-template-columns:repeat(auto-fit,minmax(120px,1fr));gap:10px;padding:10px 12px 4px;border-top:1px solid var(--ac-line);margin-top:8px;';
      const addKpi = (lbl, val) => {
        const item = el('div');
        const k = el('div', lbl);
        k.style.cssText = 'font-size:11px;color:var(--ac-muted);';
        const v = el('div', val);
        v.style.cssText = 'font-size:14px;font-weight:650;color:var(--ac-text);margin-top:2px;';
        item.append(k, v);
        kpi.append(item);
      };
      if (typeof data.baseline_balanced_accuracy === 'number') addKpi('Baseline Accuracy', (data.baseline_balanced_accuracy * 100).toFixed(1) + '%');
      if (typeof data.proposed_balanced_accuracy === 'number') addKpi('Proposed Accuracy', (data.proposed_balanced_accuracy * 100).toFixed(1) + '%');
      if (typeof data.improvement === 'number') addKpi('Δ Improvement', (data.improvement >= 0 ? '+' : '') + (data.improvement * 100).toFixed(2) + '%p');
      if (typeof data.reproduced === 'boolean') addKpi('Fresh-Kernel Replay', data.reproduced ? 'Verified' : 'Mismatch');
      if (kpi.childElementCount) stage.append(kpi);
      rendered = true;
    }
    if (!rendered && (kind === 'cad3d' || kind === 'mesh')) {
      const model = geom(data, text);
      if (model) { cadPreview(stage, controls, model); rendered = true; }
    } else if (!rendered && kind === 'data_table') {
      if (table.headers.length && table.rows.length) { showTable(stage, table); rendered = true; }
    } else if (!rendered) {
      const matrix = data.z || data.grid || data.values;
      if (kind === 'scientific_field' && Array.isArray(matrix?.[0])) rendered = field(stage, controls, matrix, metrics);
      if (!rendered && kind === 'circuit' && text && !table.headers.length) rendered = circuitNetlist(stage, text);
      if (!rendered) {
        const series = traces(data, table);
        if (series.length) {
          plot(stage, controls, series, {...data, xLabel:data.xLabel || table.headers[0]}, metrics);
          rendered = true;
        }
      }
    }
    if (!rendered) stage.append(el('p', artifact.previewNote || (kind === 'mesh' || kind === 'cad3d'
      ? 'No geometry or bounds in this edition.' : 'No preview samples in this edition.'), 'auc-note'));
    if (!handle && Object.keys(metrics).length) {
      const dl = el('dl', null, 'auc-metrics');
      for (const [k,v] of Object.entries(metrics)) dl.append(el('dt', k), el('dd', v));
      stage.append(dl);
    }
    if (!handle && ref.verificationState && window.AthenaSurfaceRenderer?.verificationBadgeHTML) {
      const badge = el('span');
      // This first-party renderer escapes its allowlisted verification label and description.
      badge.innerHTML = window.AthenaSurfaceRenderer.verificationBadgeHTML(ref.verificationState);
      identity.append(badge);
    }
    container.append(card);
    return {element:card, destroy() { handle?.destroy?.(); card.remove(); }};
  }

  const sameReceipt = (a,b) => a && b && ['project','name','version','sha256','media_type','size','session','run'].every(key => a[key] === b[key]);
  async function verifiedBytes(payload, artifact) {
    const bytes = ArrayBuffer.isView(payload) ? new Uint8Array(payload.buffer,payload.byteOffset,payload.byteLength) : new Uint8Array(payload);
    if (bytes.byteLength !== artifact.bytes) throw Error('Edition size mismatch');
    const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
    if (Array.from(digest, n => n.toString(16).padStart(2,'0')).join('') !== artifact.sha256) throw Error('Edition digest mismatch');
    if (['image/png','image/svg+xml'].includes(artifact.mediaType)) {
      const uri = await new Promise((resolve,reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result); reader.onerror = reject;
        reader.readAsDataURL(new Blob([bytes], {type:artifact.mediaType}));
      });
      figures.set(artifact, uri);
    } else applyText(artifact, new TextDecoder().decode(bytes));
  }
  function applyText(a, text) {
    if (typeof text !== 'string') return;
    if (a.mediaType === 'application/json') {
      const data = JSON.parse(text);
      if (data && typeof data === 'object') {
        a.data = data.structuredContent || data;
        a.kind ||= kindOf({...data, data:a.data});
      }
    } else a.text = text;
  }

  function attachToChatStream(stream) {
    if (streams.has(stream)) return streams.get(stream);
    const root = stream.closest('#athena-codex, [data-unified-chat]') || stream;
    const currentScope = () => JSON.stringify([root.dataset.projectId, root.dataset.sessionId]);
    const records = new Map(), loaded = new Map(), seen = new WeakSet(), anonymous = new WeakMap();
    let serial = 0, scope = currentScope(), disposed = false;
    function clearCards() {
      for (const r of records.values()) { r.card?.destroy(); r.ownedMessage?.remove(); }
      for (const p of loaded.values()) p.notice?.remove();
      records.clear(); loaded.clear();
    }
    function checkScope() {
      if (scope === currentScope()) return;
      clearCards(); scope = currentScope();
    }
    function matchesScope(a) {
      return [['projectId','project'],['sessionId','session']].every(([key,alias]) => {
        const value = a?.[key] ?? a?.[alias];
        return value == null || !(key in root.dataset) || value === root.dataset[key];
      });
    }
    function reconcile() {
      checkScope();
      const messages = Array.from(stream.querySelectorAll('.ac-stream-message[data-role="assistant"], [data-message-id][data-role="assistant"]'));
      for (const r of records.values()) {
        let parent = r.anchor && stream.contains(r.anchor) ? r.anchor : null;
        if (!parent && (!r.anchor || r.runId || r.messageId)) {
          parent = messages.filter(m => (!r.messageId || [m.dataset.messageId,m.dataset.streamKey].includes(r.messageId)) &&
            (!r.runId || m.dataset.runId === r.runId) && !m.hidden).at(-1);
        }
        if (!parent && !r.runId && !r.messageId && !r.anchor && !messages.length) {
          parent = el('article',null,'ac-stream-message');
          parent.dataset.role = 'assistant';
          parent.setAttribute('aria-label','Artifact');
          r.ownedMessage = parent; stream.append(parent); stream.hidden = false;
        }
        if (!parent) continue;
        if (!r.messageId && !r.runId) { r.anchor = parent; r.messageId = parent.dataset.streamKey || parent.dataset.messageId; }
        if (r.card && r.card.element.parentElement !== parent) parent.append(r.card.element);
        else if (!r.card) r.card = renderInlineArtifact(parent, r.artifact);
      }
    }
    function register(artifact, details, anchor) {
      if (!kindOf(artifact) || !matchesScope(artifact) || !matchesScope(details) || !matchesScope(artifact.ref || artifact.pubRef)) return;
      checkScope();
      const ref = artifact.ref || artifact.pubRef || artifact;
      let id = ref.artifactId || artifact.id || ref.name;
      if (!id) {
        if (!anonymous.has(artifact)) anonymous.set(artifact, ++serial);
        id = anonymous.get(artifact);
      }
      const runId = details.runId || details.executionId || artifact.runId || ref.runId;
      const messageId = details.messageId || artifact.messageId;
      const key = JSON.stringify([runId,messageId,id,ref.version,ref.sha256]);
      const prev = records.get(key);
      if (!prev) records.set(key, {artifact,anchor,runId,messageId});
      else if (anchor) {
        prev.anchor = anchor;
        if (prev.artifact !== artifact && (artifact.data || artifact.text || figures.has(artifact))) {
          prev.card?.destroy(); prev.card = null; prev.artifact = artifact;
        }
      }
      reconcile();
      return key;
    }
    function receive(event) {
      if (seen.has(event) || disposed) return;
      seen.add(event);
      if (event.target?.nodeType === 1 && !root.contains(event.target)) return;
      const detail = event.detail;
      const entry = detail?.event?.payload || detail?.event || detail;
      if (!entry || !matchesScope(detail)) return;
      const artifact = entry.artifact || entry.payload?.artifact || (event.type === 'athena:artifact-created' && entry);
      if (!artifact) return;
      // A broadcast in a bound app needs a session or an originating turn.
      if (!root.contains(event.target?.nodeType ? event.target : null) && root.dataset.sessionId &&
          !(entry.sessionId || artifact.sessionId || entry.runId || entry.executionId || artifact.runId || entry.messageId)) return;
      const data = entry.payload?.data ?? entry.data;
      register(artifact.data == null && data != null ? {...artifact,data} : artifact,
        entry, event.target?.closest?.('.ac-stream-message[data-role="assistant"]'));
    }
    function startRead(key, source, anchor, a, load) {
      const existing = loaded.get(key);
      if (existing) {
        existing.anchor = anchor; existing.source = source;
        if (existing.ready && existing.anchor !== existing.placed) {
          register(existing.artifact, {runId:existing.runId}, anchor);
          existing.placed = anchor;
        }
        return;
      }
      const notice = el('p', 'Loading preview…', 'auc-note');
      notice.setAttribute('role','status');
      anchor.append(notice);
      const pending = {artifact:a,anchor,source,runId:a.runId,notice};
      loaded.set(key, pending);
      Promise.resolve().then(load).catch(() => { a.previewNote = 'Could not read the pinned edition.'; }).then(() => {
        notice.remove();
        if (disposed || scope !== currentScope() || loaded.get(key) !== pending || !stream.contains(pending.anchor)) {
          if (loaded.get(key) === pending) loaded.delete(key);
          return;
        }
        pending.ready = true; pending.placed = pending.anchor;
        pending.recordKey = register(a, {runId:a.runId}, pending.anchor);
        if (a.previewNote === 'Could not read the pinned edition.') {
          notice.replaceChildren();
          button(notice,'retry','Retry preview', () => {
            notice.remove(); loaded.delete(key); discover();
          });
          pending.anchor.append(notice);
        }
      });
    }
    function discover() {
      checkScope();
      for (const [key,p] of loaded) {
        if (stream.contains(p.source)) continue;
        p.notice.remove();
        records.get(p.recordKey)?.card?.destroy();
        records.delete(p.recordKey);
        loaded.delete(key);
      }
      const native = stream.querySelectorAll('[data-stream-edition]:not([data-research-step])');
      const preview = stream.querySelectorAll('[data-asr-inline-artifact]');
      if (!native.length && !preview.length) return;
      const state = window.AthenaApp?.getState?.();
      if (!state) return;
      const invoke = window.__TAURI__?.core?.invoke;
      let executions;
      if (invoke && matchesScope(state)) {
        const byKey = new Map(list(state.artifacts).filter(e => e.receipt).map(e =>
          ['edition:' + JSON.stringify([e.runId,e.receipt.name,e.receipt.version,e.receipt.sha256]), e]));
        for (const e of list(state.timeline)) if (e.kind === 'artifact') byKey.set(e.key,e);
        for (const b of native) {
          // The stream suffix holds an optional action label, which can itself contain punctuation.
          const key = b.dataset.streamEdition;
          const entry = byKey.get(key) || byKey.get(Array.from(byKey.keys()).find(k => key.startsWith(k + ':')));
          const r = entry?.receipt, anchor = b.closest('[data-stream-key]');
          if (!anchor || !window.AthenaNativeResults?.validEdition?.(r,state.projectId) || !matchesScope(r)) continue;
          const a = {name:r.name,version:r.version,mediaType:r.media_type,bytes:r.size,sha256:r.sha256,
            projectId:state.projectId,sessionId:state.sessionId,runId:entry.runId};
          a.kind = kindOf(a);
          if (!a.kind && !(a.mediaType === 'application/json' && /^(engineering-|matlab-rc-|rc-response\.json$)/i.test(a.name))) continue;
          startRead(key, b, anchor, a, async () => {
            const args = {projectId:a.projectId,name:a.name,version:a.version,sha256:a.sha256};
            if (a.bytes > 4 * 1024 * 1024 && !['cad3d','mesh'].includes(a.kind)) { a.previewNote = 'Edition exceeds the inline preview limit.'; return; }
            if (a.mediaType.startsWith('image/')) { await verifiedBytes(await invoke('native_publication_figure',args), a); return; }
            if (state.capabilities?.engineeringRuns && window.AthenaNativeEngineering) {
              executions ||= window.AthenaNativeEngineering.listStatus({projectId:a.projectId, sessionId:a.sessionId,
                invoke:(cmd, params) => invoke('native_' + cmd, params)}).catch(() => []);
              for (const ex of await executions) {
                const desc = list(ex.surfaces).find(s => sameReceipt(s.artifact,r));
                if (desc && kinds.has(desc.kind)) { a.kind = desc.kind; a.data = ex.structuredContent; a.execution = ex; break; }
              }
            }
            if (a.mediaType === 'application/json' || a.mediaType.startsWith('text/')) {
              const payload = await invoke('native_publication_read',args);
              if (!sameReceipt(payload?.receipt,r)) throw Error('Edition mismatch');
              if (payload.truncated && a.mediaType === 'application/json') return;
              const value = payload.text;
              applyText(a, payload.truncated && typeof value === 'string' ? value.slice(0,value.lastIndexOf('\n') + 1) : value);
            }
          });
        }
      }
      const ws = state.workspace, files = window.AthenaResultFiles;
      if (ws?.mode !== 'runtime' || !files || !matchesScope(ws)) return;
      for (const strip of preview) {
        const anchor = strip.closest('.ac-stream-message');
        const item = list(ws.artifacts).find(a => a.id === strip.dataset.asrInlineArtifact && String(a.version ?? 1) === strip.dataset.asrInlineVersion);
        if (!item || !anchor || !matchesScope(item)) continue;
        const proc = list(ws.processes).find(p => p.id === item.processId), href = files.href(ws.sessionId,item,proc);
        const f = item.file || item;
        const a = {id:item.id,name:f.name || item.title,mediaType:f.mimeType || item.mimeType,sha256:f.sha256,bytes:f.bytes,
          runId:item.runId || proc?.runId,projectId:ws.projectId,sessionId:ws.sessionId,version:item.version,
          resultKind:item.resultKind};
        a.kind = kindOf(a);
        if (!a.kind || !href || !/^[a-f0-9]{64}$/.test(a.sha256) || !Number.isSafeInteger(a.bytes) || a.bytes > 4 * 1024 * 1024) continue;
        startRead(JSON.stringify([a.id,a.version,a.sha256]), strip, anchor, a, async () => {
          const res = await window.fetch(href, {credentials:'same-origin', redirect:'error'});
          if (!res.ok) throw Error('Publication unavailable');
          await verifiedBytes(await res.arrayBuffer(),a);
        });
      }
    }
    const streamNodes = '[data-stream-key], [data-message-id], .ac-stream-message, [data-asr-inline-artifact], [data-stream-edition]';
    const onChange = changes => {
      if (disposed || !changes.some(m => m.type === 'attributes' || [...m.addedNodes,...m.removedNodes].some(n =>
        n.nodeType === 1 && (n.matches(streamNodes) || n.querySelector(streamNodes))))) return;
      discover(); reconcile();
    };
    const observer = typeof MutationObserver === 'function' ? new MutationObserver(onChange) : null;
    if (observer) {
      observer.observe(stream, {childList:true,subtree:true,attributes:true,attributeFilter:['data-run-id','data-stream-key','data-role']});
      if (root !== stream) observer.observe(root, {attributes:true,attributeFilter:['data-project-id','data-session-id']});
    }
    const targets = [stream,document,window], events = ['athena:research-event','athena:artifact-created'];
    for (const target of targets) for (const type of events) target.addEventListener(type,receive);
    const handle = {destroy() {
      disposed = true; observer?.disconnect();
      for (const target of targets) for (const type of events) target.removeEventListener(type,receive);
      clearCards(); streams.delete(stream);
    }};
    streams.set(stream, handle); discover();
    return handle;
  }

  function mountUnifiedHome(root) {
    if (!root) return null;
    if (homes.has(root)) return homes.get(root);
    root.dataset.unifiedChat = 'true';
    const stage = root.querySelector('.ac-stage') || root;
    const nav = el('nav', null, 'auc-nav'), drawer = el('dialog', null, 'auc-drawer');
    nav.setAttribute('aria-label','Workspace tools');
    const hostNav = root.querySelector('.ac-primary-nav');
    if (hostNav) hostNav.after(nav); else stage.prepend(nav);
    drawer.hidden = true;
    const bar = el('header'), heading = el('h2'), body = el('div', null, 'auc-drawer-body');
    bar.append(heading);
    const closer = button(bar,'close','Close', () => close(true));
    drawer.append(bar, body); stage.append(drawer);
    let returnTo, mounted, moved, attached, stream, scope, closed = false;
    function restore() {
      mounted?.destroy(); mounted = null;
      if (moved) {
        moved.node.hidden = moved.hidden;
        if (moved.node.matches('details')) moved.node.open = moved.open;
        moved.marker.replaceWith(moved.node); moved = null;
      }
      body.replaceChildren();
    }
    function close(focus) {
      if (drawer.hidden) return;
      restore();
      if (drawer.open && drawer.close) drawer.close();
      drawer.removeAttribute('open'); drawer.hidden = true;
      delete root.dataset.aucDrawer;
      if (focus && returnTo?.isConnected) returnTo.focus();
    }
    function open(title, trigger) {
      if (root.dataset.panelOpen === 'true') root.querySelector('#ac-panel-toggle')?.click();
      restore();
      returnTo = trigger;
      heading.textContent = title;
      drawer.setAttribute('aria-label',title);
      root.dataset.aucDrawer = 'true';
      drawer.hidden = false;
      if (!drawer.hasAttribute('open')) {
        if (drawer.showModal && window.matchMedia?.('(max-width: 760px)').matches) drawer.showModal();
        else if (drawer.show) drawer.show();
        else drawer.setAttribute('open','');
      }
      closer.focus();
    }
    function moveTool(node) {
      const marker = document.createComment('workspace tool');
      node.before(marker); moved = {node,marker,hidden:node.hidden,open:node.open};
      node.hidden = false; body.append(node);
    }
    function openCanvas(event) {
      if (event.detail?.tab !== 'canvas' || !kindOf(event.detail.artifact)) return;
      open('Canvas',event.target);
      mounted = renderInlineArtifact(body,event.detail.artifact,true);
    }
    function goToChat() {
      if (root.dataset.desktopView !== 'workspace') return;
      const back = [...root.querySelectorAll('.ac-header button')].find(b => b.textContent.trim() === 'Back to conversation');
      back?.click();
    }
    const files = button(nav,'files','Files', e => {
      const workspace = root.querySelector('.ac-product-workspace');
      if (workspace?.firstElementChild) {
        goToChat(); open('Files',e.currentTarget); moveTool(workspace);
      } else if (window.AthenaApp?.openWorkspace) { close(false); window.AthenaApp.openWorkspace('artifacts'); }
      else root.querySelector('[data-workspace-tab="files"], [data-chat-target="results"], [data-workspace-view="artifacts"]')?.click();
    });
    function bundleTool() {
      return root.querySelector('[data-bundle-action]')?.closest('details') || root.querySelector('[data-athena-action="home-bundle"]');
    }
    const bundle = button(nav,'bundle','Bundle', e => {
      const tool = bundleTool();
      if (tool?.matches('details')) { open('Bundle',e.currentTarget); moveTool(tool); tool.open = true; }
      else if (tool) { files.click(); tool.click(); }
      else root.querySelector('[data-workspace-tab="bundle"]')?.click();
    });
    const settings = button(nav,'settings','Settings', () => {
      close(false);
      const legacy = root.querySelector('[data-action="settings"]:not([data-auc-action]),[data-athena-action="settings"],[data-workspace-tab="settings"]');
      if (legacy) legacy.click();
      else window.AthenaApp?.openSettings?.('appearance');
    });
    const toolsMenu = el('details',null,'auc-tools'), toolList = el('div');
    toolsMenu.append(el('summary','Workspace tools'),toolList); nav.append(toolsMenu);
    const proxies = new Map();
    function absorbTab(tab, key) {
      tab.dataset.aucAbsorbed = '';
      if (!key || key === 'workspace' || proxies.has(tab)) return;
      const name = tab.getAttribute('aria-label') || tab.textContent.trim() || key;
      const trigger = button(toolList,'tool',name, () => {
        toolsMenu.open = false;
        const target = document.getElementById(tab.getAttribute('aria-controls') || '');
        if (tab.matches('button, a, [role="tab"]')) tab.click();
        const pane = target || (!tab.matches('button, a, [role="tab"]') && tab);
        if (pane && root.contains(pane)) { open(name,toolsMenu.firstElementChild); moveTool(pane); }
      });
      proxies.set(tab,trigger);
    }
    function sync() {
      if (closed) return;
      const next = JSON.stringify([root.dataset.projectId,root.dataset.sessionId]);
      if (scope !== undefined && scope !== next) close(false);
      scope = next;
      const nextStream = root.querySelector('#ac-pi-transcript, [data-chat-stream]');
      if (stream !== nextStream) {
        attached?.destroy();
        stream = nextStream; attached = stream && attachToChatStream(stream);
      }
      // Resource tabs inside the live workspace retain their actions and keyboard navigation.
      for (const tab of root.querySelectorAll('.ac-primary-nav button, [data-workspace-tab]')) {
        const key = (tab.dataset.workspaceTab || '').toLowerCase();
        if (key && !['chat','files','bundle','settings'].includes(key) || tab.textContent.trim() === 'Workspace') absorbTab(tab,key);
      }
      for (const [tab,b] of proxies) if (!root.contains(tab)) { b.remove(); proxies.delete(tab); }
      toolsMenu.hidden = !proxies.size;
      files.hidden = !!root.querySelector('[data-workspace-tab="files"]');
      if (!files.hidden) files.disabled = !(root.querySelector('.ac-product-workspace,[data-chat-target="results"],[data-workspace-view="artifacts"]') || window.AthenaApp?.openWorkspace);
      bundle.hidden = !bundleTool() || !!root.querySelector('[data-workspace-tab="bundle"]');
      settings.hidden = !!root.querySelector('.ac-sidebar-bottom [data-action="settings"], [data-workspace-tab="settings"]');
      if (!settings.hidden && !window.AthenaApp?.openSettings && !root.querySelector('[data-action="settings"]:not([data-auc-action]), [data-athena-action="settings"]')) {
        // Native desktop delegates this ordinary toolbar action even without a project.
        if (root.hasAttribute('data-native-desktop')) settings.dataset.action = 'settings';
        else settings.hidden = true;
      } else delete settings.dataset.action;
      if (root.dataset.desktopView === 'workspace' && !root.querySelector('.ac-product-workspace')?.inert) {
        const trigger = document.activeElement;
        goToChat();
        if (drawer.hidden && root.dataset.desktopView === 'conversation') {
          open('Files',trigger); moveTool(root.querySelector('.ac-product-workspace'));
        } else if (moved?.node.matches('.ac-product-workspace')) moved.node.hidden = false;
      }
    }
    root.addEventListener('athena:open-side-view',openCanvas);
    const escape = event => {
      if (event.key === 'Escape' && !drawer.hidden && (drawer.contains(event.target) || !root.querySelector('dialog[open]:not(.auc-drawer)'))) {
        event.preventDefault(); close(true);
      }
    };
    drawer.addEventListener('cancel', e => { e.preventDefault(); close(true); });
    root.addEventListener('keydown',escape);
    const nativePanel = event => {
      if (event.target.closest?.('#ac-panel-toggle, [data-chat-target]')) close(false);
    };
    root.addEventListener('click',nativePanel,true);
    const observer = typeof MutationObserver === 'function' ? new MutationObserver(changes => {
      if (changes.some(m => m.type === 'childList' && [...m.addedNodes, ...m.removedNodes].some(n =>
        n.nodeType === 1 && (n.matches('.ac-product-workspace,#ac-pi-transcript,.ac-primary-nav button,[data-workspace-tab],[data-bundle-action],[data-athena-action]') ||
        n.querySelector('[data-bundle-action],[data-athena-action],#ac-pi-transcript,.ac-primary-nav button,[data-workspace-tab]'))))) sync();
    }) : null;
    observer?.observe(root,{childList:true,subtree:true});
    // Observe root state separately so changes to an edition or a control do not re-scan navigation.
    const stateObserver = typeof MutationObserver === 'function' ? new MutationObserver(sync) : null;
    stateObserver?.observe(root,{attributes:true,attributeFilter:['data-project-id','data-session-id','data-desktop-view']});
    const handle = {destroy() {
      closed = true; observer?.disconnect(); stateObserver?.disconnect(); attached?.destroy(); close(false);
      root.removeEventListener('athena:open-side-view',openCanvas); root.removeEventListener('keydown',escape);
      root.removeEventListener('click',nativePanel,true);
      for (const tab of root.querySelectorAll('[data-auc-absorbed]')) delete tab.dataset.aucAbsorbed;
      nav.remove(); drawer.remove(); delete root.dataset.unifiedChat; homes.delete(root);
    }};
    homes.set(root,handle);
    goToChat(); sync();
    return handle;
  }
  window.AthenaUnifiedChat = Object.freeze({renderInlineArtifact, attachToChatStream, mountUnifiedHome});
  const boot = () => mountUnifiedHome(document.getElementById('athena-codex'));
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded',boot,{once:true});
  else boot();
  window.addEventListener('athena:ready',boot,{once:true});
})();
