/* Athena Surfaces — Explicit Reference Contracts, 4-State Verification,
 * Action Trust Policy, and Separated Data-Selection vs Per-View Layout Store. */
(() => {
  'use strict';

  const INLINE_PUBLICATION_MAX_BYTES = 8 * 1024 * 1024;
  const INLINE_PUBLICATION_MEDIA_TYPES = Object.freeze([
    'application/json',
    'application/x-extension-fcstd',
    'model/step',
    'model/stl',
    'application/x-gmsh',
    'application/vnd.vtk',
    'application/x-nifti',
    'application/x-kicad-pcb',
    'application/x-kicad-schematic',
    'application/pdf',
    'text/csv',
    'text/plain',
    'text/markdown',
    'application/x-tex',
    'application/x-bibtex',
    'image/png',
    'image/svg+xml'
  ]);

  const ENGINEERING_SURFACE_KINDS = Object.freeze([
    'json',
    'data_table',
    'chart',
    'scientific_signal',
    'medical_imaging',
    'circuit',
    'cad3d',
    'mesh',
    'scientific_field',
    'training_dashboard'
  ]);

  const LARGE_DATASET_MEDIA_TYPES = Object.freeze([
    'application/vnd.apache.parquet',
    'application/x-hdf5',
    'application/vnd.apache.arrow.file',
    'application/vnd.apache.arrow.stream',
    'application/x-netcdf',
    'text/csv',
    'application/json',
    'image/tiff',
    'application/dicom',
    'application/x-nifti',
    'application/vnd.vtk',
    'application/x-gmsh',
    'model/gltf-binary',
    'model/step',
    'model/stl'
  ]);

  const LARGE_DATASET_FORMATS = Object.freeze([
    'parquet', 'hdf5', 'arrow', 'netcdf', 'csv-chunked', 'json-chunked',
    'tiff-stack', 'dicom', 'nifti', 'vtk', 'gmsh', 'gltf', 'step', 'stl'
  ]);

  const VERIFICATION_STATES = Object.freeze({
    published: Object.freeze({ id: 'published', label: 'Published', tone: 'neutral', description: 'Immutable edition recorded by the host.' }),
    integrity_verified: Object.freeze({ id: 'integrity_verified', label: 'Integrity Verified', tone: 'info', description: 'SHA-256 digest and host publication receipt verified (not independent scientific verification).' }),
    independently_verified: Object.freeze({ id: 'independently_verified', label: 'Independently Verified', tone: 'ok', description: 'Reproduced and verified by an independent reviewer run.' }),
    rejected: Object.freeze({ id: 'rejected', label: 'Rejected', tone: 'err', description: 'Rejected by independent review or verification checks.' })
  });

  const LOCAL_VIEW_ACTIONS = Object.freeze([
    'select_data_range', 'select_data_row', 'select_data_column', 'select_channel',
    'toggle_series', 'sort_table', 'zoom_pan_view', 'switch_workspace_tab', 'toggle_compare'
  ]);

  const HOST_EXECUTION_ACTIONS = Object.freeze([
    'invoke_mcp_tool', 'submit_bot_selection_task', 'rerun_analysis',
    'engineering_submit', 'open_external_link', 'export_published_file'
  ]);

  const SHA256_RE = /^[a-f0-9]{64}$/;
  const ID_RE = /^[a-zA-Z0-9._-]{1,128}$/;
  const NAME_RE = /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,179}$/;

  const validId = value => typeof value === 'string' && ID_RE.test(value);
  const validSha256 = value => typeof value === 'string' && SHA256_RE.test(value);

  /**
   * Resolves the 4 mutually exclusive verification states cleanly.
   * Never elevates SHA-256 integrity alone to Independently Verified.
   */
  function resolveVerificationState(ref, context = {}) {
    const reviewStatus = String(context.reviewStatus || ref?.review?.status || '').toLowerCase();
    const verification = context.verification || ref?.verification || null;

    if (
      reviewStatus === 'rejected'
      || verification?.status === 'rejected'
      || verification?.reproduced === false
      || verification?.hypothesis_supported === false
    ) {
      return 'rejected';
    }

    const independentReviewer = Boolean(
      verification
      && verification.reproduced === true
      && (verification.independent === true || (verification.reviewerRunId && verification.workerRunId && verification.reviewerRunId !== verification.workerRunId))
    );
    if (
      independentReviewer
      || reviewStatus === 'independently_verified'
      || reviewStatus === 'verified_independent'
    ) {
      return 'independently_verified';
    }

    const hasReceiptIntegrity = Boolean(
      validSha256(ref?.sha256)
      && Number.isSafeInteger(ref?.bytes)
      && ref.bytes >= 0
      && (context.receiptMatched !== false)
    );
    if (hasReceiptIntegrity) return 'integrity_verified';
    return 'published';
  }

  /**
   * Explicit Contract 1: Durable, versioned, host-published artifact reference.
   */
  function createPublicationRef(input = {}) {
    const sha256 = validSha256(input.sha256) ? input.sha256 : null;
    const bytes = Number.isSafeInteger(input.bytes) && input.bytes >= 0 ? input.bytes : null;
    const version = input.version != null && String(input.version).trim() ? String(input.version).trim() : '1';
    const mediaType = typeof input.mediaType === 'string' && input.mediaType ? input.mediaType
      : typeof input.mimeType === 'string' && input.mimeType ? input.mimeType : 'application/octet-stream';
    const verificationState = input.verificationState && VERIFICATION_STATES[input.verificationState]
      ? input.verificationState
      : resolveVerificationState({ sha256, bytes, review: input.review, verification: input.verification }, input.verificationContext);
    const projectId = input.projectId ? String(input.projectId) : 'default';
    const artifactId = String(input.artifactId || input.id || '');
    const dataVersionKey = [projectId, artifactId || input.name || 'artifact', version, sha256 || 'unhashed'].join(':');

    return Object.freeze({
      kind: 'publication_ref',
      trustBoundary: 'native_renderer',
      downloadable: Boolean(input.uri && artifactId),
      projectId,
      sessionId: input.sessionId ? String(input.sessionId) : null,
      artifactId,
      name: String(input.name || input.title || 'Artifact'),
      version,
      mediaType,
      bytes,
      sha256,
      uri: typeof input.uri === 'string' ? input.uri : null,
      resultKind: input.resultKind ? String(input.resultKind) : null,
      runId: input.runId ? String(input.runId) : null,
      taskId: input.taskId ? String(input.taskId) : null,
      attemptId: input.attemptId ? String(input.attemptId) : null,
      processId: input.processId ? String(input.processId) : null,
      verificationState,
      dataVersionKey
    });
  }

  /**
   * Explicit Contract 2: Ephemeral run-scoped tool execution receipt.
   * Explicitly NOT downloadable unless backed by a separate PublicationReference.
   */
  function createToolResultRef(input = {}) {
    const pubRef = input.publicationRef?.kind === 'publication_ref' ? input.publicationRef : null;
    return Object.freeze({
      kind: 'tool_result_ref',
      trustBoundary: 'native_renderer',
      downloadable: Boolean(pubRef?.downloadable),
      runId: String(input.runId || ''),
      taskId: String(input.taskId || ''),
      round: Number.isSafeInteger(input.round) ? input.round : 1,
      toolCallId: String(input.toolCallId || input.id || ''),
      toolName: String(input.toolName || input.name || 'tool'),
      status: String(input.status || 'running'),
      structuredContent: input.structuredContent && typeof input.structuredContent === 'object' ? input.structuredContent : null,
      textContent: typeof input.textContent === 'string' ? input.textContent : null,
      publicationRef: pubRef,
      dataVersionKey: pubRef ? pubRef.dataVersionKey : ['tool', input.runId || 'run', input.round || 1, input.toolCallId || 'call'].join(':')
    });
  }

  /**
   * Explicit Contract 3: Ephemeral sandboxed third-party MCP App instance (SEP-1865).
   * Host NEVER arbitrarily serializes or clones unsupported internal app state.
   */
  function createExternalAppInstance(input = {}) {
    const resourceUri = typeof input.resourceUri === 'string' ? input.resourceUri.trim() : '';
    if (!resourceUri.startsWith('ui://')) {
      throw new TypeError('ExternalAppInstance requires a ui:// resourceUri per SEP-1865.');
    }
    const mimeType = input.mimeType || 'text/html;profile=mcp-app';
    if (mimeType !== 'text/html;profile=mcp-app') {
      throw new TypeError('ExternalAppInstance requires text/html;profile=mcp-app MIME type.');
    }
    return Object.freeze({
      kind: 'external_app_instance',
      trustBoundary: 'mcp_apps_host',
      protocol: 'io.modelcontextprotocol/ui',
      specVersion: '2026-01-26',
      instanceId: String(input.instanceId || 'mcp-app-' + Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 7)),
      server: String(input.server || 'external-mcp'),
      tool: String(input.tool || ''),
      title: String(input.title || input.tool || 'MCP App'),
      resourceUri,
      mimeType,
      cspPolicy: Object.freeze({
        connectDomains: Array.isArray(input.csp?.connectDomains) ? Object.freeze([...input.csp.connectDomains]) : Object.freeze([]),
        resourceDomains: Array.isArray(input.csp?.resourceDomains) ? Object.freeze([...input.csp.resourceDomains]) : Object.freeze([])
      }),
      boundResultRef: input.boundResultRef || null,
      statePersistence: 'ephemeral_host_unserialized',
      downloadable: false
    });
  }

  /**
   * Explicit Contract 4: Content-addressed reference for large scientific datasets
   * exceeding Rust's 8 MiB inline publication cap or outside inline MIME allowlist.
   */
  function createLargeDatasetRef(input = {}) {
    const totalBytes = Number(input.totalBytes);
    const chunkCount = Number(input.chunkCount);
    const chunkSizeBytes = Number(input.chunkSizeBytes);
    const mediaType = String(input.mediaType || '');
    const format = String(input.format || '');
    const requiresExternal = totalBytes > INLINE_PUBLICATION_MAX_BYTES || !INLINE_PUBLICATION_MEDIA_TYPES.includes(mediaType);

    if (
      input.schemaVersion !== 1
      || !validId(input.datasetId)
      || !validId(input.projectId)
      || !NAME_RE.test(String(input.name || ''))
      || !Number.isSafeInteger(input.version) || input.version < 1
      || !LARGE_DATASET_FORMATS.includes(format)
      || !LARGE_DATASET_MEDIA_TYPES.includes(mediaType)
      || !Number.isSafeInteger(totalBytes) || totalBytes <= 0 || !requiresExternal
      || !validSha256(input.sha256)
      || !Number.isSafeInteger(chunkCount) || chunkCount < 1
      || !Number.isSafeInteger(chunkSizeBytes) || chunkSizeBytes < 64 * 1024 || chunkSizeBytes > 16 * 1024 * 1024
      || input.accessPolicy !== 'host_stream_range_only'
    ) {
      throw new TypeError('Invalid LargeDatasetReference: violates schema v1, SHA-256, chunk bounds, or >8 MiB / external scientific MIME rules.');
    }
    const preview = input.previewPublication ? createPublicationRef(input.previewPublication) : null;
    if (preview && preview.projectId !== input.projectId) {
      throw new TypeError('LargeDatasetReference previewPublication must share the same projectId.');
    }
    return Object.freeze({
      kind: 'large_dataset_ref',
      trustBoundary: 'native_renderer',
      schemaVersion: 1,
      datasetId: input.datasetId,
      projectId: input.projectId,
      name: input.name,
      version: input.version,
      format,
      mediaType,
      totalBytes,
      sha256: input.sha256,
      chunkCount,
      chunkSizeBytes,
      accessPolicy: 'host_stream_range_only',
      verificationState: input.verificationState && VERIFICATION_STATES[input.verificationState]
        ? input.verificationState : 'integrity_verified',
      previewPublication: preview,
      dataVersionKey: [input.projectId, input.datasetId, String(input.version), input.sha256].join(':')
    });
  }

  /**
   * Classifies any surface interaction against the Rust/host trust policy boundary.
   * Local GUI actions never require approval prompts; backend executions always do
   * and never overwrite prior published versions.
   */
  function classifyAction(actionKind) {
    if (LOCAL_VIEW_ACTIONS.includes(actionKind)) {
      return Object.freeze({
        actionKind,
        trustScope: 'local_view_only',
        requiresHostPolicy: false,
        requiresApprovalGate: false,
        mutatesExistingPublication: false
      });
    }
    if (HOST_EXECUTION_ACTIONS.includes(actionKind)) {
      return Object.freeze({
        actionKind,
        trustScope: 'host_execution',
        requiresHostPolicy: true,
        requiresApprovalGate: true,
        mutatesExistingPublication: false
      });
    }
    return Object.freeze({
      actionKind: String(actionKind || 'unknown'),
      trustScope: 'denied_unknown',
      requiresHostPolicy: true,
      requiresApprovalGate: true,
      mutatesExistingPublication: false
    });
  }

  function shortVersionLabel(version) {
    const raw = String(version || '').trim();
    if (!raw) return 'v1';
    if (/^v?\d{1,5}$/i.test(raw)) return raw.startsWith('v') || raw.startsWith('V') ? 'v' + raw.slice(1) : 'v' + raw;
    if (raw.length > 10) return 'rev:' + raw.slice(0, 8);
    return 'v' + raw;
  }

  /**
   * Formats a researcher's interactive chart/table selection into a structured,
   * provenance-grounded prompt for Bot task input or non-overwriting re-analysis.
   */
  function formatSelectionPrompt(pubRef, selection, mode = 'ask') {
    const name = pubRef?.name || 'artifact';
    const version = pubRef?.version ? shortVersionLabel(pubRef.version) : 'current';
    const digestShort = pubRef?.sha256 ? pubRef.sha256.slice(0, 12) : 'unhashed';
    const parts = [];
    if (Array.isArray(selection?.selectedColumns) && selection.selectedColumns.length) {
      parts.push('column(s): ' + selection.selectedColumns.join(', '));
    }
    if (Array.isArray(selection?.selectedChannels) && selection.selectedChannels.length) {
      parts.push('channel(s): ' + selection.selectedChannels.join(', '));
    }
    if (Array.isArray(selection?.timeRange) && selection.timeRange.length === 2) {
      parts.push('time window: [' + selection.timeRange[0] + ' s, ' + selection.timeRange[1] + ' s]');
    }
    if (Array.isArray(selection?.selectedRows) && selection.selectedRows.length) {
      parts.push('row indices: [' + selection.selectedRows.slice(0, 12).join(', ') + (selection.selectedRows.length > 12 ? ', …' : '') + ']');
    }
    if (selection?.experimentConditions && typeof selection.experimentConditions === 'object') {
      const entries = Object.entries(selection.experimentConditions);
      if (entries.length) {
        parts.push('conditions: ' + entries.map(([k, v]) => k + '=' + v).join(', '));
      }
    }
    const scope = parts.length ? parts.join(' · ') : 'full dataset';
    if (mode === 'rerun') {
      return 'Re-run analysis on ' + name + ' (' + version + ', sha256:' + digestShort + ') focusing on ' + scope + '. Publish a new versioned result without overwriting existing outputs.';
    }
    return 'Analyze the selected subset of ' + name + ' (' + version + ', sha256:' + digestShort + ') — ' + scope + '. Explain anomalies, uncertainty, and next verification steps.';
  }

  /**
   * Adapts a Native Rust `Receipt` (`{ project, name, version, media_type, sha256, size, session, run }`)
   * plus optional Engineering `SurfaceKind` & verification into an explicit `PublicationReference`.
   */
  function createPublicationRefFromReceipt(receipt, extra = {}) {
    if (!receipt || typeof receipt !== 'object') return null;
    const versionNum = Number.isSafeInteger(receipt.version) ? receipt.version : Number(receipt.version) || 1;
    return createPublicationRef({
      id: receipt.name + '@' + versionNum,
      artifactId: receipt.name + '@' + versionNum,
      projectId: receipt.project || extra.projectId || 'default',
      sessionId: receipt.session ?? extra.sessionId ?? null,
      runId: receipt.run ?? extra.runId ?? null,
      name: receipt.name,
      version: String(versionNum),
      mediaType: receipt.media_type || extra.mediaType || 'application/octet-stream',
      sha256: receipt.sha256,
      bytes: receipt.size,
      resultKind: extra.surfaceKind || extra.resultKind || null,
      verification: extra.verification || null,
      verificationContext: { receiptMatched: true, ...(extra.verificationContext || {}) }
    });
  }

  /**
   * Builds a structured `SurfaceSelectionContext` matching `crates/athena-core/src/surface.rs`
   * so user interactions transmit exact artifact pins, channels, ranges, and parameter overrides
   * rather than relying solely on free-text prompt strings.
   */
  function buildStructuredSelectionContext(pubRef, selection) {
    const versionNum = Number(String(pubRef?.version || '1').replace(/^v/i, ''));
    return Object.freeze({
      projectId: String(pubRef?.projectId || 'default'),
      ...(pubRef?.kind === 'artifact_ref' ? { blobRef: pubRef.blobRef, datasetId: pubRef.artifactId, signal: pubRef.signal } : {}),
      ...(pubRef?.viewer === 'nifti_2d' ? { niftiPlane: { ...selection } } : {}),
      artifactName: String(pubRef?.name || 'artifact'),
      artifactVersion: Number.isSafeInteger(versionNum) && versionNum > 0 ? versionNum : 1,
      artifactSha256: validSha256(pubRef?.sha256) ? pubRef.sha256 : null,
      surfaceKind: pubRef?.resultKind || null,
      selectedColumns: Array.isArray(selection?.selectedColumns) ? [...selection.selectedColumns] : [],
      selectedChannels: Array.isArray(selection?.selectedChannels) ? [...selection.selectedChannels] : [],
      selectedRows: Array.isArray(selection?.selectedRows) ? [...selection.selectedRows] : [],
      timeRangeSeconds: Array.isArray(selection?.timeRange) && selection.timeRange.length === 2
        ? [Number(selection.timeRange[0]), Number(selection.timeRange[1])]
        : null,
      experimentConditions: selection?.experimentConditions && typeof selection.experimentConditions === 'object'
        ? { ...selection.experimentConditions }
        : {}
    });
  }

  /**
   * Shared Data Selection Store + Independent Per-View Layout Store.
   * Multiple surfaces pointing to the same immutable dataVersionKey share selection
   * state while maintaining completely isolated zoom/sort/table/layout states.
   */
  function createSurfaceStore() {
    const selectionsByVersion = new Map();
    const layoutsByView = new Map();
    const listeners = new Set();

    function notify(change) {
      for (const fn of [...listeners]) {
        try { fn(change); } catch (_) { /* ignore subscriber errors */ }
      }
    }

    function getSelection(dataVersionKey) {
      if (!dataVersionKey) return null;
      const cur = selectionsByVersion.get(dataVersionKey);
      return cur ? {
        dataVersionKey,
        selectedColumns: [...cur.selectedColumns],
        selectedChannels: [...cur.selectedChannels],
        selectedRows: [...cur.selectedRows],
        timeRange: cur.timeRange ? [...cur.timeRange] : null,
        experimentConditions: { ...cur.experimentConditions },
        summary: cur.summary || ''
      } : null;
    }

    function setSelection(dataVersionKey, next) {
      if (!dataVersionKey) return null;
      if (!next) {
        selectionsByVersion.delete(dataVersionKey);
        notify({ kind: 'selection', dataVersionKey, selection: null });
        return null;
      }
      const normalized = {
        dataVersionKey,
        selectedColumns: Array.isArray(next.selectedColumns) ? [...new Set(next.selectedColumns.map(String))] : [],
        selectedChannels: Array.isArray(next.selectedChannels) ? [...new Set(next.selectedChannels.map(String))] : [],
        selectedRows: Array.isArray(next.selectedRows) ? [...new Set(next.selectedRows.filter(Number.isInteger))] : [],
        timeRange: Array.isArray(next.timeRange) && next.timeRange.length === 2 && next.timeRange.every(Number.isFinite)
          ? [Math.min(next.timeRange[0], next.timeRange[1]), Math.max(next.timeRange[0], next.timeRange[1])] : null,
        experimentConditions: next.experimentConditions && typeof next.experimentConditions === 'object' ? { ...next.experimentConditions } : {},
        summary: String(next.summary || '')
      };
      const empty = !normalized.selectedColumns.length && !normalized.selectedChannels.length
        && !normalized.selectedRows.length && !normalized.timeRange && !Object.keys(normalized.experimentConditions).length;
      if (empty) {
        selectionsByVersion.delete(dataVersionKey);
        notify({ kind: 'selection', dataVersionKey, selection: null });
        return null;
      }
      selectionsByVersion.set(dataVersionKey, normalized);
      notify({ kind: 'selection', dataVersionKey, selection: getSelection(dataVersionKey) });
      return getSelection(dataVersionKey);
    }

    function getLayout(viewId) {
      return {
        zoom: 1,
        sortColumn: null,
        sortDir: 'asc',
        showTable: true,
        showChart: true,
        ...(layoutsByView.get(viewId) || {})
      };
    }

    function setLayout(viewId, patch) {
      if (!viewId) return null;
      const merged = { ...getLayout(viewId), ...(patch || {}) };
      layoutsByView.set(viewId, merged);
      notify({ kind: 'layout', viewId, layout: merged });
      return merged;
    }

    function exportSelections() {
      const out = {};
      for (const [k, v] of selectionsByVersion.entries()) out[k] = getSelection(k);
      return out;
    }

    function restoreSelections(saved) {
      if (!saved || typeof saved !== 'object') return;
      for (const [k, v] of Object.entries(saved)) {
        if (v && typeof v === 'object') setSelection(k, v);
      }
    }

    function subscribe(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    }

    return Object.freeze({
      getSelection,
      setSelection,
      clearSelection: key => setSelection(key, null),
      getLayout,
      setLayout,
      exportSelections,
      restoreSelections,
      subscribe
    });
  }

  const scientificSurfaces = Object.freeze({
    large_csv: Object.freeze({ surfaceKind: 'data_table', status: 'available' }),
    biomedical_signal: Object.freeze({ surfaceKind: 'scientific_signal', status: 'available' }),
    nifti_2d: Object.freeze({ surfaceKind: 'medical_imaging', status: 'available' })
  });
  const scientificViews = Object.freeze(['inline_chat', 'results', 'expanded_workspace', 'research_inspector']);
  const rangeBytes = 256 * 1024;

  // The registry version pins a dataset edition. The nested blob version pins immutable bytes.
  function createBlobRef(blob, projectId) {
    if (!blob || typeof projectId !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(projectId)
        || blob.project_id !== projectId || !validSha256(blob.sha256) || blob.version !== 1
        || !Number.isSafeInteger(blob.size_bytes) || blob.size_bytes < 0
        || typeof blob.media_type !== 'string' || !blob.media_type) {
      throw new TypeError('Invalid blob reference for this project.');
    }
    return Object.freeze({ kind: 'blob_ref', project_id: projectId, sha256: blob.sha256,
      size_bytes: blob.size_bytes, media_type: blob.media_type, version: 1, created_at: blob.created_at });
  }

  function createArtifactRef(entry, projectId, viewer, signal) {
    const descriptor = Object.hasOwn(scientificSurfaces, viewer) && scientificSurfaces[viewer];
    const blob = createBlobRef(entry?.blob, projectId);
    if (!descriptor || typeof entry.dataset_id !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(entry.dataset_id)
        || !Number.isSafeInteger(entry.version) || entry.version < 1) throw new TypeError('Invalid dataset edition.');
    let recording = null;
    if (viewer === 'biomedical_signal') {
      const names = signal?.channels;
      if (!['ECG', 'EEG', 'EMG', 'EDA'].includes(signal?.modality) || signal.encoding !== 'float32le-interleaved'
          || !Number.isFinite(signal.samplingHz) || signal.samplingHz <= 0 || !Array.isArray(names)
          || !names.length || names.length > 64 || new Set(names).size !== names.length
          || !names.every(n => typeof n === 'string' && n.trim() && n.length <= 128)
          || !blob.size_bytes || blob.size_bytes % (4 * names.length)
          || !Number.isFinite(blob.size_bytes / (4 * names.length * signal.samplingHz))) {
        throw new TypeError('Invalid interleaved Float32 recording metadata.');
      }
      recording = Object.freeze({ modality: signal.modality, encoding: signal.encoding,
        samplingHz: signal.samplingHz, channels: Object.freeze([...names]),
        ...(typeof signal.unit === 'string' && signal.unit ? {unit:signal.unit} : {}),
        ...(typeof signal.fileName === 'string' && signal.fileName ? {fileName:signal.fileName} : {}),
        ...(signal.pyramid === true ? { pyramid: true } : {}) });
    }
    return Object.freeze({ kind: 'artifact_ref', artifactId: entry.dataset_id, name: entry.dataset_id,
      projectId, version: entry.version, sha256: blob.sha256, bytes: blob.size_bytes, mediaType: blob.media_type,
      resultKind: descriptor.surfaceKind, viewer, signal: recording, blobRef: blob,
      dataVersionKey: ['blob', projectId, entry.dataset_id, entry.version, blob.sha256].join(':') });
  }

  function scientificView(ref, view, projectId) {
    if (!scientificViews.includes(view) || ref?.kind !== 'artifact_ref' || ref.projectId !== projectId
        || ref.blobRef.project_id !== projectId || ref.sha256 !== ref.blobRef.sha256) {
      throw new TypeError('Artifact reference outside the active project or view.');
    }
    return Object.freeze({ view, artifactRef: ref, blobRef: ref.blobRef });
  }

  function openScientificSource(ref, options) {
    const check = () => scientificView(ref, options.view, options.getProjectId());
    check();
    const invoke = options.invoke || window.__TAURI__?.core.invoke;
    return async (offset, length) => {
      check();
      if (!Number.isSafeInteger(offset) || offset < 0 || !Number.isSafeInteger(length)
          || length < 1 || length > rangeBytes || offset > ref.bytes - length) throw new RangeError('Invalid blob range.');
      const result = await invoke('native_blob_read_range', { projectId: ref.projectId, sha256: ref.sha256, offset, length });
      check();
      const bytes = ArrayBuffer.isView(result) ? new Uint8Array(result.buffer, result.byteOffset, result.byteLength)
        : result instanceof ArrayBuffer ? new Uint8Array(result) : null;
      if (bytes?.length !== length) throw new TypeError('Incomplete binary blob range.');
      return bytes;
    };
  }

  window.AthenaSurfaceContract = Object.freeze({
    scientificSurfaces, scientificViews, rangeBytes, createBlobRef, createArtifactRef, scientificView, openScientificSource,
    INLINE_PUBLICATION_MAX_BYTES,
    INLINE_PUBLICATION_MEDIA_TYPES,
    ENGINEERING_SURFACE_KINDS,
    LARGE_DATASET_MEDIA_TYPES,
    LARGE_DATASET_FORMATS,
    VERIFICATION_STATES,
    resolveVerificationState,
    createPublicationRef,
    createPublicationRefFromReceipt,
    createToolResultRef,
    createExternalAppInstance,
    createLargeDatasetRef,
    classifyAction,
    shortVersionLabel,
    formatSelectionPrompt,
    buildStructuredSelectionContext,
    createSurfaceStore
  });
})();
