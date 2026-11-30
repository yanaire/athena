/* U4: Hyra 2.0 Research Workspace UI
 * Visualizes Overall -> Mission -> Worker hierarchy, Experiment Comparison,
 * Independent Verification (strictly separated from Author Self-Check),
 * Research Books (Observation / Verified Knowledge / Convention / Methods / Evidence),
 * and capability-gated Research Controls. Never fabricates backend state or mock runs.
 */
(() => {
  'use strict';

  const esc = value => String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  }[ch]));
  const icon = name => '<i data-lucide="' + name + '" aria-hidden="true"></i>';

  const SUBVIEWS = Object.freeze([
    { id: 'board', label: 'Research Board' },
    { id: 'experiments', label: 'Experiments' },
    { id: 'verification', label: 'Verification' },
    { id: 'books', label: 'Research Books' }
  ]);

  const BOOK_CATEGORIES = Object.freeze([
    { id: 'all', label: 'All' },
    { id: 'observation', label: 'Observation' },
    { id: 'verified', label: 'Verified Knowledge' },
    { id: 'convention', label: 'Convention' },
    { id: 'methods', label: 'Research Methods' },
    { id: 'evidence', label: 'Evidence' }
  ]);

  function mount(host, options = {}) {
    if (!host) return null;
    const controller = new AbortController();
    const { signal } = controller;
    let activeTab = 'board';
    let bookFilter = 'all';
    let bookSearch = '';
    let snapshot = options.getSnapshot?.() || {};
    let destroyed = false;

    function getCaps() {
      return window.AthenaEngineAdapter?.resolveCapabilities
        ? window.AthenaEngineAdapter.resolveCapabilities(snapshot)
        : { engineKind: snapshot?.mode === 'runtime' ? 'legacy-pi' : 'disconnected', engineLabel: 'Athena Host', connected: snapshot?.mode === 'runtime', steering: false };
    }

    function renderBoard(caps) {
      const tasks = Array.isArray(snapshot?.tasks) ? snapshot.tasks : [];
      const artifacts = Array.isArray(snapshot?.artifacts) ? snapshot.artifacts : [];
      const overall = tasks.filter(t => !t.parentTaskId);
      const workers = tasks.filter(t => Boolean(t.parentTaskId));
      const running = workers.filter(t => ['running', 'queued'].includes(t.status));
      const completed = workers.filter(t => t.status === 'succeeded');
      const failed = workers.filter(t => ['failed', 'timed_out'].includes(t.status));
      const project = Array.isArray(snapshot?.projects) ? snapshot.projects.find(p => p.id === snapshot.projectId) : null;

      return '<div class="ahy-section">'
        + '<div class="ahy-control-bar" aria-label="Research controls">'
        + '<button type="button" class="ahy-btn ahy-btn-primary cursor-interaction" data-ahy-action="open-flow">' + icon('workflow') + '<span>Inspect DAG</span></button>'
        + '<button type="button" class="ahy-btn cursor-interaction" data-ahy-action="open-paper">' + icon('file-pen-line') + '<span>PaperOrchestra</span></button>'
        + '<button type="button" class="ahy-btn" disabled title="Requires M4 Hyra Mission Scheduler & Steering API">' + icon('pause') + '<span>Pause Mission (M4)</span></button>'
        + '<button type="button" class="ahy-btn" disabled title="Requires M4 Hard Budget Reservation">' + icon('gauge') + '<span>Token Budget (M4)</span></button>'
        + '</div>'
        + '<div class="ahy-kpi-grid">'
        + '<div class="ahy-kpi"><span>Overall / Missions</span><strong>' + overall.length + '</strong></div>'
        + '<div class="ahy-kpi"><span>Active Workers</span><strong>' + running.length + '</strong></div>'
        + '<div class="ahy-kpi"><span>Completed</span><strong>' + completed.length + '</strong></div>'
        + '<div class="ahy-kpi"><span>Failed / Attention</span><strong>' + failed.length + '</strong></div>'
        + '</div>'
        + '<article class="ahy-card">'
        + '<h4>Research objective &amp; strategy</h4>'
        + '<p>' + esc(project?.name ? 'Active project: ' + project.name + (project.researchWorkflow ? ' (Autonomous Research workflow enabled)' : ' (Standard research project)') : 'Connected session workspace · Send a research objective in chat to initialize an Overall -> Mission -> Worker run.') + '</p>'
        + '<p class="ahy-note">Engine: <strong>' + esc(caps.engineLabel) + '</strong> · Steering &amp; iteration caps activate when the host advertises M4 Hyra capabilities.</p>'
        + '</article>'
        + '<article class="ahy-card">'
        + '<h4>Overall → Mission → Worker hierarchy</h4>'
        + (tasks.length
          ? '<ul class="ahy-tree">' + tasks.slice(0, 10).map(t => {
            const tier = !t.parentTaskId ? 'Overall' : /verif|review/i.test(String(t.title || t.role || '')) ? 'Independent Reviewer' : /mission/i.test(String(t.title || t.role || '')) ? 'Mission' : 'Worker';
            const title = window.AthenaActivityLabels?.task?.(t, tasks, t.title || 'Task') || t.title || 'Task';
            return '<li><span class="ahy-tier" data-tier="' + tier.toLowerCase().split(' ')[0] + '">' + esc(tier) + '</span><strong>' + esc(title) + '</strong><span class="ahy-status" data-status="' + esc(t.status || 'unknown') + '">' + esc(t.status || 'recorded') + '</span></li>';
          }).join('') + '</ul>'
          : '<p class="ahy-empty">No live Missions or Worker tasks recorded in this session yet.</p>')
        + (artifacts.length ? '<p class="ahy-meta">' + artifacts.length + ' published session artifact(s) linked to this run.</p>' : '')
        + '</article>'
        + '</div>';
    }

    function renderExperiments() {
      const artifacts = Array.isArray(snapshot?.artifacts) ? snapshot.artifacts : [];
      const tasks = Array.isArray(snapshot?.tasks) ? snapshot.tasks : [];
      const expTasks = tasks.filter(t => t.parentTaskId);
      return '<div class="ahy-section">'
        + '<article class="ahy-card">'
        + '<h4>Experiment comparison workspace</h4>'
        + '<p class="ahy-note">Compares recorded experimental conditions, inputs, outputs, and reproducibility status from actual host runs. Never fabricates unexecuted trials.</p>'
        + (expTasks.length
          ? '<div class="ahy-table-wrap"><table class="ahy-table"><thead><tr><th>Experiment / Worker</th><th>Status</th><th>Linked Outputs</th><th>Reproducibility</th></tr></thead><tbody>'
            + expTasks.map(t => {
              const title = window.AthenaActivityLabels?.task?.(t, tasks, t.title || 'Experiment') || 'Experiment';
              const linked = artifacts.filter(a => a.taskId === t.id);
              const repro = t.status === 'succeeded' ? 'Awaiting independent check' : t.status === 'failed' ? 'Failed run' : 'In progress';
              return '<tr><td>' + esc(title) + '</td><td><span class="ahy-status" data-status="' + esc(t.status || 'unknown') + '">' + esc(t.status || 'recorded') + '</span></td><td>'
                + (linked.length ? linked.map(a => '<button type="button" class="ahy-link" data-ahy-artifact="' + esc(a.id) + '">' + esc(a.file?.name || a.title || 'Artifact') + '</button>').join(', ') : '<span class="ahy-muted">Tool receipt / none</span>')
                + '</td><td>' + esc(repro) + '</td></tr>';
            }).join('') + '</tbody></table></div>'
          : '<p class="ahy-empty">No experiment runs recorded in this session. Upload a dataset (CSV/circuit) and run an analysis in chat to compare trials here.</p>')
        + '</article>'
        + '</div>';
    }

    function renderVerification() {
      const tasks = Array.isArray(snapshot?.tasks) ? snapshot.tasks : [];
      const verifiers = tasks.filter(t => /verif|review|audit/i.test(String((t.role || '') + ' ' + (t.workerRole || '') + ' ' + (t.title || ''))));
      return '<div class="ahy-section">'
        + '<article class="ahy-card ahy-verify-policy">'
        + '<h4>Independent Verification boundary</h4>'
        + '<p>Athena separates <strong>Author Self-Check</strong> (an experimenter checking their own run) from <strong>Independent Verifier Reproduction</strong> (a separate verifier agent reproducing conditions independently). Verified facts require an explicit independent review receipt.</p>'
        + '</article>'
        + '<article class="ahy-card">'
        + '<h4>Recorded verification runs</h4>'
        + (verifiers.length
          ? '<ul class="ahy-tree">' + verifiers.map(v => {
            const title = window.AthenaActivityLabels?.task?.(v, tasks, v.title || 'Independent Verification') || 'Independent Verification';
            return '<li><span class="ahy-tier" data-tier="independent">Independent Verifier</span><strong>' + esc(title) + '</strong><span class="ahy-status" data-status="' + esc(v.status || 'unknown') + '">' + esc(v.status || 'recorded') + '</span></li>';
          }).join('') + '</ul>'
          : '<p class="ahy-empty">No independent verification runs recorded in this session yet. Enable Research Workflow on a project or trigger Research Verifier to audit an experiment.</p>')
        + '<div class="ahy-verify-actions">'
        + '<button type="button" class="ahy-btn cursor-interaction" data-ahy-action="open-results">' + icon('file-check-2') + '<span>Open Results &amp; Review Receipts</span></button>'
        + '</div>'
        + '</article>'
        + '</div>';
    }

    function renderBooks() {
      const knowledgeState = options.getKnowledgeState?.() || {};
      const sources = Array.isArray(knowledgeState.sources) ? knowledgeState.sources : [];
      const q = bookSearch.trim().toLocaleLowerCase();
      const filtered = sources.filter(item => {
        const cat = item.bookCategory || (item.kind === 'documents' ? 'evidence' : item.kind === 'datasets' ? 'observation' : 'methods');
        if (bookFilter !== 'all' && cat !== bookFilter) return false;
        if (!q) return true;
        return [item.title, item.description, item.text, item.format, cat].join(' ').toLocaleLowerCase().includes(q);
      });

      return '<div class="ahy-section">'
        + '<div class="ahy-books-toolbar">'
        + '<input type="search" class="ahy-search" data-ahy-book-search value="' + esc(bookSearch) + '" placeholder="Search Research Books (observations, verified knowledge, methods)…" aria-label="Search Research Books">'
        + '<button type="button" class="ahy-btn cursor-interaction" data-ahy-action="open-knowledge">' + icon('library') + '<span>Manage in Knowledge</span></button>'
        + '</div>'
        + '<div class="ahy-filter-row" role="group" aria-label="Research Book category">'
        + BOOK_CATEGORIES.map(c => '<button type="button" class="ahy-pill cursor-interaction' + (bookFilter === c.id ? ' is-active' : '') + '" data-ahy-book-cat="' + c.id + '" aria-pressed="' + (bookFilter === c.id) + '">' + esc(c.label) + '</button>').join('')
        + '</div>'
        + '<p class="ahy-note">Promoting an <strong>Observation</strong> to <strong>Verified Knowledge</strong> or <strong>Convention</strong> requires explicit human review &amp; approval (project-scoped isolation enforced).</p>'
        + (filtered.length
          ? '<div class="ahy-book-list">' + filtered.map(item => {
            const cat = item.bookCategory || (item.kind === 'documents' ? 'Evidence' : item.kind === 'datasets' ? 'Observation' : 'Research Methods');
            const summary = item.description || (typeof item.text === 'string' && item.text.trim() ? item.text.trim().slice(0, 140) : 'Project-scoped record');
            return '<article class="ahy-book-item"><div><strong>' + esc(item.title || 'Untitled entry') + '</strong><span class="ahy-tier" data-tier="book">' + esc(cat) + '</span></div><p>' + esc(summary) + '</p></article>';
          }).join('') + '</div>'
          : '<p class="ahy-empty">No matching Research Book entries in the active project.</p>')
        + '</div>';
    }

    function render() {
      if (destroyed) return;
      const caps = getCaps();
      host.innerHTML = '<div class="ahy-shell">'
        + '<header class="ahy-header"><div><h2>Hyra 2.0 Research Workspace</h2><p>Overall · Mission · Worker · Independent Verification · Research Books</p></div></header>'
        + '<nav class="ahy-subtabs" role="tablist" aria-label="Hyra 2.0 sections">'
        + SUBVIEWS.map(tab => '<button type="button" role="tab" class="ahy-subtab cursor-interaction' + (activeTab === tab.id ? ' is-active' : '') + '" data-ahy-tab="' + tab.id + '" aria-selected="' + (activeTab === tab.id) + '">' + esc(tab.label) + '</button>').join('')
        + '</nav>'
        + '<div class="ahy-body">'
        + (activeTab === 'board' ? renderBoard(caps) : activeTab === 'experiments' ? renderExperiments() : activeTab === 'verification' ? renderVerification() : renderBooks())
        + '</div></div>';
      options.icons?.();
    }

    host.addEventListener('click', event => {
      if (destroyed) return;
      const tabBtn = event.target.closest('[data-ahy-tab]');
      if (tabBtn) { activeTab = tabBtn.dataset.ahyTab; render(); return; }
      const catBtn = event.target.closest('[data-ahy-book-cat]');
      if (catBtn) { bookFilter = catBtn.dataset.ahyBookCat; render(); return; }
      const artBtn = event.target.closest('[data-ahy-artifact]');
      if (artBtn) { options.openArtifact?.(artBtn.dataset.ahyArtifact); return; }
      const actBtn = event.target.closest('[data-ahy-action]');
      if (actBtn) {
        const act = actBtn.dataset.ahyAction;
        if (act === 'open-flow') options.openFlow?.();
        else if (act === 'open-paper') options.openPaper?.();
        else if (act === 'open-results') options.openResults?.();
        else if (act === 'open-knowledge') options.openKnowledge?.();
      }
    }, { signal });

    host.addEventListener('input', event => {
      if (destroyed) return;
      if (event.target.matches('[data-ahy-book-search]')) {
        bookSearch = event.target.value;
        render();
        const input = host.querySelector('[data-ahy-book-search]');
        if (input) { input.focus(); input.setSelectionRange(bookSearch.length, bookSearch.length); }
      }
    }, { signal });

    render();

    return Object.freeze({
      setTab(tab) { if (SUBVIEWS.some(t => t.id === tab)) activeTab = tab; render(); },
      update(nextSnapshot) { snapshot = nextSnapshot || {}; if (!host.hidden) render(); },
      getState: () => ({ activeTab, bookFilter }),
      destroy() { destroyed = true; controller.abort(); host.replaceChildren(); }
    });
  }

  window.AthenaHyraWorkspace = Object.freeze({ mount, SUBVIEWS, BOOK_CATEGORIES });
})();
