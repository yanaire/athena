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

  const surfaces = {
"rc-circuit-analyzer": { html: "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>RC low-pass response</title>\n<style>\n  :root { color-scheme: light dark; font: 15px/1.5 system-ui, sans-serif; }\n  body { margin: 1.2rem; } h1 { font-size: 1.25rem; }\n  .table-wrap { overflow: auto; } table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }\n  th, td { text-align: start; padding: .45rem .65rem; border-bottom: 1px solid #8887; }\n  label, button { font: inherit; } select, button { margin: .7rem .5rem .1rem 0; padding: .4rem; }\n</style></head><body><h1>RC low-pass response</h1><p id=\"summary\" aria-live=\"polite\">Waiting for tool output\u2026</p>\n<div class=\"table-wrap\"><table><thead><tr><th scope=\"col\">Frequency (Hz)</th><th scope=\"col\">Gain (dB)</th><th scope=\"col\">Phase (\u00b0)</th></tr></thead><tbody></tbody></table></div>\n<label>Selection <select disabled></select></label><button type=\"button\" disabled>Send selection to Agent</button>\n</body></html>\n", run() {

(() => {
  'use strict';
  const summary = document.querySelector('#summary'), body = document.querySelector('tbody');
  const choose = document.querySelector('select'), send = document.querySelector('button');
  const fmt = n => Number(n.toPrecision(6)).toString();
  let rows = [];
  function describe(result) {
    const points = result.points;
    summary.textContent = 'Cutoff ' + fmt(result.cutoff_hz) + ' Hz · Time constant ' + fmt(result.time_constant_s) +
      ' s · Half-power error ' + fmt(result.verification.half_power_error);
    return points.map(p => ({ label: fmt(p.frequency_hz) + ' Hz', cells: [fmt(p.frequency_hz), fmt(p.gain_db), fmt(p.phase_deg)],
      selection: { range: [p.frequency_hz, p.frequency_hz], passage: 'Bode response at ' + p.frequency_hz + ' Hz' } }));
  }
  window.addEventListener('athena:update', event => {
    body.replaceChildren();
    choose.replaceChildren();
    send.disabled = choose.disabled = true;
    try { rows = describe(event.detail); }
    catch (_) { rows = []; summary.textContent = 'Waiting for tool output…'; }
    rows.forEach(({ label, cells }, i) => {
      const row = document.createElement('tr');
      for (const value of cells) {
        const td = document.createElement('td');
        td.textContent = String(value);
        row.append(td);
      }
      body.append(row);
      const option = document.createElement('option');
      option.value = String(i);
      option.textContent = label;
      choose.append(option);
    });
    send.disabled = choose.disabled = !rows.length;
  });
  send.onclick = () => {
    const row = rows[Number(choose.value)];
    if (row) window.athenaSurface.select(row.selection);
  };
})();

} },
"biosignal-stats": { html: "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>Channel statistics</title>\n<style>\n  :root { color-scheme: light dark; font: 15px/1.5 system-ui, sans-serif; }\n  body { margin: 1.2rem; } h1 { font-size: 1.25rem; }\n  .table-wrap { overflow: auto; } table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }\n  th, td { text-align: start; padding: .45rem .65rem; border-bottom: 1px solid #8887; }\n  label, button { font: inherit; } select, button { margin: .7rem .5rem .1rem 0; padding: .4rem; }\n</style></head><body><h1>Channel statistics</h1><p id=\"summary\" aria-live=\"polite\">Waiting for tool output\u2026</p>\n<div class=\"table-wrap\"><table><thead><tr><th scope=\"col\">Channel</th><th scope=\"col\">Samples</th><th scope=\"col\">RMS</th><th scope=\"col\">Peak-to-peak</th><th scope=\"col\">Mean</th><th scope=\"col\">Population SD</th><th scope=\"col\">SNR (dB)</th></tr></thead><tbody></tbody></table></div>\n<label>Selection <select disabled></select></label><button type=\"button\" disabled>Send selection to Agent</button>\n</body></html>\n", run() {

(() => {
  'use strict';
  const summary = document.querySelector('#summary'), body = document.querySelector('tbody');
  const choose = document.querySelector('select'), send = document.querySelector('button');
  const fmt = n => Number(n.toPrecision(6)).toString();
  let rows = [];
  function describe(result) {
    summary.textContent = 'Noise reference · ' + result.noise_method.replaceAll('_', ' ');
    return result.channels.map(c => ({ label: c.name, cells: [c.name, c.samples, fmt(c.rms), fmt(c.peak_to_peak),
      fmt(c.mean), fmt(c.std), c.snr_status === 'finite' ? fmt(c.snr_db) : c.snr_status.replaceAll('_', ' ')],
      selection: { channels: [c.name], passage: 'Statistics for ' + c.samples + ' samples' } }));
  }
  window.addEventListener('athena:update', event => {
    body.replaceChildren();
    choose.replaceChildren();
    send.disabled = choose.disabled = true;
    try { rows = describe(event.detail); }
    catch (_) { rows = []; summary.textContent = 'Waiting for tool output…'; }
    rows.forEach(({ label, cells }, i) => {
      const row = document.createElement('tr');
      for (const value of cells) {
        const td = document.createElement('td');
        td.textContent = String(value);
        row.append(td);
      }
      body.append(row);
      const option = document.createElement('option');
      option.value = String(i);
      option.textContent = label;
      choose.append(option);
    });
    send.disabled = choose.disabled = !rows.length;
  });
  send.onclick = () => {
    const row = rows[Number(choose.value)];
    if (row) window.athenaSurface.select(row.selection);
  };
})();

} },
"csv-experiment-compare": { html: "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>Experiment comparison</title>\n<style>\n  :root { color-scheme: light dark; font: 15px/1.5 system-ui, sans-serif; }\n  body { margin: 1.2rem; } h1 { font-size: 1.25rem; }\n  .table-wrap { overflow: auto; } table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }\n  th, td { text-align: start; padding: .45rem .65rem; border-bottom: 1px solid #8887; }\n  label, button { font: inherit; } select, button { margin: .7rem .5rem .1rem 0; padding: .4rem; }\n</style></head><body><h1>Experiment comparison</h1><p id=\"summary\" aria-live=\"polite\">Waiting for tool output\u2026</p>\n<div class=\"table-wrap\"><table><thead><tr><th scope=\"col\">Metric</th><th scope=\"col\">Baseline mean</th><th scope=\"col\">Candidate mean</th><th scope=\"col\">Delta</th><th scope=\"col\">Change (%)</th><th scope=\"col\">Result</th></tr></thead><tbody></tbody></table></div>\n<label>Selection <select disabled></select></label><button type=\"button\" disabled>Send selection to Agent</button>\n</body></html>\n", run() {

(() => {
  'use strict';
  const summary = document.querySelector('#summary'), body = document.querySelector('tbody');
  const choose = document.querySelector('select'), send = document.querySelector('button');
  const fmt = n => Number(n.toPrecision(6)).toString();
  let rows = [];
  function describe(result) {
    summary.textContent = result.regressions + ' of ' + result.metrics.length + ' metrics regressed';
    return result.metrics.map(m => ({ label: m.name, cells: [m.name, fmt(m.baseline), fmt(m.candidate), fmt(m.delta),
      m.percent_change === undefined ? 'Undefined (zero baseline)' : fmt(m.percent_change), m.classification],
      selection: { channels: [m.name], passage: m.name + ': delta ' + m.delta + ' (' + m.classification + ')' } }));
  }
  window.addEventListener('athena:update', event => {
    body.replaceChildren();
    choose.replaceChildren();
    send.disabled = choose.disabled = true;
    try { rows = describe(event.detail); }
    catch (_) { rows = []; summary.textContent = 'Waiting for tool output…'; }
    rows.forEach(({ label, cells }, i) => {
      const row = document.createElement('tr');
      for (const value of cells) {
        const td = document.createElement('td');
        td.textContent = String(value);
        row.append(td);
      }
      body.append(row);
      const option = document.createElement('option');
      option.value = String(i);
      option.textContent = label;
      choose.append(option);
    });
    send.disabled = choose.disabled = !rows.length;
  });
  send.onclick = () => {
    const row = rows[Number(choose.value)];
    if (row) window.athenaSurface.select(row.selection);
  };
})();

} }
};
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
