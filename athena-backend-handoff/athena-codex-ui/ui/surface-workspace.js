/* Athena Expanded Multi-Tab Surface Workspace.
 * Integrates inside #ac-research-panel without adding global navigation or menus.
 * Supports multiple open Surface tabs simultaneously, side-by-side comparison,
 * separated shared data selection vs per-tab layout state, and restart restoration. */
(() => {
  'use strict';

  const STORAGE_PREFIX = 'athena:surface-tabs:v1:';

  function esc(value) {
    return String(value ?? '').replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch]));
  }

  function mount(root, slot, options = {}) {
    if (!root || !slot) return null;
    const contract = window.AthenaSurfaceContract;
    const renderer = window.AthenaSurfaceRenderer;
    const mcpHost = window.AthenaMcpAppHost;
    const store = options.surfaceStore || contract?.createSurfaceStore();
    const controller = new AbortController();
    const { signal } = controller;

    let destroyed = false;
    let isOpen = false;
    let compareMode = false;
    let currentConversationId = null;
    let tabs = [];
    let activeTabId = null;
    const mountedViews = new Map();
    const payloadCache = new Map();

    function storageKey(convId) {
      return STORAGE_PREFIX + String(convId || 'default');
    }

    function persistTabs() {
      if (!currentConversationId) return;
      try {
        const serializable = tabs.map(t => {
          if (t.ref?.kind === 'external_app_instance') {
            // Never serialize or clone untrusted external MCP App internal memory.
            return {
              tabId: t.tabId,
              kind: 'external_app_instance',
              server: t.ref.server,
              tool: t.ref.tool,
              title: t.ref.title,
              resourceUri: t.ref.resourceUri,
              mimeType: t.ref.mimeType
            };
          }
          return {
            tabId: t.tabId,
            kind: t.ref?.kind || 'publication_ref',
            artifactId: t.ref?.artifactId || null,
            version: t.ref?.version || null,
            name: t.ref?.name || t.title,
            sha256: t.ref?.sha256 || null,
            mediaType: t.ref?.mediaType || null,
            resultKind: t.resultKind || t.ref?.resultKind || null
          };
        });
        window.localStorage.setItem(storageKey(currentConversationId), JSON.stringify({
          open: isOpen,
          compareMode,
          activeTabId,
          tabs: serializable,
          selections: store?.exportSelections?.() || {}
        }));
      } catch (_) { /* ignore storage errors */ }
    }

    function loadPersistedTabs(convId) {
      if (!convId) return null;
      try {
        const raw = window.localStorage.getItem(storageKey(convId));
        if (!raw) return null;
        const parsed = JSON.parse(raw);
        return parsed && Array.isArray(parsed.tabs) ? parsed : null;
      } catch (_) {
        return null;
      }
    }

    function cleanupMounted() {
      for (const handle of mountedViews.values()) {
        try { handle?.destroy?.(); } catch (_) { /* ignore */ }
      }
      mountedViews.clear();
    }

    function syncRootState() {
      if (isOpen && tabs.length) {
        root.dataset.surfaceWorkspaceOpen = 'true';
        slot.hidden = false;
      } else {
        delete root.dataset.surfaceWorkspaceOpen;
        slot.hidden = true;
      }
      options.onVisibilityChange?.(isOpen && tabs.length > 0);
    }

    function openTab(entry, opts = {}) {
      if (destroyed || !entry) return null;
      const tabId = entry.tabId || (entry.ref?.kind === 'external_app_instance'
        ? 'ext:' + entry.ref.instanceId
        : 'pub:' + (entry.ref?.artifactId || entry.title || Date.now()) + ':' + (entry.ref?.version || '1'));
      const existing = tabs.find(t => t.tabId === tabId);
      if (existing) {
        if (entry.data !== undefined) existing.data = entry.data;
        if (entry.text !== undefined) existing.text = entry.text;
        if (entry.execution !== undefined) existing.execution = entry.execution;
        if (entry.ref) existing.ref = entry.ref;
        if (entry.resultKind) existing.resultKind = entry.resultKind;
        activeTabId = existing.tabId;
      } else {
        tabs.push({
          tabId,
          title: entry.title || entry.ref?.name || 'Surface',
          ref: entry.ref,
          resultKind: entry.resultKind || entry.ref?.resultKind || null,
          data: entry.data ?? null,
          text: entry.text ?? null,
          execution: entry.execution ?? null,
          dashboardSchema: entry.dashboardSchema || null,
          dashboardDataMap: entry.dashboardDataMap || null,
          mcpHtml: entry.mcpHtml || null,
          restoredWithoutLiveHtml: Boolean(entry.restoredWithoutLiveHtml),
          status: entry.status || 'ready'
        });
        activeTabId = tabId;
      }
      if (opts.expand !== false) isOpen = true;
      syncRootState();
      persistTabs();
      render();
      return tabId;
    }

    function closeTab(tabId) {
      tabs = tabs.filter(t => t.tabId !== tabId);
      if (activeTabId === tabId) activeTabId = tabs.at(-1)?.tabId || null;
      if (!tabs.length) isOpen = false;
      if (tabs.length < 2) compareMode = false;
      syncRootState();
      persistTabs();
      render();
    }

    function setOpen(next) {
      isOpen = Boolean(next) && tabs.length > 0;
      syncRootState();
      persistTabs();
      render();
    }

    async function ensureTabData(tab) {
      if (tab.data !== null || tab.text !== null || tab.ref?.kind !== 'publication_ref') return tab.data ?? tab.text;
      const cacheKey = tab.ref.dataVersionKey || tab.ref.uri || tab.tabId;
      if (payloadCache.has(cacheKey)) {
        const cached = payloadCache.get(cacheKey);
        tab.data = cached.data ?? null;
        tab.text = cached.text ?? null;
        if (cached.execution && !tab.execution) tab.execution = cached.execution;
        return tab.data ?? tab.text;
      }
      try {
        if (typeof options.readNativePublication === 'function' && !tab.ref?.uri) {
          const loaded = await options.readNativePublication(tab.ref);
          if (loaded) {
            tab.data = loaded.data ?? null;
            tab.text = loaded.text ?? null;
            if (loaded.execution) tab.execution = loaded.execution;
            if (loaded.resultKind && !tab.resultKind) tab.resultKind = loaded.resultKind;
            payloadCache.set(cacheKey, { data: tab.data, text: tab.text, execution: tab.execution });
            tab.status = 'ready';
            return tab.data ?? tab.text;
          }
        }
        if (!tab.ref?.uri) return null;
        const res = await window.fetch(tab.ref.uri, { credentials: 'same-origin' });
        if (!res.ok) throw new Error('HTTP ' + res.status);
        const media = String(tab.ref.mediaType || '');
        if (media === 'application/json' || String(tab.ref.name || '').endsWith('.json')) {
          const json = await res.json();
          payloadCache.set(cacheKey, { data: json, text: JSON.stringify(json, null, 2) });
          tab.data = json;
        } else {
          const txt = await res.text();
          payloadCache.set(cacheKey, { data: null, text: txt });
          tab.text = txt;
        }
        tab.status = 'ready';
        return tab.data ?? tab.text;
      } catch (err) {
        tab.status = 'load_error';
        tab.error = err?.message || 'Could not load saved artifact bytes.';
        return null;
      }
    }

    function renderPane(paneEl, tab) {
      const viewId = 'workspace-tab:' + tab.tabId;
      if (tab.ref?.kind === 'external_app_instance') {
        if (!mcpHost) { paneEl.textContent = 'MCP Apps Host unavailable.'; return; }
        const handle = mcpHost.mount(paneEl, tab.ref, {
          html: tab.mcpHtml,
          hostPolicy: options.mcpHostPolicy || {},
          loadResource: options.loadMcpResource,
          restoredWithoutLiveHtml: tab.restoredWithoutLiveHtml || (!tab.mcpHtml && !options.loadMcpResource),
          displayMode: 'fullscreen',
          getTheme: () => root.dataset.theme === 'dark' ? 'dark' : 'light',
          onToolCall: options.onMcpToolCall,
          onUiMessage: options.onMcpUiMessage,
          onOpenLink: options.onOpenLink
        });
        mountedViews.set(viewId, handle);
        return;
      }
      if (tab.ref?.kind === 'large_dataset_ref') {
        paneEl.innerHTML = renderer?.renderLargeDatasetCard(tab.ref) || '';
        return;
      }
      if (tab.dashboardSchema) {
        renderer?.renderDynamicDashboard(paneEl, tab.dashboardSchema, tab.dashboardDataMap || new Map());
        return;
      }
      if (tab.status === 'unavailable') {
        paneEl.innerHTML = '<div class="asw-empty"><h4>Artifact version unavailable</h4><p>The host did not report <strong>' + esc(tab.title) + '</strong> in this conversation. No synthetic data is substituted.</p></div>';
        return;
      }
      if (tab.status === 'load_error') {
        paneEl.innerHTML = '<div class="asw-empty"><h4>Could not load published data</h4><p>' + esc(tab.error || 'Artifact fetch failed.') + '</p></div>';
        return;
      }
      if ((tab.resultKind === 'csv-statistics' || tab.resultKind === 'rc-step-response') && tab.data) {
        const handle = renderer?.mountInteractiveSurface(paneEl, {
          pubRef: tab.ref,
          resultKind: tab.resultKind,
          data: tab.data,
          viewId,
          store,
          onAskBot: (ref, sel) => options.onAskBot?.(ref, sel),
          onRerun: (ref, sel) => options.onRerun?.(ref, sel)
        });
        if (handle) mountedViews.set(viewId, handle);
        return;
      }
      const needsLoad = (tab.ref?.uri || typeof options.readNativePublication === 'function')
        && tab.data === null && tab.text === null
        && !['image/png', 'image/svg+xml'].includes(tab.ref?.mediaType || '');
      if (needsLoad) {
        paneEl.innerHTML = '<div class="asw-loading">Loading verified publication <strong>' + esc(tab.title) + '</strong>…</div>';
        void ensureTabData(tab).then(() => {
          if (!destroyed && tabs.some(t => t.tabId === tab.tabId)) render();
        });
        return;
      }
      const eng = window.AthenaEngineeringRenderers;
      if (eng && tab.ref?.kind === 'publication_ref') {
        const handle = eng.mountEngineeringSurface(paneEl, {
          pubRef: tab.ref,
          data: tab.data,
          text: tab.text,
          execution: tab.execution,
          viewId,
          store,
          onAskBot: (ref, sel) => options.onAskBot?.(ref, sel),
          onRerun: (ref, sel) => options.onRerun?.(ref, sel),
          onEngineeringSubmit: payload => options.onEngineeringSubmit?.(payload),
          onSaveOriginal: ref => options.onSaveOriginal?.(ref),
          loadBinaryFigure: options.loadBinaryFigure
        });
        if (handle) mountedViews.set(viewId, handle);
        return;
      }
      paneEl.innerHTML = '<div class="asw-empty"><h4>' + esc(tab.title) + '</h4>'
        + (renderer ? renderer.verificationBadgeHTML(tab.ref?.verificationState) : '')
        + '<p class="asr-muted">Version ' + esc(tab.ref?.version || '1') + ' · ' + esc(tab.ref?.mediaType || 'application/octet-stream') + '</p>'
        + (tab.ref?.uri ? '<a class="asr-btn" href="' + esc(tab.ref.uri) + '" download>Download verified file</a>' : '')
        + '</div>';
    }

    function render() {
      if (destroyed) return;
      cleanupMounted();
      if (!isOpen || !tabs.length) {
        slot.replaceChildren();
        return;
      }
      const active = tabs.find(t => t.tabId === activeTabId) || tabs[0];
      activeTabId = active.tabId;
      const secondary = compareMode && tabs.length >= 2
        ? (tabs.find(t => t.tabId !== active.tabId) || null)
        : null;

      slot.innerHTML = '<div class="asw-shell" data-asw-compare="' + Boolean(secondary) + '">'
        + '<header class="asw-tabbar" role="tablist" aria-label="Open research surfaces">'
        + '<div class="asw-tabs">'
        + tabs.map(tab => {
          const selected = tab.tabId === active.tabId;
          const ver = tab.ref?.version ? contract.shortVersionLabel(tab.ref.version) : tab.ref?.kind === 'external_app_instance' ? 'MCP App' : '';
          return '<div class="asw-tab-wrap' + (selected ? ' is-active' : '') + '">'
            + '<button type="button" role="tab" class="asw-tab cursor-interaction" aria-selected="' + selected + '" data-asw-tab="' + esc(tab.tabId) + '">'
            + '<span>' + esc(tab.title) + '</span>'
            + (ver ? '<em class="asw-tab-ver" title="' + esc(tab.ref?.version || ver) + '">' + esc(ver) + '</em>' : '')
            + '</button>'
            + '<button type="button" class="asw-tab-close cursor-interaction" data-asw-close="' + esc(tab.tabId) + '" aria-label="Close ' + esc(tab.title) + '">×</button>'
            + '</div>';
        }).join('')
        + '</div>'
        + '<div class="asw-bar-actions">'
        + (tabs.length >= 2 ? '<button type="button" class="asr-btn-sm cursor-interaction" data-asw-action="toggle-compare" aria-pressed="' + Boolean(secondary) + '">' + (secondary ? 'Single pane' : 'Compare side-by-side') + '</button>' : '')
        + '<button type="button" class="asr-btn-sm cursor-interaction" data-asw-action="exit-workspace">Split Chat View</button>'
        + '</div></header>'
        + '<div class="asw-panes">'
        + '<div class="asw-pane" data-asw-pane="primary"></div>'
        + (secondary ? '<div class="asw-pane asw-pane-secondary" data-asw-pane="secondary"></div>' : '')
        + '</div></div>';

      const primaryEl = slot.querySelector('[data-asw-pane="primary"]');
      if (primaryEl) renderPane(primaryEl, active);
      if (secondary) {
        const secondaryEl = slot.querySelector('[data-asw-pane="secondary"]');
        if (secondaryEl) renderPane(secondaryEl, secondary);
      }
    }

    /**
     * Reconciles persisted Surface tabs against a live host workspace snapshot
     * (including after real host restart + browser reload).
     */
    function syncWithSnapshot(snapshot, resolvePublicationRef) {
      if (destroyed || !snapshot) return;
      const convId = snapshot.sessionId || null;
      if (convId && convId !== currentConversationId) {
        currentConversationId = convId;
        tabs = [];
        activeTabId = null;
        isOpen = false;
        compareMode = false;
        const saved = loadPersistedTabs(convId);
        if (saved?.tabs?.length) {
          for (const item of saved.tabs) {
            if (item.kind === 'external_app_instance' && item.resourceUri?.startsWith('ui://')) {
              const extRef = contract.createExternalAppInstance({
                server: item.server,
                tool: item.tool,
                title: item.title,
                resourceUri: item.resourceUri,
                mimeType: item.mimeType
              });
              tabs.push({ tabId: item.tabId, title: item.title, ref: extRef, restoredWithoutLiveHtml: true, status: 'ready' });
            } else {
              const resolved = resolvePublicationRef?.(item.artifactId, item.version, item.sha256);
              tabs.push({
                tabId: item.tabId,
                title: resolved?.ref?.name || item.name || 'Artifact',
                ref: resolved?.ref || contract.createPublicationRef({
                  projectId: snapshot.projectId, sessionId: convId,
                  artifactId: item.artifactId, name: item.name, version: item.version,
                  sha256: item.sha256, mediaType: item.mediaType
                }),
                resultKind: resolved?.resultKind || item.resultKind || null,
                data: null,
                text: null,
                execution: resolved?.execution || null,
                status: resolved ? 'ready' : 'unavailable'
              });
            }
          }
          if (saved.selections && typeof saved.selections === 'object') {
            store?.restoreSelections?.(saved.selections);
          }
          activeTabId = saved.activeTabId || tabs[0]?.tabId || null;
          compareMode = Boolean(saved.compareMode) && tabs.length >= 2;
          isOpen = Boolean(saved.open) && tabs.length > 0;
        }
        syncRootState();
        render();
        return;
      }

      // Re-bind any previously unavailable restored tabs once host hydration arrives
      let changed = false;
      for (const tab of tabs) {
        if (tab.ref?.kind === 'publication_ref' && tab.ref.artifactId) {
          const resolved = resolvePublicationRef?.(tab.ref.artifactId, tab.ref.version, tab.ref.sha256);
          if (resolved && (tab.status === 'unavailable' || tab.ref.uri !== resolved.ref.uri || tab.ref.verificationState !== resolved.ref.verificationState)) {
            tab.ref = resolved.ref;
            tab.resultKind = resolved.resultKind || tab.resultKind;
            tab.execution = resolved.execution || tab.execution;
            tab.title = resolved.ref.name;
            tab.status = 'ready';
            changed = true;
          }
        }
      }
      if (changed) {
        syncRootState();
        render();
      }
    }

    const storeOff = store ? store.subscribe(change => {
      if (!destroyed && change.kind === 'selection') persistTabs();
    }) : () => {};

    slot.addEventListener('click', event => {
      if (destroyed) return;
      const tabBtn = event.target.closest('[data-asw-tab]');
      if (tabBtn && slot.contains(tabBtn)) {
        activeTabId = tabBtn.dataset.aswTab;
        persistTabs();
        render();
        return;
      }
      const closeBtn = event.target.closest('[data-asw-close]');
      if (closeBtn && slot.contains(closeBtn)) {
        closeTab(closeBtn.dataset.aswClose);
        return;
      }
      const actionBtn = event.target.closest('[data-asw-action]');
      if (actionBtn && slot.contains(actionBtn)) {
        const act = actionBtn.dataset.aswAction;
        if (act === 'toggle-compare') { compareMode = !compareMode; persistTabs(); render(); }
        else if (act === 'exit-workspace') { setOpen(false); }
      }
    }, { signal });

    return Object.freeze({
      openTab,
      closeTab,
      setOpen,
      isOpen: () => isOpen && tabs.length > 0,
      getTabs: () => tabs.map(t => ({ tabId: t.tabId, title: t.title, ref: t.ref, status: t.status })),
      getStore: () => store,
      syncWithSnapshot,
      destroy() {
        destroyed = true;
        storeOff();
        cleanupMounted();
        controller.abort();
        delete root.dataset.surfaceWorkspaceOpen;
        slot.replaceChildren();
      }
    });
  }

  window.AthenaSurfaceWorkspace = Object.freeze({ mount });
})();
