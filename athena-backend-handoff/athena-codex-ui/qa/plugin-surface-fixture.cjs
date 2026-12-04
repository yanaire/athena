'use strict';

const assert = require('node:assert/strict');
const { webcrypto } = require('node:crypto');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { MessageChannel } = require('node:worker_threads');
const { parseHTML, EventTarget, Event, CustomEvent } = require('linkedom');

const ui = path.join(__dirname, '../ui');
const packages = path.resolve(__dirname, '../../../examples/plugins');
const scripts = ['surfaces-contract.js', 'mcp-app-host.js', 'engineering-renderers.js',
  'surface-csv-viewer.js', 'surface-signal-viewer.js', 'surface-nifti-viewer.js', 'plugin-surface-guest.js', 'surface-sdk.js'];

function host(extraScripts = []) {
  const { document } = parseHTML('<html><body><main></main></body></html>');
  // Use per-realm event targets: linkedom's default window forwards expandos to Node's global.
  const window = new EventTarget();
  const context = vm.createContext({ window, document, TextEncoder, TextDecoder, CustomEvent,
    crypto: webcrypto, structuredClone, Uint8Array });
  for (const file of [...scripts, ...extraScripts]) {
    vm.runInContext(readFileSync(path.join(ui, file), 'utf8'), context, { filename: file });
  }
  return { window, document, container: document.querySelector('main'), sdk: window.AthenaSurfaceSdk };
}

// Execute the SDK's actual srcdoc bootstrap, then the HTML it writes, in a second realm.
// Only window.postMessage delivery and the browser HTML parser are adapted for Node.
function guest(t, h, injected = {}) {
  const frame = h.container.querySelector('iframe');
  const { document: bootstrap } = parseHTML(frame.srcdoc);
  const window = Object.assign(new EventTarget(), injected);
  const source = {};
  Object.defineProperty(frame, 'contentWindow', { value: source, configurable: true });
  let connect, channel, document;
  window.parent = { postMessage(data, origin, ports) {
    assert.equal(origin, '*');
    connect = { data, ports, origin: 'null', source };
  } };
  const context = vm.createContext({ window, document: bootstrap, CustomEvent,
    MessageChannel: class extends MessageChannel {
      constructor() { super(); channel = this; }
    } });
  bootstrap.write = html => {
    ({ document } = parseHTML(html));
    context.document = document;
    for (const script of document.querySelectorAll('script')) {
      vm.runInContext(script.textContent, context, { filename: 'surface.html' });
    }
  };
  vm.runInContext(bootstrap.querySelector('script').textContent, context, { filename: 'srcdoc' });
  t.after(() => { channel?.port1.close(); channel?.port2.close(); });
  function handshake(overrides) {
    h.window.dispatchEvent(Object.assign(new Event('message'), connect, overrides));
  }
  return { document, window, frame, bootstrap, channel, connect, handshake };
}

function nextEvent(target, type) {
  return new Promise(resolve => target.addEventListener(type, e => resolve(e.detail), { once: true }));
}

const examples = [
  { id: 'rc-circuit-analyzer', args: { resistance_ohm: 1000, capacitance_f: 1e-6 },
    row: 1, cells: ['159.155', '-3.0103', '-45'],
    selection(s, result) { assert.deepEqual(s.range, [result.cutoff_hz, result.cutoff_hz]); } },
  { id: 'biosignal-stats', args: { csv: 'EMG,ECG\n0,-3\n0,3\n', noise_rms: 1 },
    row: 1, cells: ['ECG', '2', '3', '6', '0', '3', '9.54243'],
    selection(s) { assert.deepEqual(s.channels, ['ECG']); assert.equal(s.passage, 'Statistics for 2 samples'); } },
  { id: 'csv-experiment-compare', args: { baseline_csv: 'score,latency\n80,8\n120,12\n',
      candidate_csv: 'score,latency\n90,10\n120,14\n', lower_is_better: ['latency'] },
    row: 1, cells: ['latency', '10', '12', '2', '20', 'regression'],
    selection(s) { assert.deepEqual(s.channels, ['latency']); assert.match(s.passage, /delta 2 \(regression\)/); } }
];

module.exports = { host, guest, nextEvent, examples, packages, ui };
