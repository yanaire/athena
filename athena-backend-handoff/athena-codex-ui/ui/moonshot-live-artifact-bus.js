/* Give each bus one ordered stream of already-scoped public JSON events or output
 * receipts. The bus owns a frozen copy at ingress. All projections reference that copy.
 * snapshot(n) reads the first n commits; subscribe(fn) immediately delivers the live head,
 * then (snapshot, row) after each commit. Iterables support length and at(), including -1.
 * group.bots exposes each bot's last reported status. workflow.nodes tracks individual tasks.
 * Persist eventAt(1..length).raw in order; replay(rawEvents) rebuilds a new writable bus.
 * A subscriber exception is reported after commit and delivery to the other subscribers.
 * Receipt classification supplies display hints. Opening files/tabs still needs the host.
 */
(function () {
  'use strict';

  const empty = Object.freeze([]);
  const identifier = value => typeof value === 'string' && value.trim().length > 0;
  const vector = value => Array.isArray(value) && value.length > 0 && value.every(Number.isFinite);
  const matrix = value => Array.isArray(value) && value.length > 0 &&
    value.every(row => vector(row) && row.length === value[0].length);
  const pairedVectors = (x, y) => vector(x) && vector(y) && x.length === y.length;

  // Copy exactly the JSON wire domain so caller mutation and JSON round trips agree.
  function ownJson(value, ancestors = new Set()) {
    if (value === null || typeof value === 'string' || typeof value === 'boolean') return value;
    if (Number.isFinite(value)) return value === 0 ? 0 : value;
    if (!value || typeof value !== 'object' || ancestors.has(value)) throw new TypeError('Expected acyclic JSON');
    const array = Array.isArray(value);
    const proto = Object.getPrototypeOf(value);
    if (!array && proto !== null && Object.getPrototypeOf(proto) !== null) throw new TypeError('Expected a JSON object');
    ancestors.add(value);
    const keys = Object.keys(value);
    if (array && keys.length !== value.length) throw new TypeError('Expected a dense JSON array');
    const copy = array ? [] : {};
    for (const key of keys) {
      if (array && key !== String(copy.length)) throw new TypeError('Expected a dense JSON array');
      const field = Object.getOwnPropertyDescriptor(value, key);
      if (!Object.hasOwn(field, 'value')) throw new TypeError('Expected a JSON field');
      const child = ownJson(field.value, ancestors);
      if (array) copy.push(child);
      else Object.defineProperty(copy, key, {value: child, enumerable: true});
    }
    ancestors.delete(value);
    return Object.freeze(copy);
  }

  const familyByFormat = new Map([
    ...['stl','obj','step','stp','fcstd','cad3d','cad_viewer','model/stl','model/obj','model/step'].map(k => [k,'cad']),
    ...['m','matlab','octave','text/x-matlab','application/x-matlab'].map(k => [k,'matlab']),
    ...['cir','spice','ngspice','circuit','ac_sweep','transient','application/x-spice'].map(k => [k,'spice']),
    ['browser_use','browser'], ['browser-use','browser']
  ]);

  function toolFamily(name) {
    if (typeof name !== 'string') return null;
    for (const part of name.toLowerCase().split('__')) {
      if (/^(?:current_browser_page$|browser(?:[._-]|$))/.test(part)) return 'browser';
      if (/^(?:matlab|octave)(?:[._-]|$)/.test(part)) return 'matlab';
      if (/^(?:ngspice|spice)(?:[._-]|$)/.test(part)) return 'spice';
      if (/^(?:freecad|cadquery)(?:[._-]|$)/.test(part)) return 'cad';
    }
    return null;
  }

  function artifactFamily(source, hint) {
    const name = typeof source === 'string' ? source :
      source.name ?? source.path ?? source.filename ?? source.fileName ?? source.uri ?? source.artifactId;
    if (typeof name === 'string') {
      const ext = /\.([a-z0-9]+)$/i.exec(name.split(/[?#]/, 1)[0])?.[1].toLowerCase();
      if (familyByFormat.has(ext)) return familyByFormat.get(ext);
      if ((hint === 'spice' || hint === 'matlab') && /^(?:csv|dat|svg|png|mat|fig|json)$/.test(ext)) return hint;
    }
    for (const tag of [source.kind, source.type, source.format, source.surface,
      source.mediaType, source.media_type, source.mimeType]) {
      if (typeof tag !== 'string') continue;
      const family = familyByFormat.get(tag.toLowerCase().split(';')[0].trim());
      if (family) return family;
    }
    const transient = source.transient ?? source;
    const ac = source.acSweep ?? source.ac_sweep ?? source;
    if ([source.transient_samples, source.ac_samples].some(a => Array.isArray(a) && a.length > 0) ||
        matrix(source.transient) || matrix(source.acSweep) || matrix(source.ac_sweep) ||
        pairedVectors(transient.time ?? transient.time_s, transient.voltage ?? transient.v_out_v) ||
        pairedVectors(ac.frequency ?? ac.frequency_hz ?? ac.frequenciesHz,
          ac.magnitude ?? ac.gain_v_per_v ?? ac.magnitudeDb)) return 'spice';
    if (matrix(source.matrix) || matrix(source) || pairedVectors(source.x, source.y)) {
      return hint === 'spice' || /^(?:tran|transient|ac|ac_sweep)$/i.test(source.analysis) ? 'spice' : 'matlab';
    }
    if (source.browserTabId || (identifier(source.url) &&
        (identifier(source.action) || identifier(source.screenshot))) ||
        (Array.isArray(source.tabs) && Object.hasOwn(source, 'active'))) return 'browser';
    if (hint === 'browser' && (identifier(source.title) || identifier(source.url) ||
        identifier(source.screenshot) || source.dispatched === true)) return 'browser';
    if (hint && source.type === 'image' && identifier(source.data) &&
        typeof source.mimeType === 'string' && source.mimeType.startsWith('image/')) return hint;
    if (source.curveSha256 && source.figureSha256) return toolFamily(source.program);
    return null;
  }

  // Follow output fields only. Logs, prompts and input filenames are not produced artifacts.
  const outputFields = ['result','receipt','artifact','artifacts','editions','outputFiles','outputs',
    'file','files','surfaces','workflowReceipt','structuredContent','resource','plot','plotVectors'];
  function detect(event, kind, payload) {
    const found = [];
    function visit(source, hint) {
      if (!source || !['object','string'].includes(typeof source)) return;
      if (source.isError === true || source.error || source.success === false || source.status === 'failed') return;
      const family = artifactFamily(source, hint);
      // Prefer the edition itself when a surface binding repeats its format.
      if (family && !(source.artifact && artifactFamily(source.artifact, hint) === family)) {
        found.push(Object.freeze({kind: family, source}));
      }
      if (Array.isArray(source)) {
        if (!family) for (const item of source) visit(item, hint);
        return;
      }
      for (const key of outputFields) {
        if (Object.hasOwn(source, key)) visit(source[key], hint);
      }
      if (Array.isArray(source.content)) {
        for (const block of source.content) {
          if (block?.type === 'image' || block?.type === 'resource') visit(block, hint);
        }
      }
    }

    if (kind === 'tool.completed' || kind === 'tool.receipt') {
      const hint = toolFamily(payload.tool ?? payload.tool_id ?? payload.name ?? event.tool);
      // A tool name alone proves no output. Use it to interpret an actual result/receipt.
      if (!payload.error && !payload.isError && payload.success !== false) {
        if (outputFields.some(key => Object.hasOwn(payload, key)) || Array.isArray(payload.content)) visit(payload, hint);
        else if (kind === 'tool.receipt' || (!Object.hasOwn(payload, 'arguments') &&
            !Object.hasOwn(payload, 'input'))) visit(payload, null);
      }
    } else if (kind.startsWith('browser.')) {
      visit(payload, 'browser');
    } else if (kind === 'artifact.published' || kind === 'evidence.opened' ||
        kind === 'workflow.task_completed' || kind === 'run.completed') {
      if (event.artifact && event !== payload) visit(event.artifact, null);
      for (const key of outputFields) if (Object.hasOwn(payload, key)) visit(payload[key], null);
      if (kind === 'evidence.opened' && event.followAiTarget?.browserTabId && !found.length)
        visit(event.followAiTarget, 'browser');
    }
    return Object.freeze(found);
  }

  const statuses = new Map([
    ['workflow.task_started','running'], ['workflow.task_completed','succeeded'],
    ['workflow.task_failed','failed'], ['workflow.task_cancelled','cancelled'],
    ['run.started','running'], ['run.completed','succeeded'], ['run.failed','failed'],
    ['run.cancelled','cancelled'], ['run.interrupted','interrupted'], ['research.planned','planned'],
    ['experiment.started','running'], ['research.completed','succeeded'],
    ['research.paused','paused'], ['research.cancelled','cancelled']
  ]);
  function normalize(input, seq) {
    const raw = ownJson(input);
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) throw new TypeError('Expected event or receipt object');
    const event = raw.kind === 'research.event' ? raw.payload : raw;
    if (!event || typeof event !== 'object') throw new TypeError('Invalid research.event envelope');
    if (event.schemaVersion !== undefined && event.schemaVersion !== 1) throw new TypeError('Unsupported event schema');
    const tag = event.kind ?? event.type;
    const typed = typeof tag === 'string' && /^[a-z][\w]*\.[a-z][\w.]*$/.test(tag);
    const kind = typed ? tag : 'tool.receipt';
    const payload = typed ? (event.payload ?? event) : event;
    const artifacts = detect(event, kind, payload);
    if (!typed && !artifacts.length) throw new TypeError('Missing event kind or recognizable output receipt');
    const workflow = kind.startsWith('workflow.task_');
    const botId = (workflow ? payload.botId : null) ?? event.workerId ?? event.botId ?? raw.bot_id ?? payload.botId ?? null;
    const taskId = (workflow ? payload.taskId : null) ?? event.taskId ?? event.executionId ?? raw.task_id ?? payload.taskId ?? null;
    const status = kind === 'bot.status' ? payload.status : statuses.get(kind) ?? null;
    if ((botId !== null && !identifier(botId)) || (taskId !== null && !identifier(taskId)) ||
        (workflow && !taskId) || (kind === 'bot.status' && (!botId || !identifier(status))))
      throw new TypeError('Invalid bot, task or status');
    return Object.freeze({seq, kind, botId, taskId, status, artifacts, raw});
  }

  // Upper bound over append-only, sequence-ordered indexes. Reading the live tail is O(1).
  function endAt(rows, cursor) {
    if (!rows.length || rows[rows.length - 1].seq <= cursor) return rows.length;
    let lo = 0, hi = rows.length;
    while (lo < hi) {
      const mid = lo + Math.floor((hi - lo) / 2);
      if (rows[mid].seq <= cursor) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  function view(rows, cursor, select = row => row) {
    const length = endAt(rows, cursor);
    return Object.freeze({
      length,
      at(i) {
        if (!Number.isInteger(i)) return undefined;
        const index = i < 0 ? length + i : i;
        if (index >= 0 && index < length) return select(rows[index]);
      },
      *[Symbol.iterator]() { for (let i = 0; i < length; i++) yield select(rows[i]); }
    });
  }

  function entities(keepTurns) {
    const byId = new Map(), ordered = [];
    return {
      byId,
      record(id, row) {
        let track = byId.get(id);
        if (!track) {
          track = {id, seq: row.seq, changes: []};
          if (keepTurns) track.turns = [];
          byId.set(id, track);
          ordered.push(track);
        }
        if (keepTurns) track.turns.push(row);
        if (!track.changes.length || (row.status && track.changes.at(-1).status !== row.status)) {
          track.changes.push(Object.freeze({id, seq: row.seq, status: row.status, event: row}));
        }
      },
      at(cursor) {
        return view(ordered, cursor, track => track.changes[endAt(track.changes, cursor) - 1]);
      }
    };
  }

  function editionKey(pin) {
    if (!pin || !identifier(pin.project) || !identifier(pin.name) || !Number.isSafeInteger(pin.version) ||
        pin.version < 1 || !Number.isSafeInteger(pin.size) || pin.size < 0 || !identifier(pin.media_type) ||
        typeof pin.sha256 !== 'string' || !/^[a-f0-9]{64}$/i.test(pin.sha256)) return null;
    return JSON.stringify([pin.project, pin.name, pin.version, pin.sha256.toLowerCase(), pin.size,
      pin.media_type, pin.session ?? null, pin.run ?? null]);
  }

  function createBus() {
    const log = [], chat = [], terminal = [], edges = [], listeners = new Set();
    const bots = entities(true), tasks = entities(false), producers = new Map();
    let notifying = false, head;
    function snapshot(cursor = log.length) {
      if (!Number.isSafeInteger(cursor) || cursor < 0 || cursor > log.length) throw new RangeError('Invalid log cursor');
      if (head?.cursor === cursor) return head;
      const state = Object.freeze({
        cursor, chat: view(chat, cursor), terminal: view(terminal, cursor),
        group: Object.freeze({bots: bots.at(cursor), turns: id => view(bots.byId.get(id)?.turns ?? empty, cursor)}),
        workflow: Object.freeze({nodes: tasks.at(cursor), edges: view(edges, cursor)})
      });
      if (cursor === log.length) head = state;
      return state;
    }

    function append(input) {
      if (notifying) throw new Error('Cannot append during subscriber delivery');
      const row = normalize(input, log.length + 1);
      const {seq, kind, taskId, botId, raw} = row;
      const event = raw.kind === 'research.event' ? raw.payload : raw;
      const p = event.payload ?? event;
      const workflow = kind.startsWith('workflow.task_') && statuses.has(kind);
      const researchTask = taskId && ['research.planned','experiment.started','research.completed',
        'research.cancelled','research.paused'].includes(kind);
      // A new task may depend only on earlier nodes. This makes a cycle unrepresentable.
      const parents = new Set(), publications = [];
      if (kind === 'workflow.task_started') {
        if (tasks.byId.has(taskId)) throw new Error('Task already declared');
        if ((p.dependencies !== undefined && !Array.isArray(p.dependencies)) ||
            (p.inputEditions !== undefined && !Array.isArray(p.inputEditions))) throw new TypeError('Invalid dependencies');
        for (const id of p.dependencies ?? empty) {
          if (!tasks.byId.has(id)) throw new Error('Dependency must name an earlier task');
          parents.add(id);
        }
        for (const pin of p.inputEditions ?? empty) {
          const producer = producers.get(editionKey(pin));
          if (producer) parents.add(producer);
        }
      }
      if (kind === 'workflow.task_completed' && Array.isArray(p.editions)) {
        for (const pin of p.editions) {
          const key = editionKey(pin);
          if (key) publications.push(key);
        }
      }

      log.push(row);
      if (botId) bots.record(botId, row);
      if (workflow || researchTask) tasks.record(taskId, row);
      for (const from of parents) edges.push(Object.freeze({seq, from, to: taskId, event: row}));
      for (const key of publications) producers.set(key, taskId);
      if (kind === 'chat.message' || (kind === 'run.started' && p.message) ||
          (kind === 'run.completed' && p.summary) || row.artifacts.length) chat.push(row);
      if (/^(?:terminal|tool|browser)\./.test(kind) || row.artifacts.some(a => a.kind === 'browser')) terminal.push(row);

      if (listeners.size) {
        const state = snapshot(), errors = [];
        notifying = true;
        try {
          for (const listener of [...listeners]) {
            try { if (listeners.has(listener)) listener(state, row); }
            catch (error) { errors.push(error); }
          }
        } finally { notifying = false; }
        if (errors.length) throw new AggregateError(errors, 'Event ' + seq + ' committed; subscriber delivery failed');
      }
      return row;
    }
    return Object.freeze({
      append, snapshot, get length() { return log.length; },
      eventAt(seq) {
        if (!Number.isSafeInteger(seq) || seq < 1 || seq > log.length) throw new RangeError('Invalid event sequence');
        return log[seq - 1];
      },
      subscribe(fn) {
        if (typeof fn !== 'function') throw new TypeError('Expected subscriber');
        const listener = (state, row) => fn(state, row);
        const wasNotifying = notifying;
        notifying = true;
        try { listener(snapshot(), null); } finally { notifying = wasNotifying; }
        listeners.add(listener);
        return () => listeners.delete(listener);
      }
    });
  }

  const api = Object.freeze({createBus, replay(rawEvents) {
    const bus = createBus();
    for (const event of rawEvents) bus.append(event);
    return bus;
  }});
  if (typeof module === 'object' && module && module.exports) module.exports = api;
  if (typeof window !== 'undefined') window.AthenaLiveArtifactBus = api;
  else globalThis.AthenaLiveArtifactBus = api; // Side-effect import in type:module packages.
})();
