import assert from 'node:assert/strict';
import { createHash, webcrypto } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import vm from 'node:vm';

const requireQa = createRequire(new URL('../qa/package.json', import.meta.url));
const dependencyPaths = [fileURLToPath(new URL('../qa', import.meta.url))];
if (process.env.ATHENA_QA_DEPENDENCIES) dependencyPaths.push(process.env.ATHENA_QA_DEPENDENCIES);
const { parseHTML } = requireQa(requireQa.resolve('linkedom', { paths: dependencyPaths }));
const surfacesScripts = ['surfaces-contract.js', 'surface-renderer.js', 'engineering-renderers.js'];

function setup(markup = '<main></main>', scripts = [], configure = () => {}) {
  const { window: dom, document } = parseHTML('<html><body>' + markup + '</body></html>');
  const copied = [];
  const navigator = { clipboard: { async writeText(value) { copied.push(value); } } };
  const window = {
    document, navigator, CustomEvent: dom.CustomEvent, Event: dom.Event, MutationObserver: dom.MutationObserver,
    addEventListener: dom.addEventListener.bind(dom), removeEventListener: dom.removeEventListener.bind(dom),
    dispatchEvent: dom.dispatchEvent.bind(dom)
  };
  configure(window);
  const context = vm.createContext({
    window, document, navigator, CustomEvent: window.CustomEvent,
    MutationObserver: window.MutationObserver, AbortController, TextDecoder, crypto: webcrypto, setTimeout, clearTimeout
  });
  for (const file of [...scripts, 'unified-chat-canvas.js']) {
    const source = new URL('../ui/' + file, import.meta.url);
    vm.runInContext(readFileSync(source, 'utf8'), context, { filename: file });
  }
  function click(container, selector) {
    const button = container.querySelector(selector);
    assert.ok(button, 'Missing control ' + selector);
    button.dispatchEvent(new window.Event('click', { bubbles: true, cancelable: true }));
    return button;
  }
  return {
    window, document, copied, click, host: document.body.firstElementChild,
    chat: window.AthenaUnifiedChat
  };
}

const action = name => '[data-auc-action="' + name + '"]';
const cardFor = (host, kind) => host.querySelector('.auc-card[data-kind="' + kind + '"]');
const tick = () => new Promise(resolve => setImmediate(resolve));
const untrustedLabel = '"><img src="javascript:fixture()" onerror="fixture()"><style>p{}</style><script>fixture()</script>';
function assertPreviewCsp(card) {
  assert.equal(card.querySelector('script, style, iframe, object, embed, foreignObject'), null);
  for (const node of [card, ...card.querySelectorAll('*')]) {
    for (const { name, value } of node.attributes) {
      assert.doesNotMatch(name, /^(?:on|style$|srcdoc$)/i);
      if (/^(?:src|href|xlink:href|formaction)$/i.test(name)) {
        assert.doesNotMatch(value.replace(/[\u0000-\u0020]/g, ''), /^(?:javascript:|vbscript:|data:text\/html)/i);
      }
    }
  }
}

const cad = {
  kind: 'cad3d',
  id: 'fixture-cad',
  title: 'Bracket',
  data: {
    vertices: [[0, 0, 0], [3, 0, 0], [1, 2, 0], [1, 0, 4]],
    faces: [[0, 1, 2], [0, 1, 3], [1, 2, 3], [2, 0, 3]]
  }
};
const plot = {
  kind: 'matlab_plot',
  id: 'fixture-plot',
  title: 'Frequency response',
  data: {
    series: [
      { name: 'Observed', x: [1, 10, 100], y: [1, 10, 100] },
      { name: 'Model', x: [1, 10, 100], y: [2, 12, 95] }
    ],
    metrics: { cutoffHz: 12.5 }
  }
};
const table = {
  kind: 'data_table',
  id: 'fixture-table',
  title: 'Measurements',
  data: { columns: ['Channel', 'mV'], rows: [['CH1', 8.25], ['CH2', 0]] }
};

const fixtures = [
  [cad, 'svg polygon'],
  [{ ...cad, kind: 'mesh', id: 'fixture-mesh', title: 'Finite-element mesh' }, 'svg polygon'],
  [plot, 'svg path, svg polyline, svg circle'],
  [{ ...plot, kind: 'chart', id: 'fixture-chart', title: 'Efficiency' }, 'svg path, svg polyline, svg circle'],
  [{ ...plot, kind: 'scientific_signal', id: 'fixture-signal', title: 'EMG trace' }, 'svg path, svg polyline, svg circle'],
  [{
    kind: 'scientific_field', id: 'fixture-field', title: 'Stress distribution',
    data: { values: [[0, 1], [2, 4]] }
  }, 'svg rect'],
  [{
    kind: 'circuit', id: 'fixture-circuit', title: 'RC low-pass',
    text: 'R1 in out 1k\nC1 out 0 10n'
  }, 'svg'],
  [table, 'table tbody td']
];

for (const [artifact, previewSelector] of fixtures) {
  test(artifact.kind + ' renders a visible preview with an expand action', () => {
    const { chat, host } = setup();
    chat.renderInlineArtifact(host, artifact);
    const card = cardFor(host, artifact.kind);
    assert.ok(card);
    assert.ok(card.textContent.includes(artifact.title));
    assert.ok(card.querySelector(previewSelector), card.innerHTML);
    assert.equal(card.querySelector(action('expand')).textContent.trim(), '크게 보기');
  });
}

test('CAD controls change the projected geometry and reset the original view', () => {
  const { chat, host, click } = setup();
  chat.renderInlineArtifact(host, cad);
  const faces = () => [...host.querySelectorAll('svg polygon')];
  const points = () => faces().map(face => face.getAttribute('points'));
  const fills = () => faces().map(face => face.getAttribute('fill') ?? face.getAttribute('class'));
  const base = points();
  const appearance = fills();
  assert.equal(base.length, 4);
  click(host, action('rotate-x'));
  const rotatedX = points();
  assert.notDeepEqual(rotatedX, base);
  click(host, action('rotate-y'));
  const rotatedY = points();
  assert.notDeepEqual(rotatedY, rotatedX);
  click(host, action('zoom-in'));
  const zoomed = points();
  assert.notDeepEqual(zoomed, rotatedY);
  click(host, action('zoom-out'));
  assert.notDeepEqual(points(), zoomed);
  const solid = fills();
  const mode = click(host, action('mode'));
  assert.notDeepEqual(fills(), solid);
  assert.equal(mode.getAttribute('aria-pressed'), 'true');
  click(host, action('reset'));
  assert.deepEqual(points(), base);
  assert.deepEqual(fills(), appearance);
  assert.equal(mode.getAttribute('aria-pressed'), 'false');
});

test('CAD geometry accepts OBJ faces and labeled bounds, and discards malformed vertices and faces', () => {
  const { chat, host } = setup();
  const obj = chat.renderInlineArtifact(host, {
    name: 'bracket.obj', text: 'v 0 0 0\nv 3 0 1\nv 0 2 0\nf -3 -2 -1'
  }).element;
  assert.equal(obj.querySelectorAll('svg polygon').length, 1);
  assert.equal(obj.querySelector('svg').getAttribute('aria-label'), 'Projected mesh geometry');
  const bbox = chat.renderInlineArtifact(host, {
    name: 'housing.step', text: 'ISO-10303-21;', data: { dimensionsMm: [9, 3, 2] }
  }).element;
  assert.equal(bbox.querySelectorAll('svg polygon').length, 6);
  assert.equal(bbox.querySelector('svg').getAttribute('aria-label'), 'Isometric bounding box');
  assert.match(bbox.textContent, /Bounding box from reported dimensions/);
  const sanitized = chat.renderInlineArtifact(host, {
    ...cad, data: {
      vertices: [[0, 0, 0], [3, 0, 1], [0, 2, 0], [Infinity, 'invalid', 4], null],
      faces: [[0, 1, 2], [0, 1, 3], [0, 1, 4], [0, 1, 99]]
    }
  }).element;
  const points = [...sanitized.querySelectorAll('svg polygon')].map(face => face.getAttribute('points'));
  assert.deepEqual(points, [obj.querySelector('svg polygon').getAttribute('points')]);
  assert.doesNotMatch(sanitized.querySelector('svg').outerHTML, /Infinity|NaN/);
});

test('plot series, scale and copy controls act on the supplied samples and metrics', async () => {
  const { chat, host, copied, click } = setup();
  chat.renderInlineArtifact(host, plot);
  const traces = () => [...cardFor(host, plot.kind).querySelectorAll('svg [data-auc-series]')]
    .map(trace => ['d', 'points', 'cx', 'cy'].map(attribute => trace.getAttribute(attribute)));
  const initial = traces();
  assert.ok(initial.length >= 2);
  assert.equal(host.querySelectorAll(action('series')).length, 2);
  assert.equal(click(host, action('series')).getAttribute('aria-pressed'), 'false');
  assert.ok(traces().length < initial.length, 'Turning off a series must remove its geometry');
  click(host, action('series'));
  assert.deepEqual(traces(), initial);
  assert.equal(click(host, action('scale')).getAttribute('aria-pressed'), 'true');
  assert.notDeepEqual(traces(), initial);
  click(host, action('scale'));
  assert.deepEqual(traces(), initial);
  click(host, action('copy'));
  await tick();
  assert.equal(copied.length, 1);
  assert.match(copied[0], /12\.5/);
});

test('expand bubbles the original artifact and requests the Canvas tab', () => {
  const { chat, host, click } = setup();
  chat.renderInlineArtifact(host, cad);
  const events = [];
  host.addEventListener('athena:open-side-view', event => events.push(event));
  click(host, action('expand'));
  assert.equal(events.length, 1);
  assert.equal(events[0].detail.tab, 'canvas');
  assert.equal(events[0].detail.artifact, cad);
});

test('table rows preserve zero values and untrusted text stays literal', () => {
  const { chat, host } = setup();
  const untrusted = '<img src=x onerror=alert(1)>';
  chat.renderInlineArtifact(host, {
    ...table,
    title: untrusted,
    data: { columns: [untrusted, 'mV'], rows: [[untrusted, 0]] }
  });
  const card = cardFor(host, table.kind);
  assert.equal(card.querySelector('img, [onerror]'), null);
  assert.ok(card.textContent.includes(untrusted));
  assert.equal(card.querySelector('th').textContent, untrusted);
  assert.deepEqual([...card.querySelectorAll('tbody td')].map(cell => cell.textContent), [untrusted, '0']);
});

test('custom cards put supplied labels into text and omit inline script, handlers, styles and unsafe links', () => {
  const { chat, host } = setup();
  const inputs = [
    ...fixtures.map(([artifact]) => ({ ...artifact, title: untrustedLabel, uri: 'javascript:fixture()' })),
    { ...plot, title: untrustedLabel, data: {
      ...plot.data, xLabel: untrustedLabel, yLabel: untrustedLabel,
      series: [{ ...plot.data.series[0], name: untrustedLabel }], metrics: { [untrustedLabel]: untrustedLabel }
    } },
    { ...table, title: untrustedLabel, data: { columns: [untrustedLabel], rows: [[untrustedLabel]] } }
  ];
  for (const artifact of inputs) {
    const { element: card } = chat.renderInlineArtifact(host, artifact);
    assert.equal(card.querySelector('h3').textContent, untrustedLabel);
    assert.equal(card.querySelector('img'), null);
    assertPreviewCsp(card);
    if (artifact.data?.xLabel) {
      assert.equal(card.querySelector(action('series')).textContent, untrustedLabel);
      assert.ok([...card.querySelectorAll('svg text')].some(node => node.textContent === untrustedLabel));
      assert.equal(card.querySelector('dt').textContent, untrustedLabel);
      assert.equal(card.querySelector('dd').textContent, untrustedLabel);
    }
  }
});

test('stream events put artifact previews in their originating assistant messages', async t => {
  const { chat, host, window, document } = setup(
    '<main><article class="ac-stream-message" data-role="assistant" data-run-id="older"><p>Analyzing dimensions</p></article>'
      + '<article class="ac-stream-message" data-role="assistant" data-run-id="newer"><p>Analyzing signal</p></article></main>'
  );
  const stream = chat.attachToChatStream(host);
  t.after(() => stream.destroy());
  const publish = (target, name, detail) => target.dispatchEvent(new window.CustomEvent(name, { detail }));
  publish(window, 'athena:research-event', { kind: 'artifact.published', artifact: cad, runId: 'older' });
  publish(document, 'athena:artifact-created', { artifact: plot, runId: 'newer' });
  await tick();
  const older = host.querySelector('[data-run-id="older"]');
  const newer = host.querySelector('[data-run-id="newer"]');
  assert.equal(older.querySelector('p').textContent, 'Analyzing dimensions');
  assert.ok(cardFor(older, 'cad3d'));
  assert.equal(cardFor(older, 'matlab_plot'), null);
  assert.ok(cardFor(newer, 'matlab_plot'));
  publish(window, 'athena:artifact-created', { artifact: cad, runId: 'older' });
  await tick();
  assert.equal(older.querySelectorAll('.auc-card').length, 1);
});

test('pending artifacts wait for the matching run and do not cross session switches', async t => {
  const { chat, host, window } = setup(
    '<main id="athena-codex" data-session-id="first"><div id="ac-pi-transcript">'
      + '<article class="ac-stream-message" data-role="assistant" data-run-id="unrelated"></article></div></main>'
  );
  const transcript = host.querySelector('#ac-pi-transcript');
  const home = chat.mountUnifiedHome(host);
  t.after(() => home.destroy());
  const publish = (artifact, runId, sessionId) => window.dispatchEvent(
    new window.CustomEvent('athena:artifact-created', { detail: { artifact, runId, sessionId } })
  );
  const addAssistant = (runId) => {
    transcript.insertAdjacentHTML('beforeend', '<article class="ac-stream-message" data-role="assistant"></article>');
    const article = transcript.lastElementChild;
    article.dataset.runId = runId;
    return article;
  };

  publish(cad, 'late');
  await tick();
  assert.equal(transcript.querySelector('.auc-card'), null);
  const late = addAssistant('late');
  await tick();
  assert.ok(cardFor(late, 'cad3d'));

  publish(plot, 'other');
  host.dataset.sessionId = 'second';
  transcript.replaceChildren();
  const other = addAssistant('other');
  await tick();
  assert.equal(cardFor(other, 'matlab_plot'), null);
  publish(plot, 'other', 'first');
  await tick();
  assert.equal(cardFor(other, 'matlab_plot'), null);
  publish(plot, 'other', 'second');
  await tick();
  assert.ok(cardFor(other, 'matlab_plot'));
});

test('native replay previews the pinned CSV inside its existing publication row', async t => {
  const text = 'channel,amplitude\nCH1,23.75\n';
  const receipt = {
    project: 'project-a', session: 'session-a', name: 'samples.csv', version: 3,
    media_type: 'text/csv', size: Buffer.byteLength(text),
    sha256: createHash('sha256').update(text).digest('hex')
  };
  const artifact = { receipt, runId: 'owning-run', taskId: 'task-a', seq: 5 };
  const foreign = { ...artifact, receipt: { ...receipt, project: 'project-b', name: 'foreign.csv' } };
  const snapshot = {
    projectId: receipt.project, sessionId: receipt.session,
    timeline: [
      { kind: 'message', key: 'message', runId: artifact.runId, seq: 2,
        message: { role: 'assistant', text: 'The samples are ready.' } },
      { kind: 'artifact', key: 'foreign', ...foreign },
      { kind: 'artifact', key: 'csv', ...artifact }
    ],
    artifacts: [foreign, artifact]
  };
  const reads = [], opened = [];
  const { chat, host, window, click } = setup(
    '<main id="athena-codex" data-native-desktop="true" data-project-id="project-a" data-session-id="session-a">'
      + '<section id="ac-pi-transcript"></section></main>',
    [...surfacesScripts, 'native-results.js', 'pi-session-view.js', 'conversation-stream.js'],
    window => {
      window.AthenaApp = { getState: () => snapshot };
      window.__TAURI__ = { core: { async invoke(command, args) {
        reads.push([command, JSON.parse(JSON.stringify(args))]);
        return { receipt, text, truncated: false };
      } } };
    }
  );
  const transcript = host.querySelector('#ac-pi-transcript');
  const conversation = window.AthenaConversationStream.mount(transcript, { onOpenEdition: pin => opened.push(pin) });
  t.after(() => conversation.destroy());
  const home = chat.mountUnifiedHome(host);
  t.after(() => home.destroy());
  conversation.native(snapshot);
  await tick();
  assert.deepEqual(reads, [['native_publication_read', {
    projectId: receipt.project, name: receipt.name, version: receipt.version, sha256: receipt.sha256
  }]]);
  const row = transcript.querySelector('article[data-stream-key="csv:"]');
  assert.ok(row);
  const card = cardFor(row, 'data_table');
  assert.ok(card, row.textContent);
  assert.match(card.textContent, /23\.75/);
  assert.equal(transcript.querySelectorAll('.auc-card').length, 1);
  assert.doesNotMatch(host.textContent, /foreign\.csv/);
  click(row, 'button[data-stream-edition="csv:"]');
  assert.deepEqual(opened, [receipt]);
});

test('runtime preview renders only publication bytes whose size and digest match the receipt', async t => {
  const projectId = 'project-a', sessionId = 'session-a', runId = 'owning-run';
  const payload = JSON.stringify({
    series: [{ name: untrustedLabel, x: [1, 10, 100], y: [1, 10, 100] }],
    metrics: { measured: 23.75 }
  });
  const mediaType = 'application/json';
  const bytes = new TextEncoder().encode(payload);
  const sha256 = createHash('sha256').update(bytes).digest('hex');
  const artifact = {
    projectId, sessionId, runId, id: 'verified', name: 'verified.json', resultKind: 'matlab_plot',
    mimeType: mediaType, bytes: bytes.byteLength, sha256, version: 2
  };
  const workspace = {
    mode: 'runtime', projectId, sessionId, processes: [],
    artifacts: [
      artifact,
      { ...artifact, id: 'wrong-sha', name: 'wrong-sha.json', sha256: 'a'.repeat(64) },
      { ...artifact, id: 'wrong-size', name: 'wrong-size.json', bytes: bytes.byteLength + 1 }
    ]
  };
  const requests = [];
  let provideBytes;
  const waitForBytes = new Promise(resolve => { provideBytes = resolve; });
  const { chat, host, window } = setup(
    '<main id="athena-codex" data-project-id="project-a" data-session-id="session-a"><section id="ac-pi-transcript"></section></main>',
    [...surfacesScripts, 'result-files.js', 'pi-session-view.js', 'conversation-stream.js'],
    window => {
      window.AthenaApp = { getState: () => ({ workspace }) };
      window.fetch = async (path, options) => {
        requests.push([path, options.credentials, options.redirect]);
        return { ok: true, arrayBuffer: () => waitForBytes };
      };
    }
  );
  const transcript = host.querySelector('#ac-pi-transcript');
  const conversation = window.AthenaConversationStream.mount(transcript, { getWorkspace: () => workspace });
  const home = chat.mountUnifiedHome(host);
  t.after(() => { home.destroy(); conversation.destroy(); });
  conversation.history([{
    role: 'assistant', content: 'Results are published.',
    athena: { projectId, sessionId, runId, attemptId: 'attempt-a' }
  }]);
  await tick();
  assert.deepEqual(requests, workspace.artifacts.map(({ id }) => [
    '/api/artifacts/session-a/' + id, 'same-origin', 'error'
  ]));
  assert.equal(transcript.querySelectorAll('[data-asr-inline-artifact]').length, 3);
  assert.equal(transcript.querySelectorAll('.auc-card').length, 0);
  await new Promise((resolve, reject) => {
    const observer = new window.MutationObserver(() => {
      if (transcript.querySelectorAll('.auc-card').length !== 3) return;
      clearTimeout(timeout);
      observer.disconnect();
      resolve();
    });
    const timeout = setTimeout(() => {
      observer.disconnect();
      reject(new Error('Timed out waiting for verified preview and two rejected payloads'));
    }, 1000);
    observer.observe(transcript, { childList: true, subtree: true });
    provideBytes(bytes.buffer);
  });
  const cards = [...transcript.querySelectorAll('.auc-card')];
  const byTitle = title => cards.find(card => card.getAttribute('aria-label') === title);
  const verified = byTitle('verified.json');
  assert.match(verified.textContent, /23\.75/);
  assert.ok(verified.querySelector('svg [data-auc-series]'));
  assert.equal(verified.querySelector(action('series')).textContent, untrustedLabel);
  for (const title of ['wrong-sha.json', 'wrong-size.json']) {
    const rejected = byTitle(title);
    assert.match(rejected.textContent, /Could not read the pinned edition/);
    assert.doesNotMatch(rejected.textContent, /23\.75/);
    assert.equal(rejected.querySelector('svg'), null);
  }
  for (const card of cards) assertPreviewCsp(card);
});

test('unified home absorbs tool tabs and opens the larger Canvas from an inline result', t => {
  const { chat, host, click } = setup(
    '<main id="athena-codex"><nav class="ac-primary-nav"><button>Chat</button><button id="workspace-tab">Workspace</button>'
      + '<button id="settings">Settings</button></nav><div data-workspace-tab="simulation"></div>'
      + '<div data-workspace-tab="files"></div><div data-workspace-tab="bundle"></div>'
      + '<div id="ac-pi-transcript"><article class="ac-stream-message" data-role="assistant"></article></div></main>'
  );
  const home = chat.mountUnifiedHome(host);
  t.after(() => home.destroy());
  assert.equal(host.dataset.unifiedChat, 'true');
  assert.ok(host.querySelector('#workspace-tab').hasAttribute('data-auc-absorbed'));
  assert.ok(host.querySelector('[data-workspace-tab="simulation"]').hasAttribute('data-auc-absorbed'));
  for (const selector of ['#settings', '[data-workspace-tab="files"]', '[data-workspace-tab="bundle"]']) {
    assert.equal(host.querySelector(selector).hasAttribute('data-auc-absorbed'), false);
  }
  const inline = host.querySelector('#ac-pi-transcript article');
  chat.renderInlineArtifact(inline, cad);
  click(inline, action('expand'));
  const drawer = host.querySelector('.auc-drawer');
  assert.ok(drawer);
  assert.equal(drawer.hidden, false);
  assert.ok(cardFor(drawer, 'cad3d').querySelector('svg polygon'));
  assert.ok(cardFor(inline, 'cad3d').querySelector('svg polygon'));
});

test('existing Files and Bundle controls retain their listeners in the drawer and return to their owners', t => {
  const { chat, host, click } = setup(
    '<main id="athena-codex"><div id="files-owner"><span id="files-before"></span><section class="ac-product-workspace">'
      + '<button id="existing-files">File action</button></section><span id="files-after"></span></div>'
      + '<div id="bundle-owner"><details><summary>Research Bundle</summary><button data-bundle-action="export">Export</button>'
      + '</details><span id="bundle-after"></span></div><button data-athena-action="settings">Existing settings</button></main>'
  );
  const home = chat.mountUnifiedHome(host);
  t.after(() => home.destroy());
  const drawer = host.querySelector('.auc-drawer');
  const workspace = host.querySelector('.ac-product-workspace');
  const bundle = host.querySelector('#bundle-owner details');
  const actions = [];
  workspace.querySelector('#existing-files').addEventListener('click', () => actions.push('file'));
  bundle.querySelector('[data-bundle-action]').addEventListener('click', () => actions.push('bundle'));
  host.querySelector('[data-athena-action="settings"]').addEventListener('click', () => actions.push('settings'));
  assert.equal(host.querySelector(action('files')).disabled, false);
  assert.equal(host.querySelector(action('bundle')).hidden, false);

  click(host, action('files'));
  assert.equal(drawer.hidden, false);
  assert.equal(drawer.querySelector('.ac-product-workspace'), workspace);
  click(drawer, '#existing-files');
  click(drawer, action('close'));
  assert.equal(drawer.hidden, true);
  assert.equal(workspace.parentElement.id, 'files-owner');
  assert.equal(workspace.previousElementSibling.id, 'files-before');
  assert.equal(workspace.nextElementSibling.id, 'files-after');

  click(host, action('bundle'));
  assert.equal(drawer.hidden, false);
  assert.equal(drawer.querySelector('details'), bundle);
  click(drawer, '[data-bundle-action="export"]');
  click(host, action('settings'));
  assert.equal(drawer.hidden, true);
  assert.equal(bundle.parentElement.id, 'bundle-owner');
  assert.equal(bundle.nextElementSibling.id, 'bundle-after');
  assert.deepEqual(actions, ['file', 'bundle', 'settings']);
});

test('native Settings without an existing button delegates once to the desktop action handler', t => {
  const { chat, host, click } = setup('<main id="athena-codex" data-native-desktop="true"></main>');
  const home = chat.mountUnifiedHome(host);
  t.after(() => home.destroy());
  const targets = [];
  host.addEventListener('click', event => {
    const settings = event.target.closest('[data-action="settings"]');
    if (settings) targets.push(settings);
  });
  const button = click(host, action('settings'));
  assert.equal(button.hidden, false);
  assert.deepEqual(targets, [button]);
});

test('CSV and circuit metadata use the established Surfaces renderers', () => {
  const { chat, host } = setup(undefined, surfacesScripts);
  chat.renderInlineArtifact(host, {
    kind: 'data_table', id: 'csv-preview', title: 'observations.csv', mediaType: 'text/csv',
    text: 'channel,mV\nCH1,8.25\nCH2,0', verificationState: 'integrity_verified'
  });
  const csv = cardFor(host, 'data_table');
  assert.ok(csv.querySelector('[data-asr-kind="data_table"]'));
  assert.match(csv.textContent, /Integrity Verified/i);
  assert.deepEqual([...csv.querySelectorAll('tbody td')].map(cell => cell.textContent), ['CH1', '8.25', 'CH2', '0']);
  chat.renderInlineArtifact(host, {
    kind: 'circuit', id: 'circuit-summary', title: 'Circuit summary',
    data: { cutoffHz: 1591 }
  });
  const circuit = cardFor(host, 'circuit');
  assert.ok(circuit.querySelector('[data-asr-kind="circuit"]'));
  assert.match(circuit.textContent, /Measured cutoff\s*1591/);
  chat.renderInlineArtifact(host, { ...plot, verificationState: 'integrity_verified' });
  assert.match(cardFor(host, 'matlab_plot').querySelector('header').textContent, /Integrity Verified/i);
});

test('a failing engineering renderer leaves a usable preview card', () => {
  const { chat, host, window } = setup();
  let calls = 0;
  window.AthenaEngineeringRenderers = {
    mountEngineeringSurface(node) {
      calls += 1;
      node.textContent = 'Interrupted delegated rendering';
      throw new Error('Renderer unavailable');
    }
  };
  const circuit = {
    kind: 'circuit', id: 'failed-renderer', title: 'Circuit summary', data: { cutoffHz: 1591 }
  };
  chat.renderInlineArtifact(host, circuit);
  const card = cardFor(host, 'circuit');
  assert.equal(calls, 1);
  assert.ok(card);
  assert.ok(card.querySelector(action('expand')));
  assert.ok(!card.textContent.includes('Interrupted delegated rendering'));
});

test('missing geometry and malformed table data produce deterministic fallbacks', () => {
  const { chat, host, document } = setup();
  for (const artifact of [
    { kind: 'cad3d', id: 'empty-cad', title: 'Unpreviewable CAD' },
    { ...table, data: { columns: ['Channel', 'mV'], rows: null } }
  ]) {
    chat.renderInlineArtifact(host, artifact);
    const first = cardFor(host, artifact.kind);
    assert.ok(first);
    assert.ok(first.textContent.includes(artifact.title));
    assert.equal(first.querySelector('svg polygon, tbody td'), null);
    assert.ok(first.textContent.replace(artifact.title, '').replace('크게 보기', '').trim());
    const secondHost = document.createElement('div');
    chat.renderInlineArtifact(secondHost, artifact);
    assert.equal(cardFor(secondHost, artifact.kind).textContent, first.textContent);
  }
});

// From the repo root: ATHENA_TEST_CHROMIUM=/path/to/chromium node --test athena-backend-handoff/athena-codex-ui/tests/unified-chat-canvas.test.mjs
if (process.env.ATHENA_TEST_CHROMIUM) {
  test('real Chromium enforces strict CSP while desktop and mobile drawers stay interactive', { timeout: 30000 }, async t => {
    const { chromium } = requireQa(requireQa.resolve('playwright', { paths: dependencyPaths }));
    const browser = await chromium.launch({ executablePath: process.env.ATHENA_TEST_CHROMIUM });
    t.after(() => browser.close());

    const origin = 'https://athena-canvas.test';
    const csp = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; base-uri 'none'; object-src 'none'";
    const load = name => readFileSync(new URL('../ui/' + name, import.meta.url), 'utf8');
    const listener = `
      window.canvasFixture = { violations: [], actions: [] };
      document.addEventListener('securitypolicyviolation', event => {
        window.canvasFixture.violations.push({ directive: event.effectiveDirective, blocked: event.blockedURI });
      });
      document.querySelector('#existing-file').addEventListener('click', () => window.canvasFixture.actions.push('file'));
      document.querySelector('[data-bundle-action]').addEventListener('click', () => window.canvasFixture.actions.push('bundle'));
    `;
    const artifacts = fixtures.map(([item], i) => i ? item : { ...item, title: untrustedLabel });
    const mount = `
      const root = document.querySelector('#athena-codex');
      const assistant = root.querySelector('[data-role="assistant"]');
      window.AthenaUnifiedChat.mountUnifiedHome(root);
      for (const artifact of ${JSON.stringify(artifacts)}) window.AthenaUnifiedChat.renderInlineArtifact(assistant, artifact);
    `;
    for (const [theme, viewport] of [['light', { width: 1280, height: 900 }], ['dark', { width: 390, height: 844 }]]) {
      const mobile = theme === 'dark';
      const page = await browser.newPage({ viewport, colorScheme: theme });
      page.setDefaultTimeout(5000);
      const requestsOutsideFixture = [], pageErrors = [];
      page.on('pageerror', error => pageErrors.push(String(error)));
      const html = `<!doctype html><html lang="en"><head><meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <link rel="stylesheet" href="/fixture.css"><link rel="stylesheet" href="/canvas.css">
        <script defer src="/listener.js"></script><script defer src="/canvas.js"></script><script defer src="/mount.js"></script></head>
        <body><main id="athena-codex" data-theme="${theme}">
          <nav class="ac-primary-nav"><button>Workspace</button></nav>
          <div class="ac-stage"><section class="ac-workspace"><div id="ac-pi-transcript">
            <article class="ac-stream-message" data-role="assistant"></article></div></section></div>
          <div id="files-owner" hidden><section class="ac-product-workspace"><button id="existing-file">Existing file</button></section></div>
          <div id="bundle-owner" hidden><details><summary>Research bundle</summary>
            <button data-bundle-action="export">Export bundle</button></details></div>
        </main></body></html>`;
      const pages = new Map([
        ['/', ['text/html; charset=utf-8', html]],
        ['/favicon.ico', ['image/x-icon', '']],
        ['/fixture.css', ['text/css', 'body{margin:0}.ac-stage{height:100vh}.ac-workspace{height:100%;overflow:auto}']],
        ['/canvas.css', ['text/css', load('unified-chat-canvas.css')]],
        ['/canvas.js', ['text/javascript; charset=utf-8', load('unified-chat-canvas.js')]],
        ['/listener.js', ['text/javascript; charset=utf-8', listener]],
        ['/mount.js', ['text/javascript; charset=utf-8', mount]]
      ]);
      await page.route('**/*', async route => {
        const url = new URL(route.request().url());
        const asset = url.origin === origin && pages.get(url.pathname);
        if (!asset) {
          requestsOutsideFixture.push(url.href);
          await route.abort();
          return;
        }
        await route.fulfill({ contentType: asset[0], body: asset[1], headers: { 'content-security-policy': csp } });
      });
      try {
        await page.goto(origin, { waitUntil: 'load' });
        const inline = page.locator('#ac-pi-transcript');
        assert.equal(await inline.locator('.auc-card').count(), fixtures.length);
        for (const [artifact, selector] of fixtures) {
          const preview = inline.locator('.auc-card[data-kind="' + artifact.kind + '"]');
          assert.equal(await preview.locator(selector).first().isVisible(), true, artifact.kind + ' in ' + theme);
        }
        assert.equal(await inline.locator('.auc-card h3').first().textContent(), untrustedLabel);
        const expand = inline.locator(action('expand')).first();
        const drawer = page.locator('.auc-drawer');
        const close = drawer.locator(action('close'));
        await expand.click();
        await drawer.waitFor({ state: 'visible' });
        assert.equal(await close.evaluate(button => document.activeElement === button), true);
        const placement = await drawer.evaluate(node => {
          const rect = node.getBoundingClientRect(), stage = node.closest('.ac-stage').getBoundingClientRect();
          const style = getComputedStyle(node);
          return { position: style.position, modal: node.matches(':modal'), trace: style.getPropertyValue('--auc-trace-1').trim(),
            right: rect.right, width: rect.width, stageRight: stage.right, stageWidth: stage.width };
        });
        assert.equal(placement.position, mobile ? 'fixed' : 'absolute');
        assert.equal(placement.modal, mobile);
        assert.equal(placement.trace, mobile ? '#80c5d4' : '#27687a');
        assert.ok(Math.abs(placement.right - placement.stageRight) < 1);
        assert.ok(Math.abs(placement.width - (mobile ? viewport.width : placement.stageWidth * 0.48)) < 1);
        assert.ok(await drawer.locator('svg polygon').first().isVisible());
        await page.keyboard.press('Escape');
        await drawer.waitFor({ state: 'hidden' });
        assert.equal(await expand.evaluate(button => document.activeElement === button), true);

        await page.locator(action('files')).click();
        await drawer.locator('.ac-product-workspace #existing-file').click();
        await close.click();
        assert.equal(await page.locator('#files-owner .ac-product-workspace').count(), 1);
        await page.locator(action('bundle')).click();
        await drawer.locator('details[open] [data-bundle-action]').click();
        await close.click();
        assert.equal(await page.locator('#bundle-owner details:not([open])').count(), 1);
        assert.deepEqual(await page.evaluate(() => window.canvasFixture.actions), ['file', 'bundle']);
        assert.deepEqual(await page.evaluate(() => window.canvasFixture.violations), []);
        assert.deepEqual(requestsOutsideFixture, []);
        assert.deepEqual(pageErrors, []);

        await page.evaluate(() => {
          const script = document.createElement('script');
          script.textContent = 'window.inlineControlRan = true';
          const style = document.createElement('style');
          style.textContent = 'body { outline: 10px solid red }';
          document.head.append(script, style);
        });
        await page.waitForFunction(() => window.canvasFixture.violations.length >= 2);
        const blocked = await page.evaluate(() => window.canvasFixture.violations.map(event => event.directive).sort());
        assert.deepEqual(blocked, ['script-src-elem', 'style-src-elem']);
        assert.equal(await page.evaluate(() => window.inlineControlRan), undefined);
      } finally {
        await page.close();
      }
    }
  });
}
