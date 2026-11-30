/* Athena Native Surface Renderer — First-Party Deterministic Trust Boundary.
 * Renders interactive scientific surfaces (CSV statistics, RC step response,
 * declarative Dynamic Dashboards, LargeDatasetReferences, Inline cards) using
 * validated schemas only. Arbitrary JavaScript execution is strictly forbidden. */
(() => {
  'use strict';

  const ALLOWED_DASHBOARD_WIDGETS = Object.freeze([
    'kpi_grid', 'bar_chart', 'line_chart', 'data_table', 'markdown_note', 'verification_banner'
  ]);
  const FORBIDDEN_DASHBOARD_KEYS = new Set([
    'script', 'html', 'innerhtml', 'outerhtml', 'eval', 'function', 'code', 'js', 'javascript', 'onload', 'onclick', 'onerror'
  ]);
  const DANGEROUS_TEXT_RE = /<\s*script|javascript\s*:|\bon[a-z]+\s*=|\beval\s*\(|new\s+Function\s*\(/i;

  function esc(value) {
    return String(value ?? '').replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch]));
  }

  function formatBytes(bytes) {
    if (!Number.isFinite(bytes) || bytes < 0) return '—';
    if (bytes < 1024) return bytes + ' B';
    if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + ' KiB';
    return (bytes / (1024 * 1024)).toFixed(2) + ' MiB';
  }

  function shortVer(version) {
    return window.AthenaSurfaceContract?.shortVersionLabel?.(version) || ('v' + String(version || '1').slice(0, 8));
  }

  function verificationBadgeHTML(stateId) {
    const states = window.AthenaSurfaceContract?.VERIFICATION_STATES;
    const spec = states?.[stateId] || states?.published || { id: 'published', label: 'Published', tone: 'neutral', description: 'Recorded publication' };
    return '<span class="asr-verify-badge" data-verification-state="' + esc(spec.id) + '" data-tone="' + esc(spec.tone) + '" title="' + esc(spec.description) + '">' + esc(spec.label) + '</span>';
  }

  function containsForbiddenKey(obj, depth = 0) {
    if (depth > 8 || !obj || typeof obj !== 'object') return false;
    if (Array.isArray(obj)) return obj.some(item => containsForbiddenKey(item, depth + 1));
    for (const [key, val] of Object.entries(obj)) {
      const lower = key.toLowerCase();
      if (FORBIDDEN_DASHBOARD_KEYS.has(lower) || lower.startsWith('on')) return true;
      if (typeof val === 'string' && DANGEROUS_TEXT_RE.test(val)) return true;
      if (val && typeof val === 'object' && containsForbiddenKey(val, depth + 1)) return true;
    }
    return false;
  }

  /**
   * Validates a declarative Dynamic Dashboard schema (`athena-dashboard-v1`).
   * Strictly forbids arbitrary JS, raw HTML, unknown widget types, or unbound fake data.
   */
  function validateDashboardSchema(schema, availableRefs = new Map()) {
    if (!schema || typeof schema !== 'object' || Array.isArray(schema)) {
      return { valid: false, reason: 'Dashboard schema must be a JSON object.' };
    }
    if (schema.schemaVersion !== 'athena-dashboard-v1') {
      return { valid: false, reason: 'Unsupported dashboard schemaVersion; expected athena-dashboard-v1.' };
    }
    if (containsForbiddenKey(schema)) {
      return { valid: false, reason: 'Dashboard schema rejected: executable code, inline script, or raw HTML fields are forbidden.' };
    }
    if (!Array.isArray(schema.widgets) || !schema.widgets.length || schema.widgets.length > 24) {
      return { valid: false, reason: 'Dashboard schema requires 1 to 24 declarative widgets.' };
    }
    for (const widget of schema.widgets) {
      if (!widget || typeof widget !== 'object' || !ALLOWED_DASHBOARD_WIDGETS.includes(widget.type)) {
        return { valid: false, reason: 'Unsupported widget type: ' + String(widget?.type || 'missing') };
      }
      if (widget.type !== 'markdown_note' && widget.type !== 'verification_banner') {
        const refId = widget.dataRef;
        if (typeof refId !== 'string' || !refId.trim()) {
          return { valid: false, reason: 'Widget "' + widget.type + '" must declare a real dataRef.' };
        }
        if (availableRefs.size > 0 && !availableRefs.has(refId)) {
          return { valid: false, reason: 'Widget dataRef "' + refId + '" does not match a verified publication or tool result reference.' };
        }
      }
    }
    return { valid: true, reason: null };
  }

  function resolvePath(obj, path) {
    if (!path || typeof path !== 'string') return obj;
    return path.split('.').reduce((cur, key) => (cur && typeof cur === 'object' && Object.hasOwn(cur, key) ? cur[key] : undefined), obj);
  }

  /**
   * Renders a validated declarative Dynamic Dashboard strictly from real data references.
   */
  function renderDynamicDashboard(container, schema, dataMap = new Map()) {
    const check = validateDashboardSchema(schema, dataMap);
    if (!check.valid) {
      container.innerHTML = '<section class="asr-schema-error" role="alert"><h4>Dynamic Dashboard Blocked</h4><p>' + esc(check.reason) + '</p></section>';
      return { rendered: false, reason: check.reason };
    }
    const widgetsHtml = schema.widgets.map(widget => {
      const bound = widget.dataRef ? dataMap.get(widget.dataRef) : null;
      const data = bound?.data ?? bound ?? null;
      const refMeta = bound?.ref || null;
      if (widget.type === 'verification_banner') {
        const st = refMeta?.verificationState || 'published';
        return '<div class="asr-dash-widget asr-dash-banner"><strong>' + esc(widget.title || 'Verification Status') + '</strong>' + verificationBadgeHTML(st) + '</div>';
      }
      if (widget.type === 'markdown_note') {
        return '<div class="asr-dash-widget"><h4>' + esc(widget.title || 'Note') + '</h4><p>' + esc(widget.text || '') + '</p></div>';
      }
      if (widget.type === 'kpi_grid') {
        const metrics = Array.isArray(widget.metrics) ? widget.metrics : [];
        return '<div class="asr-dash-widget"><h4>' + esc(widget.title || 'Summary Metrics') + '</h4><dl class="asr-kpi-grid">'
          + metrics.map(m => {
            const raw = resolvePath(data, m.field);
            return '<div><dt>' + esc(m.label || m.field) + '</dt><dd>' + esc(raw ?? '—') + (m.unit ? '<small> ' + esc(m.unit) + '</small>' : '') + '</dd></div>';
          }).join('') + '</dl></div>';
      }
      if (widget.type === 'bar_chart') {
        const rows = Array.isArray(resolvePath(data, widget.seriesField)) ? resolvePath(data, widget.seriesField) : [];
        const labelKey = widget.labelField || 'column';
        const valueKey = widget.valueField || 'mean';
        const vals = rows.map(r => Number(r?.[valueKey])).filter(Number.isFinite);
        const maxVal = Math.max(1, ...vals.map(Math.abs));
        return '<div class="asr-dash-widget"><h4>' + esc(widget.title || 'Bar Chart') + '</h4><div class="asr-bars">'
          + rows.slice(0, 12).map(r => {
            const v = Number(r?.[valueKey]);
            const pct = Number.isFinite(v) ? Math.min(100, Math.max(4, Math.round((Math.abs(v) / maxVal) * 100))) : 0;
            return '<div class="asr-bar-row"><span>' + esc(r?.[labelKey] ?? '—') + '</span><div class="asr-bar-track"><div class="asr-bar-fill" style="width:' + pct + '%"></div></div><strong>' + esc(Number.isFinite(v) ? v : '—') + '</strong></div>';
          }).join('') + '</div></div>';
      }
      if (widget.type === 'line_chart') {
        const rows = Array.isArray(resolvePath(data, widget.seriesField)) ? resolvePath(data, widget.seriesField) : [];
        const xKey = widget.xField || 'timeSeconds';
        const yKey = widget.yField || 'outputVolt';
        const pts = rows.filter(r => Number.isFinite(Number(r?.[xKey])) && Number.isFinite(Number(r?.[yKey])));
        if (!pts.length) return '<div class="asr-dash-widget"><h4>' + esc(widget.title || 'Line Chart') + '</h4><p class="asr-muted">No finite numeric points.</p></div>';
        const xs = pts.map(p => Number(p[xKey])), ys = pts.map(p => Number(p[yKey]));
        const minX = Math.min(...xs), maxX = Math.max(...xs), minY = Math.min(...ys), maxY = Math.max(...ys);
        const dx = maxX - minX || 1, dy = maxY - minY || 1;
        const poly = pts.map((p, i) => (i ? 'L' : 'M') + (24 + ((Number(p[xKey]) - minX) / dx) * 312).toFixed(1) + ',' + (120 - ((Number(p[yKey]) - minY) / dy) * 96).toFixed(1)).join(' ');
        return '<div class="asr-dash-widget"><h4>' + esc(widget.title || 'Line Chart') + '</h4><svg class="asr-svg" viewBox="0 0 360 140" role="img" aria-label="' + esc(widget.title || 'Line chart') + '"><path d="' + poly + '" fill="none" stroke="var(--ac-accent)" stroke-width="2"/></svg></div>';
      }
      if (widget.type === 'data_table') {
        const rows = Array.isArray(resolvePath(data, widget.rowsField)) ? resolvePath(data, widget.rowsField) : [];
        const cols = Array.isArray(widget.columns) && widget.columns.length ? widget.columns : Object.keys(rows[0] || {});
        return '<div class="asr-dash-widget"><h4>' + esc(widget.title || 'Data Table') + '</h4><div class="asr-table-wrap"><table class="asr-table"><thead><tr>'
          + cols.map(c => '<th scope="col">' + esc(c) + '</th>').join('') + '</tr></thead><tbody>'
          + rows.slice(0, 20).map(r => '<tr>' + cols.map(c => '<td>' + esc(r?.[c] ?? '—') + '</td>').join('') + '</tr>').join('')
          + '</tbody></table></div></div>';
      }
      return '';
    }).join('');
    container.innerHTML = '<section class="asr-dashboard" data-trust-boundary="native_renderer" data-schema-version="athena-dashboard-v1">'
      + '<header class="asr-dash-head"><h3>' + esc(schema.title || 'Declarative Research Dashboard') + '</h3><span class="asr-boundary-pill">Declarative · No arbitrary JS</span></header>'
      + '<div class="asr-dash-grid">' + widgetsHtml + '</div></section>';
    return { rendered: true, reason: null };
  }

  /**
   * Renders a LargeDatasetReference descriptor (for >8 MiB or external scientific formats).
   */
  function renderLargeDatasetCard(datasetRef) {
    return '<section class="asr-large-dataset" data-trust-boundary="native_renderer">'
      + '<div class="asr-surface-head"><h4>' + esc(datasetRef.name) + '</h4>' + verificationBadgeHTML(datasetRef.verificationState) + '</div>'
      + '<p class="asr-muted">External chunked scientific dataset · ' + esc(datasetRef.format.toUpperCase()) + ' · ' + esc(datasetRef.mediaType) + '</p>'
      + '<dl class="asr-kpi-grid">'
      + '<div><dt>Total size</dt><dd>' + esc(formatBytes(datasetRef.totalBytes)) + '</dd></div>'
      + '<div><dt>Chunks</dt><dd>' + esc(datasetRef.chunkCount) + ' × ' + esc(formatBytes(datasetRef.chunkSizeBytes)) + '</dd></div>'
      + '<div><dt>Access policy</dt><dd>Range-streamed only</dd></div>'
      + '<div><dt>SHA-256</dt><dd><code>' + esc(datasetRef.sha256.slice(0, 14)) + '…</code></dd></div>'
      + '</dl>'
      + (datasetRef.previewPublication ? '<p class="asr-muted">Bounded preview edition linked: <strong>' + esc(datasetRef.previewPublication.name) + ' · v' + esc(datasetRef.previewPublication.version) + '</strong></p>' : '')
      + '</section>';
  }

  /**
   * Renders the shared Selection Context Action Bar allowing researchers to
   * send interactive selections directly to a Bot or trigger a non-overwriting re-run.
   */
  function selectionActionBarHTML(pubRef, selection) {
    if (!selection) return '';
    const bits = [];
    if (selection.selectedColumns?.length) bits.push('Columns: ' + selection.selectedColumns.join(', '));
    if (selection.selectedChannels?.length) bits.push('Channels: ' + selection.selectedChannels.join(', '));
    if (selection.timeRange) bits.push('Time: ' + selection.timeRange[0] + 's–' + selection.timeRange[1] + 's');
    if (selection.selectedRows?.length) bits.push(selection.selectedRows.length + ' row(s)');
    if (selection.experimentConditions && Object.keys(selection.experimentConditions).length) {
      bits.push(Object.entries(selection.experimentConditions).map(([k, v]) => k + '=' + v).join(', '));
    }
    return '<div class="asr-selection-bar" data-asr-selection-bar role="region" aria-label="Selected data context">'
      + '<div class="asr-selection-summary"><strong>Selected context</strong><span>' + esc(bits.join(' · ') || selection.summary || 'Subset') + '</span></div>'
      + '<div class="asr-selection-actions">'
      + '<button type="button" class="asr-btn asr-btn-primary cursor-interaction" data-asr-action="ask-bot">Ask Bot about selection</button>'
      + '<button type="button" class="asr-btn cursor-interaction" data-asr-action="rerun-selection">Re-run as new version</button>'
      + '<button type="button" class="asr-btn asr-btn-ghost cursor-interaction" data-asr-action="clear-selection">Clear</button>'
      + '</div></div>';
  }

  /**
   * Mounts an interactive First-Party Native Surface bound to an immutable PublicationReference.
   * Synchronizes shared Data Selection State across all surfaces viewing the same dataVersionKey,
   * while keeping view layout state (sort, zoom, table toggle) strictly isolated per viewId.
   */
  function mountInteractiveSurface(container, options = {}) {
    const {
      pubRef,
      resultKind,
      data,
      viewId,
      store,
      onAskBot,
      onRerun,
      onOpenWorkspaceTab
    } = options;
    const dataVersionKey = pubRef?.dataVersionKey || viewId;
    const controller = new AbortController();
    const { signal } = controller;
    let destroyed = false;

    function getSelection() {
      return store?.getSelection(dataVersionKey) || null;
    }

    function getLayout() {
      return store?.getLayout(viewId) || { zoom: 1, sortColumn: null, sortDir: 'asc', showTable: true, showChart: true };
    }

    function renderCsvStatistics() {
      const stats = Array.isArray(data?.statistics) ? [...data.statistics] : [];
      const layout = getLayout();
      const selection = getSelection();
      const selectedCols = new Set(selection?.selectedColumns || []);
      const selectedRows = new Set(selection?.selectedRows || []);

      if (layout.sortColumn) {
        const col = layout.sortColumn;
        const dir = layout.sortDir === 'desc' ? -1 : 1;
        stats.sort((a, b) => {
          const av = a[col], bv = b[col];
          if (typeof av === 'number' && typeof bv === 'number') return (av - bv) * dir;
          return String(av ?? '').localeCompare(String(bv ?? '')) * dir;
        });
      }

      const allVals = stats.flatMap(s => [s.min, s.mean, s.max]).filter(Number.isFinite);
      const minV = allVals.length ? Math.min(...allVals) : 0;
      const maxV = allVals.length ? Math.max(...allVals) : 1;
      const span = maxV - minV || 1;
      const plotW = Math.round(360 * Math.max(0.8, Math.min(1.6, layout.zoom || 1)));
      const rowH = 34;
      const svgH = Math.max(82, stats.length * rowH + 34);
      const xPos = v => 118 + ((v - minV) / span) * (plotW - 144);

      const svgBars = stats.map((stat, idx) => {
        const y = 24 + idx * rowH;
        const isSel = selectedCols.has(stat.column) || selectedRows.has(idx);
        const hasFinite = Number.isFinite(stat.min) && Number.isFinite(stat.max) && Number.isFinite(stat.mean);
        return '<g class="asr-svg-row' + (isSel ? ' is-selected' : '') + '" data-asr-select-col="' + esc(stat.column) + '" data-asr-select-row="' + idx + '" tabindex="0" role="button" aria-pressed="' + isSel + '" aria-label="Select column ' + esc(stat.column) + ' (mean ' + esc(stat.mean) + ')">'
          + '<rect x="2" y="' + (y - 13) + '" width="' + (plotW - 4) + '" height="26" rx="5" class="asr-svg-hit"/>'
          + '<text x="10" y="' + (y + 4) + '" class="asr-svg-label">' + esc(stat.column) + '</text>'
          + (hasFinite
            ? '<line x1="' + xPos(stat.min).toFixed(1) + '" x2="' + xPos(stat.max).toFixed(1) + '" y1="' + y + '" y2="' + y + '" class="asr-range-line"/>'
              + '<circle cx="' + xPos(stat.min).toFixed(1) + '" cy="' + y + '" r="3.5" class="asr-range-end"/>'
              + '<circle cx="' + xPos(stat.max).toFixed(1) + '" cy="' + y + '" r="3.5" class="asr-range-end"/>'
              + '<circle cx="' + xPos(stat.mean).toFixed(1) + '" cy="' + y + '" r="5.5" class="asr-range-mean"/>'
            : '<text x="122" y="' + (y + 4) + '" class="asr-svg-muted">No finite numeric values</text>')
          + '</g>';
      }).join('');

      const conditionVal = selection?.experimentConditions?.missing_handling || '';
      const headings = [['column', 'Column'], ['count', 'Numeric'], ['missing', 'Missing'], ['nonNumeric', 'Nonnumeric'], ['min', 'Min'], ['mean', 'Mean'], ['max', 'Max']];

      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="csv-statistics" data-asr-view="' + esc(viewId) + '">'
        + '<header class="asr-surface-head">'
        + '<div class="asr-surface-title"><h4>' + esc(pubRef?.name || 'Measurement statistics') + '</h4>'
        + '<span class="asr-version-pill" title="' + esc(pubRef?.version || '1') + '">' + esc(shortVer(pubRef?.version)) + '</span>'
        + verificationBadgeHTML(pubRef?.verificationState) + '</div>'
        + '<div class="asr-surface-toolbar">'
        + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-layout="zoom-out" title="Zoom out (local view state)">−</button>'
        + '<span class="asr-zoom-val">' + Math.round((layout.zoom || 1) * 100) + '%</span>'
        + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-layout="zoom-in" title="Zoom in (local view state)">+</button>'
        + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-layout="toggle-table" aria-pressed="' + Boolean(layout.showTable) + '">' + (layout.showTable ? 'Hide table' : 'Show table') + '</button>'
        + (onOpenWorkspaceTab ? '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-action="open-tab">Open Tab</button>' : '')
        + '</div></header>'
        + '<p class="asr-muted">Click any range bar or table row to select a column/condition for Bot follow-up. Local zoom &amp; sort never trigger approval prompts.</p>'
        + '<div class="asr-chart-scroll"><svg class="asr-svg" viewBox="0 0 ' + plotW + ' ' + svgH + '" style="width:' + plotW + 'px;max-width:100%" role="group" aria-label="Interactive column min-mean-max chart">'
        + '<text x="118" y="10" class="asr-svg-axis">Min ' + esc(minV) + '</text>'
        + '<text x="' + (plotW - 26) + '" y="10" text-anchor="end" class="asr-svg-axis">Max ' + esc(maxV) + '</text>'
        + svgBars + '</svg></div>'
        + '<div class="asr-condition-strip"><span>Condition filter:</span>'
        + [['exclude', 'Exclude missing'], ['flag-outliers', 'Flag outliers (>2σ)'], ['impute-median', 'Median check']].map(([val, lbl]) =>
          '<button type="button" class="asr-chip cursor-interaction' + (conditionVal === val ? ' is-active' : '') + '" data-asr-condition-key="missing_handling" data-asr-condition-val="' + val + '" aria-pressed="' + (conditionVal === val) + '">' + lbl + '</button>'
        ).join('') + '</div>'
        + selectionActionBarHTML(pubRef, selection)
        + (layout.showTable
          ? '<div class="asr-table-wrap"><table class="awv-table asr-table"><caption>Measurement statistics · ' + esc(data.rowCount) + ' rows</caption><thead><tr>'
            + headings.map(([key, label]) => '<th scope="col"><button type="button" class="asr-sort-btn" data-asr-sort="' + key + '">' + label + (layout.sortColumn === key ? (layout.sortDir === 'desc' ? ' ↓' : ' ↑') : '') + '</button></th>').join('')
            + '</tr></thead><tbody>'
            + stats.map((stat, idx) => {
              const isSel = selectedCols.has(stat.column) || selectedRows.has(idx);
              return '<tr class="asr-selectable-row' + (isSel ? ' is-selected' : '') + '" data-asr-select-col="' + esc(stat.column) + '" data-asr-select-row="' + idx + '">'
                + '<th scope="row">' + esc(stat.column) + '</th>'
                + '<td>' + esc(stat.count) + '</td><td>' + esc(stat.missing) + '</td><td>' + esc(stat.nonNumeric) + '</td>'
                + '<td>' + esc(stat.min ?? '—') + '</td><td>' + esc(stat.mean ?? '—') + '</td><td>' + esc(stat.max ?? '—') + '</td></tr>';
            }).join('') + '</tbody></table></div>'
          : '')
        + '</section>';
    }

    function renderRcStepResponse() {
      const samples = Array.isArray(data?.samples) ? data.samples : [];
      const layout = getLayout();
      const selection = getSelection();
      const selectedRows = new Set(selection?.selectedRows || []);
      const range = selection?.timeRange || null;

      const times = samples.map(s => s.timeSeconds);
      const volts = samples.map(s => s.outputVolt);
      const minT = times.length ? Math.min(...times) : 0;
      const maxT = times.length ? Math.max(...times) : 1;
      const minV = volts.length ? Math.min(0, ...volts) : 0;
      const maxV = volts.length ? Math.max(...volts) : 1;
      const dt = maxT - minT || 1, dv = maxV - minV || 1;
      const w = Math.round(380 * Math.max(0.8, Math.min(1.6, layout.zoom || 1))), h = 156;
      const xAt = t => 34 + ((t - minT) / dt) * (w - 50);
      const yAt = v => (h - 26) - ((v - minV) / dv) * (h - 46);
      const pathD = samples.map((s, i) => (i ? 'L' : 'M') + xAt(s.timeSeconds).toFixed(1) + ',' + yAt(s.outputVolt).toFixed(1)).join(' ');
      const brushRect = range
        ? '<rect x="' + xAt(range[0]).toFixed(1) + '" y="16" width="' + Math.max(4, xAt(range[1]) - xAt(range[0])).toFixed(1) + '" height="' + (h - 42) + '" class="asr-brush-rect"/>'
        : '';

      return '<section class="asr-surface" data-trust-boundary="native_renderer" data-asr-kind="rc-step-response" data-asr-view="' + esc(viewId) + '" data-awv-rc-response>'
        + '<header class="asr-surface-head">'
        + '<div class="asr-surface-title"><h4>' + esc(pubRef?.name || 'RC step response') + '</h4>'
        + '<span class="asr-version-pill" title="' + esc(pubRef?.version || '1') + '">' + esc(shortVer(pubRef?.version)) + '</span>'
        + verificationBadgeHTML(pubRef?.verificationState) + '</div>'
        + '<div class="asr-surface-toolbar">'
        + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-layout="zoom-out">−</button>'
        + '<span class="asr-zoom-val">' + Math.round((layout.zoom || 1) * 100) + '%</span>'
        + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-layout="zoom-in">+</button>'
        + (onOpenWorkspaceTab ? '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-action="open-tab">Open Tab</button>' : '')
        + '</div></header>'
        + '<dl class="awv-metrics"><div><dt>Time constant</dt><dd>' + esc(data.timeConstantSeconds) + '<small> s</small></dd></div>'
        + '<div><dt>Cutoff frequency</dt><dd>' + esc(data.cutoffHz) + '<small> Hz</small></dd></div></dl>'
        + '<div class="asr-condition-strip"><span>Time window:</span>'
        + '<button type="button" class="asr-chip cursor-interaction" data-asr-window="transient">Transient (0–1τ)</button>'
        + '<button type="button" class="asr-chip cursor-interaction" data-asr-window="settling">Settling (1τ–3τ)</button>'
        + '<button type="button" class="asr-chip cursor-interaction" data-asr-channel="v_out">Channel: V_out</button></div>'
        + '<div class="asr-chart-scroll"><svg class="asr-svg" viewBox="0 0 ' + w + ' ' + h + '" style="width:' + w + 'px;max-width:100%" role="group" aria-label="Interactive RC step response waveform">'
        + brushRect
        + '<path d="' + pathD + '" fill="none" stroke="var(--ac-accent)" stroke-width="2"/>'
        + samples.map((s, idx) => '<circle cx="' + xAt(s.timeSeconds).toFixed(1) + '" cy="' + yAt(s.outputVolt).toFixed(1) + '" r="' + (selectedRows.has(idx) ? '5' : '3.2') + '" class="asr-sample-dot' + (selectedRows.has(idx) ? ' is-selected' : '') + '" data-asr-sample-idx="' + idx + '" tabindex="0" role="button" aria-label="Sample ' + idx + ': t=' + s.timeSeconds + 's, V=' + s.outputVolt + 'V"/>').join('')
        + '</svg></div>'
        + selectionActionBarHTML(pubRef, selection)
        + '<div class="asr-table-wrap"><table class="awv-table asr-table"><caption>Saved response · ' + samples.length + ' samples</caption><thead><tr><th scope="col">Time (s)</th><th scope="col">Output (V)</th></tr></thead><tbody>'
        + samples.map((s, idx) => '<tr class="asr-selectable-row' + (selectedRows.has(idx) ? ' is-selected' : '') + '" data-asr-sample-idx="' + idx + '"><td>' + esc(s.timeSeconds) + '</td><td>' + esc(s.outputVolt) + '</td></tr>').join('')
        + '</tbody></table></div></section>';
    }

    function render() {
      if (destroyed) return;
      if (resultKind === 'csv-statistics') {
        container.innerHTML = renderCsvStatistics();
      } else if (resultKind === 'rc-step-response') {
        container.innerHTML = renderRcStepResponse();
      }
    }

    function handleInteraction(event) {
      if (destroyed) return;
      const target = event.target;
      if (!target || typeof target.closest !== 'function') return;

      const layoutBtn = target.closest('[data-asr-layout]');
      if (layoutBtn && container.contains(layoutBtn)) {
        const act = layoutBtn.dataset.asrLayout;
        const cur = getLayout();
        if (act === 'zoom-in') store?.setLayout(viewId, { zoom: Math.min(1.6, Number(((cur.zoom || 1) + 0.15).toFixed(2))) });
        else if (act === 'zoom-out') store?.setLayout(viewId, { zoom: Math.max(0.8, Number(((cur.zoom || 1) - 0.15).toFixed(2))) });
        else if (act === 'toggle-table') store?.setLayout(viewId, { showTable: !cur.showTable });
        return;
      }

      const sortBtn = target.closest('[data-asr-sort]');
      if (sortBtn && container.contains(sortBtn)) {
        const col = sortBtn.dataset.asrSort;
        const cur = getLayout();
        const nextDir = cur.sortColumn === col && cur.sortDir === 'asc' ? 'desc' : 'asc';
        store?.setLayout(viewId, { sortColumn: col, sortDir: nextDir });
        return;
      }

      const colTarget = target.closest('[data-asr-select-col]');
      if (colTarget && container.contains(colTarget)) {
        const col = colTarget.dataset.asrSelectCol;
        const row = Number(colTarget.dataset.asrSelectRow);
        const cur = getSelection() || { selectedColumns: [], selectedRows: [], selectedChannels: [], experimentConditions: {} };
        const cols = new Set(cur.selectedColumns);
        const rows = new Set(cur.selectedRows);
        if (cols.has(col)) { cols.delete(col); rows.delete(row); }
        else { cols.add(col); if (Number.isInteger(row)) rows.add(row); }
        store?.setSelection(dataVersionKey, { ...cur, selectedColumns: [...cols], selectedRows: [...rows] });
        return;
      }

      const condBtn = target.closest('[data-asr-condition-key]');
      if (condBtn && container.contains(condBtn)) {
        const k = condBtn.dataset.asrConditionKey;
        const v = condBtn.dataset.asrConditionVal;
        const cur = getSelection() || { selectedColumns: [], selectedRows: [], selectedChannels: [], experimentConditions: {} };
        const nextConds = { ...cur.experimentConditions };
        if (nextConds[k] === v) delete nextConds[k];
        else nextConds[k] = v;
        store?.setSelection(dataVersionKey, { ...cur, experimentConditions: nextConds });
        return;
      }

      const winBtn = target.closest('[data-asr-window]');
      if (winBtn && container.contains(winBtn)) {
        const tau = Number(data?.timeConstantSeconds) || 0.001;
        const cur = getSelection() || { selectedColumns: [], selectedRows: [], selectedChannels: [], experimentConditions: {} };
        const timeRange = winBtn.dataset.asrWindow === 'transient' ? [0, Number(tau.toFixed(6))] : [Number(tau.toFixed(6)), Number((tau * 3).toFixed(6))];
        const rows = (data?.samples || []).map((s, idx) => (s.timeSeconds >= timeRange[0] && s.timeSeconds <= timeRange[1] ? idx : -1)).filter(i => i >= 0);
        store?.setSelection(dataVersionKey, { ...cur, timeRange, selectedRows: rows });
        return;
      }

      const chBtn = target.closest('[data-asr-channel]');
      if (chBtn && container.contains(chBtn)) {
        const ch = chBtn.dataset.asrChannel;
        const cur = getSelection() || { selectedColumns: [], selectedRows: [], selectedChannels: [], experimentConditions: {} };
        const chs = new Set(cur.selectedChannels);
        if (chs.has(ch)) chs.delete(ch); else chs.add(ch);
        store?.setSelection(dataVersionKey, { ...cur, selectedChannels: [...chs] });
        return;
      }

      const sampleTarget = target.closest('[data-asr-sample-idx]');
      if (sampleTarget && container.contains(sampleTarget)) {
        const idx = Number(sampleTarget.dataset.asrSampleIdx);
        const sample = data?.samples?.[idx];
        const cur = getSelection() || { selectedColumns: [], selectedRows: [], selectedChannels: [], experimentConditions: {} };
        const rows = new Set(cur.selectedRows);
        if (rows.has(idx)) rows.delete(idx); else rows.add(idx);
        const selTimes = [...rows].map(i => data?.samples?.[i]?.timeSeconds).filter(Number.isFinite);
        const timeRange = selTimes.length >= 2 ? [Math.min(...selTimes), Math.max(...selTimes)] : sample ? [sample.timeSeconds, sample.timeSeconds] : null;
        store?.setSelection(dataVersionKey, { ...cur, selectedRows: [...rows], timeRange });
        return;
      }

      const actionBtn = target.closest('[data-asr-action]');
      if (actionBtn && container.contains(actionBtn)) {
        const act = actionBtn.dataset.asrAction;
        const sel = getSelection();
        if (act === 'clear-selection') { store?.clearSelection(dataVersionKey); return; }
        if (act === 'ask-bot') { onAskBot?.(pubRef, sel); return; }
        if (act === 'rerun-selection') { onRerun?.(pubRef, sel); return; }
        if (act === 'open-tab') { onOpenWorkspaceTab?.(pubRef, resultKind, data); return; }
      }
    }

    container.addEventListener('click', handleInteraction, { signal });
    container.addEventListener('keydown', event => {
      if (event.key === 'Enter' || event.key === ' ') {
        const interactive = event.target?.closest?.('[data-asr-select-col], [data-asr-sample-idx]');
        if (interactive && container.contains(interactive)) {
          event.preventDefault();
          handleInteraction(event);
        }
      }
    }, { signal });

    const unsub = store?.subscribe(change => {
      if (change.kind === 'selection' && change.dataVersionKey === dataVersionKey) render();
      else if (change.kind === 'layout' && change.viewId === viewId) render();
    });

    render();

    return Object.freeze({
      rerender: render,
      destroy() {
        destroyed = true;
        unsub?.();
        controller.abort();
      }
    });
  }

  /**
   * Renders a compact, first-party Inline Surface card for published artifacts in chat.
   */
  function inlineCardHTML(pubRef, summaryText = '') {
    return '<div class="asr-inline-card" data-trust-boundary="native_renderer" data-asr-inline-artifact="' + esc(pubRef.artifactId) + '" data-asr-inline-version="' + esc(pubRef.version) + '">'
      + '<div class="asr-inline-main">'
      + '<div class="asr-inline-title"><strong>' + esc(pubRef.name) + '</strong><span class="asr-version-pill" title="' + esc(pubRef.version) + '">' + esc(shortVer(pubRef.version)) + '</span>' + verificationBadgeHTML(pubRef.verificationState) + '</div>'
      + '<p class="asr-inline-meta">' + esc(summaryText || (pubRef.mediaType + (pubRef.bytes != null ? ' · ' + formatBytes(pubRef.bytes) : ''))) + '</p>'
      + '</div>'
      + '<div class="asr-inline-actions">'
      + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-inline-action="inspect" data-artifact-id="' + esc(pubRef.artifactId) + '" data-artifact-version="' + esc(pubRef.version) + '">Inspect</button>'
      + '<button type="button" class="asr-btn-sm cursor-interaction" data-asr-inline-action="open-tab" data-artifact-id="' + esc(pubRef.artifactId) + '" data-artifact-version="' + esc(pubRef.version) + '">Open Tab</button>'
      + '</div></div>';
  }

  window.AthenaSurfaceRenderer = Object.freeze({
    ALLOWED_DASHBOARD_WIDGETS,
    validateDashboardSchema,
    verificationBadgeHTML,
    renderDynamicDashboard,
    renderLargeDatasetCard,
    mountInteractiveSurface,
    inlineCardHTML
  });
})();
