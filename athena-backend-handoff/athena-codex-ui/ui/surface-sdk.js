/* Host-side adapter for the surface contract, scientific viewers and packaged HTML. */
(() => {
  'use strict';
  const C = window.AthenaSurfaceContract;
  const views = Object.freeze({ inline: 'inline_chat', workspace: 'expanded_workspace', inspector: 'research_inspector' });
  const viewers = Object.freeze({ large_csv: 'AthenaCsvViewer', biomedical_signal: 'AthenaSignalViewer', nifti_2d: 'AthenaNiftiViewer' });
  const maxBytes = 64 * 1024;
  const maxRead = 8 * 1024;
  const encode = new TextEncoder();
  const packaged = /* packaged surface pins */ null;
  const plain = v => v !== null && typeof v === 'object' && !Array.isArray(v);
  const keys = (v, allowed) => plain(v) && Object.keys(v).every(k => allowed.includes(k));
  const id = v => typeof v === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/.test(v) && !v.includes('..');
  function requireValue(ok, why) {
    if (!ok) throw new TypeError(why);
  }
  function wire(value) {
    const text = JSON.stringify(value);
    requireValue(typeof text === 'string' && text.length <= maxBytes && encode.encode(text).length <= maxBytes, 'Surface payload exceeds its byte limit.');
    return text;
  }
  function decode(text) {
    requireValue(typeof text === 'string' && text.length <= maxBytes && encode.encode(text).length <= maxBytes, 'Expected bounded JSON text.');
    return JSON.parse(text);
  }
  function selectionFields(data) {
    requireValue(keys(data, ['range', 'channels', 'slice', 'passage']), 'Invalid selection fields.');
    const { range = null, channels = [], slice = null, passage = null } = data;
    requireValue(range === null || (Array.isArray(range) && range.length === 2 && range.every(Number.isFinite) && range[0] <= range[1]), 'Invalid selection range.');
    requireValue(Array.isArray(channels) && channels.length <= 128 && channels.every(c => typeof c === 'string' && c.trim() && c.length <= 128), 'Invalid channels.');
    requireValue(slice === null || (Number.isSafeInteger(slice) && slice >= 0), 'Invalid slice.');
    requireValue(passage === null || (typeof passage === 'string' && passage.trim() && passage.length <= 8192), 'Invalid passage.');
    return { range: range && [...range], channels: [...channels], slice, passage };
  }

  function mount(container, options) {
    const { placement, surfaceId, getProjectId, plugin } = options;
    requireValue(container && Object.hasOwn(views, placement) && id(surfaceId) && typeof getProjectId === 'function', 'Invalid surface binding.');
    const projectId = getProjectId();
    const ref = Object.freeze(structuredClone(options.artifactRef));
    requireValue(id(projectId) && ref?.projectId === projectId && id(ref.artifactId) &&
      Number.isSafeInteger(ref.version) && ref.version > 0 && /^[a-f0-9]{64}$/.test(ref.sha256), 'Invalid project artifact pin.');
    const bytes = ref.sizeBytes ?? ref.bytes;
    requireValue(Number.isSafeInteger(bytes) && bytes >= 0, 'Invalid artifact size.');
    let surface, pluginId;
    if (plugin) {
      const manifest = plugin.manifest;
      pluginId = manifest.plugin_id;
      surface = manifest.surfaces.find(s => s.id === surfaceId);
      requireValue(manifest.schema_version === 1 && id(pluginId) && surface?.placement === placement && surface.media_type === 'text/html' &&
        typeof plugin.html === 'string' && encode.encode(plugin.html).length <= 256 * 1024 &&
        typeof options.getGrants === 'function', 'Invalid external surface binding.');
      if (packaged) {
        const pin = Object.hasOwn(packaged, pluginId) && packaged[pluginId];
        requireValue(pin && pin.version === manifest.version && pin.surfaceId === surfaceId && pin.placement === placement &&
          pin.html === plugin.html.replace(/\r\n/g, '\n') && !manifest.network_requirements?.length &&
          !surface.csp.connect_domains.length && !surface.csp.resource_domains.length, 'This offline plugin surface does not match the shipped package.');
      }
    } else {
      requireValue(Object.hasOwn(C.scientificSurfaces, surfaceId) && ref.viewer === surfaceId, 'Unknown scientific viewer.');
      C.scientificView(ref, views[placement], projectId);
    }
    const store = options.store || C.createSurfaceStore();
    let disposed = false, frame, renderer, port, connected, fallback, fallbackData, latestSelection = null, dimensions = null;
    let state = JSON.parse(wire(options.data ?? {}));
    const shell = document.createElement('section');
    shell.dataset.placement = placement;
    shell.dataset.surfaceId = surfaceId;
    function active() {
      requireValue(!disposed && getProjectId() === projectId, 'Surface outside the active project.');
      if (!plugin) return [];
      const grants = options.getGrants(projectId, pluginId);
      requireValue(Array.isArray(grants) && grants.some(g => g.projectId === projectId), 'No active plugin approval.');
      return grants;
    }
    function permits(capabilityId, scope, readOnly) {
      const match = c => c?.capabilityId === capabilityId && c.scope === scope && c.readOnly === readOnly && c.version === '1';
      return plugin.manifest.required_permissions.some(match) &&
        active().some(g => g.projectId === projectId && match(g.capability));
    }
    function send(type, payload) {
      const msg = wire({ version: 1, projectId, type, payload });
      if (port) port.postMessage(msg);
    }
    function update(data) {
      active();
      const next = JSON.parse(wire(data));
      send('update', next);
      state = next;
      if (fallbackData) fallbackData.textContent = JSON.stringify(next, null, 2);
      if (!plugin) shell.dispatchEvent(new CustomEvent('athena:update', { detail: next }));
    }
    function resize(width, height) {
      active();
      requireValue([width, height].every(n => Number.isSafeInteger(n) && n > 0 && n <= 16384), 'Invalid surface size.');
      dimensions = { width, height };
      shell.style.width = width + 'px';
      shell.style.height = height + 'px';
      send('resize', dimensions);
    }
    function selection(fields) {
      active();
      if (plugin) requireValue(permits('selection.send', surfaceId, true), 'Selection permission required.');
      const sourceId = plugin ? pluginId + '/' + surfaceId : surfaceId;
      latestSelection = { projectId, artifactId: ref.artifactId, artifactVersion: ref.version, sha256: ref.sha256,
        sourceKind: surfaceId, ...selectionFields(fields), provenance: { projectId, sourceKind: 'surface',
          sourceId, digest: ref.sha256, toolVersion: plugin?.manifest.version ?? null } };
      options.onSelection?.(structuredClone(latestSelection));
      return structuredClone(latestSelection);
    }
    function nativeSelection(artifact, data) {
      const ctx = C.buildStructuredSelectionContext(artifact, data);
      return selection({ range: ctx.timeRangeSeconds, channels: ctx.selectedChannels, slice: data.index ?? null,
        passage: JSON.stringify(ctx.niftiPlane ?? { rows: ctx.selectedRows, columns: ctx.selectedColumns }) });
    }
    function dispatchEvent(name, data = {}) {
      active();
      requireValue(id(name), 'Invalid event name.');
      const detail = JSON.parse(wire(data));
      send('event', { name, data: detail });
      shell.dispatchEvent(new CustomEvent('athena:event', { detail: { name, data: detail } }));
    }
    async function receive(event) {
      let requestId;
      try {
        active();
        const msg = decode(event.data);
        requireValue(keys(msg, ['version', 'projectId', 'type', 'payload']) && msg.version === 1 && msg.projectId === projectId, 'Invalid protocol envelope.');
        if (msg.type === 'selection') { selection(msg.payload); return; }
        requireValue(msg.type === 'artifact.read' && permits('artifact.read', surfaceId, true) &&
          keys(msg.payload, ['requestId', 'offset', 'length']), 'Unsupported surface request.');
        const { offset, length } = msg.payload;
        requireValue(id(msg.payload.requestId) && Number.isSafeInteger(offset) && offset >= 0 &&
          Number.isSafeInteger(length) && length > 0 && length <= maxRead && offset <= bytes - length, 'Invalid artifact range.');
        requestId = msg.payload.requestId;
        const result = await options.readArtifact({ projectId, artifactId: ref.artifactId, version: ref.version, sha256: ref.sha256, offset, length });
        if (!permits('artifact.read', surfaceId, true)) return;
        requireValue(result instanceof Uint8Array && result.byteLength === length, 'Incomplete artifact range.');
        send('artifact', { requestId, offset, bytes: Array.from(result) });
      } catch (_) {
        if (requestId && !disposed && getProjectId() === projectId) send('error', { requestId, code: 'read_failed' });
      }
    }
    function dispose() {
      if (disposed) return;
      disposed = true;
      if (connected) window.removeEventListener('message', connected);
      port?.close();
      renderer?.destroy();
      shell.remove();
    }
    function restore(target = container) {
      requireValue(getProjectId() === projectId, 'Restore requires the original active project.');
      dispose();
      const next = mount(target, { ...options, artifactRef: ref, store, data: state });
      if (dimensions) next.resize(dimensions.width, dimensions.height);
      return next;
    }

    active();
    if (plugin) {
      const mcp = window.AthenaMcpAppHost;
      const nonce = Array.from(crypto.getRandomValues(new Uint32Array(4)), n => n.toString(16).padStart(8, '0')).join('');
      frame = document.createElement('iframe');
      frame.setAttribute('sandbox', 'allow-scripts');
      frame.setAttribute('referrerpolicy', 'no-referrer');
      frame.setAttribute('title', pluginId + ' / ' + surfaceId);
      // Only the initial srcdoc load owns this binding.
      let loaded = false;
      frame.addEventListener('load', () => {
        if (loaded) dispose();
        loaded = true;
      });
      frame.style.width = frame.style.height = '100%';
      if (packaged) {
        const script = document.createElement('script');
        script.src = new URL('/native-assets/plugin-surface-guest.js', window.location.href).href;
        script.setAttribute('defer', '');
        Object.assign(script.dataset, { pluginId, projectId, nonce });
        const meta = document.createElement('meta');
        meta.httpEquiv = 'Content-Security-Policy';
        meta.content = mcp.buildContentSecurityPolicy().replace("script-src 'unsafe-inline'", 'script-src ' + script.src);
        frame.setAttribute('csp', meta.content);
        frame.srcdoc = '<!doctype html><html><head><meta charset="utf-8">' + meta.outerHTML + script.outerHTML + '</head><body></body></html>';
        frame.hidden = true;
        fallback = document.createElement('section');
        const status = document.createElement('p');
        status.setAttribute('role', 'status');
        status.textContent = 'Interactive view unavailable until a guest without desktop APIs connects.';
        fallbackData = document.createElement('pre');
        fallbackData.setAttribute('aria-label', 'Verified plugin output');
        fallbackData.style.whiteSpace = 'pre-wrap';
        fallbackData.style.overflowWrap = 'anywhere';
        fallbackData.textContent = options.data == null ? 'No verified result is available to preview.' : JSON.stringify(state, null, 2);
        fallback.append(status, fallbackData);
        shell.append(fallback);
      } else {
        const allowedCspDomains = (plugin.manifest.network_requirements || []).filter(s => permits('network.connect', s, false));
        const hostPolicy = { allowedCspDomains };
        const csp = { connectDomains: surface.csp.connect_domains, resourceDomains: surface.csp.resource_domains };
        frame.setAttribute('csp', mcp.buildContentSecurityPolicy(csp, hostPolicy));
        const literal = JSON.stringify(plugin.html).replace(/</g, '\\u003c');
        const bootstrap = '<html><head><script>(' + window.AthenaPluginSurfaceGuest.toString() + ')(' +
          JSON.stringify({ projectId, nonce }) + ',' + literal + ');</script></head></html>';
        frame.srcdoc = mcp.wrapSandboxedHtml(bootstrap, csp, hostPolicy);
      }
      connected = event => {
        if (disposed || port || event.source !== frame.contentWindow || event.origin !== 'null' || event.ports?.length !== 1) return;
        try {
          active();
          const msg = decode(event.data);
          requireValue(keys(msg, ['version', 'projectId', 'type', 'nonce']) && msg.type === 'connect' &&
            msg.version === 1 && msg.nonce === nonce && msg.projectId === projectId, 'Invalid handshake.');
          port = event.ports[0];
          port.onmessage = receive;
          window.removeEventListener('message', connected);
          send('update', state);
          if (dimensions) send('resize', dimensions);
          if (fallback) {
            fallback.hidden = true;
            frame.hidden = false;
          }
        } catch (_) { /* Invalid or stale handshake. */ }
      };
      window.addEventListener('message', connected);
      shell.append(frame);
    } else {
      renderer = window[viewers[surfaceId]].mount(shell, { ...options, store, artifactRef: ref, view: views[placement],
        onAskBot: nativeSelection, onRerun: nativeSelection });
    }
    container.replaceChildren(shell);
    return Object.freeze({ ready: renderer?.ready, update, resize, selection, dispatchEvent, dispose, restore });
  }

  window.AthenaSurfaceSdk = Object.freeze({ version: 1, placements: Object.freeze(Object.keys(views)),
    scientificSurfaces: C.scientificSurfaces, mount });
})();
