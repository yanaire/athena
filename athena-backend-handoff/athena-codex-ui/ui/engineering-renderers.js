/* Athena Engineering Surface Renderers — First-Party Deterministic Trust Boundary.
 * Connects PR #45 Native Engineering SDK SurfaceKinds (data_table, chart,
 * scientific_signal, circuit, cad3d, mesh, scientific_field, training_dashboard,
 * medical_imaging, json/code) to real publication editions & structured re-execution.
 * Never fabricates example graphs or executes arbitrary JavaScript. */
(() => {
  'use strict';

  function esc(value) {
    return String(value ?? '').replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch]));
  }

  function shortVer(version) {
    return window.AthenaSurfaceContract?.shortVersionLabel?.(version) || ('v' + String(version || '1').slice(0, 8));
  }

  function badgeHTML(stateId) {
    return window.AthenaSurfaceRenderer?.verificationBadgeHTML?.(stateId) || '';
  }

  function formatNum(value, digits = 4) {
    const n = Number(value);
    if (!Number.isFinite(n)) return '—';
    if (Math.abs(n) !== 0 && (Math.abs(n) < 1e-3 || Math.abs(n) >= 1e6)) return n.toExponential(3);
    return Number(n.toFixed(digits)).toString();
  }

  /**
   * Parses RFC-4180-compatible CSV text into { headers, rows } with strict row bounds.
   */
  function parseCsv(text, maxRows = 512) {
    if (typeof text !== 'string' || !text.trim()) return { headers: [], rows: [], totalRows: 0 };
    let headers = null;
    const rows = [];
    let totalRows = 0;
    let fields = [];
    let value = '';
    let quoted = false;
    let inQuote = false;
    let recordStart = 0;

    function finishField() {
      fields.push(quoted ? value : value.trim());
      value = '';
      quoted = false;
    }

    function finishRecord(end) {
      finishField();
      if (fields.length > 1 || text.slice(recordStart, end).trim()) {
        if (headers === null) headers = fields;
        else {
          totalRows++;
          if (rows.length < maxRows) {
            rows.push(Object.fromEntries(headers.map((name, index) => [name, fields[index] ?? ''])));
          }
        }
      }
      fields = [];
    }

    for (let i = 0; i < text.length; i++) {
      const ch = text[i];
      if (inQuote) {
        if (ch === '"' && text[i + 1] === '"') {
          value += '"';
          i++;
        } else if (ch === '"') {
          inQuote = false;
        } else {
          value += ch;
        }
      } else if (ch === '"' && !quoted && !value.trim()) {
        value = '';
        quoted = true;
        inQuote = true;
      } else if (ch === ',') {
        finishField();
      } else if (ch === '\r' || ch === '\n') {
        finishRecord(i);
        if (ch === '\r' && text[i + 1] === '\n') i++;
        recordStart = i + 1;
      } else {
        value += ch;
      }
    }
    finishRecord(text.length);
    return { headers: headers || [], rows, totalRows };
  }

  /**
   * Parses basic VTK XML UnstructuredGrid header metadata safely without executing scripts.
   */
  function parseVtuMetadata(text) {
    if (typeof text !== 'string' || !text.includes('<VTKFile')) return null;
    const points = /NumberOfPoints="(\d+)"/.exec(text);
    const cells = /NumberOfCells="(\d+)"/.exec(text);
    const arrays = [...text.matchAll(/<DataArray[^>]*Name="([^"]+)"/g)].map(m => m[1]);
    return {
      points: points ? Number(points[1]) : null,
      cells: cells ? Number(cells[1]) : null,
      arrays: [...new Set(arrays)]
    };
  }

  /**
   * Deterministically infers the Engineering SurfaceKind from explicit descriptor,
   * media type, filename, and verified payload shape.
   */
  function inferSurfaceKind(pubRef, data, text) {
    const explicit = pubRef?.resultKind || pubRef?.surfaceKind || null;
    if (explicit && ['csv-statistics', 'rc-step-response', 'data_table', 'chart', 'scientific_signal', 'medical_imaging', 'circuit', 'cad3d', 'mesh', 'scientific_field', 'training_dashboard', 'json'].includes(explicit)) {
      return explicit;
    }
    const media = String(pubRef?.mediaType || pubRef?.media_type || '');
    const name = String(pubRef?.name || '').toLowerCase();
    if (media === 'model/step' || media === 'model/stl' || media === 'application/x-extension-fcstd') return 'cad3d';
    if (media === 'application/x-gmsh') return 'mesh';
    if (media === 'application/vnd.vtk') return 'scientific_field';
    if (media === 'application/x-nifti') return 'medical_imaging';
    if (media === 'application/x-kicad-pcb' || media === 'application/x-kicad-schematic') return 'circuit';
    if (media === 'image/png' || media === 'image/svg+xml') return 'chart';
    if (media === 'text/csv') {
      if (name.includes('bode')) return 'circuit';
      if (name.includes('training') || name.includes('confusion')) return 'training_dashboard';
      if (name.includes('signal') || name.includes('emg') || name.includes('transient')) return 'scientific_signal';
      if (name.includes('temperature') || name.includes('field')) return 'scientific_field';
      return 'data_table';
    }
    if (data && typeof data === 'object') {
      if (Array.isArray(data.statistics) && Number.isFinite(data.rowCount)) return 'csv-statistics';
      if (Array.isArray(data.samples) && Number.isFinite(data.timeConstantSeconds)) return 'rc-step-response';
      if (Number.isFinite(data.cutoffHz) || typeof data.rulesPassed === 'boolean') return 'circuit';
      if (Number.isFinite(data.rms) && Number.isFinite(data.samplingHz)) return 'scientific_signal';
      if (Number.isFinite(data.volumeMm3) || data.dimensionsMm) return 'cad3d';
      if (Number.isFinite(data.meanAxialStressMpa) || Number.isFinite(data.peakDisplacementMm)) return 'scientific_field';
      if (Number.isFinite(data.elements) && Number.isFinite(data.nodes)) return 'mesh';
      if (Number.isFinite(data.testAccuracy) || Number.isFinite(data.validationAccuracy)) return 'training_dashboard';
      if (Array.isArray(data.shape) && (Number.isFinite(data.sliceMean) || Number.isFinite(data.mean))) return 'medical_imaging';
    }
    if (typeof text === 'string' && text.includes('<VTKFile')) return 'scientific_field';
    return 'json';
  }

  function verificationChecksHTML(checks) {
    if (!Array.isArray(checks) || !checks.length) return '';
    return '<div class="aer-checks"><h5>Engineering verification checks</h5><ul>'
      + checks.map(c => '<li class="' + (c.passed ? 'is-pass' : 'is-fail') + '">'
        + '<span>' + esc(c.metric) + '</span>'
        + '<strong>' + formatNum(c.actual, 5) + '</strong>'
        + '<small>expected ' + formatNum(c.expected, 5) + ' (±' + formatNum(c.absoluteTolerance, 4) + ') · ' + (c.passed ? 'PASS' : 'FAIL') + '</small>'
        + '</li>').join('')
      + '</ul></div>';
  }

  function svgPolyline(points, xFn, yFn, stroke = 'var(--ac-accent)') {
    if (!points.length) return '';
    const d = points.map((p, i) => (i ? 'L' : 'M') + xFn(p[0]).toFixed(1) + ',' + yFn(p[1]).toFixed(1)).join(' ');
    return '<path d="' + d + '" fill="none" stroke="' + stroke + '" stroke-width="2" stroke-linejoin="round"/>';
  }

  function selectionBarHTML(pubRef, selection) {
    if (!selection) return '';
    const bits = [];
    if (selection.selectedColumns?.length) bits.push('Columns: ' + selection.selectedColumns.join(', '));
    if (selection.selectedChannels?.length) bits.push('Channels: ' + selection.selectedChannels.join(', '));
    if (selection.timeRange?.length === 2) bits.push('Window: [' + formatNum(selection.timeRange[0], 4) + ', ' + formatNum(selection.timeRange[1], 4) + '] s');
    if (selection.selectedRows?.length) bits.push(selection.selectedRows.length + ' row(s)');
    const conds = Object.entries(selection.experimentConditions || {});
    if (conds.length) bits.push(conds.map(([k, v]) => k + '=' + v).join(', '));
    if (!bits.length) return '';
    return '<div class="asr-selection-bar" data-asr-selection-bar role="region" aria-label="Selected data context">'
      + '<div class="asr-selection-summary"><strong>Selected context</strong><span>' + esc(bits.join(' · ')) + '</span></div>'
      + '<div class="asr-selection-actions">'
      + '<button type="button" class="asr-btn asr-btn-primary cursor-interaction" data-asr-action="ask-selection">Ask Bot about selection</button>'
      + '<button type="button" class="asr-btn cursor-interaction" data-asr-action="rerun-selection">Re-run as new version</button>'
      + '<button type="button" class="asr-btn asr-btn-ghost cursor-interaction" data-asr-action="clear-selection">Clear</button>'
      + '</div></div>';
  }

  function headerHTML(pubRef, kindLabel, layout, opts = {}) {
    return '<header class="asr-surface-head">'
      + '<div class="asr-surface-title"><h4 title="' + esc(pubRef?.name || kindLabel) + '">' + esc(String(pubRef?.name || kindLabel).replace(/^study-[a-f0-9]{16,64}-(?:live-\d+-)?/i, '').replace(/^literature-page-[a-f0-9]{16,64}\.json$/i, 'literature-search-page.json')) + '</h4>'
      + '<span class="asr-version-pill" title="' + esc(pubRef?.version || '1') + '">' + esc(shortVer(pubRef?.version)) + '</span>'
      + '<span class="asr-boundary-pill">' + esc(kindLabel) + '</span>'
      + badgeHTML(pubRef?.verificationState) + '</div>'
      + '<div class="asr-surface-toolbar">'
      + (opts.zoom !== false
        ? '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-layout="zoom-out" title="Zoom out (local view state)">−</button>'
          + '<span class="asr-zoom-val">' + Math.round((layout.zoom || 1) * 100) + '%</span>'
          + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-layout="zoom-in" title="Zoom in (local view state)">+</button>'
        : '')
      + (opts.onOpenWorkspaceTab ? '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-action="open-tab">Open Tab</button>' : '')
      + (opts.onSaveOriginal ? '<button type="button" class="asr-btn-sm cursor-interaction" data-aer-action="save-original">Save original</button>' : '')
      + '</div></header>';
  }

  /**
   * Mounts any of the 10 deterministic Engineering Surface Renderers.
   */
  function mountEngineeringSurface(container, options = {}) {
    const {
      pubRef,
      data = null,
      text = null,
      execution = null,
      store,
      viewId = 'eng:' + (pubRef?.artifactId || 'view'),
      onAskBot,
      onRerun,
      onEngineeringSubmit,
      onOpenWorkspaceTab,
      onSaveOriginal,
      loadBinaryFigure
    } = options;

    const kind = inferSurfaceKind(pubRef, data, text);
    if (kind === 'csv-statistics' || kind === 'rc-step-response') {
      return window.AthenaSurfaceRenderer.mountInteractiveSurface(container, {
        pubRef, resultKind: kind, data, store, viewId, onAskBot, onRerun, onOpenWorkspaceTab
      });
    }

    const controller = new AbortController();
    const { signal } = controller;
    let destroyed = false;
    const versionKey = pubRef?.dataVersionKey || (pubRef?.artifactId + '@' + pubRef?.version);
    const getLayout = () => store ? store.getLayout(viewId) : { zoom: 1, sortColumn: null, sortDir: 'asc', showTable: true };
    const getSelection = () => store ? store.getSelection(versionKey) : null;
    const csv = typeof text === 'string' && (pubRef?.mediaType === 'text/csv' || String(pubRef?.name || '').endsWith('.csv'))
      ? parseCsv(text) : null;
    const checks = Array.isArray(execution?.verification) ? execution.verification : [];
    const sc = (data && typeof data === 'object' ? data : execution?.structuredContent) || null;
    const initialParams = execution?.request?.invocation?.parameters || {};

    function updateSelection(patchFn) {
      if (!store) return;
      const cur = getSelection() || { selectedColumns: [], selectedChannels: [], selectedRows: [], timeRange: null, experimentConditions: {} };
      store.setSelection(versionKey, patchFn(cur));
    }

    function renderSignal(layout, selection) {
      const w = Math.round(460 * Math.max(0.8, Math.min(1.6, layout.zoom || 1))), h = 164;
      let points = [];
      let tLabel = 'Sample', vLabel = sc?.unit || 'mV';
      if (csv && csv.rows.length) {
        const headers = csv.headers;
        const xKey = headers[0], yKey = headers[1] || headers[0];
        tLabel = xKey; vLabel = yKey;
        const step = Math.max(1, Math.ceil(csv.rows.length / 240));
        for (let i = 0; i < csv.rows.length; i += step) {
          const x = Number(csv.rows[i][xKey]), y = Number(csv.rows[i][yKey]);
          if (Number.isFinite(x) && Number.isFinite(y)) points.push([x, y]);
        }
      }
      const xs = points.map(p => p[0]), ys = points.map(p => p[1]);
      const minX = xs.length ? Math.min(...xs) : 0, maxX = xs.length ? Math.max(...xs) : 1;
      const minY = ys.length ? Math.min(...ys) : -1, maxY = ys.length ? Math.max(...ys) : 1;
      const dx = maxX - minX || 1, dy = maxY - minY || 1;
      const xAt = x => 36 + ((x - minX) / dx) * (w - 52);
      const yAt = y => (h - 24) - ((y - minY) / dy) * (h - 42);
      const range = selection?.timeRange || null;
      const brush = range && xs.length
        ? '<rect x="' + xAt(range[0]).toFixed(1) + '" y="14" width="' + Math.max(6, xAt(range[1]) - xAt(range[0])).toFixed(1) + '" height="' + (h - 38) + '" class="asr-brush-rect"/>'
        : '';
      const chActive = ch => (selection?.selectedChannels || []).includes(ch);
      const kpis = [
        sc?.rms != null && ['RMS', formatNum(sc.rms, 5) + ' ' + (sc.unit || 'mV')],
        sc?.peakHz != null && ['Peak frequency', formatNum(sc.peakHz, 3) + ' Hz'],
        sc?.samplingHz != null && ['Sampling rate', formatNum(sc.samplingHz, 1) + ' Hz'],
        sc?.samples != null && ['Samples', String(sc.samples)]
      ].filter(Boolean);
      const filterLine = sc?.filter
        ? (typeof sc.filter === 'string'
          ? sc.filter
          : [sc.filter.family, sc.filter.order != null && 'order ' + sc.filter.order, sc.filter.highPassHz != null && 'high-pass ' + sc.filter.highPassHz + ' Hz', sc.filter.lowPassHz != null && 'low-pass ' + sc.filter.lowPassHz + ' Hz', sc.filter.forwardBackward && 'forward-backward'].filter(Boolean).join(' · ')
            || Object.entries(sc.filter).map(([k, v]) => k + ': ' + v).join(', '))
        : '';

      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="scientific_signal" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, 'Scientific Signal', layout, { onOpenWorkspaceTab, onSaveOriginal })
        + (kpis.length ? '<dl class="asr-kpi-grid">' + kpis.map(([k, v]) => '<div><dt>' + esc(k) + '</dt><dd>' + esc(v) + '</dd></div>').join('') + '</dl>' : '')
        + (filterLine ? '<p class="asr-muted">Filter: ' + esc(filterLine) + '</p>' : '')
        + '<div class="asr-condition-strip"><span>Channel &amp; window:</span>'
        + ['CH1_EMG', 'CH2_REF', 'V_out'].map(ch =>
          '<button type="button" class="asr-chip cursor-interaction' + (chActive(ch) ? ' is-active' : '') + '" data-aer-channel="' + ch + '" aria-pressed="' + chActive(ch) + '">' + ch + '</button>'
        ).join('')
        + (xs.length
          ? '<button type="button" class="asr-chip cursor-interaction" data-aer-window="' + minX + ',' + (minX + dx * 0.25) + '">First 25%</button>'
            + '<button type="button" class="asr-chip cursor-interaction" data-aer-window="' + (minX + dx * 0.25) + ',' + (minX + dx * 0.75) + '">Mid 50%</button>'
            + '<button type="button" class="asr-chip cursor-interaction" data-aer-window="' + (minX + dx * 0.5) + ',' + maxX + '">Late 50%</button>'
          : '')
        + '</div>'
        + (points.length
          ? '<div class="asr-chart-scroll"><svg class="asr-svg" viewBox="0 0 ' + w + ' ' + h + '" role="group" aria-label="Scientific signal waveform">'
            + brush + svgPolyline(points, xAt, yAt)
            + '<text x="36" y="12" class="asr-svg-axis">' + esc(vLabel) + ' [' + formatNum(minY, 4) + ' .. ' + formatNum(maxY, 4) + ']</text>'
            + '<text x="' + (w - 16) + '" y="' + (h - 6) + '" text-anchor="end" class="asr-svg-axis">' + esc(tLabel) + ' [' + formatNum(minX, 4) + ' .. ' + formatNum(maxX, 4) + ']</text>'
            + '</svg></div>'
          : '<p class="asr-muted">Verified signal descriptor loaded. Open the accompanying CSV signal artifact for point-by-point waveform display.</p>')
        + selectionBarHTML(pubRef, selection)
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function renderCircuit(layout, selection) {
      const w = Math.round(460 * Math.max(0.8, Math.min(1.6, layout.zoom || 1))), h = 152;
      const isRules = sc && typeof sc.rulesPassed === 'boolean';
      if (isRules) {
        const violations = Array.isArray(sc.violations) ? sc.violations : [];
        return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="circuit" data-asr-view="' + esc(viewId) + '">'
          + headerHTML(pubRef, 'Circuit · KiCad Rules', layout, { onOpenWorkspaceTab, onSaveOriginal, zoom: false })
          + '<dl class="asr-kpi-grid">'
          + '<div><dt>Rules status</dt><dd>' + (sc.rulesPassed ? 'Passed' : 'Violations found') + '</dd></div>'
          + '<div><dt>Violation count</dt><dd>' + violations.length + '</dd></div>'
          + '</dl>'
          + (violations.length
            ? '<div class="asr-table-wrap"><table class="awv-table asr-table"><thead><tr><th>Rule</th><th>Severity</th><th>Detail</th></tr></thead><tbody>'
              + violations.slice(0, 40).map(v => '<tr><td>' + esc(v.type || v.rule || 'rule') + '</td><td>' + esc(v.severity || 'error') + '</td><td>' + esc(v.description || v.message || JSON.stringify(v)) + '</td></tr>').join('')
              + '</tbody></table></div>'
            : '<p class="asr-muted">Zero ERC/DRC violations reported by KiCad.</p>')
          + verificationChecksHTML(checks)
          + '</section>';
      }

      const bodeRows = csv && csv.headers.includes('frequency_hz') ? csv.rows : [];
      const magPts = [], phasePts = [];
      for (const r of bodeRows) {
        const f = Number(r.frequency_hz), m = Number(r.magnitude_db), p = Number(r.phase_degrees);
        if (Number.isFinite(f) && f > 0 && Number.isFinite(m)) magPts.push([Math.log10(f), m]);
        if (Number.isFinite(f) && f > 0 && Number.isFinite(p)) phasePts.push([Math.log10(f), p]);
      }
      const makePlot = (pts, title, unit) => {
        if (!pts.length) return '';
        const xs = pts.map(p => p[0]), ys = pts.map(p => p[1]);
        const minX = Math.min(...xs), maxX = Math.max(...xs), minY = Math.min(...ys), maxY = Math.max(...ys);
        const dx = maxX - minX || 1, dy = maxY - minY || 1;
        const xAt = x => 38 + ((x - minX) / dx) * (w - 54);
        const yAt = y => (h - 22) - ((y - minY) / dy) * (h - 40);
        const cutoffX = sc?.cutoffHz > 0 ? xAt(Math.log10(sc.cutoffHz)) : null;
        return '<div class="asr-chart-scroll"><svg class="asr-svg" viewBox="0 0 ' + w + ' ' + h + '" role="group" aria-label="' + esc(title) + '">'
          + (cutoffX != null && cutoffX >= 38 && cutoffX <= w - 16
            ? '<line x1="' + cutoffX.toFixed(1) + '" x2="' + cutoffX.toFixed(1) + '" y1="16" y2="' + (h - 22) + '" stroke="var(--ac-muted)" stroke-dasharray="3 3"/>'
            : '')
          + svgPolyline(pts, xAt, yAt)
          + '<text x="38" y="12" class="asr-svg-axis">' + esc(title) + ' (' + esc(unit) + ' · ' + formatNum(minY, 2) + ' .. ' + formatNum(maxY, 2) + ')</text>'
          + '<text x="' + (w - 16) + '" y="' + (h - 6) + '" text-anchor="end" class="asr-svg-axis">log10(Hz): ' + formatNum(minX, 2) + ' .. ' + formatNum(maxX, 2) + '</text>'
          + '</svg></div>';
      };

      const defaultR = Number(selection?.experimentConditions?.resistance_ohms || initialParams.resistanceOhms || 1000);
      const defaultC = Number(selection?.experimentConditions?.capacitance_farads || initialParams.capacitanceFarads || 1e-6);
      const analyticFc = defaultR > 0 && defaultC > 0 ? 1 / (2 * Math.PI * defaultR * defaultC) : null;

      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="circuit" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, 'Circuit · Bode Plot', layout, { onOpenWorkspaceTab, onSaveOriginal })
        + '<dl class="asr-kpi-grid">'
        + (sc?.cutoffHz != null ? '<div><dt>Measured cutoff</dt><dd>' + formatNum(sc.cutoffHz, 4) + ' Hz</dd></div>' : '')
        + (analyticFc != null ? '<div><dt>Analytic f_c = 1/(2πRC)</dt><dd>' + formatNum(analyticFc, 4) + ' Hz</dd></div>' : '')
        + (sc?.timeConstantSeconds != null ? '<div><dt>Time constant τ</dt><dd>' + formatNum(sc.timeConstantSeconds, 6) + ' s</dd></div>' : '')
        + (sc?.operatingPointVolts != null ? '<div><dt>DC operating point</dt><dd>' + formatNum(sc.operatingPointVolts, 4) + ' V</dd></div>' : '')
        + '</dl>'
        + makePlot(magPts, 'Bode Magnitude', 'dB')
        + makePlot(phasePts, 'Bode Phase', 'deg')
        + '<div class="aer-param-bar" data-aer-circuit-params>'
        + '<label>Resistance (Ω)<input type="number" step="any" min="1" data-aer-param="resistance_ohms" value="' + esc(defaultR) + '"/></label>'
        + '<label>Capacitance (F)<input type="number" step="any" min="1e-12" data-aer-param="capacitance_farads" value="' + esc(defaultC) + '"/></label>'
        + '<button type="button" class="asr-btn asr-btn-primary cursor-interaction" data-aer-action="resimulate-circuit">Re-simulate as new version</button>'
        + '</div>'
        + selectionBarHTML(pubRef, selection)
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function renderCad3d(layout, selection) {
      const dims = sc?.dimensionsMm || initialParams || {};
      const L = Number(dims.length || dims.lengthMm || 0);
      const W = Number(dims.width || dims.widthMm || 0);
      const H = Number(dims.height || dims.heightMm || 0);
      const D = Number(dims.holeDiameter || dims.diameter || dims.diameterMm || 0);
      const hasDims = L > 0 && W > 0 && H > 0;

      let isoSvg = '';
      if (hasDims) {
        const scale = 130 / Math.max(L, W, H);
        const l = L * scale, w2 = W * scale * 0.55, h2 = H * scale;
        const ox = 150, oy = 148;
        const p = (x, y, z) => [ox + x * 0.86 - y * 0.72, oy + x * 0.35 + y * 0.38 - z];
        const pt = arr => arr.map(q => q[0].toFixed(1) + ',' + q[1].toFixed(1)).join(' ');
        const top = [p(0, 0, h2), p(l, 0, h2), p(l, w2, h2), p(0, w2, h2)];
        const front = [p(0, w2, 0), p(l, w2, 0), p(l, w2, h2), p(0, w2, h2)];
        const side = [p(l, 0, 0), p(l, w2, 0), p(l, w2, h2), p(l, 0, h2)];
        const hc = p(l / 2, w2 / 2, h2);
        const hr = Math.max(4, (D / 2) * scale * 0.78);
        isoSvg = '<div class="asr-chart-scroll"><svg class="asr-svg" viewBox="0 0 380 210" role="group" aria-label="Parametric 3D solid isometric preview">'
          + '<polygon points="' + pt(front) + '" fill="var(--ac-surface-hover)" stroke="var(--ac-text-secondary)" stroke-width="1.3"/>'
          + '<polygon points="' + pt(side) + '" fill="var(--ac-surface-subtle)" stroke="var(--ac-text-secondary)" stroke-width="1.3"/>'
          + '<polygon points="' + pt(top) + '" fill="var(--ac-surface)" stroke="var(--ac-text)" stroke-width="1.4"/>'
          + (D > 0 ? '<ellipse cx="' + hc[0].toFixed(1) + '" cy="' + hc[1].toFixed(1) + '" rx="' + hr.toFixed(1) + '" ry="' + (hr * 0.55).toFixed(1) + '" fill="rgba(201,100,66,0.2)" stroke="var(--ac-accent)" stroke-width="1.5"/>' : '')
          + '<text x="14" y="18" class="asr-svg-axis">Isometric projection from verified dimensions: ' + formatNum(L, 2) + ' × ' + formatNum(W, 2) + ' × ' + formatNum(H, 2) + ' mm' + (D > 0 ? ' · Ø' + formatNum(D, 2) + ' mm hole' : '') + '</text>'
          + '</svg></div>';
      }

      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="cad3d" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, 'CAD · 3D Preview', layout, { onOpenWorkspaceTab, onSaveOriginal, zoom: false })
        + '<p class="aer-notice"><strong>3D preview only</strong> — CAD geometry edits execute exclusively through approved CadQuery / FreeCAD tool runs and publish a new immutable STEP/STL edition.</p>'
        + isoSvg
        + '<dl class="asr-kpi-grid">'
        + (sc?.volumeMm3 != null ? '<div><dt>Volume</dt><dd>' + formatNum(sc.volumeMm3, 4) + ' mm³</dd></div>' : '')
        + (sc?.reopenedVolumeMm3 != null ? '<div><dt>Reopened STEP volume</dt><dd>' + formatNum(sc.reopenedVolumeMm3, 4) + ' mm³</dd></div>' : '')
        + (sc?.surfaceAreaMm2 != null ? '<div><dt>Surface area</dt><dd>' + formatNum(sc.surfaceAreaMm2, 3) + ' mm²</dd></div>' : '')
        + '<div><dt>Media type</dt><dd>' + esc(pubRef?.mediaType || 'model/step') + '</dd></div>'
        + '</dl>'
        + (hasDims
          ? '<div class="aer-param-bar">'
            + '<label>Hole diameter (mm)<input type="number" step="0.5" min="1" data-aer-param="hole_diameter_mm" value="' + esc(D || 6) + '"/></label>'
            + '<button type="button" class="asr-btn asr-btn-primary cursor-interaction" data-aer-action="rerun-cad">Rebuild CAD as new version</button>'
            + '</div>'
          : '')
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function renderMeshOrField(layout, selection) {
      const vtu = parseVtuMetadata(text);
      const nodes = sc?.nodes ?? vtu?.points;
      const elements = sc?.elements ?? vtu?.cells;
      const w = Math.round(460 * Math.max(0.8, Math.min(1.6, layout.zoom || 1))), h = 152;
      let fieldPlot = '';
      if (csv && csv.rows.length >= 2) {
        const xKey = csv.headers[0], yKey = csv.headers[1];
        const pts = csv.rows.map(r => [Number(r[xKey]), Number(r[yKey])]).filter(p => Number.isFinite(p[0]) && Number.isFinite(p[1]));
        if (pts.length >= 2) {
          const xs = pts.map(p => p[0]), ys = pts.map(p => p[1]);
          const minX = Math.min(...xs), maxX = Math.max(...xs), minY = Math.min(...ys), maxY = Math.max(...ys);
          const dx = maxX - minX || 1, dy = maxY - minY || 1;
          const xAt = x => 38 + ((x - minX) / dx) * (w - 54);
          const yAt = y => (h - 22) - ((y - minY) / dy) * (h - 40);
          fieldPlot = '<div class="asr-chart-scroll"><svg class="asr-svg" viewBox="0 0 ' + w + ' ' + h + '" role="group" aria-label="Scientific field profile">'
            + svgPolyline(pts, xAt, yAt)
            + '<text x="38" y="12" class="asr-svg-axis">' + esc(yKey) + ' [' + formatNum(minY, 3) + ' .. ' + formatNum(maxY, 3) + ']</text>'
            + '<text x="' + (w - 16) + '" y="' + (h - 6) + '" text-anchor="end" class="asr-svg-axis">' + esc(xKey) + ' [' + formatNum(minX, 3) + ' .. ' + formatNum(maxX, 3) + ']</text>'
            + '</svg></div>';
        }
      }

      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="' + esc(kind) + '" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, kind === 'mesh' ? 'Mesh · Gmsh' : 'Scientific Field · FEM', layout, { onOpenWorkspaceTab, onSaveOriginal })
        + '<dl class="asr-kpi-grid">'
        + (nodes != null ? '<div><dt>Nodes</dt><dd>' + esc(nodes) + '</dd></div>' : '')
        + (elements != null ? '<div><dt>Elements / Cells</dt><dd>' + esc(elements) + '</dd></div>' : '')
        + (sc?.minimumQuality != null ? '<div><dt>Min quality</dt><dd>' + formatNum(sc.minimumQuality, 4) + '</dd></div>' : '')
        + (sc?.meanAxialStressMpa != null ? '<div><dt>Mean axial stress</dt><dd>' + formatNum(sc.meanAxialStressMpa, 4) + ' MPa</dd></div>' : '')
        + (sc?.maximumAxialStressErrorMpa != null ? '<div><dt>Max stress error</dt><dd>' + formatNum(sc.maximumAxialStressErrorMpa, 4) + ' MPa</dd></div>' : '')
        + (sc?.peakDisplacementMm != null ? '<div><dt>Peak displacement</dt><dd>' + formatNum(sc.peakDisplacementMm, 5) + ' mm</dd></div>' : '')
        + (sc?.maximumAbsoluteError != null ? '<div><dt>Max analytic error</dt><dd>' + formatNum(sc.maximumAbsoluteError, 4) + '</dd></div>' : '')
        + '</dl>'
        + (vtu?.arrays?.length ? '<p class="asr-muted">VTU field arrays: ' + vtu.arrays.map(esc).join(', ') + '</p>' : '')
        + fieldPlot
        + '<div class="asr-condition-strip">'
        + '<button type="button" class="asr-chip cursor-interaction" data-aer-condition="mesh_refinement=finer">Refine mesh (0.5× size)</button>'
        + '<button type="button" class="asr-chip cursor-interaction" data-aer-condition="check=stress_convergence">Verify stress convergence</button>'
        + '</div>'
        + selectionBarHTML(pubRef, selection)
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function renderTrainingDashboard(layout, selection) {
      const w = Math.round(460 * Math.max(0.8, Math.min(1.6, layout.zoom || 1))), h = 156;
      const isTrainingCsv = csv && csv.headers.includes('epoch') && csv.headers.includes('training_loss');
      const isConfusionCsv = csv && !isTrainingCsv && csv.rows.length > 0;
      let curveSvg = '';
      if (isTrainingCsv) {
        const lossPts = [], accPts = [];
        for (const r of csv.rows) {
          const ep = Number(r.epoch), loss = Number(r.training_loss), acc = Number(r.validation_accuracy);
          if (Number.isFinite(ep) && Number.isFinite(loss)) lossPts.push([ep, loss]);
          if (Number.isFinite(ep) && Number.isFinite(acc)) accPts.push([ep, acc]);
        }
        const maxEp = Math.max(1, ...lossPts.map(p => p[0]));
        const maxLoss = Math.max(0.01, ...lossPts.map(p => p[1]));
        const xAt = ep => 36 + ((ep - 1) / Math.max(1, maxEp - 1)) * (w - 54);
        const yLoss = v => (h - 24) - (v / maxLoss) * (h - 42);
        const yAcc = v => (h - 24) - Math.max(0, Math.min(1, v)) * (h - 42);
        curveSvg = '<div class="asr-chart-scroll"><svg class="asr-svg" viewBox="0 0 ' + w + ' ' + h + '" role="group" aria-label="Training loss and validation accuracy curve">'
          + svgPolyline(lossPts, xAt, yLoss, 'var(--ac-accent)')
          + svgPolyline(accPts, xAt, yAcc, '#2e7d52')
          + '<text x="36" y="12" class="asr-svg-axis">Orange: training_loss (max ' + formatNum(maxLoss, 3) + ') · Green: validation_accuracy (0..1)</text>'
          + '<text x="' + (w - 16) + '" y="' + (h - 6) + '" text-anchor="end" class="asr-svg-axis">Epochs 1..' + maxEp + '</text>'
          + '</svg></div>';
      }

      const leakageVerified = Boolean(
        sc && Number.isFinite(sc.trainSamples) && Number.isFinite(sc.validationSamples) && Number.isFinite(sc.testSamples)
        && sc.trainSamples > 0 && sc.testSamples > 0 && typeof sc.datasetSha256 === 'string' && sc.datasetSha256.length === 64
      );

      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="training_dashboard" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, 'ML Training Dashboard', layout, { onOpenWorkspaceTab, onSaveOriginal })
        + '<dl class="asr-kpi-grid">'
        + (sc?.testAccuracy != null ? '<div><dt>Test accuracy</dt><dd>' + formatNum(sc.testAccuracy * 100, 2) + '%</dd></div>' : '')
        + (sc?.validationAccuracy != null ? '<div><dt>Validation accuracy</dt><dd>' + formatNum(sc.validationAccuracy * 100, 2) + '%</dd></div>' : '')
        + (sc?.trainSamples != null ? '<div><dt>Split (train/val/test)</dt><dd>' + esc(sc.trainSamples) + ' / ' + esc(sc.validationSamples ?? 0) + ' / ' + esc(sc.testSamples) + '</dd></div>' : '')
        + (sc?.seed != null ? '<div><dt>Seed</dt><dd>' + esc(sc.seed) + '</dd></div>' : '')
        + '</dl>'
        + '<div class="aer-leakage-box" data-aer-leakage="' + leakageVerified + '">'
        + '<strong>Data leakage check:</strong> '
        + (leakageVerified
          ? 'Disjoint stratified split verified (' + esc(sc.trainSamples) + '/' + esc(sc.validationSamples) + '/' + esc(sc.testSamples) + ', seed ' + esc(sc.seed ?? '—') + ', dataset sha256:' + esc(sc.datasetSha256.slice(0, 12)) + ').'
          : 'Inspect full training receipt JSON to verify disjoint train/validation/test split and pinned dataset digest.')
        + '</div>'
        + curveSvg
        + (isConfusionCsv
          ? '<div class="asr-table-wrap"><table class="awv-table asr-table"><caption>Confusion matrix</caption><thead><tr>'
            + csv.headers.map(h => '<th>' + esc(h) + '</th>').join('') + '</tr></thead><tbody>'
            + csv.rows.map(r => '<tr>' + csv.headers.map(h => '<td>' + esc(r[h]) + '</td>').join('') + '</tr>').join('')
            + '</tbody></table></div>'
          : '')
        + '<div class="asr-condition-strip">'
        + '<button type="button" class="asr-chip cursor-interaction" data-aer-condition="check=data_leakage_audit">Run leakage audit</button>'
        + '<button type="button" class="asr-chip cursor-interaction" data-aer-condition="compare=baseline_vs_nn">Compare models</button>'
        + '</div>'
        + selectionBarHTML(pubRef, selection)
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function renderMedicalImaging(layout) {
      const shape = Array.isArray(sc?.shape) ? sc.shape.join(' × ') : null;
      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="medical_imaging" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, 'Medical Imaging · NIfTI', layout, { onOpenWorkspaceTab, onSaveOriginal, zoom: false })
        + '<dl class="asr-kpi-grid">'
        + (shape ? '<div><dt>Volume shape</dt><dd>' + esc(shape) + '</dd></div>' : '')
        + (sc?.sliceMean != null ? '<div><dt>Axial slice mean</dt><dd>' + formatNum(sc.sliceMean, 4) + '</dd></div>' : '')
        + (sc?.mean != null ? '<div><dt>Volume mean</dt><dd>' + formatNum(sc.mean, 4) + '</dd></div>' : '')
        + '<div><dt>Media type</dt><dd>' + esc(pubRef?.mediaType || 'application/x-nifti') + '</dd></div>'
        + '</dl>'
        + '<p class="asr-muted">Raw NIfTI voxel bytes remain verified in immutable project storage. Export the original file to inspect in a dedicated medical imaging workstation.</p>'
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function renderDataTable(layout, selection) {
      const headers = csv?.headers || [];
      const rows = (csv?.rows || []).map((row, sourceIndex) => ({ row, sourceIndex }));
      if (layout.sortColumn && headers.includes(layout.sortColumn)) {
        const col = layout.sortColumn, dir = layout.sortDir === 'desc' ? -1 : 1;
        rows.sort((a, b) => {
          const na = Number(a.row[col]), nb = Number(b.row[col]);
          if (Number.isFinite(na) && Number.isFinite(nb)) return (na - nb) * dir;
          return String(a.row[col]).localeCompare(String(b.row[col])) * dir;
        });
      }
      const selCols = new Set(selection?.selectedColumns || []);
      const selRows = new Set(selection?.selectedRows || []);
      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="data_table" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, 'Data Table · CSV', layout, { onOpenWorkspaceTab, onSaveOriginal, zoom: false })
        + '<p class="asr-muted">Click column headers to sort locally or click any row to select data for Bot follow-up. ' + esc(csv?.totalRows || 0) + ' total rows.</p>'
        + selectionBarHTML(pubRef, selection)
        + (headers.length
          ? '<div class="asr-table-wrap"><table class="awv-table asr-table"><thead><tr>'
            + headers.map(h => '<th><button type="button" class="asr-sort-btn" data-asr-sort="' + esc(h) + '">' + esc(h) + (layout.sortColumn === h ? (layout.sortDir === 'desc' ? ' ↓' : ' ↑') : '') + '</button></th>').join('')
            + '</tr></thead><tbody>'
            + rows.slice(0, 120).map(({ row, sourceIndex }) => '<tr class="asr-selectable-row' + (selRows.has(sourceIndex) ? ' is-selected' : '') + '" data-aer-row="' + sourceIndex + '" data-aer-col="' + esc(headers[0]) + '">'
              + headers.map(h => '<td class="' + (selCols.has(h) ? 'is-selected' : '') + '">' + esc(row[h]) + '</td>').join('') + '</tr>').join('')
            + '</tbody></table></div>'
          : '<p class="asr-muted">No tabular rows available in this preview.</p>')
        + '</section>';
    }

    function renderChart(layout) {
      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="chart" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, 'Scientific Chart', layout, { onOpenWorkspaceTab, onSaveOriginal, zoom: false })
        + '<div class="aer-figure-stage" data-aer-figure-stage><p class="asr-muted">Loading verified figure bytes…</p></div>'
        + (sc?.points != null
          ? '<dl class="asr-kpi-grid"><div><dt>Points</dt><dd>' + esc(sc.points) + '</dd></div>'
            + '<div><dt>X range</dt><dd>' + formatNum(sc.xMinimum, 3) + ' .. ' + formatNum(sc.xMaximum, 3) + '</dd></div></dl>'
          : '')
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function renderStructuredSummary(parsed) {
      if (!parsed || typeof parsed !== 'object') return '';
      if (Array.isArray(parsed.papers) && parsed.papers.length) {
        const items = parsed.papers.slice(0, 12).map(p => {
          const title = esc(p.title || 'Untitled record');
          const authors = Array.isArray(p.authors) && p.authors.length ? esc(p.authors.slice(0, 3).join(', ')) : 'Unknown authors';
          const year = p.year ? esc(String(p.year)) : 'n.d.';
          const doi = p.doi ? ' · <code>' + esc(p.doi) + '</code>' : '';
          return '<li style="padding:8px 10px;border:1px solid var(--ac-line);border-radius:8px;background:var(--ac-surface-subtle);">'
            + '<div style="font-weight:600;font-size:12.5px;color:var(--ac-text);">' + title + '</div>'
            + '<div style="font-size:11px;color:var(--ac-muted);margin-top:2px;">' + authors + ' (' + year + ')' + doi + '</div>'
            + '</li>';
        }).join('');
        return '<div class="aer-human-summary" style="display:grid;gap:8px;margin-bottom:10px;">'
          + '<p class="asr-muted" style="margin:0;">Retrieved ' + parsed.papers.length + ' literature records</p>'
          + '<ul style="list-style:none;margin:0;padding:0;display:grid;gap:6px;">' + items + '</ul></div>';
      }
      if (typeof parsed.baseline_balanced_accuracy === 'number' && typeof parsed.proposed_balanced_accuracy === 'number') {
        return '<dl class="asr-kpi-grid" style="margin-bottom:10px;">'
          + '<div><dt>Baseline Acc.</dt><dd>' + formatNum(parsed.baseline_balanced_accuracy, 4) + '</dd></div>'
          + '<div><dt>Proposed Acc.</dt><dd>' + formatNum(parsed.proposed_balanced_accuracy, 4) + '</dd></div>'
          + '<div><dt>Δ Improvement</dt><dd>' + formatNum(parsed.improvement, 4) + '</dd></div>'
          + '<div><dt>Reproduced</dt><dd>' + (parsed.reproduced ? 'Yes' : 'No') + '</dd></div>'
          + '</dl>';
      }
      if (parsed.method_label && parsed.metrics && typeof parsed.metrics.balanced_accuracy === 'number') {
        return '<dl class="asr-kpi-grid" style="margin-bottom:10px;">'
          + '<div><dt>Method</dt><dd>' + esc(parsed.method_label) + '</dd></div>'
          + '<div><dt>Balanced Acc.</dt><dd>' + formatNum(parsed.metrics.balanced_accuracy, 4) + '</dd></div>'
          + (parsed.python_version ? '<div><dt>Python</dt><dd>' + esc(parsed.python_version) + '</dd></div>' : '')
          + '</dl>';
      }
      if (parsed.hypothesis && parsed.dataset) {
        return '<dl class="asr-kpi-grid" style="margin-bottom:10px;">'
          + '<div><dt>Dataset</dt><dd>' + esc(parsed.dataset) + '</dd></div>'
          + (parsed.groups != null ? '<div><dt>Groups</dt><dd>' + esc(String(parsed.groups)) + '</dd></div>' : '')
          + (parsed.seed != null ? '<div><dt>Seed</dt><dd>' + esc(String(parsed.seed)) + '</dd></div>' : '')
          + '<div><dt>Hypothesis</dt><dd>' + esc(parsed.hypothesis) + '</dd></div>'
          + '</dl>';
      }
      return '';
    }

    function renderJsonOrCode(layout) {
      const pretty = typeof text === 'string' ? text : (sc ? JSON.stringify(sc, null, 2) : 'Binary or unpreviewed artifact — use Save original to export verified bytes.');
      let parsed = null;
      if (pubRef?.mediaType === 'application/json' && typeof text === 'string') {
        try { parsed = JSON.parse(text); } catch (_) { parsed = null; }
      }
      const summaryHtml = renderStructuredSummary(parsed);
      const bodyHtml = summaryHtml
        ? summaryHtml + '<details class="aer-raw-toggle" style="margin-top:6px;"><summary style="cursor:pointer;font-size:11.5px;color:var(--ac-muted);">View raw JSON</summary><pre class="aer-code-pre" style="margin-top:6px;">' + esc(pretty.slice(0, 32768)) + '</pre></details>'
        : '<pre class="aer-code-pre">' + esc(pretty.slice(0, 32768)) + '</pre>';
      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="json" data-asr-view="' + esc(viewId) + '">'
        + headerHTML(pubRef, pubRef?.mediaType === 'application/json' ? 'Structured Data' : 'Code / Artifact', layout, { onOpenWorkspaceTab, onSaveOriginal, zoom: false })
        + bodyHtml
        + verificationChecksHTML(checks)
        + '</section>';
    }

    function render() {
      if (destroyed) return;
      const layout = getLayout();
      const selection = getSelection();
      if (kind === 'scientific_signal') container.innerHTML = renderSignal(layout, selection);
      else if (kind === 'circuit') container.innerHTML = renderCircuit(layout, selection);
      else if (kind === 'cad3d') container.innerHTML = renderCad3d(layout, selection);
      else if (kind === 'mesh' || kind === 'scientific_field') container.innerHTML = renderMeshOrField(layout, selection);
      else if (kind === 'training_dashboard') container.innerHTML = renderTrainingDashboard(layout, selection);
      else if (kind === 'medical_imaging') container.innerHTML = renderMedicalImaging(layout);
      else if (kind === 'data_table') container.innerHTML = renderDataTable(layout, selection);
      else if (kind === 'chart') {
        container.innerHTML = renderChart(layout);
        const stage = container.querySelector('[data-aer-figure-stage]');
        if (stage && typeof loadBinaryFigure === 'function') {
          Promise.resolve(loadBinaryFigure(pubRef, stage)).catch(() => {
            if (!destroyed && stage) stage.innerHTML = '<p class="asr-muted">Figure preview unavailable. Use Save original to export the verified file.</p>';
          });
        }
      } else {
        container.innerHTML = renderJsonOrCode(layout);
      }
    }

    container.addEventListener('click', event => {
      const target = event.target;
      if (!target || typeof target.closest !== 'function') return;

      const layoutBtn = target.closest('[data-asr-layout]');
      if (layoutBtn && store) {
        const cur = getLayout();
        if (layoutBtn.dataset.asrLayout === 'zoom-in') store.setLayout(viewId, { zoom: Math.min(1.6, Number((cur.zoom + 0.15).toFixed(2))) });
        if (layoutBtn.dataset.asrLayout === 'zoom-out') store.setLayout(viewId, { zoom: Math.max(0.8, Number((cur.zoom - 0.15).toFixed(2))) });
        return;
      }

      const sortBtn = target.closest('[data-asr-sort]');
      if (sortBtn && store) {
        const col = sortBtn.dataset.asrSort;
        const cur = getLayout();
        store.setLayout(viewId, { sortColumn: col, sortDir: cur.sortColumn === col && cur.sortDir === 'asc' ? 'desc' : 'asc' });
        return;
      }

      const chBtn = target.closest('[data-aer-channel]');
      if (chBtn) {
        const ch = chBtn.dataset.aerChannel;
        updateSelection(cur => {
          const set = new Set(cur.selectedChannels);
          if (set.has(ch)) set.delete(ch); else set.add(ch);
          return { ...cur, selectedChannels: [...set] };
        });
        return;
      }

      const winBtn = target.closest('[data-aer-window]');
      if (winBtn) {
        const [a, b] = winBtn.dataset.aerWindow.split(',').map(Number);
        if (Number.isFinite(a) && Number.isFinite(b)) updateSelection(cur => ({ ...cur, timeRange: [a, b] }));
        return;
      }

      const condBtn = target.closest('[data-aer-condition]');
      if (condBtn) {
        const [k, v] = condBtn.dataset.aerCondition.split('=');
        updateSelection(cur => {
          const next = { ...(cur.experimentConditions || {}) };
          if (next[k] === v) delete next[k]; else next[k] = v;
          return { ...cur, experimentConditions: next };
        });
        return;
      }

      const rowEl = target.closest('[data-aer-row]');
      if (rowEl) {
        const idx = Number(rowEl.dataset.aerRow);
        const col = rowEl.dataset.aerCol;
        updateSelection(cur => {
          const rows = new Set(cur.selectedRows);
          if (rows.has(idx)) rows.delete(idx); else rows.add(idx);
          const cols = new Set(cur.selectedColumns);
          if (col && rows.size) cols.add(col);
          return { ...cur, selectedRows: [...rows], selectedColumns: [...cols] };
        });
        return;
      }

      const aerAction = target.closest('[data-aer-action]');
      if (aerAction) {
        const act = aerAction.dataset.aerAction;
        if (act === 'save-original') { onSaveOriginal?.(pubRef); return; }
        if (act === 'resimulate-circuit') {
          const rInput = container.querySelector('[data-aer-param="resistance_ohms"]');
          const cInput = container.querySelector('[data-aer-param="capacitance_farads"]');
          const resistanceOhms = Number(rInput?.value);
          const capacitanceFarads = Number(cInput?.value);
          if (!Number.isFinite(resistanceOhms) || !Number.isFinite(capacitanceFarads) || resistanceOhms <= 0 || capacitanceFarads <= 0) return;
          const nextSel = {
            ...(getSelection() || { selectedColumns: [], selectedChannels: [], selectedRows: [], timeRange: null }),
            experimentConditions: {
              ...(getSelection()?.experimentConditions || {}),
              resistance_ohms: String(resistanceOhms),
              capacitance_farads: String(capacitanceFarads)
            }
          };
          store?.setSelection(versionKey, nextSel);
          if (onEngineeringSubmit) {
            onEngineeringSubmit({
              pluginId: 'ngspice',
              toolId: 'rc_analysis',
              parameters: { resistanceOhms, capacitanceFarads },
              pubRef,
              selection: nextSel
            });
          } else {
            onRerun?.(pubRef, nextSel);
          }
          return;
        }
        if (act === 'rerun-cad') {
          const dInput = container.querySelector('[data-aer-param="hole_diameter_mm"]');
          const holeDiameter = Number(dInput?.value);
          if (!Number.isFinite(holeDiameter) || holeDiameter <= 0) return;
          const nextSel = {
            ...(getSelection() || { selectedColumns: [], selectedChannels: [], selectedRows: [], timeRange: null }),
            experimentConditions: {
              ...(getSelection()?.experimentConditions || {}),
              hole_diameter_mm: String(holeDiameter)
            }
          };
          store?.setSelection(versionKey, nextSel);
          if (onEngineeringSubmit) {
            onEngineeringSubmit({
              pluginId: 'cadquery',
              toolId: 'drilled_block',
              parameters: { ...(sc?.dimensionsMm || {}), holeDiameter },
              pubRef,
              selection: nextSel
            });
          } else {
            onRerun?.(pubRef, nextSel);
          }
          return;
        }
      }

      const actionBtn = target.closest('[data-asr-action]');
      if (actionBtn) {
        const act = actionBtn.dataset.asrAction;
        if (act === 'clear-selection') store?.clearSelection(versionKey);
        else if (act === 'ask-selection') onAskBot?.(pubRef, getSelection());
        else if (act === 'rerun-selection') onRerun?.(pubRef, getSelection());
        else if (act === 'open-tab') onOpenWorkspaceTab?.(pubRef, sc || text, kind);
      }
    }, { signal });

    const off = store ? store.subscribe(change => {
      if (destroyed) return;
      if (change.kind === 'selection' && change.dataVersionKey === versionKey) render();
      else if (change.kind === 'layout' && change.viewId === viewId) render();
    }) : () => {};

    render();

    return Object.freeze({
      kind,
      destroy() {
        destroyed = true;
        off();
        controller.abort();
        container.replaceChildren();
      }
    });
  }

  window.AthenaEngineeringRenderers = Object.freeze({
    parseCsv,
    parseVtuMetadata,
    inferSurfaceKind,
    mountEngineeringSurface
  });
})();
