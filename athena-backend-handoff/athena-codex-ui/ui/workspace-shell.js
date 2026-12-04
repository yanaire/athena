/* Project workspace. Host adapters own resource content. The layout contains only references. */
(() => {
  'use strict';

  const activities = {
    Conversations: ['conversation'], Missions: ['mission'],
    Datasets: ['dataset', 'large_csv', 'biomedical_signal', 'nifti'],
    Literature: ['literature', 'pdf'], Manuscripts: ['manuscript'],
    Engineering: ['engineering_artifact', 'experiment_result'], Flow: ['research_flow'], Plugins: ['plugin_surface']
  };
  const kinds = Object.freeze(Object.values(activities).flat());
  const selectionKinds = Object.freeze(['csv_range', 'signal_interval', 'signal_channels', 'nifti_slice',
    'literature_passage', 'research_graph_node', 'experiment_result', 'engineering_artifact', 'manuscript_section']);
  const nativeViewers = {
    large_csv: 'AthenaCsvViewer', biomedical_signal: 'AthenaSignalViewer', nifti: 'AthenaNiftiViewer'
  };
  const panels = { explorer: 'project-explorer', inspector: 'inspector', execution: 'execution-panel' };
  const groupIds = ['primary', 'secondary'];
  const modes = ['single', 'horizontal', 'vertical'];
  const prefix = 'athena:workspace-shell:';
  const text = value => typeof value === 'string' && value.trim().length > 0;
  const uint = value => Number.isSafeInteger(value) && value >= 0;
  const digest = value => typeof value === 'string' && value.length === 64 && /^[a-f0-9]+$/.test(value);
  const optional = (value, validate) => value == null || validate(value);
  const copy = value => JSON.parse(JSON.stringify(value));
  const record = value => value != null && typeof value === 'object' && !Array.isArray(value);
  const fields = (obj, keys) => record(obj) && Object.keys(obj).every(key => keys.includes(key));
  function requireThat(condition, message) {
    if (!condition) throw new TypeError(message);
  }

  function validateSelection(selection, projectId) {
    const s = selection;
    requireThat(text(projectId) && s?.projectId === projectId && s.provenance?.projectId === projectId,
      'Selection and provenance must belong to the active project.');
    requireThat(fields(s, ['projectId', 'artifactId', 'artifactVersion', 'sha256', 'sourceKind', 'range', 'channels',
      'slice', 'passage', 'graphNodeId', 'manuscriptSection', 'provenance']) &&
      text(s.artifactId) && uint(s.artifactVersion) && s.artifactVersion > 0 && digest(s.sha256) &&
      selectionKinds.includes(s.sourceKind), 'Invalid selection identity.');
    const p = s.provenance;
    requireThat(fields(p, ['sourceKind', 'sourceId', 'projectId', 'digest', 'toolVersion', 'seed', 'recordedAt']) &&
      text(p.sourceKind) && text(p.sourceId) && optional(p.digest, digest) && optional(p.seed, uint) &&
      optional(p.toolVersion, text) && optional(p.recordedAt, text), 'Invalid selection provenance.');
    requireThat(optional(s.range, r => Array.isArray(r) && r.length === 2 &&
      Number.isFinite(r[0]) && Number.isFinite(r[1]) && r[0] <= r[1]) &&
      (s.channels === undefined || Array.isArray(s.channels) && Array.from(s.channels).every(text)) &&
      optional(s.slice, uint) && [s.passage, s.graphNodeId, s.manuscriptSection].every(v => optional(v, text)),
    'Invalid selection coordinates.');
    const required = {
      csv_range: 'range', signal_interval: 'range', signal_channels: 'channels', nifti_slice: 'slice',
      literature_passage: 'passage', research_graph_node: 'graphNodeId', manuscript_section: 'manuscriptSection'
    }[s.sourceKind];
    requireThat(!required || (s[required] != null && (required !== 'channels' || s.channels.length)),
      'Missing coordinates for ' + s.sourceKind + '.');
    return copy(s);
  }

  function validateSurface(ref, projectId) {
    requireThat(fields(ref, ['surfaceId', 'placement', 'kind', 'pluginId', 'artifact']) && text(ref.surfaceId) &&
      ['inline', 'workspace', 'inspector'].includes(ref.placement) &&
      ['json', 'data_table', 'chart', 'scientific_signal', 'medical_imaging', 'circuit', 'cad3d', 'mesh',
        'scientific_field', 'training_dashboard'].includes(ref.kind) && optional(ref.pluginId, text), 'Invalid SurfaceRef.');
    const a = ref.artifact;
    if (a != null) requireThat(fields(a, ['projectId', 'artifactId', 'version', 'sha256', 'mediaType', 'sizeBytes',
      'verificationLevel']) && a.projectId === projectId && text(a.artifactId) && uint(a.version) && a.version > 0 &&
      digest(a.sha256) && text(a.mediaType) && uint(a.sizeBytes) && ['published', 'integrity_verified',
        'independently_verified', 'rejected'].includes(a.verificationLevel), 'Invalid or foreign surface artifact.');
  }

  function identity(resource) {
    return JSON.stringify([resource.projectId, resource.kind, resource.resourceRef]);
  }

  function resourceRecord(input, projectId) {
    requireThat(input?.projectId === projectId && kinds.includes(input.kind) && text(input.title),
      'Expected a named resource in the active project.');
    let resourceRef = input.resourceRef;
    if (Object.hasOwn(nativeViewers, input.kind)) {
      const pin = input.artifactRef;
      const viewer = input.kind === 'nifti' ? 'nifti_2d' : input.kind;
      requireThat(pin?.viewer === viewer && pin.projectId === projectId, 'Invalid scientific viewer or project.');
      const C = window.AthenaSurfaceContract;
      const checked = C.createArtifactRef({ dataset_id: pin.artifactId, version: pin.version, blob: pin.blobRef },
        projectId, viewer, pin.signal);
      requireThat(checked.sha256 === pin.sha256 && checked.dataVersionKey === pin.dataVersionKey,
        'Invalid scientific edition.');
      resourceRef = checked.dataVersionKey;
      requireThat(input.resourceRef == null || input.resourceRef === resourceRef, 'Scientific resourceRef must pin the edition.');
      input = { ...input, artifactRef: checked };
    }
    if (input.surfaceRef != null) validateSurface(input.surfaceRef, projectId);
    requireThat(text(resourceRef), 'Expected a project-relative resourceRef.');
    return { ...input, resourceRef };
  }

  function freshLayout(projectId) {
    const group = () => ({ tabIds: [], activeTabId: null });
    const panel = (slot, sizeRatio) => ({ panelId: panels[slot], slot, collapsed: slot !== 'explorer', sizeRatio, dockGroup: null });
    return {
      workspace: { projectId, workspaceId: 'main', schemaVersion: 1 }, activity: 'Datasets', tabs: [],
      split: 'single', activeGroup: 'primary', groups: { primary: group(), secondary: group() }, dockedChatId: null,
      panels: { explorer: panel('explorer', 0.2), inspector: panel('inspector', 0.24), execution: panel('execution', 0.25) }
    };
  }

  function validLayout(l, projectId) {
    if (!fields(l, ['workspace', 'activity', 'tabs', 'split', 'activeGroup', 'groups', 'dockedChatId', 'panels']) ||
        !fields(l.workspace, ['schemaVersion', 'workspaceId', 'projectId']) || l.workspace.schemaVersion !== 1 ||
        l.workspace.workspaceId !== 'main' || l.workspace.projectId !== projectId || !Object.hasOwn(activities, l.activity) ||
        !modes.includes(l.split) || !groupIds.includes(l.activeGroup) || !Array.isArray(l.tabs) ||
        !fields(l.groups, groupIds) || !fields(l.panels, Object.keys(panels))) return false;
    const ids = new Set(), resources = new Set();
    for (const t of l.tabs) {
      if (!fields(t, ['tabId', 'projectId', 'kind', 'title', 'resourceRef', 'pinned', 'dirty', 'closable']) ||
          t.projectId !== projectId || !kinds.includes(t.kind) || ![t.tabId, t.title, t.resourceRef].every(text) ||
          ![t.pinned, t.dirty, t.closable].every(v => typeof v === 'boolean') ||
          ids.has(t.tabId) || resources.has(identity(t))) return false;
      ids.add(t.tabId);
      resources.add(identity(t));
    }
    for (const id of groupIds) {
      const g = l.groups[id];
      if (!fields(g, ['tabIds', 'activeTabId']) || !Array.isArray(g.tabIds) ||
          (g.tabIds.length ? !g.tabIds.includes(g.activeTabId) : g.activeTabId !== null) ||
          !g.tabIds.every(tabId => ids.delete(tabId))) return false;
    }
    if (l.split === 'single' && (l.activeGroup !== 'primary' || l.groups.secondary.tabIds.length)) return false;
    if (l.dockedChatId !== null && (!ids.delete(l.dockedChatId) ||
        !l.tabs.some(t => t.tabId === l.dockedChatId && t.kind === 'conversation'))) return false;
    return !ids.size && Object.entries(panels).every(([slot, panelId]) => {
      const p = l.panels[slot];
      return fields(p, ['panelId', 'slot', 'collapsed', 'sizeRatio', 'dockGroup']) && p.slot === slot && p.panelId === panelId &&
        typeof p.collapsed === 'boolean' && Number.isFinite(p.sizeRatio) && p.sizeRatio >= 0.1 && p.sizeRatio <= 0.9 &&
        p.dockGroup === (slot === 'inspector' && l.dockedChatId !== null ? 'chat' : null);
    });
  }

  function element(tag, component, label) {
    const node = document.createElement(tag);
    node.dataset.athenaComponent = component;
    if (label != null) node.textContent = label;
    return node;
  }

  function button(action, label, onclick) {
    const node = element('button', 'action', label);
    node.type = 'button';
    node.dataset.athenaAction = action;
    node.onclick = onclick;
    return node;
  }

  function mount(host, options = {}) {
    requireThat(host?.replaceChildren && text(options.projectId), 'Expected a host and a projectId.');
    let storage;
    try { storage = options.storage === undefined ? window.localStorage : options.storage; } catch { /* Optional. */ }
    const root = element('section', 'workspace-shell');
    const regions = {};
    function region(slot, tag, label) {
      const node = element(tag, slot);
      node.dataset.athenaSlot = slot;
      node.setAttribute('aria-label', label);
      root.append(node);
      regions[slot] = node;
      return node;
    }
    const activityBar = region('activity-bar', 'nav', 'Explorer context');
    const explorer = region('project-explorer', 'aside', 'Project explorer');
    const center = region('workspace-center', 'section', 'Workspace');
    const inspector = region('inspector', 'aside', 'Inspector');
    const execution = region('execution-panel', 'section', 'Execution');
    const status = region('status-bar', 'footer', 'Workspace status');
    const tree = element('div', 'project-tree');
    explorer.append(tree);
    const toolbar = element('div', 'workspace-toolbar');
    const panes = element('div', 'split-panes');
    center.append(toolbar, panes);
    const details = element('div', 'inspector-context');
    const dock = element('div', 'chat-dock');
    const dockControls = element('div', 'dock-controls');
    inspector.append(element('header','inspector-heading','Inspector'), details, dockControls, dock);
    const jobs = element('ul', 'job-list');
    execution.append(element('h2', 'panel-heading', 'Execution'), jobs);
    const summary = element('output', 'workspace-summary');
    const toggles = element('div', 'panel-toggles');
    status.append(summary, toggles);

    let layout, catalog, drag, destroyed = false;
    const menuLife = new AbortController();
    const views = new Map(), groups = {}, resizeHandles = {};
    const project = () => layout.workspace.projectId;
    const projectName = () => project() === options.projectId ? options.projectName || 'Project' : 'Project';
    const currentId = () => layout.groups[layout.activeGroup].activeTabId;
    const tab = id => layout.tabs.find(t => t.tabId === id);
    const groupOf = id => groupIds.find(group => layout.groups[group].tabIds.includes(id));
    const ensureLive = () => requireThat(!destroyed, 'Workspace closed.');
    function persist() {
      try { storage?.setItem(prefix + project(), JSON.stringify(layout)); } catch { /* Optional. */ }
    }
    function restore(id) {
      try {
        const saved = JSON.parse(storage?.getItem(prefix + id) || 'null');
        if (validLayout(saved, id)) {
          if (!saved.groups.primary.tabIds.length || !saved.groups.secondary.tabIds.length) {
            const populated = saved.groups.primary.tabIds.length ? 'primary' : 'secondary';
            if (populated === 'secondary') [saved.groups.primary,saved.groups.secondary] = [saved.groups.secondary,saved.groups.primary];
            saved.activeGroup = 'primary';
            saved.split = 'single';
          }
          return saved;
        }
      } catch { /* Use the project defaults for unavailable storage or invalid data. */ }
      return freshLayout(id);
    }
    function catalogFor(id, entries) {
      const map = new Map();
      for (const entry of entries || []) {
        if (entry?.projectId !== id) continue;
        const resource = resourceRecord(entry, id);
        map.set(identity(resource), resource);
      }
      return map;
    }
    function dispose(handle) {
      try {
        if (typeof handle?.dispose === 'function') handle.dispose();
        else handle?.destroy?.();
      } catch { /* Continue retiring the other project views. */ }
    }
    function retire(view) {
      views.delete(view.id);
      view.node.remove();
      view.controller.abort();
      view.unsubscribe?.();
      view.observer?.disconnect();
      dispose(view.handle);
    }

    function setSelection(selection, id = currentId()) {
      ensureLive();
      const checked = validateSelection(selection, project());
      const view = views.get(id);
      requireThat(view, 'Select an open tab.');
      const pin = view.resource?.artifactRef || view.resource?.surfaceRef?.artifact;
      requireThat(!pin || (pin.artifactId === checked.artifactId && pin.version === checked.artifactVersion &&
        pin.sha256 === checked.sha256), 'Selection does not match the mounted edition.');
      view.selection = checked;
      view.notice = '';
      renderContext();
      return copy(checked);
    }

    function send(callback, selection) {
      ensureLive();
      const checked = validateSelection(selection, project());
      requireThat(typeof callback === 'function', 'Handoff destination unavailable.');
      return callback(checked);
    }

    function mountScientific(view, context) {
      const { resource, signal } = context, ref = resource.artifactRef;
      const store = window.AthenaSurfaceContract.createSurfaceStore();
      const live = () => !signal.aborted;
      function select(raw) {
        let sourceKind, coordinates, sourceId = ref.dataVersionKey, provenanceDigest = ref.sha256;
        if (resource.kind === 'large_csv') {
          const rows = [...(raw.selectedRows || [])].sort((a, b) => a - b);
          requireThat(rows.length && rows.every((n, i) => uint(n) && n === rows[0] + i),
            'Select a contiguous range of CSV rows.');
          sourceKind = 'csv_range';
          coordinates = { range: [rows[0], rows.at(-1)], channels: raw.selectedColumns || [] };
        } else if (resource.kind === 'biomedical_signal') {
          const channels = raw.selectedChannels?.length ? raw.selectedChannels : ref.signal.channels;
          sourceKind = raw.timeRange ? 'signal_interval' : 'signal_channels';
          coordinates = { channels, ...(raw.timeRange ? { range: raw.timeRange } : {}) };
        } else {
          requireThat(uint(raw.index) && !raw.mode, 'Choose a single indexed slice for handoff.');
          sourceKind = 'nifti_slice';
          coordinates = { slice: raw.index };
          sourceId += ':' + raw.axis;
          provenanceDigest = raw.manifestSha256;
        }
        return context.setSelection({ projectId: ref.projectId, artifactId: ref.artifactId, artifactVersion: ref.version,
          sha256: ref.sha256, sourceKind, ...coordinates,
          provenance: { projectId: ref.projectId, sourceKind: resource.kind, sourceId, digest: provenanceDigest } });
      }
      function capture(raw) {
        if (!live()) return;
        try { return select(raw); }
        catch (err) {
          view.selection = null;
          view.notice = err.message;
          renderContext();
        }
      }
      view.unsubscribe = store.subscribe(change => {
        if (change.kind === 'selection') capture(change.selection || {});
      });
      let destination;
      function forward(pin, raw) {
        if (!live() || pin !== ref) return;
        const selection = capture(raw);
        if (selection) return send(destination || options.onSendToAgent, selection);
      }
      const invoke = options.invoke || window.__TAURI__?.core?.invoke;
      const handle = window[nativeViewers[resource.kind]].mount(view.node, {
        artifactRef: ref, view: 'expanded_workspace', store, getProjectId: () => live() ? ref.projectId : null,
        usePyramid: options.usePyramid,
        invoke: async (command, args) => {
          requireThat(live() && args.projectId === ref.projectId, 'Scientific read outside the active project.');
          requireThat(typeof invoke === 'function', 'Native reader unavailable.');
          const result = options.invoke ? await invoke(command, args, { signal }) : await invoke(command, args);
          requireThat(live(), 'Scientific read cancelled.');
          return result;
        },
        onAskBot: forward, onRerun: forward
      });
      if (resource.kind === 'nifti') {
        // The viewer exposes its verified plane only through its action callback.
        // Route that same action to either destination, including a tool-only host.
        const action = view.node.querySelector('button');
        view.hasSlice = () => !action.disabled;
        view.sendSlice = callback => {
          destination = callback;
          try { action.click(); } finally { destination = null; }
        };
        view.observer = new MutationObserver(() => {
          if (!live()) return;
          if (action.disabled) { view.selection = null; view.notice = ''; }
          renderContext();
        });
        view.observer.observe(action, { attributes: true, attributeFilter: ['disabled'] });
      }
      return handle;
    }

    function startView(t, parent, hidden) {
      const node = element('div', 'surface-host');
      node.dataset.athenaTabId = t.tabId;
      node.dataset.athenaKind = t.kind;
      node.setAttribute('role', 'tabpanel');
      node.setAttribute('aria-label', t.title);
      node.hidden = hidden;
      parent.append(node);
      const controller = new AbortController(), { signal } = controller;
      const view = { id: t.tabId, node, controller, resource: catalog.get(identity(t)), selection: null };
      views.set(t.tabId, view);
      const scopedSelection = selection => {
        requireThat(!signal.aborted, 'Surface closed.');
        return setSelection(selection, t.tabId);
      };
      async function load() {
        node.dataset.athenaState = 'loading';
        if (!view.resource && options.resolveResource) {
          const entry = await options.resolveResource(copy(t), { signal });
          if (signal.aborted) return;
          if (entry) {
            const resolved = resourceRecord(entry, t.projectId);
            requireThat(identity(resolved) === identity(t), 'Resolved a different resource.');
            view.resource = resolved;
          }
        }
        requireThat(view.resource, 'Resource unavailable in this project.');
        const context = {
          projectId: t.projectId, tab: copy(t), resource: view.resource, signal,
          getPlacement: () => layout.dockedChatId === t.tabId ? 'inspector' : 'workspace',
          setSelection: scopedSelection,
          sendToAgent: s => send(options.onSendToAgent, scopedSelection(s)),
          sendToTool: s => send(options.onSendToTool, scopedSelection(s))
        };
        let handle;
        if (Object.hasOwn(nativeViewers, t.kind)) handle = mountScientific(view, context);
        else {
          const registry = options.surfaceRegistry;
          const renderer = registry instanceof Map || typeof registry?.get === 'function'
            ? registry.get(t.kind) : registry?.[t.kind];
          if (typeof renderer === 'function') handle = renderer(node, context);
          else {
            const sdk = window.AthenaSurfaceSdk;
            requireThat(typeof sdk?.mount === 'function', 'No viewer registered for ' + t.title + '.');
            const { surfaceRef, artifactRef, plugin, data } = view.resource;
            requireThat(surfaceRef?.placement === 'workspace', 'Expected a workspace surface reference.');
            requireThat(!surfaceRef.pluginId || surfaceRef.pluginId === plugin?.manifest.plugin_id,
              'Workspace surface belongs to a different plugin.');
            handle = sdk.mount(node, {
              placement: 'workspace', surfaceId: surfaceRef.surfaceId, artifactRef: artifactRef ?? surfaceRef.artifact,
              plugin, data, getGrants: options.getGrants, readArtifact: options.readArtifact, invoke: options.invoke,
              getProjectId: () => signal.aborted ? null : project(),
              onSelection: s => scopedSelection({ ...s, sourceKind: selectionKinds.includes(s.sourceKind) ? s.sourceKind : 'experiment_result' })
            });
          }
        }
        if (handle?.then) handle = await handle;
        if (signal.aborted) { dispose(handle); return; }
        view.handle = handle;
        await handle?.ready;
        if (!signal.aborted) node.dataset.athenaState = 'ready';
      }
      view.ready = load().catch(err => {
        if (signal.aborted) return;
        node.dataset.athenaState = 'unavailable';
        node.textContent = err?.message || 'Unable to open resource.';
      });
      return view;
    }

    function activate(id) {
      ensureLive();
      const group = groupOf(id);
      requireThat(group, 'Tab is outside the workspace panes.');
      layout.groups[group].activeTabId = id;
      layout.activeGroup = group;
      commit();
    }
    function removeFromGroup(id) {
      const group = layout.groups[groupOf(id)];
      if (!group) return;
      const index = group.tabIds.indexOf(id);
      group.tabIds.splice(index, 1);
      if (group.activeTabId === id) group.activeTabId = group.tabIds[index] || group.tabIds.at(-1) || null;
    }
    function place(id, group) {
      removeFromGroup(id);
      if (layout.dockedChatId === id) {
        layout.dockedChatId = null;
        layout.panels.inspector.dockGroup = null;
      }
      const g = layout.groups[group];
      g.tabIds.push(id);
      g.activeTabId = id;
      layout.activeGroup = group;
    }
    function moveTab(id, group) {
      ensureLive();
      requireThat(tab(id) && groupIds.includes(group), 'Invalid tab destination.');
      const origin = groupOf(id);
      if (group === 'secondary' && layout.split === 'single') layout.split = 'horizontal';
      place(id, group);
      if (origin === 'secondary' && group === 'primary' && !layout.groups.secondary.tabIds.length) return setSplit('single');
      commit();
    }
    function openTab(entry, { group } = {}) {
      ensureLive();
      const resource = resourceRecord(entry, project()), key = identity(resource);
      requireThat(group === undefined || groupIds.includes(group), 'Invalid tab group.');
      let t = layout.tabs.find(item => identity(item) === key);
      if (!t) {
        const tabId = resource.tabId ?? key;
        requireThat(text(tabId) && !tab(tabId), 'Duplicate or invalid tabId.');
        t = { tabId, projectId: project(), kind: resource.kind, title: resource.title, resourceRef: resource.resourceRef,
          pinned: resource.pinned === true, closable: resource.closable !== false, dirty: resource.dirty === true };
        layout.tabs.push(t);
      } else if (views.get(t.tabId)?.node.dataset.athenaState === 'unavailable') retire(views.get(t.tabId));
      catalog.set(key, resource);
      if (layout.dockedChatId === t.tabId && group === undefined) {
        layout.panels.inspector.collapsed = false;
        commit();
      } else if (!group && groupOf(t.tabId)) activate(t.tabId);
      else moveTab(t.tabId, group || layout.activeGroup);
      return t.tabId;
    }
    function pinTab(id, pinned = true) {
      ensureLive();
      requireThat(tab(id) && typeof pinned === 'boolean', 'Invalid tab pin.');
      tab(id).pinned = pinned;
      commit();
    }
    function closeTab(id) {
      ensureLive();
      const t = tab(id);
      if (!t || !t.closable || t.pinned) return false;
      removeFromGroup(id);
      if (layout.dockedChatId === id) {
        layout.dockedChatId = null;
        layout.panels.inspector.dockGroup = null;
      }
      layout.tabs.splice(layout.tabs.indexOf(t), 1);
      const view = views.get(id);
      if (view) retire(view);
      if (layout.split !== 'single' && (!layout.groups.primary.tabIds.length || !layout.groups.secondary.tabIds.length)) { setSplit('single'); return true; }
      const other = layout.activeGroup === 'primary' ? 'secondary' : 'primary';
      if (!currentId() && layout.groups[other].activeTabId) layout.activeGroup = other;
      commit();
      return true;
    }
    function setSplit(mode) {
      ensureLive();
      requireThat(modes.includes(mode), 'Invalid split mode.');
      const active = currentId();
      if (mode === 'single') {
        for (const id of [...layout.groups.secondary.tabIds]) place(id, 'primary');
        layout.activeGroup = 'primary';
        if (active) layout.groups.primary.activeTabId = active;
      } else if (layout.split === 'single' && layout.groups.primary.tabIds.length > 1) place(active, 'secondary');
      layout.split = mode;
      commit();
    }
    function dockChat(id) {
      ensureLive();
      requireThat(tab(id)?.kind === 'conversation', 'Only conversation tabs can dock in the Inspector.');
      if (layout.dockedChatId && layout.dockedChatId !== id) place(layout.dockedChatId, 'primary');
      const origin = groupOf(id);
      removeFromGroup(id);
      layout.dockedChatId = id;
      layout.panels.inspector.dockGroup = 'chat';
      layout.panels.inspector.collapsed = false;
      overlay.inspector = true;
      if (layout.split !== 'single' && origin && !layout.groups[origin].tabIds.length) return setSplit('single');
      if (!currentId() && layout.groups.primary.activeTabId) layout.activeGroup = 'primary';
      commit();
    }

    const compact = {
      inspector:window.matchMedia?.('(max-width:1150px)'),
      explorer:window.matchMedia?.('(max-width:760px)')
    };
    const overlay = {inspector:false, explorer:false};
    function panelClosed(slot) {
      return compact[slot]?.matches ? !overlay[slot] : layout.panels[slot].collapsed;
    }
    for (const media of Object.values(compact)) media?.addEventListener('change', () => {
      overlay.inspector = overlay.explorer = false;
      renderPanels();
    }, {signal:menuLife.signal});
    function setPanel(slot, patch) {
      ensureLive();
      requireThat(Object.hasOwn(panels, slot) && fields(patch, ['sizeRatio', 'collapsed']) &&
        (patch.collapsed === undefined || typeof patch.collapsed === 'boolean') &&
        (patch.sizeRatio === undefined || Number.isFinite(patch.sizeRatio)), 'Invalid panel settings.');
      const p = layout.panels[slot];
      if (patch.collapsed !== undefined) {
        if (compact[slot]?.matches) overlay[slot] = !patch.collapsed;
        else p.collapsed = patch.collapsed;
      }
      if (patch.sizeRatio !== undefined) p.sizeRatio = Math.min(0.9, Math.max(0.1, patch.sizeRatio));
      renderPanels();
      persist();
    }
    function setActivity(activity) {
      ensureLive();
      requireThat(Object.hasOwn(activities, activity), 'Unknown explorer context.');
      layout.activity = activity;
      layout.panels.explorer.collapsed = false;
      overlay.explorer = true;
      commit();
    }
    function setResources(id, entries) {
      ensureLive();
      requireThat(id === project() && Array.isArray(entries), 'Resources outside the active project.');
      catalog = catalogFor(id, entries);
      for (const view of [...views.values()]) {
        const key = identity(tab(view.id));
        if (!catalog.has(key) || !view.resource || view.node.dataset.athenaState === 'unavailable') retire(view);
      }
      render();
    }
    function setJobs(id, entries) {
      ensureLive();
      requireThat(id === project() && Array.isArray(entries) && entries.every(j => j?.projectId === id &&
        text(j.jobId) && text(j.state)), 'Job status must identify a job in the active project.');
      jobs.replaceChildren(...entries.map(job => {
        const row = element('li', 'job-status', (job.title || 'Engineering run') + ' · ' + job.state);
        row.dataset.athenaJobId = job.jobId;
        return row;
      }));
    }

    for (const name of Object.keys(activities)) {
      const control = button('activity', name, () => setActivity(name));
      control.dataset.athenaActivity = name;
      activityBar.append(control);
    }
    // One native popover serves the toolbar and every tab's keyboard/context menu.
    const menu = element('div', 'editor-menu');
    menu.setAttribute('popover', 'manual');
    document.addEventListener('pointerdown', event => {
      if (!menu.contains(event.target) && menu.matches(':popover-open')) menu.hidePopover();
    }, {capture:true, signal:menuLife.signal});
    menu.setAttribute('aria-label', 'Editor actions');
    root.append(menu);
    function glyph(node, icon, label) {
      const mark = document.createElement('i');
      mark.dataset.lucide = icon;
      mark.setAttribute('aria-hidden', 'true');
      node.replaceChildren(mark);
      node.setAttribute('aria-label', label);
      node.title = label;
      window.lucide?.createIcons({root: node, attrs: {'aria-hidden':'true'}});
      return node;
    }
    function showMenu(trigger, actions) {
      if (menu.matches(':popover-open')) menu.hidePopover();
      menu.replaceChildren(...actions);
      menu.showPopover();
      const rect = trigger.getBoundingClientRect();
      menu.style.left = Math.max(4, Math.min(rect.left, window.innerWidth - menu.offsetWidth - 4)) + 'px';
      menu.style.top = Math.max(4, Math.min(rect.bottom + 3, window.innerHeight - menu.offsetHeight - 4)) + 'px';
      menu.querySelector('button:not(:disabled)')?.focus();
      menu.onkeydown = event => {
        const items = [...menu.querySelectorAll('button:not(:disabled)')];
        if (event.key === 'Escape') { menu.hidePopover(); trigger.focus(); }
        if (['ArrowDown','ArrowUp'].includes(event.key)) {
          event.preventDefault();
          items[(items.indexOf(document.activeElement) + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length]?.focus();
        }
      };
      menu.onclick = event => { if (event.target.closest('button')) { menu.hidePopover(); (trigger.isConnected ? trigger : toolbar.querySelector('button'))?.focus(); } };
    }
    const splitButton = glyph(button('split-menu', '', () => {
      showMenu(splitButton, modes.map(mode => {
        const label = { single: 'Single pane', horizontal: 'Split side by side', vertical: 'Split top and bottom' }[mode];
        const control = button('split', label, () => setSplit(mode));
        control.dataset.athenaSplit = mode;
        control.setAttribute('aria-pressed', String(layout.split === mode));
        control.disabled = mode !== 'single' && layout.tabs.filter(t => t.tabId !== layout.dockedChatId).length < 2;
        if (control.disabled) control.title = 'Open a second resource to split the editor.';
        return control;
      }));
    }), 'columns-2', 'Split view');
    const more = glyph(button('tab-menu', '', () => showTabMenu(currentId(), more)), 'ellipsis', 'Tab actions');
    for (const trigger of [splitButton,more]) trigger.setAttribute('aria-haspopup','true');
    toolbar.append(splitButton, more);

    for (const group of groupIds) {
      const pane = element('section', 'split-pane'), tabs = element('div', 'tab-list'), body = element('div', 'pane-body');
      pane.dataset.athenaGroup = group;
      pane.setAttribute('aria-label', group + ' pane');
      tabs.setAttribute('role', 'tablist');
      tabs.setAttribute('aria-label', group + ' tabs');
      tabs.onkeydown = e => {
        if (e.target.getAttribute('role') !== 'tab') return;
        const ids = layout.groups[group].tabIds, index = ids.indexOf(e.target.dataset.athenaTabId);
        const next = { Home: 0, End: ids.length - 1, ArrowLeft: (index - 1 + ids.length) % ids.length,
          ArrowRight: (index + 1) % ids.length }[e.key];
        if (next === undefined) return;
        e.preventDefault();
        activate(ids[next]);
        tabs.querySelector('[aria-selected="true"]')?.focus();
      };
      function focusPane() {
        if (!destroyed && layout.activeGroup !== group && !pane.hidden) {
          layout.activeGroup = group;
          renderContext();
          persist();
        }
      }
      body.addEventListener('focusin', focusPane);
      body.addEventListener('pointerdown', focusPane);
      const empty = element('section', 'empty-pane');
      empty.append(element('h2', 'pane-heading', 'Project workspace'),
        element('p', 'pane-hint', 'Open a dataset, notebook or result from the project explorer.'));
      if (options.onImportData) empty.append(button('import-data', 'Import scientific data', options.onImportData));
      body.append(empty);
      pane.append(tabs, body);
      panes.append(pane);
      groups[group] = { pane, tabs, body, empty };
    }

    const divider = element('div','editor-divider');
    divider.tabIndex = 0;
    divider.setAttribute('role','separator');
    divider.setAttribute('aria-label','Resize split editors');
    divider.setAttribute('aria-valuemin','20');
    divider.setAttribute('aria-valuemax','80');
    panes.insertBefore(divider, groups.secondary.pane);
    function splitRatio(value) {
      const ratio = Math.round(Math.max(20, Math.min(80, value)));
      panes.style.setProperty('--editor-first', ratio + 'fr');
      panes.style.setProperty('--editor-second', (100 - ratio) + 'fr');
      divider.setAttribute('aria-valuenow', String(ratio));
    }
    splitRatio(50);
    divider.onkeydown = event => {
      const vertical = layout.split === 'vertical';
      const delta = vertical ? {ArrowUp:-5, ArrowDown:5} : {ArrowLeft:-5, ArrowRight:5};
      if (event.key === 'Escape') splitRatio(50);
      else if (delta[event.key]) splitRatio(Number(divider.getAttribute('aria-valuenow')) + delta[event.key]);
      else return;
      event.preventDefault();
    };
    divider.onpointerdown = event => {
      if (event.button !== 0) return;
      event.preventDefault();
      divider.setPointerCapture(event.pointerId);
    };
    divider.onpointermove = event => {
      if (!divider.hasPointerCapture(event.pointerId)) return;
      const rect = panes.getBoundingClientRect();
      const value = layout.split === 'vertical' ? (event.clientY - rect.top)/rect.height : (event.clientX - rect.left)/rect.width;
      splitRatio(100 * value);
    };
    divider.ondblclick = () => splitRatio(50);

    function renderPanels() {
      const fraction = slot => panelClosed(slot) ? 0 : layout.panels[slot].sizeRatio;
      const left = fraction('explorer'), right = fraction('inspector'), bottom = fraction('execution');
      root.style.setProperty('--explorer-width', left ? 'clamp(180px, ' + Math.round(left * 1200) + 'px, 440px)' : '0px');
      root.style.setProperty('--inspector-width', right ? 'clamp(260px, ' + Math.round(right * 1333) + 'px, 460px)' : '0px');
      const scale = Math.min(1, 0.9 / (left + right));
      for (const [name, value] of Object.entries({ explorer: left * scale, inspector: right * scale,
        center: 1 - (left + right) * scale, execution: bottom, main: 1 - bottom })) {
        root.style.setProperty('--athena-' + name + '-track', value + 'fr');
      }
      for (const [slot, panelId] of Object.entries(panels)) {
        const p = layout.panels[slot], node = regions[panelId];
        node.hidden = panelClosed(slot);
        node.dataset.athenaCollapsed = String(node.hidden);
        node.dataset.athenaSizeRatio = String(p.sizeRatio);
        resizeHandles[slot].setAttribute('aria-valuenow', String(Math.round(p.sizeRatio * 100)));
        toggles.querySelector('[data-athena-panel="' + slot + '"]').setAttribute('aria-expanded', String(!node.hidden));
      }
    }

    for (const [slot, regionId] of Object.entries(panels)) {
      const toggle = button('toggle-panel', slot[0].toUpperCase() + slot.slice(1), () => {
        setPanel(slot, { collapsed: !panelClosed(slot) });
      });
      toggle.dataset.athenaPanel = slot;
      glyph(toggle, {explorer:'panel-left',inspector:'panel-right',execution:'panel-bottom'}[slot], toggle.textContent);
      toggles.append(toggle);
      const handle = element('div', 'resize-handle'), vertical = slot === 'execution';
      handle.dataset.athenaPanel = slot;
      handle.tabIndex = 0;
      handle.setAttribute('role', 'separator');
      handle.setAttribute('aria-label', 'Resize ' + slot);
      handle.setAttribute('aria-orientation', vertical ? 'horizontal' : 'vertical');
      handle.setAttribute('aria-valuemin', '10');
      handle.setAttribute('aria-valuemax', '90');
      handle.onkeydown = e => {
        const delta = vertical ? { ArrowUp: 0.05, ArrowDown: -0.05 }[e.key] :
          { ArrowRight: 0.05, ArrowLeft: -0.05 }[e.key] * (slot === 'explorer' ? 1 : -1);
        if (!Number.isFinite(delta)) return;
        e.preventDefault();
        setPanel(slot, { sizeRatio: layout.panels[slot].sizeRatio + delta });
      };
      handle.onpointerdown = e => {
        if (e.button !== 0) return;
        const rect = root.getBoundingClientRect();
        const extent = vertical ? rect.height - status.getBoundingClientRect().height :
          rect.width - activityBar.getBoundingClientRect().width;
        if (extent <= 0) return;
        e.preventDefault();
        drag = { handle, pointerId: e.pointerId, extent, start: vertical ? e.clientY : e.clientX,
          ratio: layout.panels[slot].sizeRatio };
        handle.setPointerCapture(e.pointerId);
      };
      handle.onpointermove = e => {
        if (drag?.handle !== handle || drag.pointerId !== e.pointerId) return;
        const distance = (vertical ? e.clientY : e.clientX) - drag.start;
        setPanel(slot, { sizeRatio: drag.ratio + (slot === 'explorer' ? distance : -distance) / drag.extent });
      };
      handle.onlostpointercapture = handle.onpointerup = handle.onpointercancel = () => { drag = null; };
      regions[regionId].append(handle);
      resizeHandles[slot] = handle;
    }

    const activeTitle = element('h2', 'inspector-title'), selectionLabel = element('p', 'selection-summary');
    function handoff(callback) {
      const v = views.get(currentId());
      if (v?.sendSlice && v.hasSlice()) return v.sendSlice(callback);
      return send(callback, v?.selection);
    }
    const agent = button('send-to-agent', 'Send to Agent', () => handoff(options.onSendToAgent));
    const tool = button('send-to-tool', 'Send to Tool', () => handoff(options.onSendToTool));
    details.append(activeTitle, selectionLabel, agent, tool);
    function renderContext() {
      const id = currentId(), active = tab(id), v = views.get(id), s = v?.selection;
      let label = v?.notice || 'No selection';
      if (s) {
        const coords = [s.range?.join('–'), s.channels?.join(', '), s.slice, s.passage, s.graphNodeId, s.manuscriptSection]
          .filter(value => value != null && value !== '').join(' · ');
        const resourceLabel = v?.resource?.notebookRef?.notebookId === s.artifactId ? active.title : s.artifactId;
        label = [s.sourceKind.replaceAll('_', ' '), resourceLabel + ' v' + s.artifactVersion, coords].filter(Boolean).join(' · ');
      }
      activeTitle.textContent = active?.title || 'Inspector';
      selectionLabel.textContent = label;
      const breadcrumb = root.closest('#athena-codex')?.querySelector('.ac-workspace-breadcrumb');
      if (breadcrumb) breadcrumb.textContent = [projectName(),active?.title].filter(Boolean).join('  /  ');
      details.dataset.athenaKind = active?.kind || '';
      const available = v?.hasSlice ? v.hasSlice() : Boolean(s);
      agent.disabled = !available || !options.onSendToAgent;
      tool.disabled = !available || !options.onSendToTool;
      agent.title = agent.disabled ? (available ? 'No agent is connected here.' : 'Select data in a resource first.') : '';
      tool.title = tool.disabled ? (available ? 'No compatible tool is connected here.' : 'Select data in a resource first.') : '';
      root.dataset.athenaActiveGroup = layout.activeGroup;
      for (const group of groupIds) groups[group].pane.dataset.athenaActive = String(group === layout.activeGroup);
      summary.textContent = [projectName(), layout.tabs.length + (layout.tabs.length === 1 ? ' tab' : ' tabs'),
        layout.split === 'single' ? 'Single pane' : layout.split + ' split', label].join(' · ');
    }
    function renderTree() {
      explorer.dataset.athenaActivity = layout.activity;
      tree.dataset.athenaProjectId = project();
      const all = explorer.dataset.context === 'projects';
      const oldBranch = tree.querySelector('details');
      const expanded = new Map([...tree.querySelectorAll('[data-resource-folder]')].map(n => [n.dataset.resourceFolder,n.open]));
      const branch = element('details', 'explorer-branch');
      branch.open = oldBranch?.open ?? true;
      branch.append(element('summary', 'explorer-heading', all ? projectName() : layout.activity));
      const list = element('ul', 'resource-list');
      const folders = new Map();
      function folder(label) {
        if (!all) return list;
        if (folders.has(label)) return folders.get(label);
        const item = element('li','tree-folder'), group = element('details','folder'), children = element('ul','resource-list');
        group.dataset.resourceFolder = label;
        group.open = expanded.get(label) ?? ['Notebooks','Datasets'].includes(label);
        group.append(element('summary','folder-name',label),children);
        item.append(group); list.append(item); folders.set(label,children);
        return children;
      }
      for (const resource of catalog.values()) {
        if (!all && !activities[layout.activity].includes(resource.kind)) continue;
        const row = element('li', 'resource-item'), open = button('open-resource', resource.title, () => openTab(resource));
        const active = tab(currentId());
        if (active && identity(active) === identity(resource)) open.setAttribute('aria-current','page');
        open.dataset.athenaKind = resource.kind;
        open.dataset.athenaResourceRef = resource.resourceRef;
        const mark = resource.resourceRef.startsWith('notebook/') ? 'notebook-pen' :
          ({conversation:'message-square',large_csv:'table-2',dataset:'database',research_flow:'git-branch'})[resource.kind] || 'file-text';
        const text = resource.viewer ? resource.title + ' properties' : resource.title;
        glyph(open, mark, text).append(element('span','tree-label',text));
        row.append(open);
        const type = resource.notebookRef ? 'Notebooks' :
          ({conversation:'Conversations',mission:'Missions',large_csv:'Datasets',dataset:'Datasets',biomedical_signal:'Datasets',nifti:'Datasets',pdf:'Literature',literature:'Literature',experiment_result:'Experiments',research_flow:'Research flow'})[resource.kind] || 'Artifacts';
        folder(type).append(row);
      }
      if (!list.children.length) list.append(element('li', 'empty-explorer', 'No resources in this section.'));
      branch.append(list);
      tree.replaceChildren(branch);
      if (['Plugins','Engineering','Literature'].includes(explorer.dataset.context) && ![...catalog.values()].some(r => activities[layout.activity].includes(r.kind))) tree.hidden = true;
      else tree.hidden = false;
    }
    function tabButton(t, action, label, handler) {
      const b = button(action, label, handler);
      b.dataset.athenaTabId = t.tabId;
      b.setAttribute('aria-label', label + ' ' + t.title);
      return b;
    }
    function closeControl(t) {
      const close = tabButton(t, 'close-tab', 'Close', () => closeTab(t.tabId));
      close.disabled = !t.closable || t.pinned;
      return close;
    }
    function pinControl(t) {
      const pin = tabButton(t, 'pin-tab', t.pinned ? 'Unpin' : 'Pin', () => pinTab(t.tabId, !t.pinned));
      pin.setAttribute('aria-pressed', String(t.pinned));
      return pin;
    }
    function showTabMenu(id, trigger) {
      const t = tab(id), group = groupOf(id);
      if (!t || !group) return;
      const ids = layout.groups[group].tabIds;
      const actions = [-1, 1].map(delta => {
        const index = ids.indexOf(id) + delta;
        const control = button(delta < 0 ? 'tab-earlier' : 'tab-later', delta < 0 ? 'Move tab earlier' : 'Move tab later', () => {
          ids.splice(ids.indexOf(id), 1); ids.splice(index, 0, id); commit();
        });
        control.disabled = index < 0 || index >= ids.length;
        return control;
      });
      const other = group === 'primary' ? 'secondary' : 'primary';
      const move = tabButton(t, 'move-tab', 'Move to ' + other, () => moveTab(id, other));
      move.disabled = ids.length < 2 && !layout.groups[other].tabIds.length;
      actions.push(move, pinControl(t), closeControl(t));
      if (t.kind === 'conversation') actions.push(tabButton(t, 'dock-chat', 'Dock', () => dockChat(id)));
      showMenu(trigger, actions);
    }
    function renderTabs(group) {
      const g = layout.groups[group], { pane, tabs, empty } = groups[group];
      pane.hidden = layout.split === 'single' && group === 'secondary';
      empty.hidden = Boolean(g.activeTabId);
      tabs.replaceChildren(...g.tabIds.map(id => {
        const t = tab(id), row = element('div', 'tab-item');
        row.dataset.athenaPinned = String(t.pinned);
        row.dataset.athenaDirty = String(t.dirty);
        const select = button('activate-tab', t.title, () => activate(id));
        select.dataset.athenaComponent = 'tab';
        select.dataset.athenaTabId = id;
        select.setAttribute('role', 'tab');
        select.setAttribute('aria-selected', String(id === g.activeTabId));
        select.tabIndex = id === g.activeTabId ? 0 : -1;
        const textNode = element('span', 'tab-title', t.title);
        const kindIcon = t.resourceRef.startsWith('notebook/') ? 'notebook-pen' :
          ({conversation:'message-square',pdf:'file-text',large_csv:'table-2',dataset:'database',research_flow:'git-branch'})[t.kind] || 'file';
        glyph(select, kindIcon, t.title).append(textNode);
        const close = closeControl(t);
        glyph(close, t.pinned ? 'pin' : 'x', close.getAttribute('aria-label'));
        row.append(select, close);
        row.oncontextmenu = event => { event.preventDefault(); showTabMenu(id, select); };
        select.onkeydown = event => {
          if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) {
            event.preventDefault(); showTabMenu(id, select);
          }
        };
        return row;
      }));
    }

    function render() {
      root.dataset.athenaProjectId = project();
      root.dataset.athenaSplit = layout.split;
      divider.hidden = layout.split === 'single';
      divider.setAttribute('aria-orientation', layout.split === 'vertical' ? 'horizontal' : 'vertical');
      root.dataset.athenaChatDocked = String(layout.dockedChatId !== null);
      for (const b of activityBar.querySelectorAll('button')) b.setAttribute('aria-pressed', String((b.dataset.athenaActivity || b.dataset.athenaAction) === (explorer.dataset.context || layout.activity)));
      more.disabled = !currentId();
      renderTree();
      renderPanels();
      for (const group of groupIds) renderTabs(group);
      const chat = tab(layout.dockedChatId);
      dock.hidden = dockControls.hidden = !chat;
      dockControls.replaceChildren();
      if (chat) dockControls.append(element('h3', 'dock-title', chat.title),
        tabButton(chat, 'undock-chat', 'Move to workspace', () => moveTab(chat.tabId, layout.activeGroup)),
        pinControl(chat), closeControl(chat));
      for (const t of layout.tabs) {
        const group = groupOf(t.tabId), parent = group ? groups[group].body : dock;
        const hidden = Boolean(group && layout.groups[group].activeTabId !== t.tabId);
        const v = views.get(t.tabId) || startView(t, parent, hidden);
        if (v.node.parentNode !== parent) {
          if (parent.moveBefore && v.node.isConnected) parent.moveBefore(v.node, null);
          else parent.append(v.node);
        }
        v.node.hidden = hidden;
      }
      renderContext();
    }
    function commit() {
      persist();
      render();
    }
    function switchProject(id, entries = options.resources) {
      ensureLive();
      requireThat(text(id), 'Expected a projectId.');
      if (layout && project() === id) return;
      const next = catalogFor(id, entries);
      if (layout) persist();
      drag = null;
      overlay.inspector = overlay.explorer = false;
      for (const v of [...views.values()]) retire(v);
      layout = restore(id);
      catalog = next;
      jobs.replaceChildren();
      render();
    }
    host.replaceChildren(root);
    switchProject(options.projectId);
    return Object.freeze({
      switchProject, setResources, setJobs, setActivity, refreshTree: renderTree, openTab, activateTab: activate, closeTab, pinTab, moveTab,
      dockChat, setSplit, setPanel, setSelection,
      sendToAgent: (selection = views.get(currentId())?.selection) => send(options.onSendToAgent, selection),
      sendToTool: (selection = views.get(currentId())?.selection) => send(options.onSendToTool, selection),
      getLayout: () => copy(layout),
      getSelection: () => copy(views.get(currentId())?.selection || null),
      whenReady(id) { return views.get(id)?.ready; },
      destroy() {
        if (destroyed) return;
        destroyed = true;
        menuLife.abort();
        persist();
        for (const v of [...views.values()]) retire(v);
        root.remove();
      }
    });
  }

  window.AthenaWorkspaceShell = Object.freeze({ mount, validateSelection, resourceKinds: kinds, selectionKinds });
})();
