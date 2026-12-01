'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const UI_ROOT = path.resolve(__dirname, '..');

function createWindow() {
  const dom = parseHTML('<!doctype html><html><body><div id="athena-codex"></div></body></html>');
  const win = dom.window;
  win.window = win;
  win.self = win;
  win.globalThis = win;
  win.Element = win.Element || dom.Element;
  win.HTMLElement = win.HTMLElement || dom.HTMLElement;
  win.CustomEvent = win.CustomEvent || class CustomEvent extends win.Event {
    constructor(type, init = {}) { super(type, init); this.detail = init.detail; }
  };
  const storage = new Map();
  win.localStorage = {
    getItem: k => (storage.has(k) ? storage.get(k) : null),
    setItem: (k, v) => { storage.set(k, String(v)); },
    removeItem: k => { storage.delete(k); }
  };
  return win;
}

function loadScript(win, relPath) {
  const code = fs.readFileSync(path.join(UI_ROOT, relPath), 'utf8');
  const ctx = vm.isContext(win) ? win : vm.createContext(win);
  vm.runInContext(code, ctx, { filename: relPath });
}

const SAMPLE_SHA = '8ef6391e7c272131f4a4be2ed8f3c09618bd593451d4ce89c73a25bf57fd74d6';

test('Explicit Reference Contracts distinguish PublicationRef, ToolResultRef, ExternalAppInstance, and LargeDatasetRef', () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  const C = win.AthenaSurfaceContract;

  const pub = C.createPublicationRef({
    projectId: 'proj-1', sessionId: 'sess-1', artifactId: 'art-1',
    name: 'statistics.json', version: '1', mediaType: 'application/json',
    bytes: 169, sha256: SAMPLE_SHA, uri: '/api/artifacts/sess-1/art-1'
  });
  assert.equal(pub.kind, 'publication_ref');
  assert.equal(pub.trustBoundary, 'native_renderer');
  assert.equal(pub.downloadable, true);
  assert.equal(pub.verificationState, 'integrity_verified');

  // ToolResultReference without PublicationReference is NEVER downloadable
  const toolOnly = C.createToolResultRef({
    runId: 'run-1', taskId: 'task-1', round: 1, toolCallId: 'call-1',
    toolName: 'numeric_stats', status: 'succeeded', structuredContent: { mean: 19 }
  });
  assert.equal(toolOnly.kind, 'tool_result_ref');
  assert.equal(toolOnly.downloadable, false);
  assert.equal(toolOnly.publicationRef, null);

  // ExternalAppInstance enforces SEP-1865 ui:// + text/html;profile=mcp-app + unserialized persistence
  assert.throws(() => C.createExternalAppInstance({ resourceUri: 'https://evil.example/app.html' }), /ui:\/\//);
  const ext = C.createExternalAppInstance({
    server: 'spectroscopy-mcp', tool: 'fit_peaks', title: 'Peak Fitter',
    resourceUri: 'ui://spectroscopy/peak-fitter', mimeType: 'text/html;profile=mcp-app'
  });
  assert.equal(ext.kind, 'external_app_instance');
  assert.equal(ext.trustBoundary, 'mcp_apps_host');
  assert.equal(ext.protocol, 'io.modelcontextprotocol/ui');
  assert.equal(ext.statePersistence, 'ephemeral_host_unserialized');
  assert.equal(ext.downloadable, false);

  // LargeDatasetReference mirrors Rust 8 MiB inline BLOB limit & external scientific MIME allowlist
  assert.equal(C.INLINE_PUBLICATION_MAX_BYTES, 8 * 1024 * 1024);
  const large = C.createLargeDatasetRef({
    schemaVersion: 1, datasetId: 'ds-01', projectId: 'proj-1',
    name: 'emg-16ch.parquet', version: 1, format: 'parquet',
    mediaType: 'application/vnd.apache.parquet', totalBytes: 64 * 1024 * 1024,
    sha256: SAMPLE_SHA, chunkCount: 32, chunkSizeBytes: 2 * 1024 * 1024,
    accessPolicy: 'host_stream_range_only', previewPublication: pub
  });
  assert.equal(large.kind, 'large_dataset_ref');
  assert.equal(large.previewPublication.artifactId, 'art-1');

  // Inline-sized JSON masquerading as LargeDatasetRef is rejected
  assert.throws(() => C.createLargeDatasetRef({
    schemaVersion: 1, datasetId: 'ds-small', projectId: 'proj-1',
    name: 'tiny.json', version: 1, format: 'json-chunked',
    mediaType: 'application/json', totalBytes: 512,
    sha256: SAMPLE_SHA, chunkCount: 1, chunkSizeBytes: 64 * 1024,
    accessPolicy: 'host_stream_range_only'
  }), /LargeDatasetReference/);
});

test('Four-State Verification strictly separates Published, Integrity Verified, Independently Verified, and Rejected', () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  const C = win.AthenaSurfaceContract;

  assert.equal(C.resolveVerificationState({ sha256: null, bytes: null }), 'published');
  assert.equal(C.resolveVerificationState({ sha256: SAMPLE_SHA, bytes: 169 }), 'integrity_verified');
  // Self-check (same run) MUST NOT promote to Independently Verified
  assert.equal(C.resolveVerificationState(
    { sha256: SAMPLE_SHA, bytes: 169 },
    { verification: { reproduced: true, reviewerRunId: 'run-1', workerRunId: 'run-1' } }
  ), 'integrity_verified');
  // Distinct independent reviewer run promotes to Independently Verified
  assert.equal(C.resolveVerificationState(
    { sha256: SAMPLE_SHA, bytes: 169 },
    { verification: { reproduced: true, reviewerRunId: 'run-reviewer-2', workerRunId: 'run-1' } }
  ), 'independently_verified');
  // Rejected overrides SHA-256 integrity
  assert.equal(C.resolveVerificationState(
    { sha256: SAMPLE_SHA, bytes: 169 },
    { verification: { reproduced: false, reviewerRunId: 'run-reviewer-2', workerRunId: 'run-1' } }
  ), 'rejected');
});

test('SurfaceStore shares Data Selection across surfaces on the same immutable version while isolating Per-View Layout state', () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  loadScript(win, 'ui/surface-renderer.js');

  const store = win.AthenaSurfaceContract.createSurfaceStore();
  const pub = win.AthenaSurfaceContract.createPublicationRef({
    projectId: 'p1', sessionId: 's1', artifactId: 'stats-1',
    name: 'statistics.json', version: '1', mediaType: 'application/json',
    bytes: 169, sha256: SAMPLE_SHA, uri: '/api/artifacts/s1/stats-1'
  });
  const data = {
    schemaVersion: 1, rowCount: 5, columns: ['measurement_mV', 'noise_uV'],
    statistics: [
      { column: 'measurement_mV', count: 4, missing: 1, nonNumeric: 0, min: 7, mean: 19, max: 35 },
      { column: 'noise_uV', count: 5, missing: 0, nonNumeric: 0, min: 0.4, mean: 1.1, max: 2.3 }
    ]
  };

  const viewA = win.document.createElement('div');
  const viewB = win.document.createElement('div');
  let botPayload = null;
  const hA = win.AthenaSurfaceRenderer.mountInteractiveSurface(viewA, {
    pubRef: pub, resultKind: 'csv-statistics', data, viewId: 'inspector:detail', store,
    onAskBot: (ref, sel) => { botPayload = { ref, sel }; }
  });
  const hB = win.AthenaSurfaceRenderer.mountInteractiveSurface(viewB, {
    pubRef: pub, resultKind: 'csv-statistics', data, viewId: 'workspace:tab-1', store
  });

  // Change layout (zoom) in View A -> View B layout MUST stay unchanged
  viewA.querySelector('[data-asr-layout="zoom-in"]').click();
  assert.equal(store.getLayout('inspector:detail').zoom, 1.15);
  assert.equal(store.getLayout('workspace:tab-1').zoom, 1);

  // Select column in View A -> View B MUST reflect the exact same Data Selection immediately
  viewA.querySelector('[data-asr-select-col="measurement_mV"]').dispatchEvent(new win.Event('click', { bubbles: true }));
  assert.deepEqual([...store.getSelection(pub.dataVersionKey).selectedColumns], ['measurement_mV']);
  assert.ok(viewB.querySelector('[data-asr-selection-bar]'), 'View B must sync shared data selection bar');
  assert.match(viewB.querySelector('[data-asr-selection-bar]').textContent, /measurement_mV/);

  // Ask Bot dispatches structured selection & provenance
  viewA.querySelector('[data-asr-action="ask-bot"]').dispatchEvent(new win.Event('click', { bubbles: true }));
  assert.equal(botPayload.ref.sha256, SAMPLE_SHA);
  assert.deepEqual([...botPayload.sel.selectedColumns], ['measurement_mV']);
  const prompt = win.AthenaSurfaceContract.formatSelectionPrompt(botPayload.ref, botPayload.sel, 'rerun');
  assert.match(prompt, /Re-run analysis on statistics\.json \(v1, sha256:8ef6391e7c27\)/);
  assert.match(prompt, /column\(s\): measurement_mV/);

  hA.destroy();
  hB.destroy();
});

test('Dynamic Dashboard allows validated declarative schemas with real dataRefs and strictly blocks arbitrary JavaScript', () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  loadScript(win, 'ui/surface-renderer.js');
  const R = win.AthenaSurfaceRenderer;
  const pub = win.AthenaSurfaceContract.createPublicationRef({
    projectId: 'p1', artifactId: 'stats-1', name: 'statistics.json', version: '1',
    mediaType: 'application/json', bytes: 169, sha256: SAMPLE_SHA
  });
  const dataMap = new Map([['stats-1', { ref: pub, data: { rowCount: 5, statistics: [{ column: 'measurement_mV', mean: 19, min: 7, max: 35 }] } }]]);

  // Valid declarative schema renders cleanly
  const okHost = win.document.createElement('div');
  const ok = R.renderDynamicDashboard(okHost, {
    schemaVersion: 'athena-dashboard-v1',
    title: 'Voltage Summary Dashboard',
    widgets: [
      { type: 'verification_banner', title: 'Provenance', dataRef: 'stats-1' },
      { type: 'kpi_grid', title: 'Metrics', dataRef: 'stats-1', metrics: [{ label: 'Rows', field: 'rowCount' }] },
      { type: 'bar_chart', title: 'Means', dataRef: 'stats-1', seriesField: 'statistics', labelField: 'column', valueField: 'mean' }
    ]
  }, dataMap);
  assert.equal(ok.rendered, true);
  assert.match(okHost.textContent, /Voltage Summary Dashboard/);
  assert.match(okHost.textContent, /Integrity Verified/);

  // Adversarial JS/HTML schemas MUST be blocked
  const badHost = win.document.createElement('div');
  for (const malicious of [
    { schemaVersion: 'athena-dashboard-v1', widgets: [{ type: 'markdown_note', text: '<script>alert(1)</script>' }] },
    { schemaVersion: 'athena-dashboard-v1', widgets: [{ type: 'markdown_note', onclick: 'alert(1)', text: 'ok' }] },
    { schemaVersion: 'athena-dashboard-v1', widgets: [{ type: 'kpi_grid', dataRef: 'nonexistent-ref', metrics: [] }] },
    { schemaVersion: 'athena-dashboard-v1', widgets: [{ type: 'custom_js', script: 'return 1;' }] }
  ]) {
    const res = R.renderDynamicDashboard(badHost, malicious, dataMap);
    assert.equal(res.rendered, false);
    assert.ok(badHost.querySelector('.asr-schema-error'));
  }
});

test('MCP Apps Host enforces SEP-1865 sandbox boundary, strict CSP, JSON-RPC handshake, host tool policy gate, and unserialized restart state', async () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  loadScript(win, 'ui/mcp-app-host.js');
  const C = win.AthenaSurfaceContract;
  const H = win.AthenaMcpAppHost;

  const caps = H.advertiseCapabilities();
  assert.deepEqual([...caps.extensions['io.modelcontextprotocol/ui'].mimeTypes], ['text/html;profile=mcp-app']);
  const csp = H.buildContentSecurityPolicy();
  assert.match(csp, /default-src 'none'/);
  assert.match(csp, /connect-src 'none'/);

  const ext = C.createExternalAppInstance({
    server: 'spectrum-mcp', tool: 'inspect_peaks', title: 'Spectrum Viewer',
    resourceUri: 'ui://spectrum-mcp/viewer', mimeType: 'text/html;profile=mcp-app'
  });

  const hostEl = win.document.createElement('div');
  const posted = [];
  let toolPolicyCalled = null;
  const handle = H.mount(hostEl, ext, {
    html: '<div>Spectrum App</div>',
    initialToolInput: { channel: 'ch1' },
    initialToolResult: { content: [{ type: 'text', text: 'ok' }], structuredContent: { peakHz: 440 } },
    onToolCall: async req => { toolPolicyCalled = req; return { content: [{ type: 'text', text: 'approved' }] }; }
  });

  const iframe = hostEl.querySelector('iframe.asw-mcp-iframe');
  assert.equal(iframe.getAttribute('sandbox'), 'allow-scripts', 'MUST NOT include allow-same-origin');
  assert.doesNotMatch(iframe.getAttribute('sandbox'), /allow-same-origin/);

  // Simulate iframe contentWindow & SEP-1865 JSON-RPC 2.0 handshake
  const fakeChildWindow = { postMessage: msg => posted.push(msg) };
  Object.defineProperty(iframe, 'contentWindow', { value: fakeChildWindow, configurable: true });

  const sendFromView = data => {
    const ev = new win.Event('message');
    ev.source = fakeChildWindow;
    ev.data = data;
    win.dispatchEvent(ev);
  };

  sendFromView({ jsonrpc: '2.0', id: 1, method: 'ui/initialize', params: { protocolVersion: '2026-01-26' } });
  assert.equal(posted[0].result.protocolVersion, '2026-01-26');
  sendFromView({ jsonrpc: '2.0', method: 'ui/notifications/initialized', params: {} });
  assert.equal(handle.isInitialized(), true);
  assert.equal(posted.some(m => m.method === 'ui/notifications/tool-input'), true);
  assert.equal(posted.some(m => m.method === 'ui/notifications/tool-result'), true);

  // View requests tool execution -> routed strictly through host policy callback
  sendFromView({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'refit_baseline', arguments: { order: 2 } } });
  await new Promise(r => setTimeout(r, 10));
  assert.equal(toolPolicyCalled.name, 'refit_baseline');
  assert.equal(posted.some(m => m.id === 2 && m.result?.content?.[0]?.text === 'approved'), true);

  // Action classifier verifies local GUI vs host execution boundary
  assert.equal(C.classifyAction('zoom_pan_view').requiresHostPolicy, false);
  assert.equal(C.classifyAction('invoke_mcp_tool').requiresHostPolicy, true);
  assert.equal(C.classifyAction('rerun_analysis').mutatesExistingPublication, false);

  handle.destroy();
  assert.equal(posted.some(m => m.method === 'ui/resource-teardown'), true);

  // Restored external app after restart displays honest unserialized notice instead of fabricated state
  const restoredEl = win.document.createElement('div');
  const restored = H.mount(restoredEl, ext, { restoredWithoutLiveHtml: true });
  assert.match(restoredEl.textContent, /not serialized across restarts/);
  assert.equal(restoredEl.querySelector('iframe'), null);
  restored.destroy();
});

test('MCP Apps Host enforces host CSP domain allowlist (deny-by-default), theme sync, and displayMode requests', () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  loadScript(win, 'ui/mcp-app-host.js');
  const C = win.AthenaSurfaceContract;
  const H = win.AthenaMcpAppHost;

  // Unapproved external server domain MUST be blocked by default
  const requested = { connectDomains: ['https://unapproved.example.com', 'https://approved.lab.org'] };
  const defaultCsp = H.buildContentSecurityPolicy(requested);
  assert.match(defaultCsp, /connect-src 'none'/);
  const policyCsp = H.buildContentSecurityPolicy(requested, { allowedCspDomains: ['https://approved.lab.org'] });
  assert.match(policyCsp, /connect-src https:\/\/approved\.lab\.org/);
  assert.doesNotMatch(policyCsp, /unapproved\.example\.com/);
  const audit = H.auditRequestedCsp(requested, { allowedCspDomains: ['https://approved.lab.org'] });
  assert.deepEqual([...audit.admitted], ['https://approved.lab.org']);
  assert.deepEqual([...audit.blocked], ['https://unapproved.example.com']);

  const ext = C.createExternalAppInstance({
    server: 'lab-app', tool: 'tune_rc', title: 'RC Tuner',
    resourceUri: 'ui://lab-app/tuner', mimeType: 'text/html;profile=mcp-app', csp: requested
  });
  const hostEl = win.document.createElement('div');
  const posted = [];
  const handle = H.mount(hostEl, ext, { html: '<p>tuner</p>', hostPolicy: { allowedCspDomains: ['https://approved.lab.org'] } });
  const iframe = hostEl.querySelector('iframe.asw-mcp-iframe');
  const fakeChild = { postMessage: msg => posted.push(msg) };
  Object.defineProperty(iframe, 'contentWindow', { value: fakeChild, configurable: true });
  const sendFromView = data => {
    const ev = new win.Event('message');
    ev.source = fakeChild; ev.data = data; win.dispatchEvent(ev);
  };
  sendFromView({ jsonrpc: '2.0', id: 1, method: 'ui/initialize', params: {} });
  sendFromView({ jsonrpc: '2.0', method: 'ui/notifications/initialized', params: {} });
  handle.setTheme('dark');
  assert.equal(posted.some(m => m.method === 'ui/notifications/host-context-changed' && m.params.theme === 'dark'), true);
  sendFromView({ jsonrpc: '2.0', id: 2, method: 'ui/request-display-mode', params: { mode: 'fullscreen' } });
  assert.equal(handle.getDisplayMode(), 'fullscreen');
  assert.equal(posted.some(m => m.id === 2 && m.result?.mode === 'fullscreen'), true);
  handle.destroy();
});

test('Engineering Renderers deterministically render all 10 PR #45 surface kinds with real receipts and structured selection', () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  loadScript(win, 'ui/surface-renderer.js');
  loadScript(win, 'ui/engineering-renderers.js');
  const C = win.AthenaSurfaceContract;
  const E = win.AthenaEngineeringRenderers;
  const store = C.createSurfaceStore();
  const sha = ch => ch.repeat(64);
  const host = win.document.createElement('div');

  const cases = [
    {
      kind: 'scientific_signal',
      receipt: { project: 'p1', name: 'emg-signal.csv', version: 1, media_type: 'text/csv', sha256: sha('1'), size: 120 },
      data: { rms: 0.03828, peakHz: 238.28125, samplingHz: 4000, samples: 2048, unit: 'mV', filter: 'Butterworth' },
      text: 'time_s,emg_mv\n0.000,0.01\n0.001,0.04\n0.002,-0.02\n',
      expect: /238\.281/
    },
    {
      kind: 'circuit',
      receipt: { project: 'p1', name: 'rc-low-pass-bode.csv', version: 1, media_type: 'text/csv', sha256: sha('2'), size: 220 },
      data: { cutoffHz: 159.15494, timeConstantSeconds: 0.001, operatingPointVolts: 0 },
      text: 'frequency_hz,gain_v_per_v,magnitude_db,phase_degrees\n10,0.99,-0.02,-3.6\n159.15,0.707,-3.01,-45\n1000,0.157,-16.1,-81\n',
      expect: /Bode Magnitude/
    },
    {
      kind: 'cad3d',
      receipt: { project: 'p1', name: 'part.step', version: 1, media_type: 'model/step', sha256: sha('3'), size: 8400 },
      data: { dimensionsMm: { length: 40, width: 25, height: 10, holeDiameter: 6 }, volumeMm3: 9717.25666, reopenedVolumeMm3: 9717.25666, surfaceAreaMm2: 3320 },
      expect: /3D preview only/
    },
    {
      kind: 'mesh',
      receipt: { project: 'p1', name: 'part.msh', version: 1, media_type: 'application/x-gmsh', sha256: sha('4'), size: 12000 },
      data: { nodes: 364, elements: 1118, minimumQuality: 0.3262 },
      expect: /1118/
    },
    {
      kind: 'scientific_field',
      receipt: { project: 'p1', name: 'field.vtu', version: 1, media_type: 'application/vnd.vtk', sha256: sha('5'), size: 15000 },
      data: { nodes: 364, elements: 1118, meanAxialStressMpa: 70, maximumAxialStressErrorMpa: 1e-13, peakDisplacementMm: 0.04 },
      text: '<VTKFile type="UnstructuredGrid"><UnstructuredGrid><Piece NumberOfPoints="364" NumberOfCells="1118"><PointData><DataArray Name="displacement_mm"/></PointData></Piece></UnstructuredGrid></VTKFile>',
      expect: /70 MPa/
    },
    {
      kind: 'training_dashboard',
      receipt: { project: 'p1', name: 'iris-pytorch-training.csv', version: 1, media_type: 'text/csv', sha256: sha('6'), size: 900 },
      data: { trainSamples: 90, validationSamples: 30, testSamples: 30, validationAccuracy: 0.933, testAccuracy: 0.90, seed: 42, datasetSha256: sha('9') },
      text: 'epoch,training_loss,validation_accuracy\n1,1.04,0.66\n2,0.89,0.80\n3,0.52,0.93\n',
      expect: /Disjoint stratified split verified/
    },
    {
      kind: 'medical_imaging',
      receipt: { project: 'p1', name: 'volume.nii', version: 1, media_type: 'application/x-nifti', sha256: sha('7'), size: 4096 },
      data: { shape: [4, 3, 2], sliceMean: 17.5 },
      expect: /4 × 3 × 2/
    },
    {
      kind: 'data_table',
      receipt: { project: 'p1', name: 'dc.csv', version: 1, media_type: 'text/csv', sha256: sha('8'), size: 100 },
      text: 'vin,vout\n0,0\n1,1\n',
      expect: /Data Table/
    }
  ];

  for (const c of cases) {
    const pubRef = C.createPublicationRefFromReceipt(c.receipt, { surfaceKind: c.kind });
    const h = E.mountEngineeringSurface(host, { pubRef, data: c.data || null, text: c.text || null, store, viewId: 'test:' + c.kind });
    assert.equal(h.kind, c.kind);
    assert.match(host.textContent, c.expect, `Expected ${c.expect} for ${c.kind}`);
    h.destroy();
  }

  // Structured SurfaceSelectionContext matches Rust contract
  const rcRef = C.createPublicationRefFromReceipt(cases[1].receipt, { surfaceKind: 'circuit' });
  const ctx = C.buildStructuredSelectionContext(rcRef, {
    selectedChannels: ['V_out'],
    timeRange: [0.0, 0.005],
    experimentConditions: { resistance_ohms: '2000' }
  });
  assert.equal(ctx.artifactName, 'rc-low-pass-bode.csv');
  assert.equal(ctx.artifactVersion, 1);
  assert.equal(ctx.artifactSha256, sha('2'));
  assert.deepEqual([...ctx.selectedChannels], ['V_out']);
  assert.deepEqual([...ctx.timeRangeSeconds], [0, 0.005]);
  assert.equal(ctx.experimentConditions.resistance_ohms, '2000');
});

test('multiline CSV rows keep their publication indices through table sorting', () => {
  const win = createWindow();
  loadScript(win, 'ui/surfaces-contract.js');
  loadScript(win, 'ui/surface-renderer.js');
  loadScript(win, 'ui/engineering-renderers.js');
  const C = win.AthenaSurfaceContract;
  const E = win.AthenaEngineeringRenderers;
  const text = 'condition,value\r\n"control\r\nbaseline",20\r\n"treated ""A""",10\r\n';
  const parsed = E.parseCsv(text);
  assert.equal(parsed.totalRows, 2);
  assert.equal(parsed.rows[0].condition, 'control\r\nbaseline');
  assert.equal(parsed.rows[1].condition, 'treated "A"');
  const ref = C.createPublicationRefFromReceipt({
    project: 'p1', name: 'sample.csv', version: 1, media_type: 'text/csv', sha256: SAMPLE_SHA, size: text.length
  });
  const store = C.createSurfaceStore();
  const host = win.document.createElement('div');
  const surface = E.mountEngineeringSurface(host, { pubRef: ref, text, store, viewId: 'sorted-csv' });
  const click = selector => host.querySelector(selector).dispatchEvent(new win.Event('click', { bubbles: true }));
  click('[data-asr-sort="value"]');
  assert.equal(host.querySelector('tbody tr').dataset.aerRow, '1');
  click('tbody tr td');
  assert.equal(host.querySelector('tr.is-selected').dataset.aerRow, '1');
  click('[data-asr-sort="value"]');
  assert.equal(host.querySelector('tbody tr').dataset.aerRow, '0');
  assert.equal(host.querySelector('tr.is-selected').dataset.aerRow, '1');
  surface.destroy();
});
