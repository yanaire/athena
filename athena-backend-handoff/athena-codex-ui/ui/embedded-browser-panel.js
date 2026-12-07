// Mount a dedicated slot in #sv-browser after the workbench mounts. Forward address opens
// to the returned navigate(url), and call sync() when a workspace host allowlist changes.
(() => {
  'use strict';

  let mounted, nextNavigation = 0, nativeQueue = Promise.resolve();
  const invoke = (command, args = {}) => {
    const core = window.__TAURI__?.core;
    if (!core?.invoke) throw Error('Open Athena desktop to use the browser.');
    return core.invoke(command, args);
  };
  const message = error => error?.message || String(error);

  function address(raw, hosts) {
    if (typeof raw !== 'string' || raw.length > 8192 || /[\s\\\u0000-\u001f\u007f]/u.test(raw)) return null;
    const authority = /^https?:\/\/([^/?#]+)/i.exec(raw)?.[1];
    if (!authority || authority.includes('@')) return null;
    try {
      const url = new URL(raw), host = url.hostname;
      if (!host || url.href.length > 8192 || url.port === '0' || authority.endsWith(':') ||
          ['ipc.localhost', 'tauri.localhost', 'asset.localhost'].includes(host.replace(/\.+$/, ''))) return null;
      if (url.protocol === 'http:' && !/^(localhost|127\.0\.0\.1)(:\d+)?$/i.test(authority)) return null;
      if (hosts != null && !hosts.includes(host)) return null;
      return url.href;
    } catch { return null; }
  }

  function element(tag, text, cls) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (cls) node.className = cls;
    return node;
  }
  function select(name, entries) {
    const field = element('select');
    field.setAttribute('aria-label', name);
    for (const [value, text] of entries) { const opt = document.createElement('option'); opt.value = value; opt.textContent = text; field.append(opt); }
    return field;
  }
  function button(text) {
    const node = element('button', text);
    node.type = 'button';
    return node;
  }

  function mount(host, options = {}) {
    if (mounted?.host === host) return mounted;
    const panel = host?.closest('#sv-browser'), drawer = panel?.closest('#athena-side-view');
    if (!drawer) throw Error('Mount the embedded browser in the Side View Browser tab.');
    mounted?.dispose();

    const app = drawer.closest('#athena-codex');
    const root = element('section');
    root.setAttribute('aria-label', 'Embedded browser');
    Object.assign(root.style, {display:'flex', flexDirection:'column', gap:'8px', height:'100%', minWidth:'0'});
    const previousHeight = host.style.height;
    host.style.height = '100%';
    const mode = select('Browser mode', [
      ['interactive', 'Interactive WebView'], ['ai', 'BrowserSkill (AI)'], ['cua', 'CUA Fallback']
    ]);
    const toolbar = element('div', null, 'sv-tools'), extract = button('Extract Paper → Paper Shelf');
    toolbar.append(mode, extract);
    const form = element('form', null, 'sv-row'), urlInput = element('input'), go = button('Open');
    urlInput.setAttribute('aria-label', 'URL');
    urlInput.placeholder = 'https://…';
    urlInput.inputMode = 'url';
    urlInput.spellcheck = false;
    urlInput.autocomplete = 'off';
    go.type = 'submit';
    go.className = 'sv-primary';
    form.append(urlInput, go);
    const ai = element('div'), action = select('Action', [
      ['navigate','Navigate'], ['screenshot','Screenshot'], ['click','Click'], ['type','Type']
    ]);
    const fields = element('div', null, 'sv-row'), selector = element('input'), textInput = element('input');
    for (const [input, name, limit] of [[selector, 'CSS selector', 512], [textInput, 'Text to enter', 4096]]) {
      input.setAttribute('aria-label', name);
      input.placeholder = name;
      input.maxLength = limit;
      fields.append(input);
    }
    const aiTools = element('div', null, 'sv-tools'), run = button('Run action'), stream = button('Start live screenshots');
    aiTools.append(action, run, stream);
    ai.append(element('p', 'Each action opens a fresh Chromium page.', 'sv-note'), aiTools, fields);
    const status = element('p', '', 'sv-note'), viewport = element('div'), cua = element('div');
    status.setAttribute('role', 'status');
    viewport.dataset.browserViewport = '';
    Object.assign(viewport.style, {flex:'1 0 9rem', minWidth:'0', marginTop:'6px', overflow:'auto', background:'var(--sv-soft)'});
    root.append(toolbar, form, ai, status, viewport, cua);
    host.append(root);

    const events = new AbortController(), listen = (target, type, handler, capture = false) =>
      target.addEventListener(type, handler, {signal:events.signal, capture});
    const allowed = () => options.getAllowedHosts?.() ?? null;
    function scope() {
      const state = window.AthenaApp?.getState?.() || {}, ws = state.workspace || state;
      const id = key => Object.hasOwn(ws, key) ? ws[key] : app?.dataset[key];
      return {projectId:id('projectId') || null, sessionId:id('sessionId') || null};
    }
    const scopeId = () => { const s = scope(); return JSON.stringify([s.projectId, s.sessionId]); };
    const policyKey = () => JSON.stringify(allowed());
    let disposed = false, pageHidden = false, lastScope = scopeId(), lastPolicy = policyKey();
    let pageUrl = '', navigationId = 0, lastSequence = 0;
    let applied = null, scheduled = false, opening = false, earlyHide;
    let generation = 0, pending = false, streaming = false, timer, unlisten, wasVisible = false;
    const visible = () => !disposed && root.isConnected && !document.hidden && !pageHidden &&
      drawer.dataset.open === 'true' && !drawer.inert && drawer.getAttribute('aria-hidden') !== 'true' && !panel.hidden;
    const interactive = () => mode.value === 'interactive' && visible();
    function bounds() {
      const rect = viewport.getBoundingClientRect(), clip = panel.getBoundingClientRect();
      const formBottom = form.getBoundingClientRect().bottom;
      const x = Math.max(0, rect.left, clip.left), y = Math.max(0, rect.top, clip.top, Number.isFinite(formBottom) ? Math.ceil(formBottom) + 6 : 0);
      const width = Math.min(innerWidth, rect.right, clip.right) - x, height = Math.min(innerHeight, rect.bottom, clip.bottom) - y;
      return [x,y,width,height].every(Number.isFinite) && width >= 1 && height >= 1 ? {x,y,width,height} : null;
    }

    // Coalesce splitter updates and serialize commands across close, reopen, and remount.
    function syncDock() {
      if (opening && (!interactive() || !pageUrl) && !earlyHide) {
        earlyHide = invoke('embedded_browser_hide').catch(() => {}); // Reconcile again once open finishes.
      }
      if (scheduled) return;
      scheduled = true;
      nativeQueue = nativeQueue.then(async () => {
        scheduled = false;
        if (earlyHide) {
          await earlyHide;
          earlyHide = null;
          await invoke('embedded_browser_hide');
          applied = null;
        }
        const sliding = drawer.getAnimations().some(animation => animation.transitionProperty === 'transform');
        const box = interactive() && pageUrl && !sliding && bounds();
        if (!box) {
          if (applied) { await invoke('embedded_browser_hide'); applied = null; }
          return;
        }
        const next = {navigationId, box, scope:lastScope, policy:lastPolicy};
        if (!applied || applied.scope !== next.scope || applied.policy !== next.policy) {
          next.navigationId = navigationId = ++nextNavigation;
          lastSequence = 0;
          opening = true;
          try {
            await invoke('embedded_browser_open', {url:pageUrl, bounds:box, scopeId:lastScope, navigationId, allowedHosts:allowed()});
          } finally { opening = false; }
        } else {
          if (applied.navigationId !== navigationId) await invoke('embedded_browser_navigate', {url:pageUrl, navigationId});
          if (Object.keys(box).some(key => box[key] !== applied.box[key])) await invoke('embedded_browser_resize', {bounds:box});
        }
        applied = next;
      }).catch(error => { if (!disposed) status.textContent = message(error); });
    }

    function controls() {
      const automation = mode.value === 'ai', fallback = mode.value === 'cua';
      const desktop = typeof window.__TAURI__?.core?.invoke === 'function';
      ai.hidden = !automation; cua.hidden = !fallback;
      form.hidden = extract.hidden = viewport.hidden = fallback;
      go.disabled = !desktop || pending || streaming;
      extract.disabled = run.disabled = !desktop || pending || streaming;
      stream.disabled = !desktop || (pending && !streaming);
      selector.hidden = !['click','type'].includes(action.value);
      textInput.hidden = action.value !== 'type';
      fields.hidden = selector.hidden;
      stream.textContent = streaming ? 'Stop live screenshots' : 'Start live screenshots';
      stream.setAttribute('aria-pressed', String(streaming));
    }

    function invalidate() {
      generation++;
      pending = streaming = false;
      clearTimeout(timer);
      controls();
    }
    let cuaGeneration = -1;
    async function connectCUA() {
      const version = generation;
      if (cuaGeneration === version) return;
      cuaGeneration = version;
      try {
        const driver = window.AthenaComputerUse;
        if (!driver?.mountControls) throw Error('Computer Use controls are unavailable.');
        let route;
        if (options.toolName) {
          route = await driver.resolveRoute(options.toolName, options.installedPlugins || []);
          if (generation !== version || !visible()) return;
          if (route?.mode !== 'computer_use') {
            status.textContent = route?.reason || 'Use the installed engineering plugin.';
            return;
          }
        }
        const card = driver.mountControls(cua);
        const target = card?.querySelector?.('select[name="app"]');
        if (route?.target_app && target) {
          const primary = Array.from(target.options).some(item => item.value === route.target_app);
          target.value = primary ? route.target_app : 'custom';
          target.dispatchEvent(new Event('change'));
          if (!primary) status.textContent = 'Select ' + route.target_app + ' under Custom approved app.';
        }
      } catch (error) { if (generation === version) status.textContent = message(error); }
    }

    function sync() {
      const currentScope = scopeId(), policy = policyKey(), showing = visible();
      if (lastScope !== currentScope || lastPolicy !== policy) {
        lastScope = currentScope; lastPolicy = policy;
        invalidate();
        pageUrl = urlInput.value = selector.value = textInput.value = status.textContent = '';
        viewport.replaceChildren(); cua.replaceChildren();
      } else if (wasVisible && !showing) {
        invalidate();
        cua.replaceChildren();
      }
      wasVisible = showing;
      if (showing && mode.value === 'cua') void connectCUA();
      syncDock();
    }
    function fieldAddress(raw) {
      const url = address(raw, allowed());
      if (!url) status.textContent = 'Enter an HTTPS address or an allowed local HTTP address.';
      return url;
    }
    function navigate(raw) {
      sync();
      if (!visible() || mode.value === 'cua') return;
      const url = fieldAddress(raw);
      if (!url) return;
      urlInput.value = url;
      if (mode.value === 'ai') return execute('navigate');
      pageUrl = url;
      navigationId = ++nextNavigation;
      lastSequence = 0;
      status.textContent = 'Opening page…';
      syncDock();
    }

    async function execute(kind) {
      const url = fieldAddress(urlInput.value);
      if (!url || pending || !visible() || mode.value === 'cua') return false;
      const request = {action:kind, url}, hosts = allowed();
      if (hosts != null) request.allowedHosts = hosts;
      if (kind === 'click' || kind === 'type') {
        request.selector = selector.value.trim();
        if (!request.selector) { status.textContent = 'Enter a CSS selector.'; selector.focus(); return false; }
        if (kind === 'type') request.text = textInput.value;
      }
      const version = generation, project = scope(), key = lastScope, policy = lastPolicy;
      const current = () => generation === version && key === scopeId() && policy === policyKey() && visible();
      pending = true; controls();
      status.textContent = kind === 'extract_paper' ? 'Extracting paper…' : 'Capturing in Chromium…';
      try {
        const result = await invoke('browser_use_execute_action', {request});
        if (!current()) return false;
        if (result?.ok !== true) throw Error(result?.error || result?.blocked || 'Browser action failed.');
        const finalUrl = address(result.url, allowed());
        if (!finalUrl) throw Error('Chromium returned a blocked address.');
        if (kind === 'extract_paper') {
          if (!result.paper || !address(result.paper.url, allowed())) throw Error('No paper was extracted.');
          if (!window.AthenaPaperReader || !window.AthenaSideView) throw Error('The Paper Shelf is unavailable.');
          window.AthenaSideView.open('paper');
          window.dispatchEvent(new CustomEvent('athena:paper-discovered',
            {detail:{...project, paper:{...result.paperMeta, ...result.paper}}}));
        } else {
          const png = result.screenshotBase64;
          if (typeof png !== 'string' || png.length > 4 * 1024 * 1024 || !png.startsWith('iVBORw0KGgo') ||
              png.length % 4 || !/^[A-Za-z0-9+/]+={0,2}$/.test(png)) throw Error('Chromium returned an invalid PNG.');
          const image = element('img');
          image.alt = 'Chromium screenshot of ' + (result.title || finalUrl);
          image.style.width = '100%';
          image.src = 'data:image/png;base64,' + png;
          viewport.replaceChildren(element('strong', result.title || finalUrl), image, element('p', result.textExcerpt));
          pageUrl = finalUrl;
          if (urlInput.value === url || address(urlInput.value, allowed()) === url) urlInput.value = finalUrl;
        }
        status.textContent = kind === 'extract_paper' ? 'Added to the Paper Shelf.' : 'Captured in Chromium.';
        return true;
      } catch (error) { if (current()) status.textContent = message(error); return false; }
      finally { if (generation === version) { pending = false; controls(); } }
    }

    async function captureLoop(version) {
      const success = await execute('screenshot');
      if (generation !== version) return;
      if (success && streaming && visible()) timer = setTimeout(() => captureLoop(version), 2000);
      else { streaming = false; controls(); }
    }

    listen(form, 'submit', e => { e.preventDefault(); if (e.isTrusted) navigate(urlInput.value); });
    listen(mode, 'change', () => {
      invalidate();
      status.textContent = '';
      viewport.replaceChildren(); cua.replaceChildren();
      sync();
    });
    listen(action, 'change', controls);
    listen(run, 'click', e => { if (e.isTrusted) void execute(action.value); });
    listen(extract, 'click', e => { if (e.isTrusted) void execute('extract_paper'); });
    listen(stream, 'click', e => {
      if (!e.isTrusted) return;
      if (streaming) { invalidate(); return; }
      if (!fieldAddress(urlInput.value)) return;
      streaming = true; controls(); void captureLoop(generation);
    });
    listen(urlInput, 'input', () => { if (streaming || pending) invalidate(); });
    const resize = typeof ResizeObserver === 'function' ? new ResizeObserver(sync) : { observe() {}, disconnect() {} };
    for (const node of [viewport, panel, drawer]) resize.observe(node);
    const observer = typeof MutationObserver === 'function' ? new MutationObserver(sync) : { observe() {}, disconnect() {} };
    observer.observe(panel, {attributes:true, attributeFilter:['hidden']});
    observer.observe(drawer, {attributes:true, attributeFilter:['data-open','aria-hidden','inert','style']});
    if (app) observer.observe(app, {attributes:true, attributeFilter:['data-project-id','data-session-id']});
    listen(window, 'scroll', sync, true);
    listen(window, 'resize', sync);
    listen(drawer, 'transitionrun', sync);
    listen(drawer, 'transitionend', sync);
    listen(drawer, 'transitioncancel', sync);
    listen(document, 'visibilitychange', sync);
    listen(window, 'pagehide', () => { pageHidden = true; sync(); });
    listen(window, 'pageshow', () => { pageHidden = false; sync(); });
    const bus = window.__TAURI__?.event;
    if (bus?.listen) Promise.resolve(bus.listen('athena-embedded-browser-location', ({payload}) => {
      const url = address(payload?.url, allowed());
      if (!interactive() || !pageUrl || !url || payload.scopeId !== scopeId() ||
          payload.navigationId !== navigationId || !Number.isSafeInteger(payload.sequence) || payload.sequence <= lastSequence) return;
      lastSequence = payload.sequence;
      if (urlInput.value === pageUrl || document.activeElement !== urlInput) urlInput.value = url;
      pageUrl = url;
      status.textContent = '';
    }, {target:{kind:'Webview', label:'native'}})).then(off => { if (disposed) off?.(); else unlisten = off; }).catch(error => {
      if (!disposed) status.textContent = message(error);
    });

    function dispose() {
      if (disposed) return;
      disposed = true;
      invalidate(); syncDock();
      events.abort(); resize.disconnect(); observer.disconnect(); unlisten?.();
      root.remove(); host.style.height = previousHeight;
      mounted = null;
    }
    controls();
    if (!window.__TAURI__?.core?.invoke) status.textContent = 'Open Athena desktop to use the browser.';
    mounted = Object.freeze({host, navigate, sync, dispose});
    sync();
    return mounted;
  }
  window.AthenaEmbeddedBrowser = Object.freeze({mount});
  function autoMountNative() {
    if (mounted) return;
    const shell = document.getElementById('athena-codex');
    if (!shell?.hasAttribute('data-native-desktop')) return;
    const slot = document.querySelector('#athena-side-view #sv-browser');
    if (slot) mount(slot);
  }
  window.addEventListener('athena:ready', autoMountNative);
  window.addEventListener('athena:open-side-view', () => Promise.resolve().then(autoMountNative), true);
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', () => Promise.resolve().then(autoMountNative), {once:true});
  else Promise.resolve().then(autoMountNative);
})();
