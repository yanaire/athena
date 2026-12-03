/* Native RC missions. Opaque mission and edition references stay in IPC arguments. */
(() => {
  'use strict';
  const phases = new Map(Object.entries({
    draft: 'Ready to start', running: 'Running', paused: 'Paused', suspended: 'Suspended', stopped: 'Stopped',
  }));
  const reasons = new Map(Object.entries({
    ToleranceMet: 'Target tolerance reached', IterationLimit: 'Iteration limit reached',
    BudgetLimit: 'Budget spent', TimeLimit: 'Time limit reached', Cancelled: 'Stopped by operator',
    Failed: 'Run failed', Interrupted: 'Run interrupted',
  }));

  function el(tag, text, cls) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (cls) node.className = cls;
    return node;
  }
  function button(label, click) {
    const node = el('button', label, 'ac-text-button cursor-interaction');
    node.type = 'button';
    node.addEventListener('click', click);
    return node;
  }
  function field(group, title, name, type, value, attrs = {}) {
    const label = el('label', title);
    const node = el(type === 'select' ? 'select' : 'input', null, 'ac-select');
    node.name = name;
    if (type !== 'select') node.type = type;
    if (value != null) node.setAttribute('value', value);
    Object.assign(node, attrs);
    label.append(node);
    group.append(label);
    return node;
  }
  function group(form, title) {
    const box = el('fieldset');
    box.append(el('legend', title));
    form.append(box);
    return box;
  }
  function boundsFields(form) {
    const box = group(form, 'Component constraints');
    const parts = [
      ['resistance_ohm', 'Resistance (Ω)', 1000, 10000],
      ['capacitance_f', 'Capacitance (F)', 1e-8, 1e-7],
    ].map(([key, label, low, high]) => {
      const number = (end, initial) => field(box, label + ' · ' + end, key + '_' + end, 'number', initial,
        { step: 'any', required: true });
      return { key, min: number('min', low), max: number('max', high) };
    });
    return {
      read() {
        return Object.fromEntries(parts.map(({ key, min, max }) => [key, { min: Number(min.value), max: Number(max.value) }]));
      },
      set(bounds) {
        for (const { key, min, max } of parts) { min.value = bounds[key].min; max.value = bounds[key].max; }
      },
    };
  }
  const ordered = bounds => Object.values(bounds).every(({ min, max }) =>
    Number.isFinite(min) && Number.isFinite(max) && min > 0 && min <= max);
  const positiveIndex = value => Number.isSafeInteger(value) && value > 0;
  const count = value => Number.isSafeInteger(value) && value >= 0 ? value : 0;
  const fmt = value => Number.isFinite(value) ? String(Number(value.toPrecision(7))) : '—';

  function displayRounds(host, rounds) {
    const timeline = el('ol');
    const curve = [];
    for (const round of rounds) {
      const item = el('li');
      item.append(el('strong', round.number ? 'Iteration ' + round.number : 'Before the first iteration'));
      if (round.plan) item.append(el('p', 'Chief plan recorded'));
      const branches = el('ul', null, 'ac-optimize-dag');
      let lowest = Infinity;
      for (const candidate of round.candidates) {
        const measured = candidate.measurement;
        const role = candidate.role === 'Moonshot' ? 'Moonshot' : 'Worker';
        const stages = ['Chief plan', role + ' proposal'];
        if (measured) stages.push('RC sweep ' + fmt(measured.cutoff_hz) + ' Hz');
        if (candidate.verified === true) {
          stages.push('Verifier accepted');
          if (Number.isFinite(measured?.absolute_error_hz)) lowest = Math.min(lowest, measured.absolute_error_hz);
        } else if (candidate.verified === false) stages.push('Verifier rejected');
        branches.append(el('li', stages.join(' → ')));
      }
      if (branches.childElementCount) item.append(branches);
      for (const directive of round.steering) {
        if (directive.NarrowBounds) item.append(el('p', 'Component bounds narrowed'));
        if (directive.Pause) item.append(el('p', 'Paused by operator'));
        if (directive.Resume) item.append(el('p', 'Resumed by operator'));
      }
      if (Number.isFinite(lowest)) curve.push({ number: round.number, error: lowest });
      timeline.append(item);
    }
    host.replaceChildren(el('h3', 'Iteration timeline and dependency graph'));
    if (rounds.length) host.append(timeline);
    else host.append(el('p', 'Waiting for the first recorded iteration.'));
    if (!curve.length) return;
    host.append(el('h3', 'Best verified error per iteration (Hz)'));
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 300 68');
    svg.setAttribute('role', 'img');
    svg.setAttribute('aria-label', 'Absolute cutoff error by iteration');
    const peak = Math.max(...curve.map(p => p.error)) || 1;
    const points = curve.map(p => [6 + (p.number - curve[0].number) / (curve.at(-1).number - curve[0].number || 1) * 288,
      62 - p.error / peak * 56]);
    const line = document.createElementNS(svg.namespaceURI, 'polyline');
    line.setAttribute('points', points.map(p => p.join(',')).join(' '));
    line.setAttribute('fill', 'none');
    line.setAttribute('stroke', 'currentColor');
    svg.append(line);
    for (const [x, y] of points) {
      const dot = document.createElementNS(svg.namespaceURI, 'circle');
      dot.setAttribute('cx', x);
      dot.setAttribute('cy', y);
      dot.setAttribute('r', '3');
      dot.setAttribute('fill', 'currentColor');
      svg.append(dot);
    }
    host.append(svg, el('p', curve.map(p => 'Iteration ' + p.number + ' · ' + fmt(p.error) + ' Hz').join(' / ')));
  }

  function mount(root, { invoke, inspect, configure }) {
    const tab = el('button', 'Optimize', 'cursor-interaction');
    tab.type = 'button';
    tab.dataset.inspectorTab = 'optimize';
    root.querySelector('#ac-inspector-nav').append(tab);
    const chat = el('section', null, 'ac-optimize');
    root.querySelector('.ac-conversation-inner').append(chat);
    const inspector = el('section', null, 'ac-inspector-slot');
    root.querySelector('#ac-workbench-slot').before(inspector);
    const body = el('div', null, 'art-inspector-scroll ac-optimize');
    inspector.append(body);
    const setup = el('form');
    chat.append(el('h2', 'Optimize an RC low-pass filter'), setup);
    const objective = field(setup, 'Objective', 'objective', 'text', 'Tune the RC low-pass cutoff to 1000 Hz.',
      { maxLength: 4096, required: true });
    const roles = group(setup, 'Research team');
    const chief = field(roles, 'Chief model', 'chief', 'select');
    const worker = field(roles, 'Worker model', 'worker', 'select');
    const moonshot = field(roles, 'Include Moonshot exploration', 'moonshot', 'checkbox');
    const bounds = boundsFields(setup);
    const criteria = group(setup, 'Stopping criteria');
    const numeric = (label, name, initial, min, max, step) => field(criteria, label, name, 'number', initial,
      { min, ...(max == null ? {} : { max }), step, required: true });
    const target = numeric('Target cutoff (Hz)', 'target', 1000, 0, null, 'any');
    const tolerance = numeric('Absolute tolerance (Hz)', 'tolerance', 1, 0, null, 'any');
    const iterations = numeric('Iteration limit', 'iterations', 10, 1, 32, 1);
    const budget = numeric('Budget (units)', 'budget', 60, 1, 256, 1);
    const time = numeric('Time limit (seconds)', 'seconds', 60, 1, 86400, 1);
    const start = el('button', 'Start optimization', 'ac-button');
    start.type = 'submit';
    setup.append(start);
    const summary = el('p');
    const openInspector = button('Open Optimize inspector', inspect);
    const notice = el('p');
    notice.setAttribute('role', 'status');
    chat.append(summary, openInspector, notice);

    const status = el('p'), message = el('p'), actions = el('div', null, 'ac-optimize-actions');
    message.setAttribute('role', 'status');
    const steer = el('form');
    const limits = boundsFields(steer);
    const note = field(steer, 'Steering note', 'note', 'text', '', { maxLength: 4096, required: true });
    const apply = el('button', 'Apply steering', 'ac-text-button');
    apply.type = 'submit';
    steer.append(apply);
    const history = el('section'), result = el('section'), artifacts = el('section'), trace = el('section');
    trace.id = 'ac-optimize-trace';
    body.append(el('h2', 'Optimize'), status, actions, message, steer, history, result, artifacts, trace);

    let ctx = {}, current, inspecting = false, timer, modelsKey, boundsKey, evidenceKey, traceRequest = 0;
    const records = new Map();
    function remember(run, missionId) {
      run.missionId = missionId;
      try {
        if (missionId) window.localStorage.setItem(run.key, missionId);
        else window.localStorage.removeItem(run.key);
      } catch (_) { /* In-memory references still work in this window. */ }
    }
    const args = run => ({ ...run.scope, missionId: run.missionId });
    const call = (run, action, extra) => invoke('mission_' + action, { ...args(run), ...extra });
    const watching = () => ctx.available && (ctx.selected || inspecting);
    function feedback(text) { notice.textContent = message.textContent = text; }
    function schedule(run) {
      clearTimeout(timer);
      if (current === run && watching() && run.missionId && (!run.status || run.status.status === 'running' || run.retry)) {
        timer = setTimeout(() => refresh(run), 1200);
      }
    }
    async function refresh(run) {
      if (!run.missionId || run.busy || run.reading) return;
      const revision = run.revision;
      run.reading = true;
      try {
        const snapshot = await call(run, 'status');
        const [rounds, editions] = await Promise.all([call(run, 'iterations'), call(run, 'artifacts')]);
        if (revision !== run.revision) return;
        run.status = snapshot;
        run.rounds = rounds;
        run.editions = editions;
        if (run.retry) run.error = '';
        run.retry = false;
      } catch (error) {
        if (revision !== run.revision) return;
        if (error?.code === 'mission_not_found') {
          remember(run, null);
          run.status = null;
          run.rounds = [];
          run.editions = [];
        }
        run.retry = true;
        run.error = 'Could not load the mission in this conversation.';
      } finally {
        if (revision === run.revision) {
          run.reading = false;
          if (current === run) { render(); schedule(run); }
        }
      }
    }
    async function mutate(action, extra) {
      const run = current;
      if (!run || run.busy || ctx.locked) return;
      clearTimeout(timer);
      run.revision++;
      run.reading = false;
      run.busy = true;
      run.error = '';
      render();
      try {
        if (action === 'create') {
          const draft = await invoke('mission_create', { ...run.scope, input: extra });
          remember(run, draft.missionId);
          run.status = draft;
          if (current !== run) return;
          action = 'start';
          extra = undefined;
        }
        run.status = await call(run, action, extra);
        if (action === 'steer' && current === run) { run.steering = false; note.value = ''; }
      } catch (_) {
        run.error = 'Could not ' + (action === 'cancel' ? 'stop' : action) + ' this mission. Check the provider, limits and current run state.';
      } finally {
        run.busy = false;
        if (current === run) { render(); void refresh(run); }
      }
    }
    setup.addEventListener('submit', event => {
      event.preventDefault();
      if (!current || current.missionId || !ctx.selected || start.disabled) return;
      const input = { objective: objective.value.trim(), chiefModel: chief.value, workerModel: worker.value,
        moonshot: !!moonshot.checked, bounds: bounds.read(), targetHz: Number(target.value),
        toleranceHz: Number(tolerance.value), maxIterations: Number(iterations.value), budgetLimit: Number(budget.value),
        timeLimitMs: Number(time.value) * 1000 };
      if (!ordered(input.bounds) || !input.objective || !input.targetHz || input.targetHz < 0 ||
          ![input.targetHz, input.toleranceHz].every(Number.isFinite) || !tolerance.value || input.toleranceHz < 0 ||
          ![[input.maxIterations, 32], [input.budgetLimit, 256], [Number(time.value), 86400]]
            .every(([n, max]) => positiveIndex(n) && n <= max)) {
        feedback('Enter an objective, positive ordered bounds and valid stopping criteria.');
        return;
      }
      void mutate('create', input);
    });
    steer.addEventListener('submit', event => {
      event.preventDefault();
      const next = limits.read();
      const active = current?.status?.bounds;
      if (!active || !note.value.trim() || !ordered(next) || !Object.entries(next).every(([key, range]) =>
        active[key].min <= range.min && range.max <= active[key].max)) {
        feedback('Keep the new bounds inside the current constraints and enter a steering note.');
        return;
      }
      void mutate('steer', { bounds: next, note: note.value.trim() });
    });

    async function openArtifact(run, edition, label) {
      const request = ++traceRequest;
      trace.textContent = 'Loading measurement…';
      try {
        const { project, name, version, sha256 } = edition;
        const preview = await invoke('publication_read', { projectId: project, name, version, sha256 });
        if (request !== traceRequest || run !== current) return;
        const pin = preview.receipt;
        if (preview.truncated || pin.project !== project || pin.name !== name || pin.version !== version || pin.sha256 !== sha256)
          throw Error();
        const rows = JSON.parse(preview.text).trace_csv.trim().split(/\r?\n/);
        if (rows.shift() !== 'frequency_hz,power_gain' || !rows.length) throw Error();
        const table = el('table');
        const heading = el('tr');
        heading.append(el('th', 'Frequency (Hz)'), el('th', 'Power gain'));
        table.append(heading);
        for (const line of rows) {
          const cells = line.split(',');
          if (cells.length !== 2 || !cells.every(cell => cell.trim() && Number.isFinite(Number(cell)))) throw Error();
          const row = el('tr');
          row.append(...cells.map(cell => el('td', fmt(Number(cell)))));
          table.append(row);
        }
        trace.replaceChildren(el('h3', label), table);
        trace.scrollIntoView?.({ block: 'nearest' });
      } catch (_) {
        if (request === traceRequest && run === current) trace.textContent = 'This measurement edition could not be opened.';
      }
    }

    function render() {
      const run = current;
      tab.hidden = !ctx.available;
      chat.hidden = !ctx.available || !ctx.selected;
      inspector.hidden = !ctx.available || !inspecting;
      if (!run) return;
      const snapshot = run.status, phase = snapshot?.status;
      const exists = !!run.missionId;
      setup.hidden = exists;
      const disabled = ctx.locked || run.busy;
      start.disabled = disabled || !ctx.models.includes(chief.value) || !ctx.models.includes(worker.value);
      const title = exists ? phases.get(phase) || 'Loading mission…' : 'Configure a mission in Chat.';
      summary.textContent = status.textContent = snapshot ? [title, reasons.get(snapshot.reason),
        count(snapshot.iterationsCompleted) + ' iterations completed', count(snapshot.unitsSpent) + ' / ' + count(snapshot.budgetLimit) + ' units'].filter(Boolean).join(' · ') : title;
      summary.hidden = !exists;
      openInspector.hidden = !exists;
      feedback(run.error || (!exists && !ctx.models.length ? 'Load a provider model to start.' : ''));
      const controls = [];
      function action(label, click) {
        const control = button(label, click);
        control.disabled = disabled;
        controls.push(control);
      }
      if (!exists) action('Configure in Chat', configure);
      if (phase === 'draft') action('Start mission', () => mutate('start'));
      if (phase === 'running') action('Pause', () => mutate('pause'));
      if (phase === 'paused' || phase === 'suspended') action('Resume', () => mutate('resume'));
      if (['running', 'paused'].includes(phase)) action('Steering', () => {
        run.steering = !run.steering;
        render();
        if (run.steering) note.focus();
      });
      if (['running', 'paused', 'suspended'].includes(phase)) action('Stop', () => mutate('cancel'));
      if (phase === 'stopped') action('New optimization', () => {
        remember(run, null);
        run.revision++;
        Object.assign(run, { status: null, rounds: [], editions: [], error: '', retry: false, steering: false, reading: false });
        traceRequest++;
        trace.replaceChildren();
        render();
        configure();
      });
      const signature = JSON.stringify([controls.map(c => c.textContent), disabled]);
      if (actions.dataset.signature !== signature) { actions.replaceChildren(...controls); actions.dataset.signature = signature; }
      steer.hidden = !run.steering || !['running', 'paused'].includes(phase);
      apply.disabled = disabled;
      if (snapshot?.bounds && boundsKey !== JSON.stringify(snapshot.bounds)) {
        boundsKey = JSON.stringify(snapshot.bounds);
        limits.set(snapshot.bounds);
      }
      const key = JSON.stringify([run.rounds, run.editions, snapshot?.winner, exists]);
      if (key === evidenceKey) return;
      evidenceKey = key;
      history.hidden = !exists;
      displayRounds(history, run.rounds.filter(r => Number.isSafeInteger(r.number) && r.number >= 0));
      result.replaceChildren();
      const [parameters, measurement] = snapshot?.winner || [];
      if (measurement && parameters) result.append(el('h3', 'Best verified result'),
        el('p', fmt(measurement.cutoff_hz) + ' Hz · absolute error ' + fmt(measurement.absolute_error_hz) + ' Hz'),
        el('p', fmt(parameters.resistance_ohm) + ' Ω · ' + fmt(parameters.capacitance_f) + ' F'));
      artifacts.replaceChildren();
      for (const item of run.editions) {
        if (!positiveIndex(item.iteration) || !positiveIndex(item.candidate) ||
            !window.AthenaNativeResults.validEdition(item.edition, run.scope.projectId)) continue;
        if (!artifacts.childElementCount) artifacts.append(el('h3', 'Measurement artifacts'));
        const label = 'Iteration ' + item.iteration + ' · candidate ' + item.candidate + (item.winner ? ' · best verified' : '');
        const link = el('a', label);
        link.href = '#ac-optimize-trace';
        link.addEventListener('click', event => { event.preventDefault(); void openArtifact(run, item.edition, label); });
        artifacts.append(link);
      }
    }
    function update(next) {
      const wasWatching = watching();
      ctx = next;
      const key = ctx.available ? 'athena.optimize.' + JSON.stringify([ctx.projectId, ctx.sessionId]) : null;
      const changed = key !== (current?.key || null);
      if (changed) {
        clearTimeout(timer);
        current = records.get(key);
        if (!current && key) {
          let missionId;
          try { missionId = window.localStorage.getItem(key); } catch (_) { /* Storage is optional. */ }
          current = { key, scope: { projectId: ctx.projectId, sessionId: ctx.sessionId }, missionId, revision: 0,
            status: null, rounds: [], editions: [], error: '' };
          records.set(key, current);
        }
        setup.reset?.();
        note.value = '';
        traceRequest++;
        trace.replaceChildren();
        actions.replaceChildren();
        delete actions.dataset.signature;
        modelsKey = boundsKey = evidenceKey = null;
      }
      const modelList = JSON.stringify([ctx.models, ctx.model]);
      if (ctx.available && modelList !== modelsKey) {
        for (const select of [chief, worker]) {
          const value = !changed && ctx.models.includes(select.value) ? select.value :
            ctx.models.includes(ctx.model) ? ctx.model : ctx.models[0];
          select.replaceChildren(...ctx.models.map(model => {
            const option = el('option', model); option.value = model; return option;
          }));
          select.value = value || '';
        }
        modelsKey = modelList;
      }
      render();
      if (!watching()) clearTimeout(timer);
      else if (current && (changed || !wasWatching)) void refresh(current);
    }
    tab.hidden = chat.hidden = inspector.hidden = true;
    return { update, showInspector(open) {
      const wasWatching = watching();
      inspecting = open;
      render();
      if (!watching()) clearTimeout(timer);
      else if (current && !wasWatching) void refresh(current);
    } };
  }
  window.AthenaNativeOptimize = { mount };
})();
