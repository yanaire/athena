/* This bootstrap only runs package code inside an opaque guest without native IPC. */
(() => {
  'use strict';
  function guestBootstrap(config, render) {
    if (window.parent === window || window.__TAURI__ || window.__TAURI_INTERNALS__ || window.ipc ||
        window.chrome?.webview || window.webkit?.messageHandlers?.ipc) return;
    const channel = new MessageChannel();
    const send = (type, payload) => channel.port1.postMessage(JSON.stringify({
      version: 1, projectId: config.projectId, type, payload
    }));
    Object.defineProperty(window, 'athenaSurface', { value: Object.freeze({
      select: fields => send('selection', fields),
      readArtifact: (requestId, offset, length) => send('artifact.read', { requestId, offset, length })
    }) });
    channel.port1.onmessage = event => {
      const msg = JSON.parse(event.data);
      if (msg.version === 1 && msg.projectId === config.projectId)
        window.dispatchEvent(new CustomEvent('athena:' + msg.type, { detail: msg.payload }));
    };
    if (typeof render === 'function') render();
    else document.write(render);
    window.parent.postMessage(JSON.stringify({ version: 1, projectId: config.projectId, type: 'connect', nonce: config.nonce }), '*', [channel.port2]);
  }

  const surfaces = /* packaged guest entries */ null;
  if (!surfaces) {
    window.AthenaPluginSurfaceGuest = guestBootstrap;
    return;
  }
  const config = document.currentScript.dataset;
  if (!Object.hasOwn(surfaces, config.pluginId)) return;
  const surface = surfaces[config.pluginId];
  guestBootstrap(config, () => {
    const content = new DOMParser().parseFromString(surface.html, 'text/html');
    document.title = content.title;
    document.head.append(...content.head.querySelectorAll('style'));
    document.body.replaceChildren(...content.body.childNodes);
    surface.run();
  });
})();
