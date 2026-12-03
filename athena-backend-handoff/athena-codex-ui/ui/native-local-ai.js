/* Settings > Models. The desktop bridge prefixes invoke/mutate command names with native_. */
(() => {
  'use strict';

  const adapters = new Set(['ollama', 'openai-compatible', 'mlx-lm', 'llama-cpp', 'lm-studio']);
  const capabilities = [
    ['streaming', 'Streaming'], ['structured_json', 'Structured JSON'],
    ['tool_calling', 'Tool calling'], ['embeddings', 'Embeddings'], ['vision', 'Vision']
  ];
  const metrics = [
    ['ttft_ms', 'Time to first text', 'ms'], ['total_duration_ms', 'Stream duration', 'ms'],
    ['output_tokens', 'Output tokens', ''], ['tokens_per_second', 'Throughput', 'tok/s'],
    ['peak_rss_bytes', 'Client peak RSS', 'bytes'], ['load_time_ms', 'Model load', 'ms'],
    ['cancel_latency_ms', 'Reader cancellation', 'ms'], ['tool_call_success_rate', 'Tool success', '%']
  ];
  const hardwareNames = { Cpu: 'CPU', AppleSiliconMlx: 'Apple Silicon MLX / Metal', Cuda: 'CUDA', Rocm: 'ROCm' };
  const number = new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 });

  function mount(slot, { invoke, mutate = invoke, getContext, failure = err => err?.message || String(err) }) {
    slot.innerHTML = `
      <section class="anp" aria-label="Local AI" hidden>
        <header class="ast-section-heading"><h2>Local AI</h2></header>
        <label>Configured server<select class="ams-input" data-local="server"></select></label>
        <div class="anp-actions">
          <button type="button" data-local="refresh">Refresh servers</button>
          <button type="button" data-local="test">Test connection</button>
          <button type="button" data-local="discover">Discover installed models</button>
        </div>
        <p data-local="health"></p>
        <label>Installed model<select class="ams-input" data-local="model"></select></label>
        <p data-local="metadata"></p>
        <ul aria-label="Capability probe results" data-local="badges"></ul>
        <div class="anp-actions">
          <button type="button" data-local="probe">Probe capabilities</button>
          <button type="button" data-local="select">Use for this project</button>
          <button type="button" data-local="benchmark">Run benchmark</button>
          <button type="button" data-local="cancel" hidden>Cancel diagnostic</button>
          <button type="button" data-local="stop" hidden>Stop project stream</button>
        </div>
        <table data-local="table" hidden><caption>Local benchmark</caption>
          <thead><tr><th scope="col">Measurement</th><th scope="col">Result</th></tr></thead>
          <tbody data-local="results"></tbody></table>
        <p data-local="origin"></p>
        <h3>Host hardware</h3><ul data-local="hardware"></ul>
        <p role="status" aria-live="polite" data-local="status"></p>
      </section>`;
    const root = slot.firstElementChild;
    const q = name => root.querySelector('[data-local="' + name + '"]');
    for (const button of root.querySelectorAll('button')) button.className = 'ams-button cursor-interaction';
    const make = (tag, text) => {
      const el = root.ownerDocument.createElement(tag);
      el.textContent = text;
      return el;
    };
    function options(select, rows, current) {
      select.replaceChildren(...rows.map(([id, label]) => {
        const el = make('option', label);
        el.value = id;
        return el;
      }));
      const pick = [...select.options].find(el => el.value === current) || select.options[0];
      if (pick) pick.selected = true;
    }

    let epoch = 0, contextKey, open = false, job = null, stopping = false, discovery = null;
    const key = () => {
      const ctx = getContext();
      return JSON.stringify([ctx.available, ctx.project?.id, ctx.activeProfileId, ctx.providerId]);
    };
    const current = ticket => open && ticket === epoch && key() === contextKey;
    const scope = () => ({ projectId: getContext().project.id, profileId: q('server').value || null });
    const selected = () => discovery?.models.find(m => m.model_id === q('model').value);
    const stream = () => {
      const ctx = getContext(), s = ctx.activeStream;
      return s?.projectId === ctx.project?.id && s?.runId && s.sessionId ? s : null;
    };

    function render() {
      const m = selected(), ctx = getContext();
      q('badges').replaceChildren(...(m ? capabilities.map(([field, label]) => {
        const evidence = m.probe?.model_id === m.model_id && m.probe[field];
        const status = ['Verified', 'Unsupported'].includes(evidence?.status) ? evidence.status : 'Unverified';
        const row = make('li', label + ' · ' + status);
        row.dataset.status = status;
        if (evidence?.note) row.append(make('small', ' · ' + evidence.note));
        return row;
      }) : []));
      q('metadata').textContent = m ? [m.backend, m.quantization,
        m.context_length == null ? '' : number.format(m.context_length) + ' tokens of context',
        m.disk_size_bytes == null ? '' : number.format(m.disk_size_bytes) + ' bytes on disk',
        m.hardware_backend && 'Reported hardware · ' + m.hardware_backend].filter(Boolean).join(' · ') : '';
      const report = m?.benchmark?.model?.model_id === m?.model_id && m?.benchmark;
      q('table').hidden = !report;
      q('results').replaceChildren(...(report ? metrics.map(([field, label, unit]) => {
        const value = report[field];
        const tr = make('tr', ''), th = make('th', label);
        th.scope = 'row';
        let display = 'Unavailable';
        if (Number.isFinite(value)) {
          display = number.format(unit === '%' ? value * 100 : value) + (unit ? ' ' + unit : '');
          if (field === 'tool_call_success_rate') display += ' (' + report.tool_call_attempts + ' attempts)';
        }
        tr.append(th, make('td', display));
        return tr;
      }) : []));
      q('origin').textContent = report ? [report.execution_origin, report.hardware_verification].join(' · ') : '';
      const server = q('server').options.length > 0;
      for (const control of root.querySelectorAll('select,button')) control.disabled = Boolean(job);
      q('server').disabled ||= !server;
      q('test').disabled ||= !server;
      q('discover').disabled ||= !server;
      q('model').disabled ||= !m;
      q('probe').disabled ||= !m;
      q('benchmark').disabled ||= !m;
      q('select').disabled ||= !m || m.probe?.model_id !== m.model_id || m.probe.streaming?.status !== 'Verified'
        || (q('server').value || null) !== (ctx.activeProfileId || null) || ctx.locked || ctx.modelSelection === false;
      q('cancel').hidden = !job?.operationId;
      q('cancel').disabled = !job?.operationId || stopping;
      q('stop').hidden = !stream();
      q('stop').disabled = !stream() || stopping;
    }

    function clearModels() {
      discovery = null;
      q('model').replaceChildren();
      q('health').textContent = '';
    }

    async function run(message, work, diagnostic = false) {
      if (job || !current(epoch)) return;
      const ticket = epoch;
      const operationId = diagnostic ? window.crypto.randomUUID() : undefined;
      job = { operationId, projectId: getContext().project.id };
      q('status').textContent = message;
      render();
      try {
        // Apply results only after rechecking both the panel generation and live host context.
        const apply = await work(operationId);
        if (current(ticket)) q('status').textContent = apply();
      } catch (e) {
        if (current(ticket)) q('status').textContent = failure(e);
      } finally {
        if (current(ticket)) { job = null; render(); }
      }
    }

    function refresh() {
      clearModels();
      const ctx = getContext();
      const prior = q('server').options.length ? q('server').value : null;
      q('server').replaceChildren();
      q('hardware').replaceChildren();
      return run('Loading configured servers…', async () => {
        const [profiles, hardware] = await Promise.all([
          invoke('list_provider_profiles'), invoke('local_ai_hardware_status', { projectId: ctx.project.id })
        ]);
        return () => {
          const servers = profiles.filter(p => adapters.has(p.adapterId)).map(p =>
            [p.id, [p.displayName, p.endpoint, p.isActive && 'Active'].filter(Boolean).join(' · ')]);
          if (!ctx.activeProfileId && adapters.has(ctx.providerId)) servers.unshift(['', ctx.providerId + ' · Launcher']);
          options(q('server'), servers, prior ?? ctx.activeProfileId ?? '');
          q('hardware').replaceChildren(...hardware.map(h => {
            const row = make('li', hardwareNames[h.backend] + ' · ' + h.status);
            row.dataset.status = h.status;
            return row;
          }));
          return servers.length ? '' : 'Configure a local server in Provider profiles.';
        };
      });
    }

    q('refresh').onclick = refresh;
    q('server').onchange = () => { clearModels(); q('status').textContent = ''; render(); };
    q('model').onchange = () => { q('status').textContent = ''; render(); };
    q('test').onclick = () => run('Testing connection…', async () => {
      const h = await invoke('local_ai_test_connection', { scope: scope() });
      return () => {
        q('health').textContent = h.state + ' · ' + number.format(h.latency_ms) + ' ms';
        return h.error ? failure(h.error) : '';
      };
    });
    q('discover').onclick = () => {
      clearModels();
      const target = scope();
      return run('Discovering installed models…', async () => {
        const found = await invoke('local_ai_discover', { scope: target });
        return () => {
          if (found.projectId !== target.projectId || found.profileId !== target.profileId) {
            throw new Error('Local catalog scope changed.');
          }
          discovery = found;
          options(q('model'), found.models.map(m => [m.model_id, m.model_id]), getContext().project.model);
          return found.models.length ? '' : 'The server returned no installed models.';
        };
      });
    };

    function modelAction(command, message, diagnostic, apply) {
      const m = selected();
      if (!m) return;
      const pin = { binding: discovery.binding, model: m.model_id };
      return run(message, async operationId => {
        const args = { scope: scope(), pin };
        if (operationId) args.operationId = operationId;
        const result = await (diagnostic ? invoke : mutate)('local_ai_' + command, args);
        return () => apply(m, result);
      }, diagnostic);
    }
    q('probe').onclick = () => modelAction('probe_capabilities', 'Probing live model capabilities…', true, (m, result) => {
      if (result.model_id !== m.model_id) throw new Error('Model probe scope changed.');
      m.probe = result;
      return 'Capability probe complete.';
    });
    q('benchmark').onclick = () => modelAction('benchmark', 'Benchmarking local model…', true, (m, result) => {
      if (result.model?.model_id !== m.model_id) throw new Error('Benchmark scope changed.');
      m.benchmark = result;
      return 'Benchmark complete.';
    });
    q('select').onclick = () => modelAction('select_model', 'Selecting project model…', false, () => 'Project model selected.');

    async function cancel(projectId, target) {
      const ticket = epoch;
      stopping = true;
      render();
      try {
        const signalled = await invoke('local_ai_cancel', { projectId, target });
        if (current(ticket)) q('status').textContent = signalled ? 'Cancellation requested.' : 'Operation already finished.';
      } catch (e) { if (current(ticket)) q('status').textContent = failure(e); }
      finally { if (current(ticket)) { stopping = false; render(); } }
    }
    q('cancel').onclick = () => job?.operationId && cancel(job.projectId, { kind: 'diagnostic', operationId: job.operationId });
    q('stop').onclick = () => {
      const s = stream();
      if (s) return cancel(s.projectId, { kind: 'stream', sessionId: s.sessionId, runId: s.runId });
    };

    function update(visible) {
      const ctx = getContext(), next = Boolean(visible && ctx.available && ctx.project?.id);
      if (next === open && key() === contextKey) { render(); return; }
      if (job?.operationId) {
        void invoke('local_ai_cancel', { projectId: job.projectId,
          target: { kind: 'diagnostic', operationId: job.operationId } }).catch(() => {});
      }
      epoch++;
      job = null;
      stopping = false;
      open = next;
      contextKey = key();
      root.hidden = !open;
      clearModels();
      q('status').textContent = '';
      q('hardware').replaceChildren();
      q('server').replaceChildren();
      render();
      if (open) return refresh();
    }

    return Object.freeze({ update, destroy() { update(false); slot.replaceChildren(); } });
  }
  window.AthenaNativeLocalAi = Object.freeze({ mount });
})();
