/* Native product bindings. The shell owns all six layout regions and their controls. */
(() => {
  'use strict';
  const C = () => window.AthenaSurfaceContract;
  const key = projectId => 'athena:workspace-product:v1:' + projectId;
  const named = value => typeof value === 'string' && value.trim().length > 0;
  const positive = value => Number.isSafeInteger(value) && value > 0;
  const hash = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
  const levels = ['published', 'integrity_verified', 'independently_verified', 'rejected'];
  const copy = value => structuredClone(value);
  function check(value, message) {
    if (!value) throw new TypeError(message);
  }
  function pin(ref, projectId) {
    check(ref?.projectId === projectId && named(ref.artifactId) && positive(ref.version) && hash(ref.sha256) &&
      named(ref.mediaType) && Number.isSafeInteger(ref.sizeBytes) && ref.sizeBytes >= 0 &&
      levels.includes(ref.verificationLevel), 'Invalid or foreign ArtifactRef.');
    const { artifactId, version, sha256, mediaType, sizeBytes, verificationLevel } = ref;
    return Object.freeze({ projectId, artifactId, version, sha256, mediaType, sizeBytes, verificationLevel });
  }
  const editionKey = a => JSON.stringify([a.projectId, a.artifactId, a.version, a.sha256]);
  const sameEdition = (a, b) => editionKey(a) === editionKey(b);
  function publication(receipt, projectId, execution, requestedKind) {
    check(window.AthenaNativeResults.validEdition(receipt, projectId), 'Invalid or foreign publication receipt.');
    const desc = execution?.surfaces.find(s => s.artifact.name === receipt.name &&
      s.artifact.version === receipt.version && s.artifact.sha256 === receipt.sha256);
    const kind = requestedKind || (receipt.media_type === 'application/pdf' ? 'pdf' :
      receipt.media_type === 'text/markdown' || /\.md$/i.test(receipt.name) ? 'manuscript' :
      desc ? 'engineering_artifact' : 'experiment_result');
    const artifactRef = pin({ projectId, artifactId: receipt.name, version: receipt.version, sha256: receipt.sha256,
      mediaType: receipt.media_type, sizeBytes: receipt.size, verificationLevel: 'published' }, projectId);
    return { projectId, kind, artifactRef, resourceRef: editionKey(artifactRef), receipt, execution,
      resultKind: desc?.kind, title: receipt.name + ' · v' + receipt.version };
  }
  function dataset(entry, projectId) {
    const blob = C().createBlobRef(entry.blob, projectId);
    const format = entry.format || { kind: ({ 'text/csv': 'csv', 'application/x-nifti': 'nifti' })[blob.media_type] };
    const viewer = ({ csv: 'large_csv', signal: 'biomedical_signal', nifti: 'nifti_2d' })[format.kind];
    const edition = pin({ projectId, artifactId: entry.dataset_id, version: entry.version,
      sha256: blob.sha256, sizeBytes: blob.size_bytes, mediaType: blob.media_type, verificationLevel: 'published' }, projectId);
    const title = entry.dataset_id + ' · v' + entry.version;
    const summary = { projectId, kind: 'dataset', title, artifactRef: edition, resourceRef: editionKey(edition) };
    if (!viewer) return [summary];
    const artifactRef = C().createArtifactRef(entry, projectId, viewer, { ...format, encoding: 'float32le-interleaved' });
    const surface = { projectId, kind: viewer === 'nifti_2d' ? 'nifti' : viewer, title, artifactRef,
      edition, resourceRef: artifactRef.dataVersionKey };
    return [{ ...summary, viewer: surface }, surface];
  }

  // Host-supplied products are data. Only the registry below can choose a renderer.
  function extra(input, projectId) {
    const r = copy(input);
    check(r.projectId === projectId && named(r.title), 'Invalid resource project or title.');
    const a = pin(r.artifactRef || r.surfaceRef?.artifact, projectId);
    const base = { projectId, title: r.title, artifactRef: a, resourceRef: editionKey(a) };
    switch (r.kind) {
      case 'notebook': {
        const n = r.notebookRef;
        check(n?.projectId === projectId && n.notebookId === a.artifactId && n.version === a.version &&
          n.sha256 === a.sha256 && r.document?.project_id === projectId, 'Notebook edition mismatch.');
        return { ...base, kind: 'dataset', product: 'notebook', notebookRef: n, document: r.document,
          resourceRef: JSON.stringify(['notebook', a.artifactId]) };
      }
      case 'plugin_surface': {
        const s = r.surfaceRef;
        check(s?.placement === 'workspace' && named(s.pluginId) && s.pluginId === r.plugin?.manifest?.plugin_id &&
          sameEdition(a, pin(s.artifact, projectId)) && s.artifact.sizeBytes === a.sizeBytes &&
          s.artifact.mediaType === a.mediaType, 'Plugin surface edition mismatch.');
        return { ...base, kind: r.kind, surfaceRef: s, plugin: r.plugin, data: r.data,
          resourceRef: JSON.stringify([s.pluginId, s.surfaceId, editionKey(a)]) };
      }
      case 'literature': return { ...base, kind: r.kind };
      case 'research_flow': {
        check(r.snapshot?.projectId === projectId && [r.snapshot.run, ...(r.snapshot.tasks || []),
          ...(r.snapshot.attempts || []), ...(r.snapshot.processes || [])].every(item =>
          item?.projectId == null || item.projectId === projectId), 'Foreign workflow snapshot.');
        return { ...base, kind: r.kind, snapshot: r.snapshot };
      }
      default: throw new TypeError('Unknown workspace product.');
    }
  }
  function selection(a, sourceKind, fields = {}, provenanceKind = sourceKind, sourceId = a.artifactId) {
    return { projectId: a.projectId, artifactId: a.artifactId, artifactVersion: a.version, sha256: a.sha256,
      sourceKind, ...fields, provenance: { projectId: a.projectId, sourceKind: provenanceKind, sourceId, digest: a.sha256 } };
  }
  function element(tag, text) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    return node;
  }
  function button(action, label, run) {
    const node = element('button', label);
    node.type = 'button';
    node.dataset.athenaAction = action;
    node.onclick = run;
    return node;
  }

  async function loadCatalog(services, snapshot, scope) {
    const { projectId, sessionId, signal } = scope;
    const capabilities = snapshot.capabilities || {};
    async function editions() {
      if (!capabilities.publications) return [];
      const entries = [], cursors = new Set();
      let after = null;
      do {
        check(!signal.aborted, 'Project closed.');
        const page = await services.invoke('publication_list', { projectId, after }, { signal });
        check(Array.isArray(page?.editions), 'Invalid publication page.');
        entries.push(...page.editions);
        after = page.nextAfter;
        if (after != null) {
          const cursor = JSON.stringify([after.name, after.version]);
          check(named(after.name) && positive(after.version) && !cursors.has(cursor), 'Invalid publication cursor.');
          cursors.add(cursor);
        }
      } while (after != null);
      return entries;
    }
    const [papers, datasets, executions, resources, notebooks] = await Promise.all([
      editions(), services.invokeBlob ? services.invokeBlob('native_blob_list', { projectId }, { signal }) : [],
      sessionId && capabilities.engineeringRuns ? services.invoke('engineering_status', { projectId, sessionId }, { signal }) : [],
      services.listResources?.(scope) || [],
      services.invokeNative ? services.invokeNative('native_notebook_list', { projectId }) : []
    ]);
    return { papers, datasets, executions, resources, notebooks };
  }

  function executionJobs(rows, projectId) {
    const ids = new Set();
    return copy(rows).map(execution => {
      const { executionId: jobId, status: state, request } = execution;
      check(request?.projectId === projectId && named(jobId) && !ids.has(jobId) && named(state) &&
        [execution.files, execution.surfaces, execution.inputs].every(Array.isArray), 'Invalid or foreign execution.');
      ids.add(jobId);
      const receipts = [...execution.files, ...execution.surfaces.map(s => s.artifact)];
      check([...receipts, ...execution.inputs].every(r => window.AthenaNativeResults.validEdition(r, projectId)),
        'Foreign execution artifact.');
      const results = new Map();
      for (const receipt of receipts) {
        const r = publication(receipt, projectId, execution);
        results.set(r.resourceRef, r);
      }
      return { projectId, jobId, state, results: [...results.values()] };
    });
  }

  function mountProject(host, services, snapshot, scope, data, saved, navigate, changed) {
    const { projectId, signal } = scope;
    const ensure = () => check(!signal.aborted, 'Workspace project closed.');
    let shell, nativeNotebooks;
    const nativePlugins = snapshot.capabilities?.pluginExecution && services.invokeNative
      ? window.AthenaNativePluginSdk.create({invoke: services.invokeNative, getProjectId: () => signal.aborted ? null : projectId,
          onSelection: s => handoff(services.onSendToAgent)?.({...s, sourceKind: 'experiment_result'}) })
      : null;
    function pluginResource(request) {
      const {pin, surfaceId, invocationId, placement} = request;
      const component = v => typeof v === 'string' && /^[a-zA-Z0-9_-]{1,128}$/.test(v);
      check(placement === 'workspace' && component(pin?.pluginId) && hash(pin.packageSha256) &&
        component(surfaceId) && component(invocationId), 'Invalid plugin surface reference.');
      return {projectId, kind: 'plugin_surface', title: pin.pluginId + ' · ' + surfaceId,
        resourceRef: 'plugin/' + JSON.stringify([pin.pluginId, pin.packageSha256, surfaceId, invocationId]), request};
    }
    const resources = new Map(), dirty = new Map(), drafts = new Map(), receipts = new Map();
    const resourceKey = r => JSON.stringify([r.kind, r.resourceRef]);
    function add(r) {
      resources.set(resourceKey(r), r);
      if (r.receipt) receipts.set(r.resourceRef, r.receipt);
      return r;
    }
    for (const session of snapshot.sessions) add({ kind: 'conversation', projectId, resourceRef: session.id, title: session.name });
    for (const r of data.papers) add(publication(r, projectId));
    for (const d of data.datasets) dataset(d, projectId).forEach(add);
    for (const r of data.resources) add(extra(r, projectId));
    const notebookNames = new Map();
    function nativeBook(ref) {
      check(ref?.projectId === projectId && named(ref.notebookId) && positive(ref.version) && hash(ref.sha256), 'Invalid notebook edition.');
      if (!notebookNames.has(ref.notebookId)) {
        const generated = /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(ref.notebookId);
        notebookNames.set(ref.notebookId, generated ? 'Notebook ' + (notebookNames.size + 1) : ref.notebookId);
      }
      return { projectId, kind: 'dataset', title: notebookNames.get(ref.notebookId), resourceRef: 'notebook/' + ref.notebookId, notebookRef: ref };
    }
    for (const ref of data.notebooks) add(nativeBook(ref));
    let jobs = executionJobs(data.executions, projectId);
    function addResults(rows) {
      for (const j of rows) for (const r of j.results) {
        // A publication discovered without its execution initially has a generic classification.
        if (r.kind === 'engineering_artifact') resources.delete(resourceKey({ ...r, kind: 'experiment_result' }));
        add(r);
      }
    }
    addResults(jobs);
    if (services.workspaceState && saved?.version === 1 && saved.projectId === projectId) {
      // Open only references that still resolve in the current project catalog.
      const l = copy(saved.layout);
      l.tabs = l.tabs.flatMap(tab => {
        if (nativePlugins && tab.projectId === projectId && tab.kind === 'plugin_surface' && tab.resourceRef.startsWith('plugin/')) {
          try {
            const [pluginId, packageSha256, surfaceId, invocationId] = JSON.parse(tab.resourceRef.slice(7));
            const r = pluginResource({pin: {pluginId, packageSha256}, surfaceId, invocationId, placement: 'workspace'});
            if (r.resourceRef === tab.resourceRef) add(r);
          } catch { /* The native broker rechecks valid saved references before rendering. */ }
        }
        const resource = tab.projectId === projectId && resources.get(resourceKey(tab));
        return resource ? [{ ...tab, title: resource.title }] : [];
      });
      const ids = new Set(l.tabs.map(tab => tab.tabId));
      for (const group of Object.values(l.groups)) {
        group.tabIds = group.tabIds.filter(id => ids.has(id));
        if (!ids.has(group.activeTabId)) group.activeTabId = group.tabIds.at(-1) || null;
      }
      if (!ids.has(l.dockedChatId)) {
        l.dockedChatId = null;
        l.panels.inspector.dockGroup = null;
      }
      saved = { ...saved, layout: l };
    }
    if (saved?.version === 1 && saved.projectId === projectId && Array.isArray(saved.drafts)) {
      for (const pair of saved.drafts) if (Array.isArray(pair) && named(pair[0]) && typeof pair[1] === 'string' &&
        snapshot.sessions.some(s => s.id === pair[0])) drafts.set(...pair);
    }
    const guarded = (ctx, fn) => (...args) => {
      ensure();
      check(!ctx.signal.aborted, 'Workspace tab closed.');
      return fn(...args);
    };
    function invokeFor(ctx) {
      return async (cmd, args) => {
        const live = guarded(ctx, () => check(args.projectId === projectId, 'Foreign IPC project.'));
        live();
        const result = await services.invoke(cmd, args, { signal: ctx.signal });
        live();
        return result;
      };
    }
    function metadata(a) {
      return [a.artifactId + ' · v' + a.version, a.mediaType, a.sizeBytes + ' bytes', a.verificationLevel, a.sha256].join(' · ');
    }
    function chat(node, ctx) {
      const sessionId = ctx.resource.resourceRef;
      const draft = element('textarea');
      draft.setAttribute('aria-label', 'Conversation draft');
      draft.value = drafts.get(sessionId) || '';
      const setDraft = guarded(ctx, value => {
        check(typeof value === 'string', 'Expected draft text.');
        if (value) drafts.set(sessionId, value); else drafts.delete(sessionId);
        setDirty(ctx.tab.tabId, Boolean(value));
      });
      if (services.mountChat) return services.mountChat(node, { projectId, sessionId, signal: ctx.signal,
        draft: draft.value, setDraft });
      draft.oninput = guarded(ctx, () => setDraft(draft.value));
      const send = button('send-chat', 'Send', async () => {
        if (ctx.signal.aborted || send.disabled || !draft.value.trim()) return;
        const value = draft.value;
        send.disabled = true;
        try {
          await services.sendChat(value, { projectId, sessionId, signal: ctx.signal });
          if (!ctx.signal.aborted && draft.value === value) { draft.value = ''; setDraft(''); }
        } catch (error) { if (!ctx.signal.aborted) status.textContent = error.message; }
        finally { if (!ctx.signal.aborted) send.disabled = false; }
      });
      send.disabled = !services.sendChat;
      const status = element('output');
      node.append(draft, send, status);
    }

    async function reader(node, ctx) {
      const { artifactRef: a, receipt, kind, execution, resultKind } = ctx.resource;
      const args = { projectId, name: receipt.name, version: a.version, sha256: a.sha256 };
      const invoke = invokeFor(ctx);
      const preview = await invoke('publication_read', args);
      const returned = publication(preview.receipt, projectId).artifactRef;
      check(sameEdition(returned, a) && returned.mediaType === a.mediaType && returned.sizeBytes === a.sizeBytes &&
        (preview.text === null || typeof preview.text === 'string'), 'Publication reader returned a different edition.');
      if (kind === 'pdf' || receipt.media_type === 'image/png') {
        const pdf = kind === 'pdf';
        const payload = await invoke(pdf ? 'publication_pdf' : 'publication_figure', args);
        check(Array.isArray(payload) || ArrayBuffer.isView(payload) || payload instanceof ArrayBuffer, 'Invalid publication bytes.');
        const bytes = new Uint8Array(payload);
        check(bytes.length === a.sizeBytes && bytes.length <= (pdf ? 8 : 4) * 1024 * 1024, 'Invalid publication size.');
        const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
        check(Array.from(digest, b => b.toString(16).padStart(2, '0')).join('') === a.sha256, 'Invalid publication digest.');
        if (!pdf) {
          const image = element('img');
          image.alt = receipt.name;
          const reader = new FileReader();
          reader.onload = () => { if (!ctx.signal.aborted) image.src = reader.result; };
          reader.readAsDataURL(new Blob([bytes], {type: 'image/png'}));
          node.append(image);
          return {dispose() { if (reader.readyState === FileReader.LOADING) reader.abort(); }};
        }
        const render = services.mountPdf || (await import(new URL('./native-assets/pdf-viewer.mjs', document.baseURI).href)).mountPdf;
        return { dispose: guarded(ctx, render)(node, bytes) };
      }
      if (kind === 'manuscript') {
        node.append(element('pre', preview.text));
        if (preview.truncated) node.append(element('p', 'Preview limited to 64 KiB.'));
        node.append(button('select-manuscript', 'Select edition', () => ctx.setSelection(selection(a, 'manuscript_section',
          { manuscriptSection: receipt.name }))));
        return;
      }
      const stage = element('div');
      node.append(stage, element('p', execution ? [execution.executionId, execution.status,
        execution.executionReceipt?.platform, execution.executionReceipt && execution.executionReceipt.duration_ms + ' ms']
        .filter(Boolean).join(' · ') : metadata(a)));
      const pubRef = C().createPublicationRefFromReceipt(receipt, { surfaceKind: resultKind });
      let parsed = null;
      if (receipt.media_type === 'application/json' && !preview.truncated && preview.text != null) parsed = JSON.parse(preview.text);
      const fromViewer = (ref, raw) => {
        check(ref === pubRef, 'Foreign engineering edition.');
        return selection(a, kind, { channels: raw?.selectedChannels || [], range: raw?.timeRange || null,
          ...(raw ? { passage: JSON.stringify(C().buildStructuredSelectionContext(ref, raw)) } : {}) });
      };
      ctx.setSelection(selection(a, kind));
      return window.AthenaEngineeringRenderers.mountEngineeringSurface(stage, { pubRef, data: parsed,
        text: preview.text, execution, store: C().createSurfaceStore(), viewId: ctx.tab.tabId,
        onAskBot: (ref, raw) => ctx.sendToAgent(fromViewer(ref, raw)),
        onRerun: (ref, raw) => ctx.sendToTool(fromViewer(ref, raw)),
        onSaveOriginal: () => invoke('publication_save', args) });
    }

    function notebook(node, ctx) {
      const r = ctx.resource;
      // The tab follows the notebook document. Each output still pins its exact edition.
      let pending;
      const kernel = {};
      for (const method of ['executeCell', 'applyPatch', 'proposePatch', 'interrupt', 'restart']) {
        if (!services.kernel?.[method]) continue;
        kernel[method] = guarded(ctx, async (...args) => {
          const result = await services.kernel[method](...args);
          if (method === 'executeCell' || method === 'applyPatch') {
            guarded(ctx, () => {
              const next = extra({ ...result, kind: 'notebook', projectId, title: r.title }, projectId);
              check(next.resourceRef === r.resourceRef && next.artifactRef.version > r.artifactRef.version,
                'Unexpected notebook revision.');
              pending = next;
            })();
          }
          return result;
        });
      }
      const handle = window.AthenaNotebookSurface.mount(node, { ...ctx, kernel, setSelection(s) {
        if (pending && s.artifactVersion === pending.artifactRef.version && s.sha256 === pending.artifactRef.sha256) {
          Object.assign(r, pending);
          add(r);
          pending = null;
        }
        return ctx.setSelection(s);
      } });
      return handle;
    }

    function plugin(node, ctx) {
      const r = ctx.resource;
      if (r.request && nativePlugins) return nativePlugins.mountSurface(node, r.request);
      return window.AthenaSurfaceSdk.mount(node, {
        placement: 'workspace', surfaceId: r.surfaceRef.surfaceId, artifactRef: r.artifactRef, plugin: r.plugin, data: r.data,
        getProjectId: () => ctx.signal.aborted || signal.aborted ? null : projectId,
        getGrants: services.getGrants,
        readArtifact: guarded(ctx, request => services.readArtifact(request, { signal: ctx.signal })),
        onSelection: s => (services.onSendToAgent ? ctx.sendToAgent : ctx.setSelection)({ ...s, sourceKind: 'experiment_result' })
      });
    }
    function literature(node, ctx) {
      return window.AthenaNativeLiteratureEvidence.mount(node, { projectId, invoke: invokeFor(ctx),
        getEditions: guarded(ctx, () => [...receipts.values()]),
        askBot: guarded(ctx, prompt => services.askBot(prompt, { projectId, signal: ctx.signal })),
        openEdition: guarded(ctx, receipt => open(publication(receipt, projectId))) });
    }
    function flow(node, ctx) {
      const r = ctx.resource;
      const graph = window.AthenaWorkflowGraph.project(r.snapshot);
      // The standalone mission board consumes the same dependency model as the desktop graph.
      const list = element('ul');
      for (const task of graph.nodes) {
        const row = element('li');
        row.dataset.awgNode = task.id;
        row.append(button('inspect-task', task.task.title || task.id, () => ctx.setSelection(selection(r.artifactRef,
          'research_graph_node', { graphNodeId: task.id }))), element('span', ' · ' + (task.task.status || 'Unknown')));
        if (task.dependencies.length) row.append(element('p', 'Depends on ' + task.dependencies.join(', ')));
        list.append(row);
      }
      node.append(element('h3', r.title), list);
      if (!graph.nodes.length) node.append(element('p', 'No workflow tasks yet.'));
    }
    const registry = { conversation: chat, dataset(node, ctx) {
      if (ctx.resource.notebookRef && !ctx.resource.product && nativeNotebooks) return nativeNotebooks.mount(node, ctx);
      if (ctx.resource.product === 'notebook') return notebook(node, ctx);
      node.append(element('p', metadata(ctx.resource.artifactRef)));
      if (ctx.resource.viewer) node.append(button('open-viewer', 'Open viewer', guarded(ctx, () => open(ctx.resource.viewer))));
    }, pdf: reader, manuscript: reader, engineering_artifact: reader, experiment_result: reader,
    literature, plugin_surface: plugin, research_flow: flow };

    const layout = () => {
      const result = shell.getLayout();
      for (const t of result.tabs) if (dirty.has(t.tabId)) t.dirty = dirty.get(t.tabId);
      return result;
    };
    function handoff(fn) {
      return fn && (s => {
        ensure();
        return fn(window.AthenaWorkspaceShell.validateSelection(s, projectId));
      });
    }
    const validSave = saved?.version === 1 && saved.projectId === projectId;
    if (services.invokeNative) {
      nativeNotebooks = window.AthenaNativeNotebook.connect({ projectId, signal, getProjectId: () => signal.aborted ? null : projectId,
        invoke: services.invokeNative, workspace: { openTab(entry) {
          ensure();
          if (entry.notebookRef) return open(nativeBook(entry.notebookRef));
          return open(publication(entry.receipt, projectId));
        } } });
    }
    shell = window.AthenaWorkspaceShell.mount(host, { projectId, projectName: snapshot.projects.find(p => p.id === projectId)?.name, resources: [...resources.values()],
      storage: { getItem: () => validSave ? JSON.stringify(saved.layout) : null,
        setItem(_, json) {
          if (dirty.size) {
            const ids = new Set(JSON.parse(json).tabs.map(t => t.tabId));
            for (const id of dirty.keys()) if (!ids.has(id)) dirty.delete(id);
          }
          if (!signal.aborted) changed();
        } },
      onImportData: services.manageDatasets, surfaceRegistry: registry, usePyramid: services.usePyramid ?? true,
      invoke: async (cmd, args, ctx) => {
        ensure();
        check(!ctx.signal.aborted && args.projectId === projectId, 'Foreign scientific read.');
        return services.invokeBlob(cmd, args, ctx);
      },
      onSendToAgent: handoff(services.onSendToAgent), onSendToTool: handoff(services.onSendToTool) });
    function open(r, options) {
      ensure();
      add(r);
      services.selectWorkspace?.();
      return shell.openTab(r, options);
    }
    function setDirty(id, value) {
      ensure();
      check(typeof value === 'boolean' && shell.getLayout().tabs.some(t => t.tabId === id), 'Invalid dirty tab.');
      dirty.set(id, value);
      decorate();
      changed();
    }
    function reorder(id, index) {
      ensure();
      const l = layout();
      const group = Object.keys(l.groups).find(g => l.groups[g].tabIds.includes(id));
      const ids = l.groups[group]?.tabIds;
      check(ids && Number.isSafeInteger(index) && index >= 0 && index < ids.length, 'Invalid tab position.');
      ids.splice(ids.indexOf(id), 1);
      ids.splice(index, 0, id);
      for (const tab of ids.slice(Math.min(index, shell.getLayout().groups[group].tabIds.indexOf(id)))) shell.moveTab(tab, group);
      shell.activateTab(l.groups[group].activeTabId);
      const active = l.groups[l.activeGroup].activeTabId;
      if (active && l.activeGroup !== group) shell.activateTab(active);
    }

    const root = host.firstElementChild;
    const find = component => root.querySelector('[data-athena-component="' + component + '"]');
    const rail = find('activity-bar');
    if (services.openSettings) {
      const overview = element('section');
      overview.className = 'ac-project-overview';
      overview.hidden = true;
      const projectInfo = snapshot.projects.find(item => item.id === projectId);
      const title = element('h2', projectInfo.name);
      title.tabIndex = -1;
      const back = button('back-to-workspace', 'Return to workspace', () => {
        overview.hidden = true;
        find('split-panes').hidden = false;
        rail.querySelector('[data-athena-action="home"]').focus();
      });
      overview.append(title);
      if (projectInfo.description) overview.append(element('p', projectInfo.description));
      overview.append(element('p', 'Storage location · ' + (snapshot.managedStoragePath || 'Athena local project library')), back);
      find('workspace-center').append(overview);
      const explorer = find('project-explorer');
      const caption = element('header', 'Explorer');
      caption.className = 'ac-context-title';
      explorer.prepend(caption);
      function context(name, label) {
        services.selectWorkspace?.();
        overview.hidden = true;
        find('split-panes').hidden = false;
        explorer.dataset.context = name;
        shell.refreshTree();
        caption.textContent = label;
        shell.setPanel('explorer', {collapsed:false});
        for (const b of rail.querySelectorAll('button')) b.setAttribute('aria-pressed', String((b.dataset.athenaActivity || b.dataset.athenaAction) === name));
      }
      const routes = [
        ['home', 'Home', 'house', () => { context('home', 'Project'); find('split-panes').hidden = true; overview.hidden = false; title.focus(); }],
        ['projects', 'Projects', 'folder', () => {
          context('projects','Explorer');
          root.querySelector('[aria-label="Switch project"]')?.focus();
        }],
        ['search', 'Search', 'search', services.openSearch],
        ['agents', 'Research agents', 'users', () => { context('agents','Research team'); if (!services.mountTeam) services.openAgents(); }],
        ['devices', 'Devices', 'monitor', () => { context('devices','Compute devices'); reveal('devices'); }],
        ['settings', 'Settings', 'settings', services.openSettings]
      ];
      for (const [key, title, icon, run] of routes) {
        const control = button(key, title, run);
        control.dataset.railIcon = icon;
        if (key === 'devices' && !nativeNotebooks) {
          control.disabled = true;
          control.title = 'Native compute services are unavailable in this workspace.';
        }
        if (key === 'devices' || key === 'settings') rail.append(control);
        else rail.insertBefore(control, rail.querySelector('[data-athena-activity]'));
      }
      function reveal(name) {
        shell.setPanel('explorer', { collapsed: false });
        const section = root.querySelector('[data-workspace-tools="' + name + '"]');
        if (section) {
          section.open = true;
          section.querySelector('summary').focus();
        }
      }
      const glyphs = { Conversations: 'message-square', Missions: 'target', Datasets: 'database', Literature: 'book-open',
        Manuscripts: 'file-text', Engineering: 'wrench', Flow: 'git-branch', Plugins: 'blocks' };
      for (const control of rail.querySelectorAll('button')) {
        const activity = control.dataset.athenaActivity;
        const label = activity === 'Flow' ? 'Research flow' : control.textContent;
        control.setAttribute('aria-label', label);
        control.title ||= label;
        const icon = element('i');
        icon.dataset.lucide = control.dataset.railIcon || glyphs[activity];
        icon.setAttribute('aria-hidden', 'true');
        control.replaceChildren(icon);
        if (activity) control.addEventListener('click', () => {
          context(activity, label);
          overview.hidden = true;
          find('split-panes').hidden = false;
          shell.setPanel('explorer', { collapsed: false });
          if (activity === 'Plugins') reveal('plugins');
          if (activity === 'Engineering') reveal('engineering');
          if (activity === 'Literature') reveal('literature');
        });
      }
      if (services.mountTeam) {
        const team = element('div'); team.className = 'ac-context-team';
        explorer.append(team);
        services.mountTeam(team, signal);
      }
      explorer.dataset.context = 'projects';
      shell.refreshTree();
      for (const b of rail.querySelectorAll('button')) b.setAttribute('aria-pressed', String(b.dataset.athenaAction === 'projects'));
      explorer.prepend(caption);
      services.refreshIcons?.();
    }
    const meta = element('output');
    meta.dataset.athenaComponent = 'artifact-metadata';
    find('inspector-context').append(meta);
    if (services.mountStudy && snapshot.capabilities?.autonomousStudy) {
      const study = element('section');
      study.className = 'ac-live-study ac-workspace-live-study';
      find('inspector-context').after(study);
      services.mountStudy(study, signal);
    }

    function decorate() {
      if (signal.aborted) return;
      const l = layout(), ids = new Set(l.tabs.map(t => t.tabId));
      for (const id of dirty.keys()) if (!ids.has(id)) dirty.delete(id);
      for (const row of root.querySelectorAll('[data-athena-component="tab-item"]')) {
        const id = row.querySelector('[role=tab]').dataset.athenaTabId;
        if (dirty.has(id)) row.dataset.athenaDirty = String(dirty.get(id));
      }
      const tab = l.tabs.find(t => t.tabId === l.groups[l.activeGroup].activeTabId);
      const r = tab && resources.get(resourceKey(tab));
      const a = r?.edition || r?.artifactRef;
      const value = a ? metadata(a) : '';
      if (meta.textContent !== value) meta.textContent = value;
    }
    const observer = new MutationObserver(decorate);
    for (const strip of root.querySelectorAll('[role=tablist]')) observer.observe(strip, { childList: true });
    observer.observe(root, { attributes: true, attributeFilter: ['data-athena-active-group'] });
    decorate();
    function paintJobs() {
      shell.setJobs(projectId, jobs);
      const rows = find('job-list').children;
      jobs.forEach((job, index) => {
        if (job.state !== 'completed') return;
        for (const r of job.results) rows[index].append(button('open-execution-result', 'Open ' + r.title, () => {
          ensure();
          check(jobs.includes(job), 'Execution list replaced.');
          return open(r);
        }));
      });
    }
    paintJobs();
    navigate(find('project-explorer'));
    const explorerTitle = root.querySelector('.ac-context-title');
    if (explorerTitle) explorerTitle.parentNode.prepend(explorerTitle);
    const api = {
      projectId, signal, getLayout: layout, whenReady: shell.whenReady, getSelection: shell.getSelection,
      listResources: () => [...resources.values()].map(r => ({ projectId, kind: r.product || r.kind,
        title: r.title, resourceRef: r.resourceRef, artifactRef: r.edition || r.artifactRef })),
      openTab(entry, options) {
        check(entry?.projectId === projectId, 'Foreign workspace tab.');
        const r = resources.get(resourceKey({ ...entry, kind: entry.kind === 'notebook' ? 'dataset' : entry.kind }));
        check(r && (!entry.artifactRef || sameEdition(pin(entry.artifactRef, projectId), r.edition || r.artifactRef)),
          'Unknown resource or edition.');
        return open(r, options);
      },
      onOpenSurfaceTab(ref, payload) {
        const receipt = payload?.receipt;
        const exec = payload?.execution;
        if (exec) executionJobs([exec], projectId);
        const r = publication(copy(receipt), projectId, copy(exec));
        check(ref?.projectId === projectId && ref.name === receipt.name && Number(ref.version) === receipt.version &&
          ref.sha256 === receipt.sha256, 'Publication callback edition mismatch.');
        if (exec) check([...exec.files, ...exec.surfaces.map(s => s.artifact)].some(e =>
          e.name === receipt.name && e.version === receipt.version && e.sha256 === receipt.sha256), 'Unrelated execution receipt.');
        return open(r);
      },
      setJobs(id, executions) {
        check(id === projectId, 'Foreign job update.');
        jobs = executionJobs(executions, id);
        addResults(jobs);
        shell.setResources(id, [...resources.values()]);
        paintJobs();
      },
      addDataset(entry) {
        const items = dataset(entry, projectId);
        items.forEach(add);
        shell.setResources(projectId, [...resources.values()]);
        return items.at(-1);
      },
      async registerDataset(datasetId, blob, format) {
        C().createBlobRef(blob, projectId);
        const entry = await services.invokeBlob('native_blob_register_dataset', { projectId, datasetId, sha256: blob.sha256, format }, { signal });
        ensure();
        check(entry.dataset_id === datasetId && entry.blob.sha256 === blob.sha256, 'Registered a different dataset.');
        return open(api.addDataset(entry));
      },
      setDirty, reorderTab: reorder, activateTab: shell.activateTab, closeTab: shell.closeTab, pinTab: shell.pinTab,
      moveTab: shell.moveTab, setSplit: shell.setSplit, setActivity: shell.setActivity, setPanel: shell.setPanel,
      dockChat: shell.dockChat, undockChat: (id, group = layout().activeGroup) => shell.moveTab(id, group)
    };
    if (nativeNotebooks) {
      const explorer = find('project-explorer');
      const status = element('output');
      if (services.manageDatasets) explorer.append(button('manage-datasets', 'Manage datasets', services.manageDatasets));
      const source = element('textarea');
      source.setAttribute('aria-label', 'First notebook cell (Python)');
      source.placeholder = 'First notebook cell (Python)';
      const create = button('new-notebook', 'New notebook', async () => {
        create.disabled = true;
        try {
          const code = source.value;
          const edition = await nativeNotebooks.create([{ cellId: 'cell-1', kind: 'code', source: code }]);
          nativeNotebooks.openTab(edition);
          if (source.value === code) source.value = '';
        } catch (err) { if (!signal.aborted) status.textContent = err.message || String(err); }
        finally { if (!signal.aborted) create.disabled = false; }
      });
      const input = element('input');
      input.type = 'file';
      input.accept = '.ipynb';
      input.setAttribute('aria-label', 'Import Jupyter notebook');
      input.onchange = async () => {
        if (!input.files[0]) return;
        try { nativeNotebooks.openTab(await nativeNotebooks.importIpynb(input.files[0])); }
        catch (err) { if (!signal.aborted) status.textContent = err.message || String(err); }
      };
      const books = section(explorer, 'Add notebook…');
      books.append(source, create, input);
      explorer.append(status);
      function section(parent, label) {
        const details = element('details');
        const body = element('div');
        details.dataset.workspaceTools = ({'Add notebook…': 'notebooks', 'Compute settings':'devices', 'Compute devices': 'devices', 'Engineering tools': 'engineering', 'Plugins': 'plugins', 'Literature evidence': 'literature'})[label] || '';
        details.append(element('summary', label), body);
        parent.append(details);
        return body;
      }
      const compute = window.AthenaNativeCompute.mount({
        devices: section(explorer, 'Compute devices'), settings: section(explorer, 'Compute settings'),
        execution: section(find('execution-panel'), 'Compute jobs')
      }, { projectId, signal, invoke: services.invokeNative, workspace: api });
      compute.ready.catch(err => { if (!signal.aborted) status.textContent = err.message || String(err); });
      if (scope.sessionId) {
        const engineering = window.AthenaNativeEngineeringV2.mount(section(explorer, 'Engineering tools'), {
          invoke: services.invoke, getContext: () => signal.aborted ? null : scope,
          openSurfaceTab: ({ref}, {receipt}) => api.onOpenSurfaceTab(ref, {receipt})
        });
        signal.addEventListener('abort', engineering.destroy, {once: true});
      }
      if (!scope.sessionId) {
        section(explorer, 'Engineering tools').append(element('p', 'Start a conversation in this project to authorize an engineering run.'));
      }
      if (services.openLiterature && snapshot.capabilities?.paperDiscovery) {
        section(explorer, 'Literature evidence').append(button('literature', 'Search papers and evidence', services.openLiterature));
      }
      if (services.openFlow) {
        section(find('execution-panel'), 'Research flow').append(button('run-history', 'Open run history', services.openFlow));
      }
      if (nativePlugins) {
        const plugins = window.AthenaNativePluginSdk.mount(section(explorer, 'Plugins'), {
          sdk: nativePlugins, getProjectId: () => signal.aborted ? null : projectId,
          openWorkspaceSurface(request) {
            ensure();
            const r = add(pluginResource(request));
            shell.setResources(projectId, [...resources.values()]);
            return open(r);
          },
          onUnavailable(pin) {
            for (const r of resources.values()) {
              if (r.request?.pin.pluginId !== pin.pluginId) continue;
              const tab = layout().tabs.find(t => t.kind === r.kind && t.resourceRef === r.resourceRef);
              if (tab) {
                if (tab.pinned) shell.pinTab(tab.tabId, false);
                shell.closeTab(tab.tabId);
              }
              resources.delete(resourceKey(r));
            }
            shell.setResources(projectId, [...resources.values()]);
          }
        });
        signal.addEventListener('abort', plugins.dispose, { once: true });
      } else {
        section(explorer, 'Plugins').append(element('p', 'Plugin execution is unavailable in this desktop runtime.'));
      }
    }
    return {
      api: Object.freeze(Object.fromEntries(Object.entries(api).map(([name, value]) =>
        [name, typeof value === 'function' ? (...args) => { ensure(); return value(...args); } : value]))),
      state: () => ({ version: 1, projectId, layout: layout(), drafts: [...drafts] }),
      destroy() { observer.disconnect(); shell.destroy(); }
    };
  }

  function projectOptions(snapshot) {
    const options = element('details');
    const description = element('textarea');
    description.maxLength = 2000;
    const descriptionLabel = element('label', 'Research description (optional)');
    descriptionLabel.append(description);
    const template = element('select');
    for (const [value, title] of [['', 'Blank project'], ['research', 'Research notes']]) {
      const option = element('option', title);
      option.value = value;
      template.append(option);
    }
    const templateLabel = element('label', 'Project template');
    templateLabel.append(template);
    const location = element('p', 'Storage location · ' + (snapshot.managedStoragePath || 'Athena local project library'));
    options.append(element('summary', 'Project options'), descriptionLabel, templateLabel, location);
    return { node: options, values() {
      const data = {};
      if (description.value?.trim()) data.description = description.value.trim();
      if (template.value) data.template = template.value;
      return data;
    } };
  }

  function mount(host, services) {
    check(host?.replaceChildren && typeof services?.invoke === 'function', 'Expected a dedicated workspace host and native invoke.');
    const workspaceState = services.workspaceState;
    let storage = services.storage;
    if (!workspaceState && storage === undefined) try { storage = window.localStorage; } catch { /* Storage is optional. */ }
    const memory = new Map();
    let project, lifetime, snapshot, changing = false, destroyed = false;
    function read(id) {
      if (workspaceState) return workspaceState.read(id);
      try {
        const raw = storage?.getItem(key(id));
        if (raw != null) return JSON.parse(raw);
      } catch { /* Invalid or unavailable storage. */ }
      return memory.get(id);
    }
    const changed = () => {
      if (project && workspaceState) workspaceState.queue(project.state());
    };
    function saveState() {
      check(!destroyed && project, 'No mounted project.');
      const state = project.state();
      if (workspaceState) workspaceState.queue(state);
      else {
        memory.set(state.projectId, state);
        storage?.setItem(key(state.projectId), JSON.stringify(state));
      }
      return copy(state);
    }
    function retire(save) {
      if (project && save && !workspaceState) saveState();
      lifetime?.abort();
      project?.destroy();
      project = null;
      host.replaceChildren();
    }
    function navigation(parent) {
      const home = !snapshot.selectedProjectId;
      const token = lifetime.signal;
      const area = element(home ? 'section' : 'div');
      area.className = home ? 'ac-workspace-home' : 'ac-explorer-projects';
      const status = element('output');
      status.dataset.athenaComponent = 'project-status';
      status.setAttribute('role', 'status');
      const form = element('form');
      form.className = 'ac-create-project';
      const heading = element(home ? 'h1' : 'h3', home ? 'Start a research project' : 'Create a project');
      const nameLabel = element('label', 'Project name');
      const name = element('input');
      name.setAttribute('aria-label', 'New project name');
      name.placeholder = 'e.g. Signal analysis';
      name.required = true;
      name.maxLength = 120;
      nameLabel.append(name);
      const create = element('button', 'Create project');
      create.type = 'submit';
      create.dataset.athenaAction = 'create-project';
      const line = element('div');
      line.className = 'ac-create-line';
      line.append(nameLabel, create);
      const options = projectOptions(snapshot);
      form.append(line, options.node);
      let nextAction = null;
      function report(error) {
        const target = host.querySelector('[data-athena-component="project-status"]') || status;
        target.textContent = error?.message || 'Could not open the project. Try again.';
      }
      form.onsubmit = async event => {
        event.preventDefault();
        if (token.aborted || create.disabled) return;
        create.disabled = true;
        status.textContent = 'Creating project…';
        try {
          await createProject(name.value, options.values());
          if (nextAction) await services.continueImport?.(nextAction);
        } catch (error) { report(error); }
        finally { if (!token.aborted) create.disabled = false; }
      };
      const picker = element('select');
      picker.setAttribute('aria-label', 'Switch project');
      for (const p of snapshot.projects) {
        const opt = element('option', p.name);
        opt.value = p.id;
        opt.selected = p.id === snapshot.selectedProjectId;
        picker.append(opt);
      }
      picker.onchange = () => {
        if (!token.aborted) switchProject(picker.value).catch(report);
      };
      if (home) {
        area.append(heading, element('p', 'Keep datasets, notebooks and research results together on this computer.'), form);
        const actions = element('div');
        actions.className = 'ac-home-actions';
        function row(key, caption, hint, run) {
          const control = button(key, '', run);
          control.append(element('strong', caption), element('span', hint));
          actions.append(control);
        }
        row('open-existing', 'Open existing project', 'Browse the local library and previous workspaces', () => {
          if (picker.options.length) picker.focus();
          else services.openLibrary?.();
        });
        for (const [key, caption, hint] of [
          ['bundle', 'Import research bundle', 'Preview an Athena bundle before importing'],
          ['dataset', 'Import scientific data', 'Register a dataset in a local project']
        ]) row('home-' + key, caption, hint, () => {
          nextAction = key;
          create.textContent = key === 'bundle' ? 'Create and open bundle tools' : 'Create and open datasets';
          status.textContent = 'Name the local project to use for this import.';
          name.focus();
        });
        row('configure-model', 'Configure AI model', 'Manage providers and model connections', () => services.openModels?.());
        const guide = element('details');
        guide.className = 'ac-home-guide';
        guide.append(element('summary', 'Getting-started guide'));
        const steps = element('ol');
        for (const step of ['Create or open a local project. A model connection is optional.',
          'Use Datasets to register a file. Open it in the explorer to inspect the data.',
          'Open a notebook to work locally, or configure a model and start a conversation.']) steps.append(element('li', step));
        guide.append(steps);
        area.append(status, actions, guide);
      } else {
        const more = element('details');
        more.append(element('summary', 'New project'), form);
        area.append(picker, more, status);
      }
      if (home && snapshot.projects.length) area.append(picker);
      parent.prepend(area);
      if (!home) {
        window.AthenaNativeResearchBundle?.mount(parent, {
          projectId: snapshot.selectedProjectId, projectName: snapshot.projects.find(p => p.id === snapshot.selectedProjectId)?.name, signal: token,
          invoke: services.invokeBundle || services.invokeNative || services.invoke,
          openImportedProject: projectId => services.navigate ? services.navigate('select_project', {projectId}) : change('select_project', { projectId }, projectId)
        });
      }
    }
    async function bind(value, expected) {
      check(!destroyed, 'Workspace closed.');
      const id = value?.selectedProjectId;
      check(value?.engineKind === 'native' && Array.isArray(value.projects) && Array.isArray(value.sessions) &&
        value.projects.every(p => named(p?.id) && named(p.name)) && (id == null || value.projects.some(p => p.id === id)) &&
        (!expected || id === expected) && value.sessions.every(s => named(s?.id) && named(s.name) && s.projectId === id) &&
        (value.selectedSessionId == null || value.sessions.some(s => s.id === value.selectedSessionId)),
      'Invalid native workspace snapshot or selected project.');
      snapshot = copy(value);
      lifetime = new AbortController();
      if (id == null) { navigation(host); return; }
      const scope = Object.freeze({ projectId: id, sessionId: value.selectedSessionId, signal: lifetime.signal });
      const [data, saved] = await Promise.all([loadCatalog(services, snapshot, scope), read(id)]);
      check(!scope.signal.aborted, 'Workspace closed.');
      project = mountProject(host, services, snapshot, scope, data, saved, navigation, changed);
    }
    async function change(command, args, expected, save = true) {
      check(!destroyed && !changing, 'Workspace closed or project switch in progress.');
      changing = true;
      let retired = false;
      try {
        if (project && save && workspaceState) await workspaceState.flush(project.api.projectId);
        retire(save);
        retired = true;
        const value = command ? await services.invoke(command, args) : snapshot;
        await bind(value, expected);
        return project?.api;
      } catch (error) {
        // Selection IPC may have succeeded before catalog loading failed. Recover
        // against the authoritative snapshot, including the empty first-run case.
        if (retired && !destroyed && command !== 'bootstrap') {
          retire(false);
          await bind(await services.invoke('bootstrap', {}));
        }
        throw error;
      } finally { changing = false; }
    }
    async function createProject(value, options = {}) {
      check(named(value) && value.trim().length <= 120, 'Expected a project name.');
      const args = { name: value.trim() };
      if (options.description) args.description = options.description;
      if (options.template) args.template = options.template;
      if (services.navigate) return services.navigate('create_project', args);
      return change('create_project', args);
    }
    async function switchProject(projectId) {
      check(named(projectId) && snapshot?.projects.some(p => p.id === projectId), 'Unknown project.');
      if (!changing && project?.api.projectId === projectId) return project.api;
      if (services.navigate) return services.navigate('select_project', { projectId });
      return change('select_project', { projectId }, projectId);
    }
    const ready = services.snapshot ? (snapshot = services.snapshot, change(null)) : change('bootstrap', {});
    return Object.freeze({ ready, get project() { return project?.api || null; }, createProject, switchProject, saveState,
      restoreState() { return change(null, null, snapshot?.selectedProjectId, false); },
      destroy() {
        if (destroyed) return;
        try { retire(true); }
        finally {
          // Cleanup remains mandatory if the storage adapter fails.
          if (project) retire(false);
          destroyed = true;
        }
      }
    });
  }
  window.AthenaNativeWorkspaceBridge = Object.freeze({ mount, projectOptions });
})();
