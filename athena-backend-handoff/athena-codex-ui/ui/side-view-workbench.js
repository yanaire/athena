/* Chat handoff: dispatch athena:open-side-view with {tab, payload}.
 * Browser payloads may pin a discovery edition. Canvas accepts {artifact} or
 * {pubRef, data, text, execution}. Output and research events never execute commands.
 */
(() => {
  'use strict';

  const tabs = {browser: 'Browser Use', paper: 'Paper', workflow: 'Workflow', terminal: 'Terminal', canvas: 'Canvas'};
  const widthKey = 'athena.ui.side-view-width.v1';
  const toggleSelector = '#ac-panel-toggle, [data-side-view-toggle]';
  const el = (tag, text, cls) => {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (cls) node.className = cls;
    return node;
  };
  const list = value => Array.isArray(value) ? value : [];
  const describe = value => typeof value === 'object' && value !== null ? JSON.stringify(value, null, 2) : String(value ?? '');
  const errorText = e => e?.message || String(e);
  const note = text => el('p', text, 'sv-note');
  const hostState = () => window.AthenaApp?.getState?.() || {};
  const workspace = state => state.workspace || state;
  const browserIpc = () => {
    const adapter = window.AthenaNativeBrowser;
    if (typeof adapter?.invoke === 'function') return (command, args) => adapter.invoke(command, args);
    const core = window.__TAURI__?.core;
    if (core?.invoke) return (command, args) => core.invoke('native_' + command, args);
  };
  const editionPin = ref => ref && typeof ref.name === 'string' && ref.name && Number.isSafeInteger(ref.version)
    && ref.version > 0 && /^[a-f\d]{64}$/i.test(ref.sha256) ? {name: ref.name, version: ref.version, sha256: ref.sha256} : null;
  let drawer, root, active = 'browser', visible = false, opener, preferred = 560;
  let state, canvasHandle, readerHandle, drag, scopeObserver, layoutObserver, terminalFrame, listenStarted = false;
  const q = selector => drawer.querySelector(selector);
  const byId = id => q('#sv-' + id);
  const blank = (projectId, sessionId) => ({
    projectId, sessionId, history: [], position: -1, actions: [], captures: [], refs: [], edition: null,
    allowlist: null, navigating: false, entries: [], running: false, nodes: [], edges: [], selected: null,
    workflowLoaded: false, observedAt: new Map(), receivedSeq: new Set(), processEntries: new Map()
  });
  function syncScope(app = hostState()) {
    const snapshot = workspace(app);
    const projectId = Object.hasOwn(snapshot,'projectId') ? snapshot.projectId : root?.dataset.projectId || null;
    const sessionId = Object.hasOwn(snapshot,'sessionId') ? snapshot.sessionId : root?.dataset.sessionId || null;
    if (state && state.projectId === projectId && state.sessionId === sessionId) return state;
    state = blank(projectId, sessionId);
    if (drawer) {
      byId('url').value = byId('command').value = '';
      byId('action').value = 'navigate';
      byId('selector').value = byId('type-text').value = '';
      byId('live-result').replaceChildren();
      resetPaper();
      if (active === 'paper') paintPaper();
      liveControls();
      byId('terminal-status').textContent = byId('workflow-status').textContent = '';
      byId('editions').hidden = true;
      byId('edition').replaceChildren();
      byId('filter').value = 'all';
      browserStatus();
      paintBrowser();
      paintWorkflow();
      paintTerminal();
      paintCanvas(null);
    }
    return state;
  }
  const current = s => syncScope() === s;
  const matchesScope = (data, s) => (!data?.projectId || data.projectId === s.projectId)
    && (!data?.sessionId || data.sessionId === s.sessionId);

  function observeWorkspace() {
    scopeObserver?.disconnect();
    if (typeof MutationObserver !== 'function') return;
    scopeObserver = new MutationObserver(() => {
      const app = hostState(), old = state, s = syncScope(app);
      if (!visible) return;
      const snapshot = workspace(app);
      if (active === 'terminal') { syncTerminalSnapshot(snapshot); terminalControls(app); }
      if (active === 'workflow') {
        if (s !== old) loadWorkflow();
        else syncTaskSnapshot(snapshot);
      }
      if (active === 'browser') discoverReferences(snapshot);
    });
    // Both desktop and hosted shells publish these attributes when projecting workspace updates.
    scopeObserver.observe(root, {attributes:true, attributeFilter:['data-project-id','data-session-id','data-session-bound']});
  }

  function mount(target = document.querySelector('#athena-codex') || document.body) {
    if (!target?.append) throw new TypeError('A workbench host element is required.');
    if (drawer) {
      if (target !== root) {
        delete root.dataset.svOpen;
        delete root.dataset.svResizing;
        root.style.removeProperty('--sv-width');
        root = target;
        root.append(drawer);
        syncScope();
        observeWorkspace();
        observeLayout();
        setWidth(preferred);
      }
      return api;
    }
    root = target;
    drawer = el('aside', null, 'sv-workbench');
    drawer.id = 'athena-side-view';
    drawer.inert = true;
    drawer.setAttribute('aria-label', 'Engineering workbench');
    drawer.setAttribute('aria-hidden', 'true');
    drawer.innerHTML = `
      <div class="sv-grip" role="separator" aria-label="Resize workbench" aria-controls="athena-side-view" aria-orientation="vertical" tabindex="0"></div>
      <header class="sv-head"><h2>Workbench</h2><button type="button" id="sv-close" aria-label="Close workbench" title="Close workbench">×</button></header>
      <div class="sv-tabs" role="tablist" aria-label="Workbench views"></div>
      <section id="sv-browser" class="sv-page" role="tabpanel">
        <form id="sv-address"><label for="sv-url">URL</label><div class="sv-row"><input id="sv-url" type="text" inputmode="url" autocomplete="off" spellcheck="false" placeholder="https://…" aria-describedby="sv-allowed"><button class="sv-primary" type="submit">Open Native</button></div></form>
        <p id="sv-allowed" class="sv-note"></p>
        <div class="sv-tools" role="group" aria-label="Address history"><button id="sv-back" title="Reopen previous address">Back</button><button id="sv-forward" title="Reopen next address">Forward</button><button id="sv-reload" title="Reopen current address in Athena Browser">Reload</button></div>
        <h3>Live Chromium</h3>
        <p class="sv-note" id="sv-live-note"></p>
        <div class="sv-tools" style="margin-block:8px"><label for="sv-action">Action</label><select id="sv-action"><option value="navigate">Navigate</option><option value="screenshot">Screenshot</option><option value="click">Click</option><option value="type">Type</option></select></div>
        <div id="sv-selector-row" hidden><label for="sv-selector">CSS selector</label><div class="sv-row"><input id="sv-selector" maxlength="512" autocomplete="off" spellcheck="false" placeholder="#search"></div></div>
        <div id="sv-type-row" hidden><label for="sv-type-text">Text to enter</label><div class="sv-row"><input id="sv-type-text" autocomplete="off" maxlength="4096"></div></div>
        <div class="sv-tools"><button id="sv-run-browser">Run Browser Use</button><button id="sv-extract">Extract Paper → Reader</button></div>
        <p class="sv-status" id="sv-browser-status" role="status"></p>
        <div id="sv-live-result"></div>
        <h3>Agent activity</h3><ol id="sv-actions" class="sv-list"></ol>
        <h3>Captured references</h3><label id="sv-editions" hidden>Discovery edition <select id="sv-edition"></select></label><ul id="sv-refs" class="sv-list"></ul>
      </section>
      <section id="sv-paper" class="sv-page" role="tabpanel" hidden><div id="sv-reader"></div></section>
      <section id="sv-workflow" class="sv-page" role="tabpanel" hidden>
        <h3>Research workflow</h3><p id="sv-workflow-status" class="sv-note" role="status"></p>
        <div id="sv-graph"></div><div id="sv-inspect"></div>
      </section>
      <section id="sv-terminal" class="sv-page" role="tabpanel" hidden>
        <div class="sv-tools"><label for="sv-filter">Filter output</label><select id="sv-filter"><option value="all">All</option><option value="stdout">stdout</option><option value="stderr">stderr</option><option value="receipt">Receipts</option></select>
        <button id="sv-copy">Copy</button><button id="sv-clear">Clear</button></div>
        <div id="sv-log" role="log" aria-label="Terminal output" tabindex="0"></div>
        <form id="sv-shell"><label for="sv-command">Command</label><div class="sv-row"><input id="sv-command" autocomplete="off" spellcheck="false"><button type="submit" class="sv-primary">Run</button></div></form>
        <p id="sv-terminal-status" class="sv-status" role="status"></p>
      </section>
      <section id="sv-canvas" class="sv-page" role="tabpanel" hidden><div id="sv-artifact"></div></section>`;
    for (const [key, name] of Object.entries(tabs)) {
      const button = el('button', name);
      button.type = 'button';
      button.id = 'sv-tab-' + key;
      button.setAttribute('role', 'tab');
      button.setAttribute('aria-controls', 'sv-' + key);
      byId(key).setAttribute('aria-labelledby', button.id);
      byId(key).tabIndex = 0;
      button.addEventListener('click', () => setTab(key));
      q('.sv-tabs').append(button);
    }
    root.append(drawer);
    try {
      const saved = Number(window.localStorage.getItem(widthKey));
      if (saved > 0 && Number.isFinite(saved)) preferred = saved;
    } catch { /* Storage is optional in standalone previews. */ }
    syncScope();
    setTab(active);
    setWidth(preferred);
    byId('close').addEventListener('click', close);
    byId('address').addEventListener('submit', e => { e.preventDefault(); if (e.isTrusted) navigate(byId('url').value); });
    byId('action').addEventListener('change', liveControls);
    byId('run-browser').addEventListener('click', e => { if (e.isTrusted) runBrowserUse(byId('action').value); });
    byId('extract').addEventListener('click', e => { if (e.isTrusted) runBrowserUse('extract_paper'); });
    for (const [id, delta] of [['back', -1], ['forward', 1], ['reload', 0]]) {
      byId(id).addEventListener('click', e => {
        if (!e.isTrusted) return;
        const s = syncScope(), position = s.position + delta;
        if (s.history[position]) navigate(s.history[position], position);
      });
    }
    byId('filter').addEventListener('change', paintTerminal);
    byId('edition').addEventListener('change', () => {
      const s = syncScope();
      const ref = s.discoveries?.[byId('edition').selectedIndex - 1];
      if (ref) loadReferences(ref);
      else { s.edition = null; s.refs = []; paintBrowser(); browserStatus(); }
    });
    byId('clear').addEventListener('click', () => { syncScope().entries = []; paintTerminal(); });
    byId('copy').addEventListener('click', copyOutput);
    byId('shell').addEventListener('submit', e => { e.preventDefault(); if (e.isTrusted) runCommand(); });
    q('.sv-tabs').addEventListener('keydown', e => {
      const keys = Object.keys(tabs), i = keys.indexOf(active);
      const key = {ArrowLeft: keys[(i + keys.length - 1) % keys.length], ArrowRight: keys[(i + 1) % keys.length], Home: keys[0], End: keys.at(-1)}[e.key];
      if (key) { e.preventDefault(); setTab(key); byId('tab-' + key).focus(); }
    });
    bindResize();
    observeLayout();
    observeWorkspace();
    subscribeNative();
    return api;
  }
  function ensure() { if (!drawer) mount(); return syncScope(); }
  function open(tab = active, payload) {
    const s = ensure();
    if (!Object.hasOwn(tabs, tab) || !matchesScope(payload, s)) return;
    if (!visible) {
      opener = document.activeElement;
      if (root.dataset.panelOpen === 'true') {
        if (window.AthenaApp?.closePanel) window.AthenaApp.closePanel();
        else root.querySelector('#ac-panel-toggle')?.click();
      }
    }
    visible = true;
    drawer.inert = false;
    drawer.dataset.open = 'true';
    drawer.setAttribute('aria-hidden', 'false');
    syncToggle();
    setWidth(preferred, true);
    setTab(tab);
    if (tab === 'browser' && payload) {
      if (Object.hasOwn(payload, 'allowlist')) {
        s.allowlist = list(payload.allowlist).filter(v => typeof v === 'string').map(v => v.toLowerCase());
        byId('live-result').replaceChildren();
        browserStatus();
      }
      if (typeof payload.url === 'string') byId('url').value = payload.url;
      if (Object.hasOwn(payload, 'edition')) loadReferences(payload.edition);
      paintBrowser();
    }
    if (tab === 'workflow' && payload) updateWorkflow(payload.dag || payload);
    if (tab === 'canvas' && payload) paintCanvas(payload.artifact ?? payload);
    byId('tab-' + tab).focus({preventScroll: true});
  }
  function setTab(tab) {
    if (!Object.hasOwn(tabs, tab)) return;
    if (!drawer) mount();
    syncScope();
    active = tab;
    for (const key of Object.keys(tabs)) {
      const selected = key === tab, button = byId('tab-' + key);
      button.setAttribute('aria-selected', String(selected));
      button.tabIndex = selected ? 0 : -1;
      byId(key).hidden = !selected;
    }
    if (tab === 'workflow' && visible) loadWorkflow();
    if (tab === 'browser' && visible) discoverReferences(workspace(hostState()));
    if (tab === 'browser') liveControls();
    if (tab === 'paper' && !readerHandle && (window.AthenaPaperReader?.mount || !byId('reader').hasChildNodes())) paintPaper();
    if (tab === 'terminal') { syncTerminalSnapshot(workspace(hostState())); terminalControls(); paintTerminal(); }
  }
  function close() {
    if (!visible) return;
    visible = false;
    drag = null;
    delete root.dataset.svResizing;
    root.dataset.svOpen = 'false';
    root.style.removeProperty('--sv-width');
    drawer.dataset.open = 'false';
    drawer.setAttribute('aria-hidden', 'true');
    drawer.inert = true;
    syncToggle();
    (opener?.isConnected && opener !== document.body ? opener : document.querySelector(toggleSelector))?.focus({preventScroll: true});
  }
  function toggle() { if (visible) close(); else open(); }
  function syncToggle() {
    for (const button of document.querySelectorAll(toggleSelector)) {
      const legacyOpen = !visible && button.id === 'ac-panel-toggle' && root.dataset.panelOpen === 'true';
      const expanded = visible || legacyOpen;
      button.setAttribute('aria-expanded', String(expanded));
      button.setAttribute('aria-pressed', String(expanded));
      button.setAttribute('aria-controls', legacyOpen ? 'ac-research-panel' : drawer.id);
      button.setAttribute('aria-label', expanded ? 'Close side view' : 'Open side view');
      if (button.hasAttribute('data-morph-tooltip')) button.dataset.morphTooltip = button.getAttribute('aria-label');
    }
  }
  function setWidth(width, opening = false) {
    if (!drawer) return;
    const desktop = window.matchMedia('(min-width: 900px)').matches;
    const viewport = document.documentElement.clientWidth || window.innerWidth;
    const stage = root.querySelector(':scope > .ac-stage');
    // Leave room for the composer, including when the project sidebar is expanded.
    const available = desktop && stage ? Math.max(0, stage.clientWidth - 320) : viewport;
    const max = Math.min(1200, available), min = Math.min(320, max);
    const px = Math.round(Math.min(max, Math.max(min, width)));
    drawer.style.width = px + 'px';
    if (visible && desktop && !opening && root.style.getPropertyValue('--sv-width') !== px + 'px') root.dataset.svResizing = 'true';
    root.dataset.svOpen = String(visible && desktop);
    if (visible && desktop) root.style.setProperty('--sv-width', px + 'px');
    else root.style.removeProperty('--sv-width');
    const header = root.querySelector('.ac-header')?.getBoundingClientRect();
    const origin = desktop ? root.getBoundingClientRect().top : 0;
    drawer.style.top = (header ? Math.max(0, header.bottom - origin) : 0) + 'px';
    const grip = q('.sv-grip');
    for (const [key, value] of Object.entries({min, max, now: px})) grip.setAttribute('aria-value' + key, String(value));
    return px;
  }
  function saveWidth(px) {
    preferred = px;
    try { window.localStorage.setItem(widthKey, String(px)); } catch { /* Optional storage. */ }
  }
  function observeLayout() {
    layoutObserver?.disconnect();
    const stage = root.querySelector(':scope > .ac-stage');
    if (stage && typeof ResizeObserver === 'function') {
      layoutObserver = new ResizeObserver(() => { if (!drag) setWidth(preferred); });
      layoutObserver.observe(stage);
    }
  }
  function bindResize() {
    const grip = q('.sv-grip');
    grip.addEventListener('pointerdown', e => {
      if (e.button !== 0 || e.isPrimary === false) return;
      e.preventDefault();
      grip.focus();
      drag = {id: e.pointerId, x: e.clientX, width: drawer.getBoundingClientRect().width};
      root.dataset.svResizing = 'true';
      grip.setPointerCapture(e.pointerId);
    });
    grip.addEventListener('pointermove', e => {
      if (drag?.id === e.pointerId) setWidth(drag.width + drag.x - e.clientX);
    });
    grip.addEventListener('pointerup', e => {
      if (drag?.id !== e.pointerId) return;
      saveWidth(setWidth(drag.width + drag.x - e.clientX));
      drag = null;
    });
    grip.addEventListener('lostpointercapture', () => {
      if (drag) setWidth(preferred);
      drag = null;
    });
    grip.addEventListener('keydown', e => {
      const width = drawer.getBoundingClientRect().width;
      const next = {ArrowLeft: width + 16, ArrowRight: width - 16, Home: 0, End: 1200}[e.key];
      if (next != null) { e.preventDefault(); saveWidth(setWidth(next)); }
    });
    window.addEventListener('resize', () => setWidth(preferred));
  }

  function address(raw) {
    if (typeof raw !== 'string' || !/^https?:\/\//i.test(raw.trim()) || /[\u0000-\u001f\u007f\\]/.test(raw)) return null;
    try {
      const url = new URL(raw.trim()), host = url.hostname.toLowerCase();
      if (url.username || url.password || ['ipc.localhost', 'tauri.localhost', 'asset.localhost'].includes(host.replace(/\.$/, ''))) return null;
      // Match the literal authority too: URL canonicalizes aliases such as 127.1 to 127.0.0.1.
      if (url.protocol !== 'https:' && !/^http:\/\/(?:localhost|127\.0\.0\.1)(?=[:/?#]|$)/i.test(raw.trim())) return null;
      if (state.allowlist && !state.allowlist.includes(host)) return null;
      return url.href;
    } catch { return null; }
  }
  function browserStatus(message) {
    byId('browser-status').textContent = message ?? (browserIpc()
      ? 'Approved references open in Athena Browser.' : 'Standalone preview · Native browser disconnected.');
  }
  function liveControls() {
    const action = byId('action').value, desktop = typeof window.__TAURI__?.core?.invoke === 'function';
    byId('selector-row').hidden = action !== 'click' && action !== 'type';
    byId('type-row').hidden = action !== 'type';
    byId('live-note').textContent = desktop
      ? 'Each action starts in a fresh Chromium page. Use a supported academic URL or a local HTTP page.'
      : 'Live browser actions require the Athena desktop app.';
    for (const id of ['run-browser', 'extract', 'action', 'selector', 'type-text'])
      byId(id).disabled = !desktop || !!state.livePending;
  }
  async function runBrowserUse(action, raw = byId('url').value) {
    const s = syncScope(), url = address(raw), core = window.__TAURI__?.core;
    if (s.livePending || typeof core?.invoke !== 'function') return;
    if (!url) { browserStatus('Address blocked. Check the scheme and allowed hosts.'); return; }
    const request = {action, url};
    const allowlist = s.allowlist;
    if (allowlist) request.allowedHosts = allowlist;
    if (action === 'click' || action === 'type') {
      request.selector = byId('selector').value.trim();
      if (!request.selector) { browserStatus('Enter a CSS selector for this action.'); byId('selector').focus(); return; }
      if (action === 'type') request.text = byId('type-text').value;
    }
    s.livePending = true;
    liveControls();
    byId('live-result').replaceChildren();
    browserStatus('Running Chromium…');
    try {
      const result = await core.invoke('browser_use_execute_action', {request});
      if (!current(s) || allowlist !== s.allowlist) return;
      if (result?.ok !== true) {
        browserStatus(result?.blocked === 'captcha_detected' ? 'Stopped at a CAPTCHA or anti-bot challenge.'
          : result?.error || result?.blocked || 'Browser action failed.');
        return;
      }
      if (!address(result.url)) throw Error('Browser returned an address outside this workspace’s allowed hosts.');
      paintLiveResult(result, s, allowlist);
      pushBrowserAction({type:action, url:result.url, title:result.title, status:'Completed'});
      browserStatus('Captured in Chromium.');
      if (action === 'extract_paper' && result.paper && visible && active === 'browser') openPaper(result, s);
    } catch (e) { if (current(s) && allowlist === s.allowlist) browserStatus(errorText(e)); }
    finally { s.livePending = false; if (current(s)) liveControls(); }
  }
  function paintLiveResult(result, s, allowlist) {
    const stage = byId('live-result');
    stage.replaceChildren(el('h3', result.title || 'Browser capture'), note(result.url));
    if (result.screenshotBase64) {
      const image = el('img');
      image.alt = 'Chromium screenshot of ' + (result.title || result.url);
      image.style.width = '100%';
      image.src = 'data:image/png;base64,' + result.screenshotBase64;
      stage.append(image);
    }
    stage.append(el('pre', result.textExcerpt));
    const tools = el('div', null, 'sv-tools'), reader = el('button', 'Open in Paper Reader');
    reader.addEventListener('click', e => {
      if (!e.isTrusted || !current(s) || allowlist !== s.allowlist) return;
      if (result.paper) openPaper(result, s);
      else runBrowserUse('extract_paper', result.url);
    });
    tools.append(reader);
    stage.append(tools);
    const links = list(result.links).filter(link => address(link?.url));
    if (links.length) {
      const items = el('ul', null, 'sv-list');
      for (const link of links) {
        const item = el('li'), button = el('button', link.text || link.url);
        button.addEventListener('click', e => {
          if (!e.isTrusted || !current(s) || s.livePending || allowlist !== s.allowlist) return;
          byId('url').value = link.url;
          runBrowserUse('navigate', link.url);
        });
        item.append(button, note(link.url));
        items.append(item);
      }
      stage.append(el('h3', 'Links'), items);
    }
  }
  function openPaper(result, s) {
    const paper = {...result.paperMeta, ...result.paper};
    s.paper = paper;
    if (!readerHandle) byId('reader').replaceChildren();
    open('paper');
    window.dispatchEvent(new CustomEvent('athena:open-paper-reader', {detail:{paper, projectId:s.projectId, sessionId:s.sessionId}}));
  }
  function resetPaper() {
    readerHandle?.dispose?.();
    readerHandle = null;
    byId('reader').replaceChildren();
  }
  function paintPaper() {
    const host = byId('reader'), {paper, projectId, sessionId} = state;
    if (typeof window.AthenaPaperReader?.mount === 'function') {
      try {
        host.replaceChildren();
        readerHandle = window.AthenaPaperReader.mount(host, {paper, projectId, sessionId});
        return;
      } catch (e) { host.replaceChildren(note('Paper Reader could not open · ' + errorText(e))); }
    }
    if (!paper) { host.append(note('Extract a paper from the Browser Use tab to read it here.')); return; }
    host.append(el('h2', paper.title || 'Extracted paper'), note(list(paper.authors).join(', ')), note(paper.url));
    if (paper.abstract) host.append(el('h3', 'Abstract'), el('p', paper.abstract));
    for (const section of list(paper.sections)) host.append(el('h3', section.heading), el('p', section.text));
  }
  async function navigate(raw, position = null, saved = null) {
    const s = syncScope(), url = address(raw), invoke = browserIpc();
    if (!url) { browserStatus('Address blocked. Check the scheme and allowed hosts.'); return; }
    if (!invoke || !s.projectId) { browserStatus(invoke ? 'Select a project to open an address.' : 'Standalone preview · Address was not opened.'); return; }
    if (s.navigating) return;
    const pin = s.edition;
    s.navigating = true;
    paintBrowser();
    browserStatus('Waiting for native confirmation…');
    try {
      const target = saved ? {kind: 'saved', ...pin, index: saved.index} : {kind: 'typed', address: url};
      const confirmed = await invoke('browser_open', {projectId: s.projectId, target});
      if (!current(s) || (saved && pin !== s.edition)) return;
      if (confirmed !== true) { browserStatus(confirmed === false ? 'Opening cancelled.' : 'Native navigation was not confirmed.'); return; }
      if (position == null) {
        s.history.splice(s.position + 1);
        s.position = s.history.push(url) - 1;
      } else s.position = position;
      byId('url').value = url;
      pushBrowserAction({type: 'navigate', url, status: 'Opened'});
      browserStatus('Opened in Athena Browser.');
    } catch (e) { if (current(s)) browserStatus(errorText(e)); }
    finally { s.navigating = false; if (current(s)) paintBrowser(); }
  }
  function pushBrowserAction(action) {
    const s = ensure();
    if (!action || !matchesScope(action, s)) return;
    for (const ref of list(action.references || (action.reference ? [action.reference] : []))) {
      if (typeof ref?.title !== 'string' || !matchesScope(ref, s)) continue;
      const url = address(ref.address || ref.url);
      if (!s.captures.some(r => r.title === ref.title && r.url === url)) s.captures.push({title:ref.title,url});
      if (s.captures.length > 300) s.captures.shift();
    }
    s.actions.push(action);
    if (s.actions.length > 300) s.actions.shift();
    paintBrowser();
  }
  function paintBrowser() {
    const s = state;
    byId('allowed').textContent = 'HTTPS · HTTP on localhost or 127.0.0.1' + (s.allowlist ? ' · Allowed hosts: ' + (s.allowlist.join(', ') || 'None') : '');
    byId('back').disabled = s.navigating || s.position < 1;
    byId('forward').disabled = s.navigating || s.position + 1 >= s.history.length;
    byId('reload').disabled = s.navigating || s.position < 0;
    byId('address').querySelector('button').disabled = s.navigating;
    byId('actions').replaceChildren(...s.actions.slice().reverse().map(a => {
      const item = el('li');
      item.append(el('strong', String(a.type || a.kind || a.action || 'Activity').replace(/_/g, ' ')),
        el('span', [a.title, a.detail || a.message, a.url, a.status].filter(Boolean).map(describe).join(' · ')));
      return item;
    }));
    if (!s.actions.length) byId('actions').append(el('li', 'No browser actions received.', 'sv-empty'));
    byId('refs').replaceChildren(...s.refs.map(record => {
      const item = el('li');
      item.append(el('strong', record.title || 'Untitled reference'));
      if (record.address) item.append(el('span', record.address));
      const controls = el('div', null, 'sv-tools');
      if (record.address && address(record.address)) {
        const openRef = el('button', 'Open reference');
        openRef.addEventListener('click', e => { if (e.isTrusted && current(s)) navigate(record.address, null, record); });
        controls.append(openRef);
      }
      if (record.pdf_available && s.sessionId) {
        const capture = el('button', 'Capture PDF');
        capture.disabled = record.pending === true;
        capture.addEventListener('click', e => { if (e.isTrusted && current(s)) capturePdf(record); });
        controls.append(capture);
      }
      item.append(controls);
      return item;
    }));
    for (const ref of s.captures) {
      const row = el('li');
      row.append(el('strong', ref.title));
      if (ref.url) row.append(el('span', ref.url));
      byId('refs').append(row);
    }
    if (!s.refs.length && !s.captures.length) byId('refs').append(el('li', 'No captured references.', 'sv-empty'));
  }
  async function loadReferences(ref) {
    const s = syncScope(), pin = editionPin(ref), invoke = browserIpc();
    s.edition = pin;
    s.refs = [];
    byId('edition').selectedIndex = 1 + list(s.discoveries).findIndex(r => pin && r.name === pin.name && r.version === pin.version && r.sha256 === pin.sha256);
    paintBrowser();
    if (!pin || !matchesScope(ref, s) || (ref.project && ref.project !== s.projectId)) { s.edition = null; browserStatus('A pinned discovery edition is required.'); return; }
    if (!invoke || !s.projectId) { browserStatus(); return; }
    browserStatus('Loading saved references…');
    try {
      const records = await invoke('browser_references', {projectId: s.projectId, ...pin});
      if (!current(s) || s.edition !== pin) return;
      if (!Array.isArray(records) || records.length > 20 || records.some((r, i) => r?.index !== i || typeof r.title !== 'string'
        || (r.address != null && typeof r.address !== 'string'))) throw Error('Invalid saved references.');
      s.refs = records.map(r => ({...r, pending: false}));
      paintBrowser();
      browserStatus('Loaded ' + records.length + ' saved references.');
    } catch (e) { if (current(s) && s.edition === pin) browserStatus(errorText(e)); }
  }
  function discoverReferences(snapshot) {
    const s = state;
    const refs = list(snapshot.artifacts).map(a => a.receipt || a).filter(r => editionPin(r)
      && /^discovery-.+\.json$/.test(r.name) && (!r.project || r.project === s.projectId));
    const signature = JSON.stringify(refs.map(editionPin));
    if (s.discoveryKey === signature) return;
    s.discoveryKey = signature;
    s.discoveries = refs;
    byId('editions').hidden = !refs.length;
    byId('edition').replaceChildren(el('option', 'Select an edition'), ...refs.map(r => el('option', r.name + ' · v' + r.version)));
    byId('edition').selectedIndex = 1 + refs.findIndex(r => r.sha256 === s.edition?.sha256 && r.name === s.edition?.name && r.version === s.edition?.version);
  }
  async function capturePdf(record) {
    const s = syncScope(), pin = s.edition, invoke = browserIpc();
    if (!invoke || !pin || !s.refs.includes(record) || record.pending) return;
    record.pending = true;
    paintBrowser();
    browserStatus('Waiting for PDF approval…');
    try {
      const result = await invoke('browser_acquire_pdf', {projectId: s.projectId, sessionId: s.sessionId, ...pin, index: record.index});
      if (!current(s) || s.edition !== pin) return;
      const files = result?.files;
      if (!Array.isArray(files) || files.length !== 2 || !files.every((f, i) => editionPin(f) && f.project === s.projectId
        && Number.isSafeInteger(f.size) && f.size >= 0 && f.media_type === ['application/pdf', 'application/json'][i])) throw Error('Invalid PDF acquisition receipts.');
      pushBrowserAction({type: 'capture_pdf', title: record.title, detail: files[0].name, status: 'Saved',
        reference: {title:files[0].name + ' · v' + files[0].version, address:record.address}});
      browserStatus('PDF and source receipt saved to this project.');
    } catch (e) { if (current(s) && s.edition === pin) browserStatus(errorText(e)); }
    finally { record.pending = false; if (current(s) && s.edition === pin) paintBrowser(); }
  }

  function updateWorkflow(dag) {
    const s = ensure();
    if (!dag || !matchesScope(dag, s)) return;
    let nodes = dag.nodes || dag.steps, edges = list(dag.edges);
    if (Array.isArray(dag.tasks)) {
      const model = window.AthenaWorkflowGraph?.project(dag);
      if (model) {
        nodes = model.nodes.map(n => ({...n.task, tools: n.task.tools || [
          ...list(dag.tools).filter(t => t.taskId === n.id).map(t => t.name || t.toolName),
          ...n.processes.map(p => p.job?.program || p.toolId)
        ].filter(Boolean)}));
        edges = model.edges;
      } else nodes = dag.tasks;
    }
    if (!Array.isArray(nodes)) return;
    const seen = new Set();
    s.nodes = nodes.filter(n => {
      if (n?.id == null || !matchesScope(n, s) || seen.has(String(n.id))) return false;
      seen.add(String(n.id));
      return true;
    }).map(n => ({...n, id: String(n.id)}));
    s.edges = [];
    const keys = new Set();
    function edge(source, target, kind = 'dependency') {
      if (source == null || target == null) return;
      const key = JSON.stringify([String(source), String(target), kind]);
      if (!keys.has(key)) s.edges.push({source: String(source), target: String(target), kind});
      keys.add(key);
    }
    edges.forEach(e => edge(e?.source ?? e?.from, e?.target ?? e?.to, e?.kind));
    for (const n of s.nodes) list(n.dependencies || n.depends_on || n.dependsOn).forEach(id => edge(id, n.id));
    if (!seen.has(s.selected)) s.selected = null;
    if (active === 'workflow' && visible) paintWorkflow();
  }
  const stepName = n => n.label || n.title || n.name || n.id;
  const stepTools = n => [n.tool || n.tool_name || n.toolName, ...list(n.tools || n.toolBindings)].filter(Boolean)
    .map(t => typeof t === 'object' ? t.name || t.toolName || describe(t) : t).join(', ');
  function paintWorkflow() {
    const s = state, graph = byId('graph'), inspect = byId('inspect');
    const focusId = graph.contains(document.activeElement) ? document.activeElement.dataset.step : null;
    graph.replaceChildren();
    inspect.replaceChildren();
    if (!s.nodes.length) { graph.append(note('No workflow steps received.')); return; }
    const indexes = new Map(s.nodes.map((n, i) => [n.id, i]));
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('aria-hidden', 'true');
    svg.classList.add('sv-links');
    svg.setAttribute('width', '27');
    svg.setAttribute('height', String(s.nodes.length * 72));
    const rows = el('div', null, 'sv-nodes');
    s.edges.forEach(({source,target,kind}, i) => {
      if (!indexes.has(source) || !indexes.has(target)) return;
      const y = indexes.get(source) * 72 + 30, end = indexes.get(target) * 72 + 36, x = 3 + (i % 4) * 4;
      const path = document.createElementNS(svg.namespaceURI, 'path');
      path.dataset.source = source;
      path.dataset.target = target;
      path.dataset.kind = kind;
      path.setAttribute('d', 'M27 ' + y + ' H' + x + ' V' + end + ' H26' + (kind === 'delegation' ? '' : ' m-4 -3 4 3 -4 3'));
      svg.append(path);
    });
    graph.append(svg, rows);
    for (const n of s.nodes) {
      const button = el('button', null, 'sv-step');
      button.dataset.step = n.id;
      button.setAttribute('aria-pressed', String(n.id === s.selected));
      const status = String(n.status || 'Not reported');
      const badge = el('span', status, 'sv-badge');
      badge.dataset.status = status.toLowerCase();
      button.append(el('strong', stepName(n)), badge, el('small', stepTools(n)));
      button.addEventListener('click', () => { s.selected = n.id; paintWorkflow(); });
      rows.append(button);
      if (n.id === focusId) button.focus({preventScroll: true});
      if (n.id !== s.selected) continue;
      inspect.append(el('h3', stepName(n)), note([status, stepTools(n)].filter(Boolean).join(' · ')));
      const names = edges => edges.map(e => indexes.has(e.source) ? stepName(s.nodes[indexes.get(e.source)]) : e.source).join(', ');
      const incoming = s.edges.filter(e => e.target === n.id);
      for (const [kind, label] of [['dependency', 'Depends on'], ['delegation', 'Delegated tasks']]) {
        const matches = incoming.filter(e => e.kind === kind);
        if (matches.length) inspect.append(note(label + ' · ' + names(matches)));
      }
      const detail = n.details ?? n.description ?? n.parameters ?? n.payload;
      if (detail != null) inspect.append(el('pre', describe(detail)));
      else if (n.outputSummary || n.inputSummary) inspect.append(el('pre', [n.inputSummary, n.outputSummary].filter(Boolean).join('\n')));
    }
  }
  function syncTaskSnapshot(snapshot) {
    if (!Array.isArray(snapshot.tasks) || snapshot.mode === 'preview') return;
    const signature = JSON.stringify([snapshot.tasks, snapshot.attempts, list(snapshot.processes).map(p => [p.id,p.taskId,p.status]), list(snapshot.tools).map(t => [t.id,t.name,t.taskId])]);
    if (signature === state.taskKey) return;
    const existed = state.taskKey != null;
    state.taskKey = signature;
    if (snapshot.tasks.length || existed) updateWorkflow(snapshot);
  }
  function loadWorkflow() {
    const app = hostState(), s = syncScope(app), snapshot = workspace(app);
    if (!s.nodes.length) {
      const cockpit = window.AthenaV060Cockpit?.getState?.();
      if (cockpit?.dag && matchesScope(cockpit, s)) updateWorkflow(cockpit.dag);
    }
    syncTaskSnapshot(snapshot);
    paintWorkflow();
    if (s.workflowLoaded || !s.projectId || !s.sessionId || !window.__TAURI__?.core?.invoke) return;
    s.workflowLoaded = true;
    window.__TAURI__.core.invoke('native_study_events', {projectId: s.projectId, sessionId: s.sessionId, afterSeq: 0})
      .then(events => {
        if (!current(s)) return;
        if (!Array.isArray(events)) throw Error('Invalid research history.');
        byId('workflow-status').textContent = '';
        events.forEach(event => researchEvent(event, true));
        paintWorkflow();
      }).catch(e => {
        if (current(s)) { s.workflowLoaded = false; byId('workflow-status').textContent = 'Research history unavailable · ' + errorText(e); }
      });
  }
  function researchEvent(detail, history = false) {
    const s = history ? state : ensure();
    if (!detail || !matchesScope(detail, s)) return;
    const envelope = detail.event ?? detail;
    if ((envelope.project_id && envelope.project_id !== s.projectId) || (envelope.session_id && envelope.session_id !== s.sessionId)) return;
    const event = envelope.kind === 'research.event' ? envelope.payload : envelope;
    if (!event || !matchesScope(event, s)) return;
    const p = event.payload || {};
    const dag = event.dag || p.dag || p.plan || (event.nodes || event.tasks || event.steps ? event : null);
    if (dag) { if (!history || !s.liveGraph) updateWorkflow(dag); if (!history) s.liveGraph = true; return; }
    const action = event.browserAction || p.browserAction;
    if (action && !history) pushBrowserAction(action);
    const entry = event.terminalEntry || p.terminalEntry;
    if (entry && !history) pushTerminalEntry(entry);
    if (typeof event.kind !== 'string') return;
    const step = p.step || event.step || {};
    const stepId = step.id ?? p.stepId ?? p.step_id ?? event.stepId;
    const tool = p.toolName || p.tool_name || p.tool || step.tool;
    const id = stepId != null ? String(stepId) : [event.executionId, p.id || tool || event.workerId, event.kind.split('.')[0]].filter(Boolean).join('/');
    const stamp = event.timestampUnixMs;
    if (stamp != null && s.observedAt.has(id) && (s.observedAt.get(id) > stamp || (history && s.observedAt.get(id) === stamp))) return;
    if (stamp != null) s.observedAt.set(id, stamp);
    const prev = s.nodes.find(n => n.id === id);
    const status = step.status || p.status || event.status || event.kind.split('.').pop();
    const next = {...prev, ...step, id, label: step.label || prev?.label || p.name || tool || stepId || event.kind,
      status, tool: tool || prev?.tool, details: p};
    if (prev) Object.assign(prev, next);
    else s.nodes.push(next);
    if (!history && active === 'workflow' && visible) paintWorkflow();
  }
  function subscribeNative() {
    const events = window.__TAURI__?.event;
    if (listenStarted || !events?.listen) return;
    listenStarted = true;
    Promise.resolve(events.listen('athena-native-event', ({payload}) => {
      const s = ensure(), row = payload?.event;
      if (!row || payload.projectId !== s.projectId || row.session_id !== s.sessionId || s.receivedSeq.has(row.seq)) return;
      if (row.seq != null) s.receivedSeq.add(row.seq);
      if (row.kind === 'research.event') researchEvent(row);
      else if (row.kind === 'terminal.output') pushTerminalEntry(row.payload);
      else if (['tool.started','tool.completed','tool.failed'].includes(row.kind)) {
        const p = row.payload || {};
        if (typeof p.name === 'string' && (p.name.startsWith('browser_') || p.name === 'current_browser_page')) {
          pushBrowserAction({type:p.name === 'current_browser_page' ? 'extract' : p.name.slice(8), detail:p.arguments?.kind || p.summary, status:row.kind});
        }
      }
    }, {target:{kind:'WebviewWindow', label:'native'}})).catch(() => { listenStarted = false; });
  }

  function pushTerminalEntry(entry) {
    const s = ensure();
    if (entry == null || !matchesScope(entry, s)) return;
    let stream = entry.stream || entry.type || entry.kind || 'stdout';
    if (stream === 'receipts') stream = 'receipt';
    if (!['command', 'receipt', 'stdout', 'stderr'].includes(stream)) return;
    const text = describe(typeof entry === 'string' ? entry : entry.text ?? entry.message ?? entry.data ?? entry.receipt ?? entry.command);
    if (!text) return;
    s.entries.push({stream, text});
    if (s.entries.length > 1000) s.entries.shift();
    scheduleTerminal();
  }
  function scheduleTerminal() {
    if (!terminalFrame && visible && active === 'terminal') terminalFrame = requestAnimationFrame(() => {
      terminalFrame = 0;
      if (visible && active === 'terminal') paintTerminal();
    });
  }
  function syncTerminalSnapshot(snapshot) {
    const s = state;
    if (snapshot.mode === 'preview') return;
    function record(key, stream, value) {
      if (value == null || value === '') return;
      const text = describe(value), prior = s.processEntries.get(key);
      if (prior?.text === text) return;
      if (prior && s.entries.includes(prior)) prior.text = text;
      else {
        const entry = {stream, text};
        s.entries.push(entry);
        s.processEntries.set(key, entry);
        if (s.entries.length > 1000) s.entries.shift();
      }
      scheduleTerminal();
    }
    for (const process of list(snapshot.processes)) {
      if (!process?.id || !matchesScope(process, s)) continue;
      const job = process.job || process, key = JSON.stringify([process.runId,process.id]);
      record(key + 'cmd', 'command', [job.program, ...list(job.args)].filter(Boolean).join(' '));
      record(key + 'out', 'stdout', job.stdout);
      record(key + 'err', 'stderr', job.stderr || job.error);
      if (job.exitCode != null) record(key + 'exit', 'receipt', 'Exit code ' + job.exitCode);
      for (const a of list(job.artifacts || (job.artifact ? [job.artifact] : []))) record(key + 'artifact:' + (a.name || a.path), 'receipt', a);
    }
    for (const artifact of list(snapshot.artifacts)) {
      const r = artifact.receipt;
      if (editionPin(r) && r.project === s.projectId && (!r.session || r.session === s.sessionId)) {
        record('publication:' + JSON.stringify([r.name,r.version,r.sha256]), 'receipt', r);
      }
    }
    // Hosted Pi exposes streamed manual output through the workspace projection.
    const pending = s.running;
    if (pending?.knownTools) {
      const tool = list(snapshot.tools).find(t => !pending.knownTools.has(t.id) && matchesScope(t, s)
        && t.name === 'bash' && t.command === pending.command);
      if (tool?.output) { pending.outputKey = 'pi:' + tool.id; record(pending.outputKey, 'stdout', tool.output); }
    }
  }
  const filtered = () => state.entries.filter(e => byId('filter').value === 'all' || e.stream === byId('filter').value);
  const logRows = new WeakMap();
  function paintTerminal() {
    const log = byId('log'), bottom = log.scrollHeight - log.scrollTop - log.clientHeight < 12;
    const entries = filtered();
    if (!entries.length) { log.replaceChildren(note(state.entries.length ? 'No matching output.' : 'Waiting for terminal output.')); return; }
    entries.forEach((e, i) => {
      let row = logRows.get(e);
      if (!row) {
        row = el('div', null, 'sv-line');
        row.dataset.stream = e.stream;
        row.append(el('small', e.stream), el('pre', e.text));
        logRows.set(e, row);
      } else if (row.lastChild.textContent !== e.text) row.lastChild.textContent = e.text;
      if (log.children[i] !== row) log.insertBefore(row, log.children[i] || null);
    });
    while (log.children.length > entries.length) log.lastChild.remove();
    if (bottom) log.scrollTop = log.scrollHeight;
  }
  async function copyOutput() {
    const s = syncScope();
    try {
      await navigator.clipboard.writeText(filtered().map(e => '[' + e.stream + '] ' + e.text).join('\n'));
      if (current(s)) byId('terminal-status').textContent = 'Output copied.';
    } catch { if (current(s)) byId('terminal-status').textContent = 'Clipboard unavailable.'; }
  }
  function runner(app = hostState()) {
    const adapter = window.AthenaTerminal;
    if (typeof adapter?.execute === 'function') return command => adapter.execute({command, projectId: state.projectId, sessionId: state.sessionId});
    if ((app.piConnected || app.piRuntime?.connected) && app.piRuntime?.capabilities?.bash?.available === true
        && workspace(app).sessionBound !== false && window.AthenaApp?.executePi) {
      return command => window.AthenaApp.executePi('bash', {command, excludeFromContext: true});
    }
  }
  function terminalControls(app = hostState()) {
    const connected = !!runner(app);
    byId('shell').querySelector('button').disabled = !connected || state.running;
    byId('command').disabled = !connected;
    byId('command').readOnly = !!state.running;
    byId('terminal-status').textContent = !connected ? 'No command adapter connected.' : state.running ? 'Command running…' :
      window.AthenaTerminal?.execute ? 'Terminal adapter connected.' : 'Connected to Pi host shell.';
  }
  async function runCommand() {
    const s = syncScope(), execute = runner(), input = byId('command'), command = input.value;
    if (s.running || !execute || !command.trim()) return;
    input.value = '';
    const pending = {command, knownTools: !window.AthenaTerminal?.execute && new Set(list(workspace(hostState()).tools).map(t => t.id))};
    s.running = pending;
    pushTerminalEntry({stream: 'command', text: command});
    terminalControls();
    try {
      const result = await execute(command);
      if (!current(s)) return;
      syncTerminalSnapshot(workspace(hostState()));
      if (typeof result === 'string') pushTerminalEntry(result);
      else if (result) {
        for (const stream of ['stdout', 'stderr']) if (result[stream]) pushTerminalEntry({stream, text: result[stream]});
        if (result.output && !result.stdout) {
          const live = s.processEntries.get(pending.outputKey);
          if (live) { live.text = result.output; scheduleTerminal(); }
          else pushTerminalEntry({stream:'stdout', text:result.output});
        }
        if (result.receipt) pushTerminalEntry({stream:'receipt', text:result.receipt});
        if (result.exitCode != null || result.cancelled) pushTerminalEntry({stream:'receipt', text:result.cancelled ? 'Cancelled' : 'Exit code ' + result.exitCode});
      }
    } catch (e) { if (current(s)) pushTerminalEntry({stream:'stderr', text:errorText(e)}); }
    finally {
      s.running = false;
      if (current(s)) {
        terminalControls();
        if (visible && active === 'terminal' && drawer.contains(document.activeElement)) input.focus();
      }
    }
  }

  function renderTable(stage, data) {
    const columns = list(data.columns || data.headers), rows = list(data.rows);
    const names = columns.length ? columns.map(c => c?.name ?? c) : Object.keys(rows[0] || {});
    if (!names.length) { stage.append(note('No table columns supplied.')); return; }
    const table = el('table'), tr = table.createTHead().insertRow(), body = table.createTBody();
    for (const name of names) { const th = el('th', name); th.scope = 'col'; tr.append(th); }
    for (const row of rows) {
      const cells = body.insertRow();
      names.forEach((name, i) => cells.insertCell().textContent = describe(Array.isArray(row) ? row[i] : row?.[name]));
    }
    stage.append(table);
  }
  function renderPlot(stage, data) {
    const traces = list(data.series || [data]).map((line, i) => ({
      name: line?.name || 'Series ' + (i + 1),
      points: list(line?.y).map((y, j) => [line.x ? line.x[j] : j, y]).filter(p => p.every(Number.isFinite))
    })).filter(line => line.points.length);
    if (!traces.length) { stage.append(note('No plot samples supplied.')); return; }
    let xmin = Infinity, xmax = -Infinity, ymin = Infinity, ymax = -Infinity;
    for (const line of traces) for (const [x,y] of line.points) {
      xmin = Math.min(xmin, x); xmax = Math.max(xmax, x); ymin = Math.min(ymin, y); ymax = Math.max(ymax, y);
    }
    const plot = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    plot.setAttribute('viewBox', '0 0 640 300');
    plot.setAttribute('role', 'img');
    plot.setAttribute('aria-label', traces.map(t => t.name).join(', '));
    const scale = (v, min, max) => max === min ? 0.5 : (v/2 - min/2) / (max/2 - min/2);
    traces.forEach(({name, points}, i) => {
      const single = points.length === 1;
      const mark = document.createElementNS(plot.namespaceURI, single ? 'circle' : 'polyline');
      const coords = points.map(([x,y]) => [10 + 620 * scale(x,xmin,xmax), 290 - 280 * scale(y,ymin,ymax)]);
      if (single) {
        mark.setAttribute('cx', coords[0][0]); mark.setAttribute('cy', coords[0][1]); mark.setAttribute('r', '3');
      } else mark.setAttribute('points', coords.map(p => p.join(',')).join(' '));
      mark.setAttribute('class', 'sv-trace sv-color-' + i % 4);
      const title = document.createElementNS(plot.namespaceURI, 'title');
      title.textContent = name; mark.append(title); plot.append(mark);
    });
    stage.append(plot, note(traces.map(t => t.name).join(' · ')), note((data.xLabel || 'X') + ' ' + xmin + ' … ' + xmax + ' · ' + (data.yLabel || 'Y') + ' ' + ymin + ' … ' + ymax));
  }
  function paintCanvas(artifact) {
    canvasHandle?.destroy?.();
    canvasHandle = null;
    const stage = byId('artifact');
    stage.replaceChildren();
    if (!artifact) { stage.append(note('Expand an artifact from the conversation.')); return; }
    const ref = artifact.pubRef || artifact.ref || artifact;
    if (!matchesScope(artifact, state) || !matchesScope(ref, state) || (ref.project && ref.project !== state.projectId)) {
      stage.append(note('This artifact belongs to another workspace.')); return;
    }
    try {
      // Pass the original object: Unified Chat keeps verified figure bytes keyed by artifact identity.
      canvasHandle = window.AthenaUnifiedChat?.renderInlineArtifact?.(stage, artifact, true);
      if (canvasHandle || stage.childElementCount) return;
      const data = artifact.data ?? artifact.payload ?? artifact, text = artifact.text ?? null;
      const kind = artifact.kind || ref.resultKind || ref.surfaceKind;
      stage.append(el('h3', artifact.title || ref.name || 'Artifact'));
      if (['table','data_table'].includes(kind) && Array.isArray(data.rows)) renderTable(stage, data);
      else if (['matlab','matlab_plot','chart'].includes(kind) && (data.series || data.y)) renderPlot(stage, data);
      else if (window.AthenaEngineeringRenderers && kind !== 'matlab_plot') {
        const surface = el('div');
        stage.append(surface);
        const aliases = {cad:'cad3d', spice:'circuit', table:'data_table'};
        const pubRef = {...ref, name:ref.name || artifact.title, resultKind:aliases[kind] || kind, mediaType:ref.mediaType || ref.media_type};
        canvasHandle = window.AthenaEngineeringRenderers.mountEngineeringSurface(surface, {
          pubRef, data, text, execution:artifact.execution, store:window.AthenaSurfaceContract?.createSurfaceStore?.()
        });
        // Expanded previews expose local controls only. Execution remains in the host.
        for (const control of surface.querySelectorAll('.aer-param-bar, [data-asr-action="ask-selection"], [data-asr-action="rerun-selection"]')) control.hidden = true;
        const params = artifact.execution?.request?.invocation?.parameters;
        if (!(params?.resistanceOhms > 0 && params?.capacitanceFarads > 0)) {
          for (const label of surface.querySelectorAll('dt')) if (label.textContent.startsWith('Analytic f_c')) label.parentElement.hidden = true;
        }
        if (surface.querySelector('[data-aer-figure-stage]')) surface.querySelector('[data-aer-figure-stage]').textContent = 'Figure bytes unavailable.';
      } else stage.append(note('Visual preview unavailable.'), el('pre', text || describe(data)));
    } catch (e) { stage.replaceChildren(note('Artifact preview unavailable · ' + errorText(e))); }
  }
  const api = Object.freeze({mount, open, close, toggle, setTab, pushBrowserAction, pushTerminalEntry, updateWorkflow});
  window.AthenaSideView = api;
  // Capture on window reaches dispatchers on window, document and nested chat cards exactly once.
  window.addEventListener('athena:open-side-view', e => {
    const d = e.detail || {};
    // Chat also owns a standalone Canvas fallback. One expand request has one viewer.
    if (d.tab === 'canvas' && e.bubbles && e.target !== window && window.AthenaUnifiedChat) e.stopPropagation();
    if (matchesScope(d, ensure())) open(d.tab, d.payload ?? (d.tab === 'canvas' ? d.artifact : d));
  }, true);
  window.addEventListener('athena:research-event', e => researchEvent(e.detail), true);
  window.addEventListener('athena:terminal-output', e => {
    if (matchesScope(e.detail, ensure())) pushTerminalEntry(e.detail?.entry ?? e.detail);
  }, true);
  document.addEventListener('click', e => {
    const button = e.target.closest?.(toggleSelector);
    if (!button || (button.id === 'ac-panel-toggle' && !visible && button.closest('[data-panel-open="true"]'))) return;
    e.preventDefault();
    e.stopPropagation();
    toggle();
  }, true);
  document.addEventListener('keydown', e => {
    if (e.isComposing || e.defaultPrevented) return;
    if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key === '\\') {
      e.preventDefault(); if (!e.repeat) toggle();
    } else if (e.key === 'Escape' && visible && drawer.contains(e.target)) {
      e.preventDefault(); e.stopPropagation(); close();
    }
  }, true);
  function start() {
    const target = document.querySelector('#athena-codex');
    if (target && !drawer) mount(target);
    subscribeNative();
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, {once:true});
  else start();
  window.addEventListener('athena:ready', start);
})();
