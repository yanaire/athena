/* Read-only Workflow projection and the Canvas readers for saved study editions. */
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
  const decisions = {keep: 'KEEP (NEW CHAMPION ↑)', discard: 'DISCARD'};
  function edition(value, projectId) {
    if (!named(projectId) || value?.project !== projectId || !named(value.name) || !named(value.media_type)
        || !positive(value.version) || !/^[0-9a-f]{64}$/.test(value.sha256)
        || !Number.isSafeInteger(value.size) || value.size < 0) return null;
    return value;
  }

  function projectStudy(view, projectId) {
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
    const state = app.workspace || (Object.hasOwn(app,'projectId') ? app : root?.dataset) || {};
    return {projectId:state.projectId || null, sessionId:state.sessionId || null};
  }
  const same = (a, b) => a.projectId === b.projectId && a.sessionId === b.sessionId;
  const ipc = (command, args) => window.__TAURI__.core.invoke(command, args);
  let panel = null;
  const current = p => p === panel && same(p.scope, scope());
  const connected = p => Boolean(p.scope.projectId && p.scope.sessionId && window.__TAURI__?.core?.invoke
    && appState().capabilities?.autonomousStudy !== false);
  function checkpoint(result, args) {
    if (result === null) return null;
    if (!named(result?.study?.status) || !named(result.study.goal) || !Array.isArray(result.study.tasks)
        || typeof result.live !== 'boolean' || [result, result.study].some(r =>
          (r.projectId != null && r.projectId !== args.projectId) || (r.sessionId != null && r.sessionId !== args.sessionId))) {
      throw Error('Invalid or foreign study checkpoint.');
    }
    return result;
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
    if (!current(p) || receipt.project !== p.scope.projectId || !pin(receipt) || !named(receipt.media_type)) return;
    clearReader(p);
    const id = p.readId, valid = () => current(p) && p.readId === id;
    const args = {projectId:p.scope.projectId, name:receipt.name, version:receipt.version, sha256:receipt.sha256};
    const host = p.reader, heading = el('h3', {bundle:'Research bundle',paper:'Manuscript',source:'Paper Reader & Translator',artifact:'Saved artifact'}[kind]);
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
          || r.media_type !== receipt.media_type || (receipt.size != null && r.size !== receipt.size)) throw Error('Edition verification failed.');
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

  function renderCanvas(p) {
    const study = p.view?.study, model = projectStudy(p.view, p.scope.projectId);
    const latest = model.iterations.at(-1);
    const signature = JSON.stringify([p.view, p.events, p.tools, p.toolError]);
    if (p.signature === signature) return;
    p.signature = signature;
    const focus = document.activeElement, key = p.body.contains(focus) && focus.dataset.arlKey;
    const expanded = new Set([...p.body.querySelectorAll('details[open]')].map(d => d.dataset.arlKey));
    p.hyra?.destroy(); p.hyra = null;
    p.body.replaceChildren();
    const pipelineBox = section(p.body, 'Research stages');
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
      details.append(el('summary','Research workspace'),host); p.body.append(details);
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
    if (p.events.length) {
      const log = el('details', null, 'arl-section'); log.dataset.arlKey = 'history';
      log.append(el('summary','Study activity'));
      for (const e of p.events) log.append(note(e.kind + (named(e.workerId) ? ' · ' + e.workerId : '')));
      p.body.append(log);
    }
    for (const d of p.body.querySelectorAll('details')) {
      d.open = expanded.has(d.dataset.arlKey);
      d.firstElementChild.dataset.arlKey = d.dataset.arlKey + '-summary';
    }
    if (key) [...p.body.querySelectorAll('[data-arl-key]')].find(n => n.dataset.arlKey === key)?.focus({preventScroll:true});
  }

  const roleGroups = [
    ['Coordinator', ['coordinator', 'chief', 'main', 'parent', 'mission', 'native-study-runner']],
    ['Literature Bot', ['literature', 'researcher', 'discovery', 'literature_search', 'paper_literature']],
    ['Experiment Bot', ['experiment', 'analyst', 'design', 'baseline', 'proposed', 'emg_analysis', 'paper_plot']],
    ['Writer / Editor Bot', ['writer', 'editor', 'report', 'paper_outline', 'paper_draft', 'paper_refine', 'paper_revision']],
    ['Independent Reviewer Bot', ['reviewer', 'review', 'verification', 'verify', 'paper_review', 'paper_review_revision']],
  ];
  const roles = new Map(roleGroups.flatMap(([label, keys]) => [...keys, label.toLowerCase()].map(key => [key, label])));
  const stages = {discovery:'Literature search', review:'Evidence and topic selection', design:'Experiment design',
    baseline:'Baseline experiment', proposed:'Proposed experiment', verify:'Independent verification', report:'Research outputs'};
  const human = value => named(value) ? value.replaceAll('_', ' ').replace(/^./u, c => c.toUpperCase()) : 'Not reported';
  const revision = verdict => ['changes_required', 'insufficient_evidence'].includes(verdict);
  const inConversation = (item, s) => item && (!item.projectId || item.projectId === s.projectId)
    && (!item.sessionId || item.sessionId === s.sessionId);
  const pin = value => value && named(value.name) && positive(value.version) && /^[a-f0-9]{64}$/i.test(value.sha256);
  const samePin = (a, b) => a.name === b.name && a.version === b.version && a.sha256 === b.sha256;
  const stageState = row => row.output?.failure ? 'failed' : 'completed';
  const toolName = item => item.name || item.toolName || item.sdkToolName || item.job?.mcp?.displayName
    || item.job?.mcp?.tool || item.job?.program || item.program || 'Recorded tool';

  function scopedEvents(events, s) {
    return list(events).filter(e => e?.schemaVersion === 1 && same(e, s) && named(e.executionId)
      && named(e.workerId) && named(e.kind));
  }
  function eventVerdict(e) {
    if (e.kind !== 'verification.completed') return null;
    if (revision(e.payload?.verdict)) return e.payload.verdict;
    if (!pin(e.artifact)) return null;
    if (e.artifact.verificationState === 'rejected') return 'rejected';
    if (e.artifact.verificationState === 'independently_verified' && e.payload?.verified !== false) return 'verified';
    return null;
  }

  function project(snapshot = {}, nativeView = null, nativeEvents = []) {
    if (typeof nativeView === 'string') return projectStudy(snapshot,nativeView); // Existing Canvas projection API.
    const runId = snapshot.run?.id;
    const real = snapshot.mode !== 'preview' && snapshot.mode !== 'demo';
    const scoped = item => inConversation(item, snapshot) && (!item.runId || item.runId === runId);
    const hostTasks = real ? list(snapshot.tasks).filter(task => scoped(task) && (task.runId || !runId)) : [];
    const tasks = hostTasks.map(t => t.delegated === false ? {...t, parentTaskId:null} : t);
    const native = new Map(), used = new Set(tasks.flatMap(t => [t.id,t.parentTaskId,...list(t.dependencies)]));
    function addNative(key, task, records) {
      let id = JSON.stringify(key);
      while (used.has(id)) id = '_' + id;
      used.add(id); native.set(id, records); tasks.push({...task, id});
    }
    // The checkpoint belongs to the conversation. It cannot identify a TaskManager request.
    const study = !runId && inConversation(nativeView, snapshot) && inConversation(nativeView.study, snapshot) && nativeView.study;
    if (study) {
      for (const [stage, title] of Object.entries(stages)) {
        const rows = list(study.tasks).filter(t => t?.stage === stage && positive(t.attempt)).sort((a,b) => a.attempt - b.attempt);
        const active = list(study.active).includes(stage) && positive(study.attempt);
        if (!active && !rows.length) continue;
        const latest = rows.at(-1);
        const status = active ? (study.status === 'running' && !nativeView.live ? 'interrupted' : study.status) : stageState(latest);
        const attempts = rows.map(row => ({number:row.attempt, status:stageState(row), output:row.output}));
        if (active && !attempts.some(a => a.number === study.attempt)) attempts.push({number:study.attempt, status});
        const outputs = rows.flatMap(row => [...list(row.artifacts),
          ...list(row.output?.records).map(record => ({...record?.edition, sourceTitle:record?.title}))]);
        const output = !active && latest?.output;
        const verdict = revision(output?.verdict) ? output.verdict : stage !== 'verify' || output?.failure ? null
          : output?.reproduced === true ? 'verified' : output?.reproduced === false ? 'replay_mismatch' : null;
        addNative(['study',stage], {title, status, role:stage === 'review' ? 'literature' : stage}, {attempts, outputs, verdict, events:[], tools:rows.flatMap(row => {
          const py = row.output?.python_version || row.output?.replay_python_version;
          return named(py) ? [{name:'Python ' + py, status:stageState(row), number:row.attempt}] : [];
        })});
      }
    }
    const groups = new Map();
    for (const e of scopedEvents(nativeEvents, snapshot)) {
      if (runId && e.executionId !== runId) continue;
      const key = JSON.stringify([e.executionId, e.workerId]);
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(e);
    }
    for (const events of groups.values()) {
      const last = events.at(-1), verdict = eventVerdict(events.findLast(e => e.kind === 'verification.completed') || {});
      const state = {'research.paused':'paused','research.cancelled':'cancelled','research.completed':'completed',
        'tool.started':'running','tool.completed':'completed','experiment.started':'running','artifact.published':'published'}[last.kind];
      addNative(['event', last.executionId, last.workerId], {
        title:human(last.kind.replaceAll('.', ' ')), status:state, role:last.workerId
      }, {attempts:[], events, outputs:[], verdict, tools:events.filter(e => ['tool.started','tool.completed'].includes(e.kind))
        .map(e => ({name:e.payload?.toolName || e.payload?.tool || e.payload?.name || 'Tool',
          status:e.kind === 'tool.started' ? 'running' : 'completed'}))});
    }

    // Use the shared SCC layout, missing-link diagnostics and dependency precedence.
    const graph = window.AthenaWorkflowGraph.project({...snapshot, tasks, attempts:[], processes:[]});
    for (const node of graph.nodes) {
      const t = node.task, n = native.get(node.id);
      const owns = (item, ids) => scoped(item) && (item.taskId ? item.taskId === t.id : list(ids).includes(item.id));
      const records = (key, ids) => n ? [] : list(snapshot[key]).filter(item => owns(item, ids));
      node.attempts = n?.attempts || records('attempts');
      node.processes = records('processes');
      node.tools = n?.tools || records('tools', t.toolIds);
      node.artifacts = records('artifacts', t.artifactIds);
      const currentAttempt = node.attempts.find(a => a.id && a.id === t.attemptId);
      node.reviews = n ? [] : list(snapshot.reviews).filter(review => {
        const r = review?.reviewer;
        return review?.state === 'completed' && r && same(r,snapshot) && r.runId === t.runId && r.taskId === t.id
          && named(r.attemptId) && (!t.agentSessionId || !r.agentSessionId || r.agentSessionId === t.agentSessionId);
      });
      const currentReview = node.reviews.findLast(review => review.reviewer.attemptId === t.attemptId);
      const agent = records('agents').find(a => (!t.agentSessionId || a.agentSessionId === t.agentSessionId)
        && (!a.attemptId || a.attemptId === t.attemptId));
      const keys = [currentAttempt?.workerRole, t.role, agent?.role, t.operation, t.botId, t.agentName];
      node.role = keys.map(key => named(key) && roles.get(key.toLowerCase())).find(Boolean)
        || t.agentName || agent?.name || (node.childCount ? 'Coordinator' : 'Research Bot');
      node.title = window.AthenaActivityLabels?.task(t, tasks) || t.title || 'Research task';
      node.events = n?.events || [];
      node.editions = [...(n?.outputs || list(t.editions)), ...node.artifacts.map(a => a.receipt)]
        .filter(ref => edition(ref, snapshot.projectId));
      for (const e of node.events) {
        if (pin(e.artifact) && named(e.artifact.mediaType) && !node.editions.some(r => samePin(r, e.artifact))) {
          node.editions.push({...e.artifact, project:snapshot.projectId, media_type:e.artifact.mediaType});
        }
      }
      node.manuscripts = list(snapshot.manuscripts).filter(doc => doc?.projectId === snapshot.projectId
        && node.artifacts.some(a => a.documentId === doc.documentId && String(a.documentVersion ?? a.version) === String(doc.version)));
      const reviewedOutput = node.manuscripts.find(doc => doc.currentVersion === doc.version && revision(doc.assessment?.verdict)
        && node.artifacts.some(a => a.documentId === doc.documentId && String(a.documentVersion ?? a.version) === String(doc.version)
          && (!t.attemptId || a.attemptId === t.attemptId)));
      node.verdict = currentReview?.verdict || reviewedOutput?.assessment.verdict || n?.verdict || t.verification?.verdict || t.assessment?.verdict || t.verdict || t.editorialStatus
        || (revision(t.status) || t.status === 'verified' ? t.status : null);
      node.revision = revision(node.verdict);
      const outcome = n?.events?.length ? eventVerdict(node.events.at(-1)) : node.verdict;
      node.status = revision(outcome) ? 'changes_required'
        : ['verified','rejected','replay_mismatch'].includes(outcome) && !['running','failed','interrupted'].includes(t.status) ? outcome
        : t.status || 'unreported';
      const latestTool = [...node.tools, ...node.processes].findLast(item => !t.attemptId || item.attemptId === t.attemptId);
      node.badge = latestTool ? toolName(latestTool) : '';
    }
    return graph;
  }

  function edgePath(edge, from, to, lane) {
    const x = from.x + from.width / 2, y = from.y + from.height, end = to.x + to.width / 2;
    if (from === to) {
      const right = from.x + from.width, top = from.y + 32;
      return 'M' + right + ' ' + top + 'c28 0 28 52 0 52';
    }
    if (edge.cyclic) {
      const bottom = to.y + to.height, bend = Math.max(y, bottom) + (from.index < to.index ? 16 : 28);
      return 'M' + x + ' ' + y + ' C' + x + ' ' + bend + ' ' + end + ' ' + bend + ' ' + end + ' ' + bottom;
    }
    if (lane != null) {
      // Leave the row before entering the side channel so a long edge cannot disappear behind other cards.
      const start = y + 12, endY = to.y - 12;
      return 'M' + x + ' ' + y + ' V' + start + ' H' + lane + ' V' + endY + ' H' + end + ' V' + to.y;
    }
    const mid = (y + to.y) / 2;
    return 'M' + x + ' ' + y + ' C' + x + ' ' + mid + ' ' + end + ' ' + mid + ' ' + end + ' ' + to.y;
  }

  function botCard(n, selected) {
    const status = human(n.status), count = n.attempts.length;
    const countLabel = count + (count === 1 ? ' attempt' : ' attempts');
    const group = svg('g', {transform:'translate(' + n.x + ' ' + n.y + ')', class:'arl-bot', role:'button', tabindex:0,
      'data-arl-node':n.id, 'data-role':n.role, 'data-status':n.status, 'aria-pressed':selected, 'aria-controls':'arl-inspector',
      'aria-label':[n.role,n.title,status,countLabel,n.badge].filter(Boolean).join(' · ')});
    group.append(svg('title',{}, group.getAttribute('aria-label')), svg('rect',{class:'arl-card', width:n.width, height:n.height, rx:10}));
    const glyph = svg('g', {transform:'translate(12 12)', class:'arl-face', 'aria-hidden':true});
    glyph.append(svg('rect',{width:27,height:27,rx:8}), svg('path',{d:'M13.5 5v3 M6 13q0-4 4-4h7q4 0 4 4v4q0 4-4 4h-7q-4 0-4-4z'}),
      svg('circle',{cx:10.5,cy:14.5,r:1.3}), svg('circle',{cx:16.5,cy:14.5,r:1.3}));
    group.append(glyph);
    const label = (x,y,w,cls,value) => {
      // A nested viewport clips variable-width host text without changing its accessible name.
      const clip = svg('svg',{x,y,width:w,height:20,overflow:'hidden'});
      clip.append(svg('text',{x:0,y:15,class:cls},value)); group.append(clip);
    };
    label(46,16,n.width-54,'arl-role',n.role);
    label(12,44,n.width-24,'arl-task-title',n.title);
    group.append(svg('circle',{cx:16,cy:77,r:3.5,class:'arl-dot'}));
    label(25,66,n.width-35,'arl-state-label',(n.revision ? '↻ ' : '') + status);
    label(12,88,87,'arl-meta',countLabel);
    if (n.badge) {
      group.append(svg('rect',{x:100,y:88,width:112,height:19,rx:5,class:'arl-tool-pill'}));
      label(106,87,100,'arl-tool-label',n.badge);
    }
    return group;
  }

  function drawGraph(p) {
    const {nodes,edges,width,height} = p.graph;
    const defs = svg('defs',{}), arrow = svg('marker',{id:'arl-arrow',viewBox:'0 0 8 8',refX:7,refY:4,
      markerWidth:7,markerHeight:7,orient:'auto'});
    arrow.append(svg('path',{d:'M0 0 L8 4 L0 8 z'})); defs.append(arrow);
    const byId = new Map(nodes.map(n => [n.id,n]));
    const paths = [];
    let lanes = 0;
    for (const e of edges) {
      const from = byId.get(e.source), to = byId.get(e.target);
      const lane = !e.cyclic && to.y > from.y + from.height + 68 ? width - 12 + 8*(lanes++ % 6) : null;
      const path = svg('path', {class:'arl-edge', 'data-arl-edge':e.kind, 'data-source':e.source, 'data-target':e.target,
        d:edgePath(e,from,to,lane), 'aria-hidden':true});
      if (e.kind === 'dependency') path.setAttribute('marker-end','url(#arl-arrow)');
      else path.setAttribute('stroke-dasharray','2 5');
      paths.push(path);
    }
    p.graph.width = width + Math.max(0,Math.min(lanes,6)-1)*8;
    const chart = svg('svg', {viewBox:'0 0 ' + p.graph.width + ' ' + height, role:'group', 'aria-label':'Bot collaboration graph'});
    chart.append(defs,...paths,...nodes.map(n => botCard(n,n.id === p.selected)));
    p.viewport.replaceChildren(chart);
    scaleGraph(p);
  }

  function scaleGraph(p) {
    const chart = p.viewport.firstElementChild;
    if (!p.graph?.nodes.length || !chart) return;
    const {width,height} = p.graph;
    if (p.fit && p.viewport.clientWidth > 0) {
      p.scale = Math.min(1, p.viewport.clientWidth / width,
        p.viewport.clientHeight > 0 ? p.viewport.clientHeight / height : 1);
    }
    chart.setAttribute('width',String(width*p.scale)); chart.setAttribute('height',String(height*p.scale));
    p.percent.textContent = Math.round(100*p.scale) + '%';
  }

  function inspect(p) {
    const node = p.graph.nodes.find(n => n.id === p.selected), box = p.inspector;
    box.replaceChildren(); box.hidden = !node;
    if (!node) return;
    const head = el('header'), title = el('h3',node.title), dismiss = button('Close inspector',() => {
      selectNode(p,null); [...p.viewport.querySelectorAll('[data-arl-node]')].find(b => b.dataset.arlNode === node.id)?.focus();
    });
    title.tabIndex = -1;
    head.append(title,dismiss); box.append(el('small','Node inspector'),head,note(node.role + ' · ' + human(node.task.status)));
    const fields = el('dl'); box.append(fields);
    const row = (name, value) => fields.append(el('dt',name),el('dd',value));
    const attemptLabel = item => {
      if (item.number) return 'Attempt ' + item.number;
      const i = node.attempts.findIndex(a => a.id === item.attemptId && a.id);
      return i >= 0 ? 'Attempt ' + (i + 1) : '';
    };
    if (!node.attempts.length) row('Attempts','None recorded');
    for (const [index, a] of node.attempts.entries()) {
      row('Attempt ' + (a.number || index+1), [human(a.status),a.error || a.result || a.output?.failure?.message].filter(Boolean).join(' · '));
      if (typeof a.output?.reproduced === 'boolean') {
        row('Replay',a.output.reproduced ? 'Matched' : 'Mismatch');
        if (typeof a.output.supported === 'boolean') row('Hypothesis',a.output.supported ? 'Supported' : 'Unsupported');
      }
    }
    if (!node.tools.length && !node.processes.length) row('Tool receipts','None recorded');
    for (const tool of node.tools) row('Tool', [toolName(tool),human(tool.status),attemptLabel(tool),
      Number.isInteger(tool.exitCode) ? 'Exit ' + tool.exitCode : '',tool.errorCode].filter(Boolean).join(' · '));
    for (const proc of node.processes) {
      const job = proc.job || proc;
      row('Process',[toolName(proc),human(proc.status),attemptLabel(proc),Number.isInteger(job.exitCode) ? 'Exit ' + job.exitCode : '',job.error].filter(Boolean).join(' · '));
    }
    row('Verification', node.verdict ? human(node.verdict) : 'No verdict recorded');
    if (node.revision) row('Revision',node.verdict === 'insufficient_evidence' ? '↻ More evidence requested' : '↻ Changes requested');
    for (const e of node.events) {
      row('Activity', human(e.kind.replaceAll('.',' ')));
      const v = eventVerdict(e);
      if (v) row('Recorded verdict',human(v));
      for (const line of verificationLines(e)) row('Check', line);
    }
    for (const review of node.reviews) {
      if (review.reviewer.attemptId !== node.task.attemptId) {
        row('Earlier review',[attemptLabel(review.reviewer),human(review.verdict)].filter(Boolean).join(' · '));
      }
      for (const finding of list(review.findings).filter(named)) row('Finding',finding);
    }
    const details = el('details',null,'arl-record-details'), ids = el('dl');
    const ref = (label, value) => { if (named(value)) ids.append(el('dt',label),el('dd',value)); };
    ref('Task ID',node.task.runId && node.id);
    ref('Worker',node.events[0]?.workerId); ref('Execution',node.events[0]?.executionId);
    for (const a of node.attempts) ref('Attempt ID',a.id);
    for (const t of node.tools) ref('Tool call',t.id);
    for (const proc of node.processes) { ref('Process ID',proc.id); ref('Server',proc.job?.mcp?.server); }
    if (ids.childElementCount) { details.append(el('summary','Technical details'),ids); box.append(details); }
    const links = el('div',null,'arl-outputs');
    for (const item of node.artifacts) {
      if (!named(item.id) || item.version == null) continue;
      const label = (item.title || item.file?.name || item.name || 'Artifact') + ' · v' + item.version;
      const open = button(label,() => {
        if (!current(p) || !p.graph.nodes.includes(node)) return;
        window.AthenaSideView?.close();
        window.AthenaApp.openWorkspace('artifacts',{artifactId:item.id,version:item.version});
      });
      open.disabled = item.status === 'unavailable' || !window.AthenaApp?.openWorkspace;
      links.append(open,el('code',item.id));
      if (item.file?.sha256 || item.sha256) links.append(el('code','SHA-256 ' + (item.file?.sha256 || item.sha256)));
      const review = item.review;
      const doc = node.manuscripts.find(d => d.documentId === item.documentId && String(d.version) === String(item.documentVersion ?? item.version));
      if (doc?.assessment?.verdict) {
        links.append(note('Manuscript review · ' + human(doc.assessment.verdict)));
        for (const finding of list(doc.assessment.findings).filter(named)) links.append(note(finding));
      } else if (review?.version != null && String(review.version) === String(item.documentVersion ?? item.version)) {
        links.append(note('Edition review · ' + human(review.verdict || review.status)));
      }
    }
    for (const r of node.editions) {
      const kind = r.media_type === 'application/x-athena-bundle' ? 'bundle' : r.sourceTitle ? 'source'
        : r.media_type === 'text/markdown' || r.media_type === 'application/pdf' ? 'paper' : 'artifact';
      const label = r.sourceTitle || r.name.replace(/^study-[a-f0-9]{64}-/i,'');
      const open = button((kind === 'bundle' ? 'Save ' : 'Open ') + label + ' · v' + r.version, () => openEdition(p,r,kind,label));
      open.disabled = !window.__TAURI__?.core?.invoke;
      links.append(open, el('code','SHA-256 ' + r.sha256));
    }
    if (links.childElementCount) box.append(el('h4','Saved outputs'),links);
    else row('Artifacts','None recorded');
  }

  function selectNode(p, id) {
    if (!current(p)) return;
    clearReader(p); p.selected = id;
    for (const n of p.viewport.querySelectorAll('[data-arl-node]')) n.setAttribute('aria-pressed',String(n.dataset.arlNode === id));
    inspect(p);
  }

  function workflowControls(p) {
    const bar = el('div',null,'arl-toolbar'), zoom = el('div',null,'arl-zoom');
    zoom.setAttribute('role','group'); zoom.setAttribute('aria-label','Graph zoom');
    p.requests = el('select'); p.requests.setAttribute('aria-label','Workflow request');
    p.requests.addEventListener('change', () => {
      p.request = p.requests.value; void refresh(p);
    });
    function control(label, text, action) {
      const b = button(text,action); b.setAttribute('aria-label',label); b.title = label; return b;
    }
    function zoomBy(delta) {
      p.fit = false; p.scale = Math.min(3,Math.max(.1, Math.round((p.scale+delta)*100)/100)); scaleGraph(p);
    }
    p.percent = el('output','100%'); p.percent.setAttribute('aria-label','Graph zoom level');
    zoom.append(control('Zoom out','−',()=>zoomBy(-.25)),p.percent,control('Zoom in','+',()=>zoomBy(.25)),
      control('Fit graph','Fit',()=>{p.fit = true; scaleGraph(p);}),
      control('Actual size','1:1',()=>{p.fit = false; p.scale = 1; scaleGraph(p);}));
    p.controls = zoom; bar.append(p.requests,zoom);
    p.viewport = el('div',null,'arl-viewport'); p.viewport.tabIndex = 0;
    p.viewport.setAttribute('aria-label','Workflow graph. Scroll to explore, or select a bot to inspect its records.');
    const activate = e => {
      const target = e.target.closest?.('[data-arl-node]');
      if (!target || e.type === 'keydown' && !['Enter',' '].includes(e.key)) return;
      e.preventDefault(); selectNode(p,target.dataset.arlNode);
    };
    p.viewport.addEventListener('click',activate);
    p.viewport.addEventListener('keydown',activate);
    let pan;
    p.viewport.addEventListener('pointerdown',e => {
      if (e.button !== 0 || e.pointerType !== 'mouse' || e.target.closest('[data-arl-node]')) return;
      pan = {x:e.clientX,y:e.clientY,left:p.viewport.scrollLeft,top:p.viewport.scrollTop};
      p.viewport.setPointerCapture(e.pointerId);
    });
    p.viewport.addEventListener('pointermove',e => {
      if (!pan) return;
      p.viewport.scrollLeft = pan.left + pan.x - e.clientX; p.viewport.scrollTop = pan.top + pan.y - e.clientY;
    });
    p.viewport.addEventListener('lostpointercapture',()=>{pan = null;});
    p.inspector = el('section',null,'arl-inspector'); p.inspector.id = 'arl-inspector'; p.inspector.hidden = true;
    p.inspector.setAttribute('aria-label','Node inspector');
    p.legend = el('div',null,'arl-legend'); p.legend.append(el('span','Dependency'),el('span','Delegation'));
    p.warning = note(''); p.warning.setAttribute('role','status');
    p.checkpoint = note(''); p.checkpoint.hidden = true;
    p.shell.append(bar,p.checkpoint,p.warning,p.viewport,p.legend,p.inspector,p.reader);
    if (typeof ResizeObserver === 'function') {
      p.resize = typeof ResizeObserver === 'function' ? new ResizeObserver(() => { if (p.fit) scaleGraph(p); }) : { observe() {}, disconnect() {} };
      p.resize.observe(p.viewport);
    }
  }

  function render(p) {
    if (!current(p)) return;
    p.alert.textContent = p.errors.join(' · '); p.alert.hidden = !p.errors.length;
    if (p.tab === 'canvas') { renderCanvas(p); return; }
    const app = appState(), s = app.workspace || app;
    const bound = p.scope.projectId && p.scope.sessionId && !['demo','preview'].includes(s.mode);
    const tasks = bound ? list(s.tasks).filter(t => inConversation(t,p.scope)) : [];
    const runs = new Map();
    for (const t of tasks) if (t.runId && (!runs.has(t.runId) || !t.parentTaskId)) runs.set(t.runId,t.title);
    if (bound && s.run?.id && !runs.has(s.run.id)) runs.set(s.run.id,s.run.goal);
    for (const e of p.events) if (!runs.has(e.executionId)) runs.set(e.executionId,'Research activity');
    const latest = bound && s.run?.id || [...runs.keys()].at(-1) || '';
    if (p.view || tasks.some(t => !t.runId)) runs.set('',p.view?.study.goal || 'Recorded tasks');
    if (!runs.has(p.request)) p.request = null;
    const id = p.request ?? latest;
    const choices = JSON.stringify([...runs]);
    if (p.choices !== choices) {
      p.choices = choices; p.requests.replaceChildren();
      let index = 0;
      for (const [key,label] of runs) {
        const option = el('option',(key ? 'Request ' + (++index) : 'Study') + ' · ' + (label || 'Waiting for tasks'));
        option.value = key; p.requests.append(option);
      }
    }
    if (p.requests.value !== id) p.requests.value = id;
    p.requests.hidden = runs.size < 2;
    if (id !== p.shown) {
      clearReader(p); p.selected = null; p.scale = 1; p.fit = false; p.shown = id;
      p.viewport.scrollTop = p.viewport.scrollLeft = 0;
    }
    const view = id ? null : p.view;
    p.checkpoint.hidden = !view;
    if (view) {
      const state = view.study.status === 'running' && !view.live ? 'Interrupted' : human(view.study.status);
      p.checkpoint.textContent = [state,view.study.goal,view.study.reason].filter(Boolean).join(' · ');
    }
    const history = id ? p.events.filter(e => e.executionId === id) : [];
    const snapshot = {...p.scope,run:{id},tasks,attempts:s.attempts,processes:s.processes,tools:s.tools,
      agents:s.agents,artifacts:s.artifacts,reviews:p.reviews ?? s.reviews,manuscripts:p.manuscripts};
    const signature = JSON.stringify([snapshot,view,history,Boolean(p.loading && !p.known),p.errors.length]);
    if (signature === p.signature) return;
    p.signature = signature;
    const active = document.activeElement, focusId = active?.closest?.('[data-arl-node]')?.dataset.arlNode;
    const restore = p.inspector.contains(active) ? [...p.inspector.querySelectorAll('button')].indexOf(active) : -1;
    p.graph = project(snapshot,view,history);
    const {nodes,edges,missing,duplicates,cyclicIds} = p.graph;
    p.controls.hidden = !nodes.length; p.legend.hidden = !edges.length;
    p.warning.textContent = [cyclicIds.length && 'Circular relationship detected. Tasks in the cycle share a level.',
      missing.length && 'Some linked tasks are missing from this request.',
      duplicates.length && 'Duplicate task records were received. Each task appears once.'].filter(Boolean).join(' ');
    p.warning.hidden = !p.warning.textContent;
    if (nodes.length) drawGraph(p);
    else {
      const empty = el('div',null,'arl-empty');
      if (p.loading && !p.known) empty.append(el('strong','Loading workflow…'));
      else if (p.errors.length) empty.append(el('strong','Workflow records unavailable'));
      else empty.append(el('strong','No workflow tasks recorded'),
        note('Ask Athena to research a topic in the main chat. Recorded work will appear here.'));
      p.viewport.replaceChildren(empty);
    }
    if (p.selected != null && !nodes.some(n => n.id === p.selected)) { clearReader(p); p.selected = null; }
    inspect(p);
    if (focusId) [...p.viewport.querySelectorAll('[data-arl-node]')].find(n => n.dataset.arlNode === focusId)?.focus({preventScroll:true});
    if (restore >= 0) p.inspector.querySelectorAll('button')[restore]?.focus({preventScroll:true});
  }

  async function refresh(p = panel) {
    if (!p || !current(p)) return;
    const args = p.scope, native = connected(p);
    const app = appState(), s = app.workspace || app;
    const hosted = p.tab === 'workflow' && window.AthenaHosted && s.mode === 'runtime' && args.sessionId
      && list(s.projects).some(project => project.id === args.projectId && project.researchWorkflow);
    if (!native && !hosted) { render(p); return; }
    if (p.loading) { render(p); p.again = true; return; }
    p.loading = true;
    try {
      render(p);
      const reads = [];
      if (native) {
        reads.push(['Study',ipc('native_study_status',args).then(v => checkpoint(v,args)),v => {p.view = v;}],
          ['Activity',ipc('native_study_events',{...args,afterSeq:0}).then(events => {
            if (!Array.isArray(events)) throw Error('Invalid research history.');
            return scopedEvents(events,args);
          }),v => {p.events = v;}]);
      }
      if (hosted) {
        // Use the same read-only RPCs as the research board and manuscript panel.
        const read = async (method,params) => {
          const response = await fetch('/api/rpc',{method:'POST',headers:{'Content-Type':'application/json'},
            body:JSON.stringify({method,args:params}),signal:p.abort.signal});
          if (!response.ok) throw Error('Review records unavailable.');
          return (await response.json()).result;
        };
        reads.push(['Reviews',read('getResearch',[args.projectId,args.sessionId])
          .then(result => {
            if (result?.schemaVersion !== 1 || result.projectId !== args.projectId || !inConversation(result,args)
              || !Array.isArray(result.reviews)) throw Error('Invalid review records.');
            return result.reviews;
          }),v => {p.reviews = v;}]);
        if (app.records?.capabilities?.getDocument && p.graph) {
          const papers = new Map();
          for (const node of p.graph.nodes) for (const a of node.artifacts) {
            const version = a.documentVersion ?? a.version;
            if (!named(a.documentId) || version == null) continue;
            if (s.revision != null && list(p.manuscripts).some(d => d.documentId === a.documentId && d.version === version
              && d.assessment?.verdict && d.revision === s.revision)) continue;
            papers.set(JSON.stringify([a.documentId,version]),{...args,documentId:a.documentId,version});
          }
          for (const request of papers.values()) {
            reads.push(['Manuscript',read('getDocument',[request]).then(doc => {
              if (doc?.projectId !== args.projectId || doc.documentId !== request.documentId || doc.version !== request.version) {
                throw Error('Manuscript review edition mismatch.');
              }
              const {projectId,documentId,version,currentVersion,assessment} = doc;
              return {projectId,documentId,version,currentVersion,assessment,revision:s.revision};
            }),doc => {
              p.manuscripts = [...list(p.manuscripts).filter(d => d.documentId !== doc.documentId || d.version !== doc.version),doc];
            }]);
          }
        }
      }
      const outcomes = await Promise.allSettled(reads.map(([,request]) => request));
      if (!current(p)) return;
      p.errors = []; p.known = true;
      outcomes.forEach((result,i) => {
        if (result.status === 'fulfilled') reads[i][2](result.value);
        else p.errors.push(reads[i][0] + ' · ' + errorText(result.reason));
      });
      if (native && p.tab === 'canvas' && p.toolGoal !== (p.view?.study.goal || '')) {
        p.toolGoal = p.view?.study.goal || '';
        try {
          p.tools = list(await ipc('native_study_discover_tools',{...args,...(p.toolGoal ? {goal:p.toolGoal} : {})}))
            .filter(t => named(t?.name) && named(t.availability?.kind)); p.toolError = '';
        } catch (e) { p.toolError = errorText(e); p.tools = []; }
      }
    } finally {
      p.loading = false;
      if (current(p)) {
        render(p);
        if (p.again) { p.again = false; void refresh(p); }
      }
    }
  }
  function close(restore = true) {
    if (!panel) return;
    const p = panel; panel = null;
    clearInterval(p.timer); p.abort.abort(); p.resize?.disconnect();
    for (const off of p.unlisten) off();
    p.hyra?.destroy(); clearReader(p); p.shell.remove();
    if (restore) {
      if (p.tab === 'workflow') window.AthenaSideView?.close();
      else p.opener?.focus();
    }
  }
  function mount(tab, parent, opener) {
    if (panel?.shell.parentNode === parent && current(panel)) return;
    close(false);
    const p = {tab,scope:scope(),opener,view:null,events:[],tools:[],errors:[],unlisten:[],
      selected:null,request:null,readId:0,hyraTab:'board',abort:new AbortController()};
    panel = p;
    p.shell = el('section',null,'arl-panel arl-' + tab);
    const header = el('header',null,'arl-heading');
    p.heading = el('h2',tab === 'workflow' ? 'Agent workflow' : 'Study results'); p.heading.tabIndex = -1;
    header.append(p.heading); p.shell.setAttribute('aria-label',p.heading.textContent);
    p.alert = el('p',null,'arl-alert'); p.alert.setAttribute('role','status');
    p.reader = el('section',null,'arl-reader'); p.reader.hidden = true;
    p.shell.append(header,p.alert);
    if (tab === 'workflow') workflowControls(p);
    else {
      header.append(button('Close results',()=>close())); p.body = el('div');
      p.shell.append(p.reader,p.body);
    }
    parent.prepend(p.shell);
    if (connected(p) && window.__TAURI__.event?.listen) {
      const listen = (name, handler) => Promise.resolve(window.__TAURI__.event.listen(name,({payload}) => {
        if (current(p) && handler(payload)) void refresh(p);
      },{target:{kind:'WebviewWindow',label:'native'}})).then(off => {
        if (p === panel) p.unlisten.push(off); else off();
      }).catch(() => { /* Polling also covers hosts without event delivery. */ });
      listen('athena-native-study',payload => payload && same(payload,p.scope));
      listen('athena-native-event',payload => payload?.projectId === p.scope.projectId
        && payload.event?.session_id === p.scope.sessionId && payload.event.kind === 'research.event');
    }
    p.timer = setInterval(() => { if (!document.hidden && current(p) && !p.loading) void refresh(p); },5000);
    return refresh(p);
  }
  function open(tab = 'workflow', opener = document.activeElement) {
    if (tab !== 'canvas') tab = 'workflow';
    window.AthenaSideView?.open(tab);
    const parent = document.querySelector('#athena-codex #sv-' + tab);
    if (parent) return mount(tab,parent,opener);
  }
  function install() {
    const root = document.querySelector('#athena-codex');
    const canvas = root?.querySelector('#sv-canvas'), workflow = root?.querySelector('#sv-workflow');
    if (canvas && !canvas.querySelector('[data-arl-entry="canvas"]')) {
      const b = button('Study results',e => open('canvas',e.currentTarget),'arl-entry');
      b.dataset.arlEntry = 'canvas'; canvas.prepend(b);
    }
    if (panel && (!panel.shell.isConnected || panel.shell.closest('[hidden],[inert],[aria-hidden="true"]') || !current(panel))) {
      const reopen = panel.tab === 'canvas' && panel.shell.parentNode === canvas && !canvas.closest('[hidden],[inert],[aria-hidden="true"]');
      close(false);
      if (reopen) void mount('canvas',canvas);
    }
    if (workflow && !workflow.closest('[hidden],[inert],[aria-hidden="true"]')) {
      if (panel?.tab === 'workflow') render(panel);
      else void mount('workflow',workflow);
    }
  }
  let observer;
  function boot() {
    install();
    if (observer || !document.body || typeof MutationObserver !== 'function') return;
    const selector = '#athena-codex,#athena-side-view,#sv-workflow,#sv-canvas';
    observer = new MutationObserver(records => {
      if (records.some(m => m.type === 'attributes' ? m.target.matches(selector) :
        [...m.addedNodes,...m.removedNodes].some(n => n.nodeType === 1 && (n.matches(selector) || n.querySelector(selector))))) install();
    });
    observer.observe(document.body,{childList:true,subtree:true,attributes:true,
      attributeFilter:['data-project-id','data-session-id','data-session-bound','data-sv-open','data-open','hidden','inert']});
  }
  window.AthenaAutonomousLoop = Object.freeze({open,close:()=>close(),refresh:()=>refresh(),project,projectStudy});
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded',boot,{once:true});
  else boot();
  window.addEventListener('athena:ready',boot);
})();
