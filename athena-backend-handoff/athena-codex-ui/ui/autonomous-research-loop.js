/* Conversation-scoped projection of native study checkpoints and their publication receipts. */
(() => {
  'use strict';
  if (window.AthenaAutonomousLoop) return;

  const pipeline = [
    ['Literature Discovery', ['discovery']],
    ['Gap & Hypothesis', ['review', 'design']],
    ['Experiment DAG', ['baseline', 'proposed']],
    ['Independent Verification', ['verify']],
    ['Paper & Research Bundle', ['report']],
  ];
  const list = value => Array.isArray(value) ? value : [];
  const named = value => typeof value === 'string' && value.trim() !== '';
  const positive = value => Number.isSafeInteger(value) && value > 0;
  const accuracy = value => Number.isFinite(value) && value >= 0 && value <= 1;
  const errorText = e => e?.message || (typeof e === 'string' && e) || 'The desktop service did not respond.';
  const terminal = status => ['cancelled', 'completed'].includes(status);
  const decisions = {keep: 'KEEP (NEW CHAMPION ↑)', discard: 'DISCARD'};
  function edition(value, projectId) {
    if (!named(projectId) || value?.project !== projectId || !named(value.name) || !named(value.media_type)
        || !positive(value.version) || !/^[0-9a-f]{64}$/.test(value.sha256)
        || !Number.isSafeInteger(value.size) || value.size < 0) return null;
    return value;
  }

  function project(view, projectId) {
    const study = view?.study, tasks = list(study?.tasks).filter(t => t && positive(t.attempt));
    const rounds = new Map();
    for (const task of tasks) {
      if (!rounds.has(task.attempt)) rounds.set(task.attempt, new Map());
      rounds.get(task.attempt).set(task.stage, task);
    }
    const current = study?.attempt || Math.max(1, ...rounds.keys());
    const taskFor = stage => rounds.get(['discovery', 'review'].includes(stage) ? 1 : current)?.get(stage);
    function stageStatus(keys) {
      const active = keys.some(key => list(study?.active).includes(key));
      let status = 'Pending';
      if (keys.some(key => taskFor(key)?.output?.failure)) status = 'Failed';
      else if (active) status = view.live && !['paused', 'blocked', 'cancelled'].includes(study.status)
        ? 'Running' : ({paused:'Paused', blocked:'Blocked', cancelled:'Cancelled'}[study.status] || 'Interrupted');
      else if (keys.every(key => taskFor(key))) status = 'Completed';
      else if (keys.some(key => taskFor(key))) status = 'Partial';
      return status;
    }
    const stages = pipeline.map(([title, keys]) => ({title, status:stageStatus(keys)}));
    const dag = ['design','baseline','proposed','verify'].map(stage => ({stage, status:stageStatus([stage])}));
    const papers = list(taskFor('discovery')?.output?.records).filter(r => named(r?.title))
      .map(r => ({title:r.title, doi:r.doi, coverage:r.coverage, edition:edition(r.edition, projectId)}));
    const review = taskFor('review')?.output;
    const gap = list(review?.candidates).find(c => named(c?.id) && c.id === review.selected);
    let champion = -Infinity;
    const iterations = [];
    for (const attempt of [...rounds.keys()].sort((a, b) => a - b)) {
      const round = rounds.get(attempt);
      if (!['design','baseline','proposed','verify'].some(stage => round.has(stage))) continue;
      const output = stage => round.get(stage)?.output;
      const v = output('verify');
      const failed = ['baseline','proposed','verify'].some(stage => output(stage)?.failure);
      const measured = !failed && !study.selection && v?.reproduced === true && typeof v.supported === 'boolean'
        && accuracy(v.baseline_balanced_accuracy) && accuracy(v.proposed_balanced_accuracy);
      const score = measured ? v.proposed_balanced_accuracy : null;
      const delta = measured ? score - v.baseline_balanced_accuracy : null;
      let decision = null;
      if (measured) {
        decision = v.supported && delta > 0 && score > champion ? 'keep' : 'discard';
        if (decision === 'keep') champion = score;
      }
      const files = list(round.get('report')?.artifacts).map(r => edition(r, projectId)).filter(Boolean);
      const python = output('proposed')?.python_version || output('baseline')?.python_version || v?.replay_python_version;
      const signal = Boolean(study.selection && (output('baseline')?.rows || v?.method === 'exact_edition_replay'));
      const verification = failed ? 'Failed' : v?.reproduced === false ? 'Replay mismatch'
        : measured ? (v.supported ? 'Verified · threshold met' : 'Verified · below threshold')
        : v?.reproduced === true && signal ? 'Verified · exact-edition replay'
        : v ? 'No verified primary metric' : 'Awaiting verification';
      iterations.push({attempt, hypothesis:output('design')?.hypothesis || '', tool:python ? 'Python ' + python : signal ? 'Signal RMS' : '',
        method:output('proposed')?.method || output('design')?.method || '', score, delta, decision, verification,
        threshold:measured && accuracy(v.minimum_improvement) ? v.minimum_improvement : null,
        paper:files.find(r => r.name.endsWith('manuscript.md') && r.media_type === 'text/markdown') || null,
        bundle:files.find(r => r.media_type === 'application/x-athena-bundle') || null});
    }
    return {stages, iterations, gap, papers, dag, attempt:current};
  }

  function verificationLines(event) {
    const a = event.artifact, v = event.payload;
    if (event.kind !== 'verification.completed' || !named(event.executionId) || !named(a?.name)
        || !positive(a.version) || !/^[0-9a-f]{64}$/.test(a.sha256)
        || !['independently_verified','rejected'].includes(a.verificationState) || !v) return [];
    if (a.verificationState === 'rejected') return ['Independent verification rejected this edition.'];
    if (v.verified === false) return [];
    const lines = [];
    if (accuracy(v.mcnemar_p)) lines.push('McNemar exact p · ' + v.mcnemar_p);
    if (positive(v.test_subjects) && positive(v.observed_test_subjects) && v.observed_test_subjects <= v.test_subjects
        && positive(v.prediction_rows)) lines.push('Subject-disjoint audit · ' + v.observed_test_subjects
          + ' observed of ' + v.test_subjects + ' test subjects · ' + v.prediction_rows + ' predictions');
    if (v.verified === true) {
      for (const [key,label] of [['cutoff_relative_error','Cutoff'],['tau_relative_error','Time constant'],
        ['max_transient_voltage_relative_error','Maximum transient voltage']]) {
        if (Number.isFinite(v[key]) && v[key] >= 0) lines.push(label + ' relative error · ' + v[key]);
      }
      if (lines.some(line => line.includes('relative error'))) lines.push('Physics tolerances · Passed');
    }
    return lines;
  }

  const el = (tag, text, cls) => {
    const n = document.createElement(tag);
    if (text != null) n.textContent = text;
    if (cls) n.className = cls;
    return n;
  };
  function button(label, action, cls = 'arl-button') {
    const b = el('button', label, cls);
    b.type = 'button';
    b.addEventListener('click', action);
    return b;
  }
  function field(label, name, value, multiline = false) {
    const wrap = el('label', label), input = el(multiline ? 'textarea' : 'input');
    input.name = name;
    input.value = value;
    wrap.append(input);
    return {wrap, input};
  }
  function section(parent, title) {
    const box = el('section', null, 'arl-section');
    box.append(el('h3', title));
    parent.append(box);
    return box;
  }
  const note = text => el('p', text, 'arl-note');
  const svg = (tag, attributes, text) => {
    const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
    for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, String(value));
    if (text != null) node.textContent = text;
    return node;
  };
  function chart(host, all) {
    const points = all.filter(r => r.decision);
    if (!points.length) { host.append(note('No independently verified primary metric yet.')); return; }
    const graph = svg('svg', {viewBox:'0 0 340 139', role:'img', 'aria-label':'Verified balanced accuracy by iteration. Values are in the iteration ledger.'});
    const max = Math.max(2, all.at(-1).attempt);
    const x = i => 40 + 279 * (i - 1) / (max - 1);
    const y = score => 101 - 82 * score;
    for (const tick of [0, 0.5, 1]) {
      graph.append(svg('line', {x1:38, x2:323, y1:y(tick), y2:y(tick), class:'arl-grid'}),
        svg('text', {x:28, y:y(tick)+4, 'text-anchor':'end'}, tick.toFixed(1)));
    }
    let best = null, line = '';
    for (const r of points) {
      if (best !== null) line += ' H' + x(r.attempt);
      if (r.decision === 'keep') {
        line += best === null ? 'M' + x(r.attempt) + ' ' + y(r.score) : ' V' + y(r.score);
        best = r.score;
      }
    }
    if (line) graph.append(svg('path', {d:line, class:'arl-champion'}));
    for (const r of points) {
      const dot = svg('circle', {cx:x(r.attempt), cy:y(r.score), r:4.7, class:'arl-' + r.decision});
      dot.append(svg('title', {}, 'Iteration ' + r.attempt + ' · ' + r.score + ' · ' + decisions[r.decision]));
      graph.append(dot, svg('text', {x:x(r.attempt), y:117, 'text-anchor':'middle'}, r.attempt));
    }
    graph.append(svg('text', {x:181, y:135, 'text-anchor':'middle'}, 'Iteration'));
    host.append(note('Verified balanced accuracy · synthetic held-out groups'), graph,
      note('KEEP marks a reproduced score that met its own threshold and exceeded the previous champion. Replications use fresh groups.'));
  }

  const appState = () => window.AthenaApp?.getState?.() || {};
  function scope() {
    const app = appState(), root = document.querySelector('#athena-codex');
    const state = Object.hasOwn(app, 'projectId') ? app : app.workspace || root?.dataset || {};
    return {projectId:state.projectId || null, sessionId:state.sessionId || null};
  }
  const same = (a, b) => a.projectId === b.projectId && a.sessionId === b.sessionId;
  const ipc = (command, args) => window.__TAURI__.core.invoke(command, args);
  const mutations = new Map();
  let panel = null;
  const current = p => p === panel && same(p.scope, scope());
  const connected = p => Boolean(p.scope.projectId && p.scope.sessionId && window.__TAURI__?.core?.invoke
    && appState().capabilities?.autonomousStudy !== false);
  // v0.6.0 stores one checkpoint per conversation and registers study_status.
  const missingCommands = new Set();
  async function optional(command, args, fallback) {
    if (!missingCommands.has(command)) {
      try { return await ipc(command, args); }
      catch (e) {
        const message = errorText(e);
        if (message !== 'Command ' + command + ' not allowed by ACL' &&
            !/(?:unknown command|command[^\n]*(?:not found|does not exist)|not implemented)/i.test(message)) throw e;
        missingCommands.add(command);
      }
    }
    return fallback();
  }
  function checkpoint(result, args) {
    if (result === null) return null;
    if (!named(result?.study?.status) || !named(result.study.goal) || !Array.isArray(result.study.tasks)
        || typeof result.live !== 'boolean' || [result, result.study].some(r =>
          (r.projectId != null && r.projectId !== args.projectId) || (r.sessionId != null && r.sessionId !== args.sessionId))) {
      throw Error('Invalid or foreign study checkpoint.');
    }
    return result;
  }
  async function refresh(p = panel, forceTools = true) {
    if (!p || !current(p) || !connected(p)) return;
    if (p.pending || p.loading) { p.again = true; return; }
    p.loading = true;
    const revision = p.revision;
    const valid = () => current(p) && p.revision === revision;
    const args = p.scope;
    try {
      const [detail, history, index] = await Promise.allSettled([
        optional('native_study_get', args, () => ipc('native_study_status', args)).then(v => checkpoint(v, args)),
        ipc('native_study_events', {...args, afterSeq:0}),
        optional('native_study_list', args, () => null),
      ]);
      if (!valid()) return;
      p.errors = [];
      p.known = detail.status === 'fulfilled';
      if (p.known) p.view = detail.value;
      else p.errors.push('Checkpoint · ' + errorText(detail.reason));
      if (history.status === 'fulfilled' && Array.isArray(history.value)) {
        p.events = history.value.filter(e => e?.schemaVersion === 1 && same(e, args) && named(e.kind));
      } else p.errors.push('Event history · ' + errorText(history.reason));
      if (index.status === 'rejected') p.errors.push('Study list · ' + errorText(index.reason));
      else if (index.value != null) {
        if (!Array.isArray(index.value)) p.errors.push('Invalid study list.');
        else p.listCount = index.value.filter(v => {
          try { return Boolean(checkpoint(v, args)); } catch { return false; }
        }).length;
      } else p.listCount = p.known ? Number(Boolean(p.view)) : null;
      render(p);
      const goal = p.view?.study.goal || p.goal.value.trim();
      if (forceTools || goal !== p.toolGoal) {
        try {
          const items = await ipc('native_study_discover_tools', {...args, ...(goal ? {goal} : {})});
          if (!valid()) return;
          if (!Array.isArray(items)) throw Error('Invalid tool catalog.');
          p.tools = items.filter(t => named(t?.name) && named(t.availability?.kind));
          p.toolError = ''; p.toolGoal = goal;
        } catch (e) { if (valid()) { p.tools = []; p.toolError = errorText(e); } }
      }
    } finally {
      p.loading = false;
      if (current(p)) {
        render(p);
        if (p.again && !p.pending) { p.again = false; void refresh(p, false); }
      }
    }
  }

  async function mutate(p, action) {
    if (!current(p) || p.pending || !p.known || !connected(p)) return;
    let args = p.scope;
    if (action === 'start') {
      if (p.view || !p.form.reportValidity()) return;
      const goal = p.goal.value.trim(), metric = p.metric.value.trim(), constraints = p.constraints.value.trim();
      if (!goal || !metric) { p.message = 'Enter a research goal and target metric.'; render(p); return; }
      args = {...args, goal:goal + '\n\nTarget metric: ' + metric + (constraints ? '\nConstraints: ' + constraints : '')};
      if (new TextEncoder().encode(args.goal).length > 16384) {
        p.message = 'The combined research request exceeds 16,384 bytes.'; render(p); return;
      }
    } else if (!p.view || terminal(p.view.study.status) || p.stopping) return;
    const scopeKey = JSON.stringify(p.scope);
    if (mutations.has(scopeKey)) return;
    mutations.set(scopeKey, action);
    p.pending = action; p.revision++; p.message = ''; render(p);
    let result, issue = '';
    try {
      result = checkpoint(await ipc('native_study_' + action, args), args);
      if (!result) throw Error('Missing study checkpoint.');
    } catch (e) { issue = errorText(e); }
    finally {
      mutations.delete(scopeKey);
      const owner = panel;
      if (owner && same(owner.scope,p.scope) && current(owner)) {
        owner.pending = ''; owner.message = issue;
        if (result) {
          owner.view = result; owner.known = true;
          owner.stopping = action === 'cancel' && result.live && !terminal(result.study.status);
        }
        render(owner); await refresh(owner);
      }
    }
  }

  function clearReader(p) {
    p.readId++;
    p.disposeReader?.();
    p.disposeReader = null;
    p.reader.replaceChildren(); p.reader.hidden = true;
  }
  function translator(parent, readText, valid, receipt) {
    const controls = el('section', null, 'arl-translate'), source = el('select'), target = el('select');
    for (const lang of ['en','ko','ja','zh','de','fr','es']) {
      source.append(new Option(lang,lang)); target.append(new Option(lang,lang));
    }
    source.value = 'en'; target.value = 'ko';
    source.setAttribute('aria-label','Source language'); target.setAttribute('aria-label','Translation language');
    const result = el('p');
    result.setAttribute('role','status');
    const passageText = () => {
      const selection = window.getSelection?.();
      const sourceBody = parent.querySelector('.arl-source-body');
      const localSelection = selection && sourceBody?.contains(selection.anchorNode) && sourceBody.contains(selection.focusNode);
      return (localSelection && selection.toString().trim()) || readText();
    };
    const translate = button('Translate passage', async () => {
      const passage = passageText();
      if (!passage) { result.textContent = 'Open page text or select a passage first.'; return; }
      translate.disabled = true;
      let model;
      try {
        const pair = {sourceLanguage:source.value, targetLanguage:target.value};
        if (pair.sourceLanguage === pair.targetLanguage) throw Error('Choose two different languages.');
        const api = window.Translator;
        if (!api || await api.availability(pair) === 'unavailable') throw Error('On-device translation is unavailable for this language pair in this browser.');
        if (!valid()) return;
        model = await api.create(pair);
        if (!valid()) return;
        const translated = await model.translate(passage);
        if (valid()) result.textContent = translated;
      } catch (e) { if (valid()) result.textContent = errorText(e); }
      finally { model?.destroy(); translate.disabled = false; }
    });
    controls.append(source, target, translate);
    const composer = document.querySelector('#ac-prompt-input');
    if (composer) controls.append(button('Draft translation in chat', () => {
      if (!valid()) return;
      const passage = passageText();
      if (!passage) { result.textContent = 'Open page text or select a passage first.'; return; }
      const citation = receipt.name + ' · v' + receipt.version + ' · SHA-256 ' + receipt.sha256;
      const draft = 'Translate the following passage from ' + source.value + ' to ' + target.value + '.\n' + citation + '\n\n' + passage;
      composer.value = [composer.value, draft].filter(Boolean).join('\n\n');
      composer.dispatchEvent(new Event('input',{bubbles:true}));
      close(false); window.AthenaSideView?.close(); composer.focus();
    }));
    controls.append(result); parent.append(controls);
  }
  async function openEdition(p, receipt, kind, title) {
    if (!current(p) || !edition(receipt, p.scope.projectId)) return;
    clearReader(p);
    const id = p.readId, valid = () => current(p) && p.readId === id;
    const args = {projectId:p.scope.projectId, name:receipt.name, version:receipt.version, sha256:receipt.sha256};
    const host = p.reader, heading = el('h3', kind === 'bundle' ? 'Research bundle' : kind === 'paper' ? 'Manuscript' : 'Paper Reader & Translator');
    heading.tabIndex = -1;
    host.hidden = false;
    host.append(heading, button('Close edition', () => { clearReader(p); p.heading.focus(); }), el('p', title || receipt.name),
      el('code', 'SHA-256 ' + receipt.sha256), note('Edition ' + receipt.version));
    heading.focus();
    try {
      if (kind === 'bundle') {
        const saved = await ipc('native_publication_save', args);
        if (valid()) host.append(note(saved ? 'Bundle saved.' : 'Save cancelled.'));
        return;
      }
      const preview = await ipc('native_publication_read', args);
      if (!valid()) return;
      const r = edition(preview?.receipt, args.projectId);
      if (!r || r.name !== receipt.name || r.version !== receipt.version || r.sha256 !== receipt.sha256
          || r.media_type !== receipt.media_type || r.size !== receipt.size) throw Error('Edition verification failed.');
      const body = el('div', null, 'arl-source-body'); host.append(body);
      if (r.media_type === 'application/pdf') {
        const raw = await ipc('native_publication_pdf', args);
        if (!valid()) return;
        if (!(raw instanceof ArrayBuffer || ArrayBuffer.isView(raw) || Array.isArray(raw))) throw Error('Invalid PDF response.');
        const bytes = new Uint8Array(raw);
        if (bytes.length !== r.size || bytes.length > 8*1024*1024) throw Error('PDF size differs from its receipt.');
        const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
        if (Array.from(hash, n => n.toString(16).padStart(2,'0')).join('') !== r.sha256) throw Error('PDF digest differs from its receipt.');
        const {mountPdf} = await import(new URL('./native-assets/pdf-viewer.mjs', document.baseURI).href);
        if (!valid()) return;
        p.disposeReader = mountPdf(body, bytes);
      } else if (typeof preview.text !== 'string') throw Error('This edition has no readable text.');
      else if (kind === 'paper' && window.AthenaPaperStudio?.mount) {
        const studio = window.AthenaPaperStudio.mount(body, {getSnapshot:() => p.scope});
        studio.selectEdition({...p.scope, documentId:r.name, version:r.version, title:r.name, text:preview.text});
        studio.setStudioExpanded(true); p.disposeReader = () => studio.destroy();
      } else body.append(el('pre', preview.text));
      if (preview.truncated) host.append(note('Showing the native edition preview (64 KiB limit).'));
      if (kind === 'source') translator(host, () => body.querySelector('pre')?.textContent || '', valid, receipt);
    } catch (e) { if (valid()) { const alert = note(errorText(e)); alert.setAttribute('role','alert'); host.append(alert); } }
  }

  function render(p) {
    if (!current(p)) return;
    const study = p.view?.study, model = project(p.view, p.scope.projectId);
    const latest = model.iterations.at(-1);
    const status = study?.status;
    const native = window.AthenaNativeStudy;
    p.form.hidden = Boolean(study);
    p.start.disabled = !connected(p) || !p.known || !!p.pending;
    p.cancel.hidden = !study || terminal(status);
    if (!p.view?.live || terminal(status)) p.stopping = false;
    p.cancel.disabled = !p.known || !!p.pending || p.stopping;
    let statusText = 'Ready to start';
    if (!window.__TAURI__?.core?.invoke) statusText = 'Offline preview · native desktop required';
    else if (appState().capabilities?.autonomousStudy === false) statusText = 'Autonomous studies are unavailable on this host.';
    else if (!connected(p)) statusText = 'Select a project and conversation to start.';
    else if (p.pending) statusText = p.pending === 'start' ? 'Starting study…' : 'Requesting cancellation…';
    else if (p.stopping) statusText = 'Cancellation requested';
    else if (!p.known) statusText = p.errors.length ? 'Checkpoint unavailable' : 'Loading checkpoint…';
    else if (study) statusText = status === 'running' && !p.view.live ? 'Interrupted during dispatch'
      : native?.statusLabel?.(status) || status.charAt(0).toUpperCase() + status.slice(1);
    p.status.textContent = statusText;
    p.alert.textContent = [...p.errors, p.message].filter(Boolean).join('\n');
    p.alert.hidden = !p.alert.textContent;
    p.summary.textContent = study?.goal || '';
    p.summary.hidden = !study;
    p.reason.textContent = study?.reason || '';
    p.reason.hidden = !p.reason.textContent;
    const signature = JSON.stringify([p.view, p.tools, p.toolError, p.toolGoal, p.events, p.listCount]);
    if (p.signature === signature) return;
    p.signature = signature;
    const focus = document.activeElement, key = p.body.contains(focus) && focus.dataset.arlKey;
    const expanded = new Set([...p.body.querySelectorAll('details[open]')].map(d => d.dataset.arlKey));
    p.hyra?.destroy(); p.hyra = null;
    p.body.replaceChildren();
    const pipelineBox = section(p.body, 'Hyra2 × Paper Orchestra Pipeline');
    const stages = el('ol', null, 'arl-pipeline'); pipelineBox.append(stages);
    const rows = model.stages.map(stage => {
      const item = el('li'), head = el('div', null, 'arl-stage-head'), details = el('div', null, 'arl-stage-body');
      item.dataset.status = stage.status;
      head.append(el('strong', stage.title), el('span', stage.status, 'arl-state'));
      item.append(head, details); stages.append(item);
      return details;
    });
    for (const [i, paper] of model.papers.entries()) {
      const row = el('div', null, 'arl-source');
      row.append(el('span',paper.title), note([paper.coverage?.replaceAll('_',' '), paper.doi].filter(Boolean).join(' · ')));
      if (paper.edition) {
        const b = button('Open in Paper Reader', () => openEdition(p, paper.edition, 'source', paper.title));
        b.dataset.arlKey = 'source-' + i; row.append(b);
      }
      rows[0].append(row);
    }
    if (model.gap) {
      rows[1].append(el('strong', model.gap.title), note(model.gap.gap));
      if (model.gap.question) rows[1].append(note(model.gap.question));
    }
    if (latest?.hypothesis) rows[1].append(note(latest.hypothesis));
    if (Number.isSafeInteger(study?.experiments_used)) rows[2].append(note(study.experiments_used + ' experiment runs charged'));
    if (study) {
      const dag = el('div', null, 'arl-dag');
      dag.setAttribute('role','group');
      dag.setAttribute('aria-label','Experiment dependencies for iteration ' + model.attempt);
      const labels = {design:'Protocol',baseline:'Baseline',proposed:'Proposed',verify:'Replay'};
      for (const step of model.dag) {
        const branch = el('div'); branch.dataset.stage = step.stage;
        branch.append(el('strong',labels[step.stage]), el('span',step.status));
        dag.append(branch);
      }
      rows[2].append(note('Round ' + model.attempt + ' · baseline and proposed runs share the protocol and feed the replay.'),dag);
    }
    if (latest?.tool) rows[2].append(note([latest.tool, latest.method].filter(Boolean).join(' · ')));
    const catalog = el('details'); catalog.dataset.arlKey = 'tools';
    catalog.append(el('summary', 'Discovered tools' + (p.tools.length ? ' (' + p.tools.length + ')' : '')));
    if (p.toolError) catalog.append(note('Tool discovery · ' + p.toolError));
    else if (p.toolGoal === undefined) catalog.append(note('Awaiting native tool discovery.'));
    else if (!p.tools.length) catalog.append(note('No matching tools returned.'));
    for (const t of p.tools) catalog.append(note(t.name + ' · ' + t.availability.kind.replaceAll('_',' ')));
    rows[2].append(catalog);
    if (latest) rows[3].append(note(latest.verification));
    if (latest?.threshold != null) rows[3].append(note('Required improvement · ' + latest.threshold));
    const checks = p.events.flatMap(event => {
      const lines = verificationLines(event);
      if (!lines.length) return [];
      return [note(event.executionId + ' · ' + event.artifact.name + ' v' + event.artifact.version), ...lines.map(note)];
    });
    if (checks.length) rows[3].append(el('strong','Conversation verification records'), ...checks);
    if (!checks.length && study) rows[3].append(note('Separate statistical, subject-disjoint and physics checks have no recorded verdict.'));
    const published = model.iterations.findLast(r => r.paper || r.bundle);
    if (published) {
      if (published.paper) rows[4].append(note('Manuscript · edition ' + published.paper.version));
      if (published.bundle) rows[4].append(el('code','SHA-256 ' + published.bundle.sha256));
    }
    chart(section(p.body, 'Champion Progression Chart'), model.iterations);
    const ledger = section(p.body, 'Iteration Ledger');
    if (!model.iterations.length) ledger.append(note('No experiment iterations recorded.'));
    for (const r of model.iterations) {
      const item = el('article', null, 'arl-round'), head = el('header');
      head.append(el('strong','Iteration ' + r.attempt));
      if (r.decision) head.append(el('span', decisions[r.decision], 'arl-verdict arl-' + r.decision));
      item.append(head);
      const fields = el('dl');
      for (const [label, value] of [['Hypothesis',r.hypothesis], ['Tool',r.tool],
        ['Balanced accuracy', r.score], ['Δ vs baseline', r.delta == null ? null : (r.delta > 0 ? '+' : '') + Number(r.delta.toPrecision(6))],
        ['Verification',r.verification]]) {
        fields.append(el('dt',label), el('dd',value === '' || value == null ? '—' : value));
      }
      item.append(fields);
      for (const [kind, label] of [['paper','Open Paper'], ['bundle','Open Bundle']]) if (r[kind]) {
        const b = button(label, () => openEdition(p, r[kind], kind));
        b.dataset.arlKey = kind + r.attempt; item.append(b);
      }
      ledger.append(item);
    }
    if (study && window.AthenaHyraWorkspace?.mount) {
      const details = el('details', null, 'arl-section'); details.dataset.arlKey = 'hyra';
      const host = el('div');
      details.append(el('summary','Hyra2 research workspace'),host); p.body.append(details);
      const report = {plan:{objective:study.goal, stages:model.stages.filter(s => s.status !== 'Pending').map(s => s.title + ' · ' + s.status)},
        previousExperiments:model.iterations.map(r => ({number:r.attempt,decision:{instruction:r.hypothesis},
          verification:{verdict:r.verification}})),
        verifications:model.iterations.filter(r => r.verification !== 'Awaiting verification').map(r => ({
          verdict:r.verification, findings:['Iteration ' + r.attempt, ...(r.score == null ? [] : ['Replayed balanced accuracy · ' + r.score])],
        }))};
      const tabs = el('div', null, 'arl-actions'); host.before(tabs);
      p.hyra = window.AthenaHyraWorkspace.mount(host, {getSnapshot:() => p.scope, getResearchFlow:() => ({...p.scope, report})});
      for (const [id, label] of [['board','Plan'],['experiments','Experiments'],['verification','Verification']]) {
        const b = button(label, () => { p.hyraTab = id; p.hyra.setTab(id); for (const tab of tabs.children) tab.setAttribute('aria-pressed', String(tab === b)); });
        b.dataset.arlKey = 'hyra-' + id; b.setAttribute('aria-pressed',String(id === p.hyraTab)); tabs.append(b);
      }
      p.hyra.setTab(p.hyraTab);
    }
    if (p.events.length || p.listCount != null) {
      const log = el('details', null, 'arl-section'); log.dataset.arlKey = 'history';
      log.append(el('summary','Study activity'));
      if (p.listCount != null) log.append(note('Studies in this conversation · ' + p.listCount));
      for (const e of p.events) log.append(note(e.kind + (named(e.workerId) ? ' · ' + e.workerId : '')));
      p.body.append(log);
    }
    for (const d of p.body.querySelectorAll('details')) {
      d.open = expanded.has(d.dataset.arlKey);
      d.firstElementChild.dataset.arlKey = d.dataset.arlKey + '-summary';
    }
    if (key) [...p.body.querySelectorAll('[data-arl-key]')].find(n => n.dataset.arlKey === key)?.focus({preventScroll:true});
  }

  function close(restore = true) {
    if (!panel) return;
    const p = panel; panel = null;
    clearInterval(p.timer); p.unlisten?.(); p.hyra?.destroy();
    clearReader(p); p.shell.remove();
    if (restore && p.opener?.isConnected) {
      if (p.opener.dataset?.arlEntry === 'home') window.AthenaSideView?.close();
      p.opener.focus();
    }
  }
  function open(tab = 'workflow', opener = document.activeElement) {
    if (tab !== 'canvas') tab = 'workflow';
    const root = document.querySelector('#athena-codex');
    if (!root) return;
    window.AthenaSideView?.open(tab);
    const parent = root.querySelector('#sv-' + tab) || root;
    if (panel && current(panel) && panel.shell.parentNode === parent) { panel.heading.focus(); return; }
    close(false);
    const selected = scope();
    const p = {scope:selected, opener, view:null, tools:[], events:[], errors:[], message:'', known:false,
      revision:0, readId:0, hyraTab:'board', pending:mutations.get(JSON.stringify(selected)) || '', listCount:null};
    panel = p;
    p.shell = el('section', null, 'arl-panel'); p.shell.setAttribute('aria-label','Autonomous Research Loop');
    const header = el('header',null,'arl-heading');
    p.heading = el('h2','Autonomous Research Loop'); p.heading.tabIndex = -1;
    header.append(p.heading, button('Close loop', () => close()));
    p.status = el('p',null,'arl-status'); p.status.setAttribute('role','status');
    p.alert = el('p',null,'arl-alert'); p.alert.setAttribute('role','alert');
    p.summary = el('p',null,'arl-goal'); p.reason = note('');
    p.form = el('form',null,'arl-launch');
    const goal = field('Goal','goal','',true), metric = field('Target metric','targetMetric','Balanced accuracy'),
      constraints = field('Constraints','constraints','',true);
    p.goal = goal.input; p.metric = metric.input; p.constraints = constraints.input;
    p.goal.required = p.metric.required = true;
    p.goal.placeholder = 'What should Athena investigate?';
    p.constraints.placeholder = 'Data, methods or resource limits';
    p.start = el('button','Start Autonomous Research','arl-primary'); p.start.type = 'submit';
    p.form.append(goal.wrap, metric.wrap, constraints.wrap, note('The engine receives the target and constraints with your goal. Classification runs report balanced accuracy.'), p.start);
    p.form.addEventListener('submit', e => { e.preventDefault(); void mutate(p,'start'); });
    const actions = el('div',null,'arl-actions');
    p.cancel = button('Cancel', () => mutate(p,'cancel')); actions.append(p.cancel);
    const reload = button('Refresh', () => refresh(p)); reload.disabled = !connected(p); actions.append(reload);
    p.reader = el('section',null,'arl-reader'); p.reader.hidden = true;
    p.body = el('div');
    p.shell.append(header,p.status,p.alert,p.summary,p.reason,p.form,actions,p.reader,p.body);
    parent.prepend(p.shell); render(p); p.heading.focus({preventScroll:true});
    if (connected(p)) {
      const event = window.__TAURI__.event;
      if (event?.listen) Promise.resolve(event.listen('athena-native-study', ({payload}) => {
        if (current(p) && payload && same(payload,p.scope)) void refresh(p,false);
      }, {target:{kind:'WebviewWindow',label:'native'}})).then(off => {
        if (p === panel) p.unlisten = off; else off?.();
      }).catch(() => { /* The checkpoint poll also covers hosts without event delivery. */ });
      p.timer = setInterval(() => { if (!document.hidden && current(p) && !p.loading && !p.pending) void refresh(p,false); }, 5000);
    }
    return refresh(p);
  }

  function install() {
    const root = document.querySelector('#athena-codex');
    if (!root) return;
    const dock = root.querySelector('.ac-composer-dock'), places = [
      [dock?.querySelector('.ac-chat-suggestions') || dock || root.querySelector('#ac-composer-slot'), 'workflow', 'home'],
      [root.querySelector('#sv-workflow'), 'workflow', 'workflow'], [root.querySelector('#sv-canvas'), 'canvas', 'canvas'],
    ];
    for (const [host, tab, place] of places) {
      if (!host) continue;
      const old = root.querySelector('[data-arl-entry="' + place + '"]');
      if (old?.parentNode === host) continue;
      const b = old || button('Autonomous Research', e => { void open(tab,e.currentTarget); },'arl-entry');
      b.dataset.arlEntry = place; host.prepend(b);
    }
    if (panel && (!panel.shell.isConnected || !current(panel))) {
      const tab = panel.shell.parentNode?.id === 'sv-canvas' ? 'canvas' : 'workflow';
      const visible = panel.shell.isConnected && !panel.shell.closest('[hidden],[inert]');
      const opener = panel.opener;
      close(false); if (visible) void open(tab,opener);
    } else if (panel?.shell.closest('#athena-side-view[inert], .sv-page[hidden]')) close(false);
  }
  let observer;
  function boot() {
    install();
    if (observer || !document.body) return;
    const selector = '#athena-codex,.ac-composer-dock,.ac-chat-suggestions,#ac-composer-slot,#sv-workflow,#sv-canvas';
    observer = new MutationObserver(records => {
      if (records.some(m => m.type === 'attributes' || [...m.addedNodes,...m.removedNodes].some(n =>
        n.nodeType === 1 && (n.matches(selector) || n.querySelector(selector))))) install();
    });
    observer.observe(document.body,{childList:true, subtree:true, attributes:true,
      attributeFilter:['data-project-id','data-session-id','data-sv-open','data-open','hidden','inert']});
  }
  window.AthenaAutonomousLoop = Object.freeze({open, close:() => close(), refresh:() => refresh(), project});
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded',boot,{once:true});
  else boot();
  window.addEventListener('athena:ready',boot);
})();
