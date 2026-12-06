import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { createContext, Script } from 'node:vm';
import '../ui/moonshot-live-artifact-bus.js';

const source = new URL('../ui/moonshot-live-artifact-bus.js', import.meta.url);
const { createBus, replay } = globalThis.AthenaLiveArtifactBus;
const taskStatus = {
  'workflow.task_started': 'running',
  'workflow.task_completed': 'succeeded',
  'workflow.task_failed': 'failed',
};
const eventCount = 1_000;

function fixture() {
  return Array.from({ length: eventCount / 10 }, (_, index) => {
    const taskId = `task-${index}`;
    const workerId = `bot-${index % 5}`;
    const dependencies = [];
    if (index > 0) dependencies.push(`task-${index - 1}`);
    if (index > 1) dependencies.push(`task-${Math.floor((index - 2) / 2)}`);
    const step = (kind, payload, artifacts = [], worker = workerId) => ({
      raw: { kind, ...(worker ? { workerId: worker } : {}), payload: { taskId, ...payload } },
      artifacts,
    });
    return [
      step('bot.status', { status: 'queued' }),
      step('workflow.task_started', { dependencies }),
      step('chat.message', { text: `Inspect ${taskId}` }, [], index % 4 ? workerId : null),
      step('tool.completed', { name: 'cad.export', receipt: { name: `part-${index}.STL` } }, ['cad']),
      step('tool.completed', { tool: 'matlab.compute', receipt: { matrix: [[index, index + 1]] } }, ['matlab']),
      step('tool.completed', { name: 'spice.simulate', receipt: { transient_samples: [[0, index], [1, 0]] } }, ['spice']),
      step('terminal.output', { text: `Read ${taskId}`, status: 'ignored', dependencies: ['unrelated'] }),
      step('browser.action', { receipt: { url: `https://example.test/${index}`, action: 'navigate' } }, ['browser']),
      step(index % 7 ? 'workflow.task_completed' : 'workflow.task_failed', {}),
      step('chat.message', { text: `Review ${taskId}` }, [], `observer-${index % 2}`),
    ];
  }).flat();
}

// A full scan serves as both the reference projection and the rebuild baseline.
function rebuild(rows, cursor) {
  const chat = [];
  const terminal = [];
  const bots = new Map();
  const turns = new Map();
  const nodes = new Map();
  const edges = [];
  for (let offset = 0; offset < cursor; offset += 1) {
    const row = rows[offset];
    const { kind, workerId, payload } = row.raw;
    const status = taskStatus[kind];
    if (kind === 'chat.message' || row.artifacts.length) chat.push(row);
    if (/^(tool|terminal|browser)\./.test(kind) || row.artifacts.some(({ kind }) => kind === 'browser')) terminal.push(row);
    if (workerId) {
      const botStatus = kind === 'bot.status' ? payload.status : status;
      if (!bots.has(workerId)) turns.set(workerId, []);
      turns.get(workerId).push(row);
      bots.set(workerId, { id: workerId, status: botStatus ?? bots.get(workerId)?.status ?? null });
    }
    if (status) {
      nodes.set(payload.taskId, { id: payload.taskId, status });
      for (const dependency of payload.dependencies ?? []) edges.push({ from: dependency, to: payload.taskId });
    }
  }
  return {
    cursor,
    chat,
    terminal,
    group: { bots: [...bots.values()], turns: (id) => turns.get(id) ?? [] },
    workflow: { nodes: [...nodes.values()], edges },
  };
}

function observable(view) {
  return {
    cursor: view.cursor,
    chat: Array.from(view.chat, ({ seq }) => seq),
    group: Array.from(view.group.bots, ({ id, status }) => [id, status, Array.from(view.group.turns(id), ({ seq }) => seq)]),
    workflow: {
      nodes: Array.from(view.workflow.nodes, ({ id, status }) => [id, status]),
      edges: Array.from(view.workflow.edges, ({ from, to }) => [from, to]),
    },
    terminal: Array.from(view.terminal, ({ seq }) => seq),
  };
}

function digest(value) {
  return createHash('sha256').update(JSON.stringify(value)).digest('hex');
}

function canonicalRows(bus) {
  return Array.from({ length: bus.length }, (_, index) => bus.eventAt(index + 1));
}

function sourceBelongsTo(raw, sourceValue) {
  return raw === sourceValue || (raw && typeof raw === 'object' && Object.values(raw).some((value) => sourceBelongsTo(value, sourceValue)));
}

function seedRows() {
  const bus = createBus();
  return fixture().map(({ raw }) => bus.append(raw));
}

function measure(count, operation) {
  let value;
  const samples = Array.from({ length: count }, (_, index) => {
    const start = performance.now();
    value = operation(index);
    return performance.now() - start;
  });
  const total = samples.reduce((sum, sample) => sum + sample, 0);
  samples.sort((first, second) => first - second);
  const median = (samples[Math.floor((count - 1) / 2)] + samples[Math.floor(count / 2)]) / 2;
  return { value, totalMs: total, medianMs: median, p99Ms: samples[Math.ceil(count * 0.99) - 1] };
}

function retain(approach) {
  const rows = seedRows();
  if (approach === 'rebuild') return { log: rows, view: rebuild(rows, rows.length) };
  const bus = replay(rows.map(({ raw }) => raw));
  return { log: bus, view: bus.snapshot() };
}

async function measureHeap(approach) {
  // Warm the same path before measuring a fresh, still-reachable log and fully read final view.
  digest(observable(retain(approach).view));
  await setImmediate();
  for (let cycle = 0; cycle < 3; cycle += 1) globalThis.gc();
  const before = process.memoryUsage().heapUsed;
  globalThis.retainedBenchmarkView = retain(approach);
  const projectionSha256 = digest(observable(globalThis.retainedBenchmarkView.view));
  await setImmediate();
  for (let cycle = 0; cycle < 3; cycle += 1) globalThis.gc();
  const bytes = process.memoryUsage().heapUsed - before;
  assert.equal(globalThis.retainedBenchmarkView.log.length, eventCount);
  const log = globalThis.retainedBenchmarkView.log;
  const canonicalLogSha256 = digest(Array.isArray(log) ? log : canonicalRows(log));
  console.log(JSON.stringify({ bytes, projectionSha256, canonicalLogSha256 }));
}

function isolatedHeap(approach) {
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  const child = spawnSync(process.execPath, ['--expose-gc', fileURLToPath(import.meta.url), '--measure-heap', approach], { env, encoding: 'utf8' });
  assert.ifError(child.error);
  assert.equal(child.status, 0, child.stderr);
  return JSON.parse(child.stdout);
}

if (process.argv[2] === '--measure-heap') {
  await measureHeap(process.argv[3]);
} else {
  test('replays all 1,001 cursors with the same independently rebuilt projections', () => {
    const bus = createBus();
    const entries = fixture();
    const observed = [bus.snapshot()];
    const rows = entries.map(({ raw, artifacts }, offset) => {
      const row = bus.append(raw);
      assert.equal(row.seq, offset + 1);
      assert.equal(bus.eventAt(row.seq), row);
      assert.equal(row.kind, raw.kind);
      assert.equal(row.botId, raw.workerId ?? null);
      assert.equal(row.taskId, raw.payload.taskId);
      assert.deepEqual(row.raw, raw);
      assert.deepEqual(row.artifacts.map(({ kind }) => kind), artifacts);
      for (const artifact of row.artifacts) {
        assert.ok(sourceBelongsTo(row.raw, artifact.source));
        assert.ok(Object.isFrozen(artifact.source));
      }
      const expectedStatus = raw.kind === 'bot.status' ? raw.payload.status : taskStatus[raw.kind];
      if (expectedStatus) assert.equal(row.status, expectedStatus);
      observed.push(bus.snapshot());
      return row;
    });
    const replayed = replay(JSON.parse(JSON.stringify(rows.map(({ raw }) => raw))));
    assert.equal(replayed.length, eventCount);
    assert.equal(bus.length, eventCount);
    for (let cursor = 0; cursor <= eventCount; cursor += 1) {
      const expected = observable(rebuild(rows, cursor));
      assert.deepEqual(observable(observed[cursor]), expected, `held snapshot at ${cursor}`);
      assert.deepEqual(observable(bus.snapshot(cursor)), expected, `historical snapshot at ${cursor}`);
      assert.deepEqual(observable(replayed.snapshot(cursor)), expected, `replayed snapshot at ${cursor}`);
    }
    const finalView = observable(bus.snapshot());
    assert.equal(finalView.chat.length, 600);
    assert.equal(finalView.terminal.length, 500);
    assert.equal(finalView.group.length, 7);
    assert.equal(finalView.workflow.nodes.length, 100);
    assert.equal(finalView.workflow.edges.length, 197);
    assert.equal(digest(canonicalRows(replayed)), digest(rows));
    const newRow = replayed.append({ kind: 'chat.message', payload: { text: 'Continued after restore' } });
    assert.equal(newRow.seq, eventCount + 1);
    assert.equal(replayed.snapshot().chat.at(-1), newRow);
    assert.deepEqual(observable(replayed.snapshot(eventCount)), finalView);
  });

  test('owns an immutable source, exposes the same canonical row across views, and rejects cyclic input atomically', () => {
    const bus = createBus();
    const raw = { kind: 'tool.completed', workerId: 'bot-0', payload: { tool: 'matlab.compute', receipt: { matrix: [[3, 4]] } } };
    const row = bus.append(raw);
    const historical = bus.snapshot();
    assert.notEqual(row.raw, raw);
    assert.ok(Object.isFrozen(row) && Object.isFrozen(row.raw) && Object.isFrozen(row.artifacts) && Object.isFrozen(row.artifacts[0]));
    assert.ok(Object.isFrozen(row.raw.payload.receipt.matrix[0]));
    assert.equal(row.artifacts[0].source, row.raw.payload.receipt);
    assert.ok(Object.isFrozen(historical));
    raw.payload.receipt.matrix[0][0] = 9;
    assert.equal(row.raw.payload.receipt.matrix[0][0], 3);
    assert.equal(historical.chat.length, 1);
    assert.equal(historical.terminal.length, 1);
    assert.equal(historical.group.turns('bot-0').length, 1);
    assert.equal(historical.group.turns('absent').length, 0);
    assert.equal(historical.chat.at(0), row);
    assert.equal(historical.terminal.at(0), row);
    assert.equal(historical.group.turns('bot-0').at(0), row);

    const notifications = [];
    const unsubscribe = bus.subscribe((view, event) => notifications.push([view, event]));
    assert.deepEqual(notifications, [[historical, null]]);
    assert.equal(notifications[0][0], historical);
    const cyclic = { kind: 'chat.message', payload: {} };
    cyclic.payload.ref = cyclic;
    assert.throws(() => bus.append(cyclic));
    assert.equal(bus.length, 1);
    assert.equal(bus.snapshot(), historical);
    assert.equal(notifications.length, 1);
    assert.throws(() => bus.eventAt(0), RangeError);
    assert.throws(() => bus.eventAt(2), RangeError);
    assert.throws(() => bus.snapshot(-1), RangeError);
    assert.throws(() => bus.snapshot(2), RangeError);

    const next = bus.append({ kind: 'chat.message', payload: { text: 'After rejected input' } });
    assert.equal(next.seq, 2);
    assert.equal(next.botId, null);
    assert.equal(next.taskId, null);
    assert.equal(next.status, null);
    assert.equal(notifications.length, 2);
    assert.equal(notifications[1][0], bus.snapshot());
    assert.equal(notifications[1][1], next);
    assert.deepEqual([...historical.chat], [row]);
    assert.deepEqual([...historical.terminal], [row]);
    assert.deepEqual([...historical.group.turns('bot-0')], [row]);
    unsubscribe();
    bus.append({ kind: 'chat.message', payload: { text: 'Unsubscribed' } });
    assert.equal(notifications.length, 2);
  });

  test('classifies receipts using their extension, payload, and producing tool', () => {
    const completed = (name, result) => ({ kind: 'tool.completed', payload: { round: 1, id: name, name, result } });
    const cases = [
      [{ name: 'part.STL' }, 'cad'],
      [{ path: 'part.obj' }, 'cad'],
      [{ filename: 'part.step' }, 'cad'],
      [{ kind: 'cad3d', name: 'exported part' }, 'cad'],
      [{ name: 'analysis.m' }, 'matlab'],
      [{ name: 'circuit.cir' }, 'spice'],
      [{ x: [0, 1], y: [2, 3] }, 'matlab'],
      [{ ac_sweep: { frequency_hz: [100, 200], gain_v_per_v: [1, 0.7] } }, 'spice'],
      [completed('spice.simulate', { x: [0, 1], y: [2, 3] }), 'spice'],
      [completed('current_browser_page', { title: 'Harbor measurements A17' }), 'browser'],
      [{ kind: 'chat.message', payload: { text: 'Open analysis.m', files: ['part.stl'] } }, null],
      [{ kind: 'tool.completed', payload: { name: 'matlab.compute', arguments: { name: 'analysis.m' } } }, null],
      [completed('matlab.compute', { ok: true }), null],
      [completed('matlab.compute', { success: false, name: 'analysis.m' }), null],
      [{ kind: 'tool.failed', payload: { name: 'current_browser_page', result: { title: 'Stale title' } } }, null],
    ];
    const bus = createBus();
    for (const [raw, family] of cases) {
      const row = bus.append(raw);
      assert.deepEqual(row.artifacts.map(({ kind }) => kind), family ? [family] : [], JSON.stringify(raw));
      if (family) assert.ok(sourceBelongsTo(row.raw, row.artifacts[0].source));
      if (family === 'browser') {
        assert.equal(row.artifacts[0].source, row.raw.payload.result);
        assert.equal(bus.snapshot().chat.at(-1), row);
        assert.equal(bus.snapshot().terminal.at(-1), row);
      }
    }
    const exported = bus.append(completed('freecad.export', { outputFiles: ['part.step', 'verification.json'] }));
    assert.deepEqual(exported.artifacts, [{ kind: 'cad', source: 'part.step' }]);
    const mixed = bus.append(completed('freecad.export', { kind: 'cad3d', files: [{ name: 'verify.m' }] }));
    const result = mixed.raw.payload.result;
    assert.deepEqual(mixed.artifacts.map(({ kind }) => kind), ['cad', 'matlab']);
    assert.equal(mixed.artifacts[0].source, result);
    assert.equal(mixed.artifacts[1].source, result.files[0]);
  });

  test('rejects missing and self dependencies without mutating the DAG or notifying listeners', () => {
    const bus = createBus();
    const start = (taskId, dependencies) => ({ kind: 'workflow.task_started', workerId: 'bot', payload: { taskId, dependencies } });
    const root = bus.append(start('root', []));
    const before = bus.snapshot();
    const delivered = [];
    const unsubscribe = bus.subscribe((_, row) => delivered.push(row));
    assert.throws(() => bus.append(start('child', ['root', 'missing'])));
    assert.throws(() => bus.append(start('self', ['self'])));
    assert.equal(bus.snapshot(), before);
    assert.equal(bus.length, 1);
    assert.deepEqual(delivered, [null]);
    assert.equal(before.workflow.nodes.at(-1).event, root);
    const child = bus.append(start('child', ['root']));
    assert.equal(child.seq, 2);
    const done = bus.append({
      kind: 'workflow.task_completed', workerId: 'bot',
      payload: { taskId: 'child', receipt: { browserTabId: 'verified-tab', action: 'open' } },
    });
    const live = bus.snapshot();
    assert.equal(done.artifacts[0].kind, 'browser');
    assert.equal(done.artifacts[0].source, done.raw.payload.receipt);
    assert.equal(bus.eventAt(done.seq), done);
    assert.equal(live.workflow.nodes.at(-1).event, done);
    assert.equal(live.chat.at(-1), done);
    assert.equal(live.group.turns('bot').at(-1), done);
    assert.equal(live.terminal.at(-1), done);
    assert.equal(live.workflow.edges.at(-1).event, child);
    assert.deepEqual(observable(live).workflow.edges, [['root', 'child']]);
    assert.deepEqual(observable(before).workflow.edges, []);
    assert.deepEqual(delivered, [null, child, done]);
    unsubscribe();
  });

  test('replays native manuscript and EMG journal fixtures with exact-edition edges and delegated status', () => {
    const load = (name) => replay(JSON.parse(readFileSync(new URL(`../../../docs/integration/evidence/${name}.json`, import.meta.url), 'utf8')));
    const manuscript = load('manuscript-stage-events');
    const manuscriptView = manuscript.snapshot();
    assert.equal(manuscript.length, 19);
    assert.equal(manuscriptView.workflow.nodes.length, 8);
    assert.equal(manuscriptView.workflow.edges.length, 16);
    const [outline, plot] = manuscriptView.workflow.nodes;
    const firstEdge = manuscriptView.workflow.edges.at(0);
    assert.equal(firstEdge.from, outline.id);
    assert.equal(firstEdge.to, plot.id);
    const published = outline.event.raw.payload.editions;
    assert.ok(firstEdge.event.raw.payload.inputEditions.some((input) => published.some((pin) =>
      pin.project === input.project && pin.name === input.name && pin.version === input.version && pin.sha256 === input.sha256)));
    assert.equal(manuscript.snapshot(firstEdge.event.seq - 1).workflow.edges.length, 0);

    const emg = load('emg-delegated-tool-events');
    assert.equal(emg.length, 7);
    assert.deepEqual(Array.from(emg.snapshot().group.bots, ({ id, status }) => [id, status]), [
      ['chief', 'succeeded'], ['data-analyst', 'succeeded'], ['paper-explorer', 'cancelled'],
    ]);
  });

  test('a failing listener leaves the commit and other subscribers intact', () => {
    const bus = createBus();
    const failure = new Error('Listener failure');
    const unsubscribe = bus.subscribe((_, row) => {
      if (row) throw failure;
    });
    const delivered = [];
    bus.subscribe((view, row) => delivered.push([view, row]));
    const raw = { kind: 'chat.message', payload: { text: 'Delivered once' } };
    assert.throws(() => bus.append(raw), (error) => error instanceof AggregateError && error.errors[0] === failure);
    assert.equal(bus.length, 1);
    assert.equal(delivered.length, 2);
    assert.equal(delivered[1][0], bus.snapshot());
    assert.equal(delivered[1][1], bus.eventAt(1));
    unsubscribe();
    assert.equal(bus.append(raw).seq, 2);
  });

  test('loads as a classic browser script without dynamic code generation and as CommonJS', () => {
    const browser = createContext({}, { codeGeneration: { strings: false, wasm: false } });
    new Script('globalThis.window = globalThis').runInContext(browser);
    new Script(readFileSync(source, 'utf8'), { filename: fileURLToPath(source) }).runInContext(browser);
    const api = browser.AthenaLiveArtifactBus;
    assert.equal(typeof api.createBus, 'function');
    assert.equal(browser.window.AthenaLiveArtifactBus, api);
    const event = { kind: 'chat.message', payload: { text: 'Classic script' } };
    const browserBus = api.replay([event]);
    assert.equal(browserBus.snapshot().chat.at(0).raw.payload.text, 'Classic script');

    const directory = mkdtempSync(join(tmpdir(), 'athena-artifact-cjs-'));
    try {
      const file = join(directory, 'moonshot-live-artifact-bus.cjs');
      copyFileSync(source, file);
      const commonJS = createRequire(import.meta.url)(file);
      const commonJSBus = commonJS.createBus();
      assert.equal(commonJSBus.append(event).kind, event.kind);
      assert.equal(commonJS.replay([event]).length, 1);
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  test('benchmarks synchronous fan-out to four views against full projection rebuilds', (t) => {
    const rows = seedRows();
    const readers = [
      ['chat', ({ chat }) => [chat.at(-1)?.seq]],
      ['group', ({ group }, row) => {
        const bot = group.bots.at(-1);
        return [group.turns(row?.botId ?? bot?.id).at(-1)?.seq, bot?.id, bot?.status];
      }],
      ['workflow', ({ workflow }) => {
        const node = workflow.nodes.at(-1);
        const edge = workflow.edges.at(-1);
        return [node?.id, node?.status, edge?.from, edge?.to];
      }],
      ['terminal', ({ terminal }) => [terminal.at(-1)?.seq]],
    ];
    const observers = () => readers.map(([name, read]) => {
      const hash = createHash('sha256');
      let deliveries = 0;
      return {
        consume(view, row) {
          if (!row) return;
          deliveries += 1;
          hash.update(JSON.stringify(read(view, row)));
        },
        report: () => [name, { deliveries, sha256: hash.digest('hex') }],
      };
    });
    const incremental = () => {
      const bus = createBus();
      const attached = observers();
      const unsubscribeCallbacks = attached.map(({ consume }) => bus.subscribe(consume));
      const timing = measure(rows.length, (index) => {
        bus.append(rows[index].raw);
        return bus.snapshot();
      });
      unsubscribeCallbacks.forEach((unsubscribe) => unsubscribe());
      return { bus, ...timing, deliveries: Object.fromEntries(attached.map(({ report }) => report())) };
    };
    const full = () => {
      const attached = observers();
      const timing = measure(rows.length, (index) => {
        const view = rebuild(rows, index + 1);
        for (const { consume } of attached) consume(view, rows[index]);
        return view;
      });
      return { ...timing, deliveries: Object.fromEntries(attached.map(({ report }) => report())) };
    };
    incremental();
    full();
    const { bus, value: incrementalView, deliveries, ...incrementalTiming } = incremental();
    const { value: rebuiltView, deliveries: rebuiltDeliveries, ...rebuildTiming } = full();
    assert.ok(incrementalTiming.p99Ms < 5, `Incremental p99 was ${incrementalTiming.p99Ms} ms`);
    assert.deepEqual(deliveries, rebuiltDeliveries);
    for (const { deliveries: count } of Object.values(deliveries)) assert.equal(count, eventCount);
    const projectionSha256 = digest(observable(incrementalView));
    const canonicalLogSha256 = digest(rows);
    assert.equal(digest(observable(rebuiltView)), projectionSha256);
    assert.equal(digest(canonicalRows(bus)), canonicalLogSha256);
    const incrementalHeap = isolatedHeap('incremental');
    const rebuildHeap = isolatedHeap('rebuild');
    for (const heap of [incrementalHeap, rebuildHeap]) {
      assert.equal(heap.projectionSha256, projectionSha256);
      assert.equal(heap.canonicalLogSha256, canonicalLogSha256);
    }

    const wireLog = JSON.stringify(rows.map(({ raw }) => raw));
    const restart = measure(20, () => replay(JSON.parse(wireLog)).snapshot());
    assert.equal(digest(observable(restart.value)), projectionSha256);

    const cursorCount = rows.length + 1;
    const cursors = Array.from({ length: cursorCount }, (_, index) => (317 * index + 137) % cursorCount);
    assert.equal(new Set(cursors).size, cursorCount);
    const historical = measure(cursorCount, (index) => {
      const cursor = cursors[index];
      const view = bus.snapshot(cursor);
      return readers.map(([, read]) => read(view, rows[cursor - 1]));
    });
    const finalCursor = cursors.at(-1);
    const historicalReference = rebuild(rows, finalCursor);
    assert.deepEqual(historical.value, readers.map(([, read]) => read(historicalReference, rows[finalCursor - 1])));

    const hydrate = (size) => {
      const bus = replay(rows.slice(0, size).map(({ raw }) => raw));
      const expected = bus.snapshot();
      let observed;
      const handler = (view, event) => {
        assert.equal(event, null);
        observed = view;
      };
      const { p99Ms } = measure(1_000, () => {
        observed = undefined;
        const unsubscribe = bus.subscribe(handler);
        assert.equal(observed, expected);
        unsubscribe();
      });
      return p99Ms;
    };
    const reportTiming = ({ totalMs, p99Ms }, heap) => ({
      totalMs: Number(totalMs.toFixed(3)),
      p99Ms: Number(p99Ms.toFixed(6)),
      retainedHeapBytes: heap.bytes,
    });
    t.diagnostic(JSON.stringify({
      events: rows.length,
      equivalent: true,
      projectionSha256,
      canonicalLogSha256,
      observerReads: { deliveriesPerView: rows.length, sha256: digest(deliveries) },
      incrementalAppendFourSubscribersAndSnapshot: reportTiming(incrementalTiming, incrementalHeap),
      fullProjectionRebuildAndFourObservers: reportTiming(rebuildTiming, rebuildHeap),
      lateSubscribeAndUnsubscribeP99Ms: { at10Events: Number(hydrate(10).toFixed(6)), at1000Events: Number(hydrate(1_000).toFixed(6)) },
      freshBusJsonParseReplayAndFirstSnapshot: { repetitions: 20, medianMs: Number(restart.medianMs.toFixed(6)) },
      permutedHistoricalSnapshotAndFourTailReads: { cursors: cursorCount, p99Ms: Number(historical.p99Ms.toFixed(6)) },
    }));
    t.diagnostic('Append and rebuild use warmed code and the same four observer reads and fingerprints. Rebuild starts from canonical rows and excludes ingest. Fresh-bus restore starts from serialized JSON in memory. Retained heap measures the matched log and final view after GC in separate Node processes with no attached observers.');
  });
}
