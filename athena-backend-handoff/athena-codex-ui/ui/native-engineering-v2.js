/* Project-scoped engineering panel shared by Engineering, Optimize and Agent Harness. */
(() => {
  'use strict';

  // id, accessible label, default, allowed SI units. Empty inductance selects an RC circuit.
  const recipes = {
    RcRlcCircuit: ['RC / RLC circuit', [
      ['resistance', 'Resistance', 1000, 'Ohm'], ['capacitance', 'Capacitance', 1e-6, 'Farad'],
      ['inductance', 'Inductance (optional)', '', 'Henry'],
      ['start_frequency', 'Start frequency', 1, 'Hertz'], ['stop_frequency', 'Stop frequency', 100000, 'Hertz']]],
    BiomedicalSignal: ['Biomedical signal', [
      ['sampling_rate', 'Sampling rate', 1000, 'Hertz'], ['duration', 'Duration', 4, 'Second'],
      ['amplitude', 'Amplitude', 0.001, 'Volt']]],
    ParametricCadStl: ['Parametric CAD STL', [
      ['x', 'Width', 40, 'Millimeter', 'Meter'], ['y', 'Depth', 25, 'Millimeter', 'Meter'],
      ['z', 'Height', 12, 'Millimeter', 'Meter']]],
    ReproducibleMl: ['Reproducible ML', [['seed', 'Random seed', 42]]]
  };

  function el(tag, text) {
    const element = document.createElement(tag);
    if (text != null) element.textContent = text;
    return element;
  }
  function button(label, action) {
    const control = el('button', label);
    control.type = 'button';
    control.addEventListener('click', action);
    return control;
  }
  function label(text, control) {
    const wrapper = el('label', text + ' ');
    wrapper.append(control);
    return wrapper;
  }
  function option(value, text) {
    const item = el('option', text);
    item.value = value;
    return item;
  }
  function choose(select, value) {
    Array.from(select.options).find(item => item.value === value).selected = true;
  }
  function badges(rows) {
    const list = el('ul');
    for (const row of rows) {
      const badge = el('li', [row.name, row.status, row.version, row.isolationStatus].filter(Boolean).join(' · '));
      badge.dataset.state = row.status;
      list.append(badge);
    }
    return list;
  }

  // invoke is the native-desktop bridge, which adds the native_ command prefix.
  function mount(host, {invoke, getContext, openSurfaceTab}) {
    const panel = el('section');
    const form = el('form'), objective = el('textarea'), workflow = el('select'), fields = el('fieldset');
    objective.required = true;
    objective.maxLength = 4096;
    objective.name = 'objective';
    workflow.name = 'workflow';
    for (const [key, [title]] of Object.entries(recipes)) workflow.append(option(key, title));
    const planButton = el('button', 'Preview plan');
    planButton.type = 'submit';
    const preview = el('section'), notice = el('p'), history = el('section'), inventory = el('details');
    notice.setAttribute('role', 'status');
    form.append(label('Research objective', objective), label('Workflow', workflow), fields, planButton);
    panel.append(form, preview, notice, inventory, history);
    host.append(panel);
    let scope, generation = 0, edit = 0, busy = false, plan, records = [], inputs;
    const current = token => token === generation && scope?.projectId &&
      scope.projectId === getContext()?.projectId && scope.sessionId === getContext()?.sessionId;
    const call = (op, extra = {}) => invoke('engineering_v2_' + op, {projectId: scope.projectId, ...extra});

    function invalidate() {
      edit++;
      plan = null;
      preview.replaceChildren();
    }
    function setFields(task) {
      invalidate();
      fields.replaceChildren(el('legend', 'Parameters'));
      inputs = [];
      for (const [id, title, initial, ...units] of recipes[workflow.value][1]) {
        const input = el('input');
        input.name = id;
        input.type = 'number';
        input.step = id === 'seed' ? '1' : 'any';
        input.required = id !== 'inductance';
        const index = ['x', 'y', 'z'].indexOf(id);
        const saved = index < 0 ? task?.parameters[id] : task?.parameters.dimensions[index];
        input.value = task ? (saved?.value ?? saved ?? '') : initial;
        const row = label(title, input);
        let select;
        if (units.length > 1) {
          select = el('select');
          select.setAttribute('aria-label', title + ' unit');
          for (const unit of units) select.append(option(unit, unit));
          choose(select, saved?.unit || units[0]);
          row.append(select);
        } else if (units.length) row.append(' ' + units[0]);
        inputs.push({id, input, unit: () => select?.value || units[0]});
        fields.append(row);
      }
    }
    function readObjective() {
      const parameters = {};
      for (const {id, input, unit} of inputs) {
        const value = Number(input.value);
        if (id === 'inductance' && input.value === '') parameters[id] = null;
        else if (!input.value.trim() || !Number.isFinite(value)) throw Error('Enter finite numeric parameters.');
        else parameters[id] = unit() ? {value, unit: unit()} : value;
      }
      const task = {workflow: workflow.value, parameters: workflow.value === 'ParametricCadStl' ?
        {dimensions: [parameters.x, parameters.y, parameters.z]} : parameters};
      return {projectId: scope.projectId, objective: objective.value.trim(), task};
    }
    function setBusy(value) {
      busy = value;
      planButton.disabled = value;
      fields.disabled = value;
      workflow.disabled = value;
      objective.disabled = value;
    }
    function describe(error) { return error?.message || String(error); }

    function displayHistory(token) {
      history.replaceChildren(el('h3', 'Execution receipts'));
      for (const run of records) {
        if (run.receipt?.projectId !== scope.projectId || run.plan?.objective.projectId !== scope.projectId) continue;
        const card = el('article'), badge = el('strong', run.verification.status === 'Verified'
          ? 'Independently verified' : run.verification.status);
        badge.dataset.state = run.verification.status;
        card.append(el('h4', run.plan.objective.objective), badge, el('p', run.verification.detail),
          el('pre', JSON.stringify(run.verification.metrics, null, 2)));
        for (const [i, pin] of run.editions.entries()) {
          const evidence = run.artifacts[i];
          if (!window.AthenaNativeResults.validEdition(pin, scope.projectId) ||
            evidence?.projectId !== pin.project || evidence.sha256 !== pin.sha256 ||
            evidence.sizeBytes !== pin.size || evidence.mediaType !== pin.media_type) continue;
          const title = evidence.artifactId.split('/').pop();
          card.append(button('Open ' + title, () => {
            if (!current(token)) return;
            const ref = window.AthenaSurfaceContract.createPublicationRefFromReceipt(pin, {
              verificationContext: {reviewStatus: evidence.verificationLevel}
            });
            openSurfaceTab({ref, title, tabId: ref.dataVersionKey}, {expand: true, receipt: pin});
          }));
        }
        card.append(button('Reproduce…', () => {
          if (busy || !current(token)) return;
          const prior = run.plan.objective;
          objective.value = prior.objective;
          choose(workflow, prior.task.workflow);
          setFields(prior.task);
          void prepare();
        }));
        history.append(card);
      }
    }
    async function prepare() {
      const token = generation;
      if (busy || !current(token)) return;
      invalidate();
      const revision = edit;
      setBusy(true);
      notice.textContent = 'Validating parameters and probing solvers…';
      try {
        const draft = readObjective();
        const next = await call('plan', {objective: draft});
        if (!current(token) || revision !== edit) return;
        if (next.objective.projectId !== scope.projectId || !/^[a-f0-9]{64}$/.test(next.planSha256))
          throw Error('Invalid project or approval digest.');
        plan = next;
        const approve = button('Approve and execute', () => void execute(next, approve, token));
        preview.replaceChildren(el('h3', 'Approval preview'), el('p', next.objective.objective),
          el('pre', JSON.stringify(next.objective.task, null, 2)), badges(next.capabilities),
          el('p', 'Plan SHA-256 ' + next.planSha256), approve);
        notice.textContent = '';
      } catch (error) { if (current(token)) notice.textContent = describe(error); }
      finally { if (current(token)) setBusy(false); }
    }
    async function execute(approved, control, token) {
      if (busy || !current(token) || plan !== approved) return;
      plan = null;
      control.disabled = true;
      setBusy(true);
      notice.textContent = 'Waiting for desktop approval and solver execution…';
      try {
        const run = await call('execute', {sessionId: scope.sessionId, objective: approved.objective,
          approvedSha256: approved.planSha256});
        if (!current(token)) return;
        if (run.plan.planSha256 !== approved.planSha256 || run.receipt.projectId !== scope.projectId)
          throw Error('Execution receipt does not match the approved plan.');
        records = [run, ...records.filter(r => r.receipt.receiptId !== run.receipt.receiptId)];
        displayHistory(token);
        notice.textContent = run.verification.detail;
      } catch (error) { if (current(token)) notice.textContent = describe(error); }
      finally { if (current(token)) { invalidate(); setBusy(false); } }
    }

    async function update() {
      const next = getContext();
      if (scope && scope.projectId === next?.projectId && scope.sessionId === next?.sessionId) return;
      const token = ++generation;
      scope = {projectId: next?.projectId, sessionId: next?.sessionId};
      setBusy(false);
      records = [];
      objective.value = '';
      choose(workflow, 'RcRlcCircuit');
      setFields();
      notice.textContent = '';
      history.replaceChildren();
      inventory.replaceChildren(el('summary', 'Host capabilities'));
      panel.hidden = !scope.projectId || !scope.sessionId;
      if (panel.hidden) return;
      try {
        const [caps, saved] = await Promise.all([call('capabilities'), call('receipts')]);
        if (!current(token)) return;
        inventory.append(badges(caps));
        const seen = new Set(records.map(r => r.receipt.receiptId));
        records.push(...saved.filter(r => !seen.has(r.receipt.receiptId)));
        displayHistory(token);
      } catch (error) { if (current(token)) notice.textContent = describe(error); }
    }
    form.addEventListener('input', invalidate);
    form.addEventListener('change', invalidate);
    workflow.addEventListener('change', () => setFields());
    form.addEventListener('submit', event => { event.preventDefault(); void prepare(); });
    const ready = update();
    return {ready, update, destroy() { generation++; panel.remove(); }};
  }
  window.AthenaNativeEngineeringV2 = Object.freeze({mount});
})();
