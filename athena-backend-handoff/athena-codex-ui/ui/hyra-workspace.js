/* Session-scoped research cards. Only the research service can report trials and verdicts. */
(() => {
  'use strict';
  const labels = {board:'Research Plan', experiments:'Experiments', verification:'Verification', books:'Research Knowledge'};
  const SUBVIEWS = Object.entries(labels).map(([id, label]) => ({id, label}));
  const rows = value => Array.isArray(value) ? value : [];
  function projectSources(projectId, knowledge) {
    if (!projectId || knowledge?.projectId !== projectId) return [];
    return rows(knowledge.sources).filter(source => source.projectId === projectId && !source.isSample);
  }
  function el(tag, text, cls) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (cls) node.className = cls;
    return node;
  }
  function mount(host, options = {}) {
    if (!host) return null;
    let snapshot = options.getSnapshot?.() || {}, activeTab = 'board', last = '';
    const content = el('section', null, 'ahy-shell'), title = el('h3'), body = el('div', null, 'ahy-body');
    content.append(title, body);
    host.replaceChildren(content);

    function render() {
      const {projectId, sessionId} = snapshot;
      const sameScope = scope => Boolean(projectId && sessionId && scope?.projectId === projectId && scope.sessionId === sessionId);
      const flow = options.getResearchFlow?.();
      const report = sameScope(flow) ? flow.report : null;
      const data = options.getResearchState?.();
      const ledger = sameScope(data) && data.snapshot?.schemaVersion === 1 && data.snapshot.projectId === projectId ? data.snapshot : null;
      const items = [];
      if (activeTab === 'board') {
        for (const mission of rows(ledger?.missions).filter(sameScope)) {
          items.push([mission.objective, ...rows(mission.stages), ...rows(mission.acceptanceCriteria)]);
        }
        if (!items.length && report?.plan) items.push([report.plan.objective, ...rows(report.plan.stages), ...rows(report.plan.acceptanceCriteria)]);
      }
      if (activeTab === 'experiments') {
        for (const trial of [...rows(report?.experimentMission?.trials), ...rows(report?.previousExperiments)]) {
          const output = trial?.outcome;
          const entries = [trial?.decision?.instruction || 'Trial ' + trial?.number];
          if (output?.artifact?.version && Number.isFinite(output.value)) entries.push('Measured value · ' + output.value, 'Result revision · ' + output.artifact.version);
          if (output?.error) entries.push(output.error);
          if (trial?.verification?.verdict) entries.push('Verification · ' + trial.verification.verdict.replaceAll('_',' '));
          items.push(entries);
        }
      }
      if (activeTab === 'verification') {
        for (const review of rows(ledger?.reviews).filter(r => sameScope(r?.requestedBy))) {
          items.push([review.question, review.state, review.verdict?.replaceAll('_',' '), ...rows(review.findings)]);
        }
        if (!items.length) for (const check of rows(report?.verifications)) items.push(['Experiment verification', check.verdict?.replaceAll('_',' ') || check.status, ...rows(check.findings)]);
      }
      if (activeTab === 'books') {
        for (const entry of rows(ledger?.books).filter(r => r?.createdBy?.projectId === projectId)) {
          items.push([entry.title, entry.level, entry.state, entry.method, entry.rationale]);
        }
      }
      const sources = activeTab === 'books' ? projectSources(projectId, options.getKnowledgeState?.()) : [];
      const sourceRows = sources.map(source => [source.id, source.title, source.format, source.sourceVersion, source.persistence]);
      const sig = JSON.stringify([activeTab, projectId, sessionId, items, sourceRows]);
      if (sig === last) return;
      last = sig;
      title.textContent = labels[activeTab];
      const nodes = items.map(([heading, ...lines]) => {
        const card = el('article', null, 'ahy-card');
        if (heading) card.append(el('h4', heading));
        for (const text of lines.filter(s => typeof s === 'string' && s.trim())) card.append(el('p', text));
        return card;
      });
      if (activeTab === 'books' && nodes.length) nodes.unshift(el('h4', 'Research entries'));
      if (sourceRows.length) {
        nodes.push(el('h4', 'Project sources'));
        for (const [id, name, format, version, persistence] of sourceRows) {
          const card = el('article', null, 'ahy-card');
          const location = {host:'Stored in project', device:'On this device', session:'This session'}[persistence];
          card.append(el('h4', name), el('p', [format, 'v' + version, location].filter(Boolean).join(' · ')));
          if (options.openSource) {
            const button = el('button', 'Read source', 'ahy-btn');
            button.type = 'button';
            button.setAttribute('aria-label', 'Read source ' + name);
            button.onclick = () => options.openSource(id, projectId);
            card.append(button);
          }
          nodes.push(card);
        }
      }
      const empty = {board:'No research plan recorded in this conversation.', experiments:'No recorded trials in this conversation.',
        verification:'No verification receipts in this conversation.', books:'No research knowledge recorded in this project.'};
      body.replaceChildren(...(nodes.length ? nodes : [el('p', empty[activeTab], 'ahy-empty')]));
    }
    render();
    return Object.freeze({
      setTab(tab) { if (Object.hasOwn(labels, tab)) { activeTab = tab; render(); } },
      update(value) { snapshot = value || {}; if (!host.hidden) render(); },
      getState: () => ({activeTab}),
      destroy() { host.replaceChildren(); }
    });
  }
  window.AthenaHyraWorkspace = Object.freeze({mount, SUBVIEWS, projectSources});
})();
