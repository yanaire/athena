(() => {
  'use strict';

  const SCHEDULES_KEY = 'athena.ui.schedules.v1';
  const esc = value => String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  }[ch]));
  const icon = name => '<i data-lucide="' + name + '" aria-hidden="true"></i>';

  function loadSchedules() {
    try {
      const parsed = JSON.parse(window.localStorage.getItem(SCHEDULES_KEY) || '[]');
      return Array.isArray(parsed) ? parsed.slice(0, 20) : [];
    } catch (_) { return []; }
  }

  function saveSchedules(items) {
    try { window.localStorage.setItem(SCHEDULES_KEY, JSON.stringify(items)); } catch (_) { /* ignore */ }
  }

  function mount(root, options = {}) {
    if (!root) return null;
    const controller = new AbortController();
    const { signal } = controller;

    let schedules = loadSchedules();
    const projectForms = new Map();
    let formProject, pendingBot = '';
    let snapshot = options.getSnapshot?.() || {};
    let destroyed = false;

    const slots = {};

    function ensureSlot(panelSelector, slotId, position = 'append') {
      const panel = root.querySelector(panelSelector);
      if (!panel) return null;
      let el = panel.querySelector('#' + slotId);
      if (!el) {
        el = document.createElement('section');
        el.id = slotId;
        el.className = 'awh-section';
        if (position === 'prepend') panel.prepend(el);
        else panel.appendChild(el);
      }
      return el;
    }

    function renderMemoryScopes() {
      const host = slots.memory;
      if (!host) return;
      const knowledgeState = options.getKnowledgeState?.() || {};
      const knowledgeCount = Array.isArray(knowledgeState.sources) ? knowledgeState.sources.length : 0;
      const matchingProject = knowledgeState.projectId && knowledgeState.projectId === snapshot?.projectId;
      const title = document.createElement('h3');
      title.textContent = 'Project records';
      const summary = document.createElement('p');
      const projectSessions = snapshot?.sessions?.filter(s => s.projectId === snapshot.projectId).length || 0;
      summary.textContent = (matchingProject && knowledgeState.recordsConnected ? knowledgeCount + ' sources · ' : '') + projectSessions + ' conversations';
      host.replaceChildren(title, summary);
    }

    function renderSchedulerList(host) {
      const listHost = host.querySelector('[data-awh-sched-list]');
      if (!listHost) return;
      const tz = (() => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || 'Local'; } catch (_) { return 'Local'; } })();
      const visible = schedules.filter(item => item.projectId === snapshot.projectId && item.projectId);
      listHost.innerHTML = visible.length
        ? '<div class="awh-list">' + visible.map(item => '<div class="awh-row">'
          + '<div><strong>' + esc(item.title) + '</strong><small>' + esc(item.botName + ' · ' + item.cadence + ' · ' + (item.timezone || tz)) + ' · ' + (item.paused ? 'Paused' : 'Draft') + '</small></div>'
          + '<div class="awh-row-actions">'
          + '<button type="button" class="awh-mini-btn cursor-interaction" data-awh-sched-toggle="' + esc(item.id) + '">' + (item.paused ? 'Resume' : 'Pause') + '</button>'
          + '<button type="button" class="awh-mini-btn awh-danger cursor-interaction" data-awh-sched-del="' + esc(item.id) + '">Remove</button>'
          + '</div></div>').join('') + '</div>'
        : '<p class="awh-empty">No schedule drafts saved.</p>';
    }

    function renderScheduler() {
      const host = slots.scheduler;
      if (!host) return;
      const bots = typeof options.getBots === 'function' ? options.getBots() : [];

      // Mount scheduler shell ONCE so incoming workspace snapshots never wipe user draft inputs or focus.
      if (!host.querySelector('[data-awh-sched-form]')) {
        host.innerHTML = '<div class="awh-head"><h3>Schedule drafts</h3><span class="awh-badge" data-awh-sched-badge></span></div>'
          + '<p class="awh-note" data-awh-sched-note></p>'
          + '<form class="awh-sched-form" data-awh-sched-form>'
          + '<input type="text" name="title" class="awh-input" placeholder="e.g. Weekly arXiv literature scan" maxlength="64" required aria-label="Schedule title">'
          + '<select name="botId" class="awh-select" aria-label="Assigned research bot"></select>'
          + '<select name="cadence" class="awh-select" aria-label="Repeat cadence"><option value="Daily">Daily</option><option value="Weekly" selected>Weekly</option><option value="On new data">On new data</option></select>'
          + '<button type="submit" class="awh-btn cursor-interaction">' + icon('plus') + '<span>Save draft</span></button>'
          + '</form>'
          + '<div data-awh-sched-list></div>';
      }

      const badge = host.querySelector('[data-awh-sched-badge]');
      badge.textContent = 'Local drafts';
      host.querySelector('[data-awh-sched-note]').textContent = 'These drafts are stored on this device. Open the selected plan to approve a recurring measurement.';
      const form = host.querySelector('[data-awh-sched-form]');
      const title = form.querySelector('[name="title"]');
      const cadence = form.querySelector('[name="cadence"]');
      const bot = form.querySelector('[name="botId"]');
      const project = snapshot.projectId || null;
      const switched = formProject !== project;
      if (switched) {
        if (formProject) projectForms.set(formProject, {title:title.value, cadence:cadence.value, botId:pendingBot || bot.value});
        formProject = project;
        const draft = projectForms.get(project);
        title.value = draft?.title || '';
        cadence.value = draft?.cadence || 'Weekly';
        pendingBot = draft?.botId || '';
      }
      const roster = JSON.stringify(bots.map(item => [item.id,item.name]));
      if (switched || bot.dataset.botSig !== roster) {
        const intended = switched ? pendingBot : pendingBot || bot.value;
        bot.innerHTML = bots.map(item => '<option value="' + esc(item.id) + '">' + esc(item.name) + '</option>').join('');
        if (intended && !bots.some(item => item.id === intended)) {
          // Keep the user's assignment while the selected project's roster loads.
          pendingBot = intended;
          const choose = document.createElement('option');
          choose.value = ''; choose.textContent = 'Choose a bot'; bot.prepend(choose); bot.value = '';
        } else {
          pendingBot = '';
          bot.value = intended || bots[0]?.id || '';
        }
        bot.dataset.botSig = roster;
      }
      form.querySelector('[type="submit"]').disabled = !project || !bot.value;
      renderSchedulerList(host);
    }

    function renderAll() {
      if (destroyed) return;
      slots.memory = ensureSlot('#ast-files-contract-slot', 'awh-memory-slot', 'append');
      slots.scheduler = ensureSlot('#ast-panel-execution', 'awh-scheduler-slot', 'append');
      renderMemoryScopes();
      renderScheduler();
      options.icons?.();
    }

    root.addEventListener('click', event => {
      if (destroyed) return;
      if (event.target.closest('[data-action="settings"], [data-action="marketplace"], [data-action="programs"], [data-ast-section]')) {
        renderAll();
      }
      const toggleId = event.target.closest('[data-awh-sched-toggle]')?.dataset.awhSchedToggle;
      if (toggleId) {
        schedules = schedules.map(s => s.id === toggleId ? { ...s, paused: !s.paused } : s);
        saveSchedules(schedules);
        renderScheduler();
        return;
      }
      const delId = event.target.closest('[data-awh-sched-del]')?.dataset.awhSchedDel;
      if (delId) {
        schedules = schedules.filter(s => s.id !== delId);
        saveSchedules(schedules);
        renderScheduler();
        options.toast?.('Schedule preset removed.');
      }
    }, { signal });

    root.addEventListener('change', event => {
      if (event.target.matches('[data-awh-sched-form] [name="botId"]')) {
        pendingBot = '';
        renderScheduler();
      }
    }, { signal });

    root.addEventListener('submit', event => {
      if (destroyed) return;
      if (!event.target.matches('[data-awh-sched-form]')) return;
      event.preventDefault();
      const form = event.target;
      if (!formProject || formProject !== snapshot.projectId) return;
      const titleInput = form.querySelector('[name="title"]');
      const title = titleInput?.value?.trim();
      if (!title) return;
      const botSelect = form.querySelector('[name="botId"]');
      const botId = botSelect?.value;
      if (!botId || !snapshot.projectId || !options.getBots?.().some(b => b.id === botId)) return;
      const botName = botSelect?.options?.[botSelect.selectedIndex]?.textContent || botId;
      const cadence = form.querySelector('[name="cadence"]')?.value || 'Weekly';
      const tz = (() => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || 'Local'; } catch (_) { return 'Local'; } })();
      schedules = [{ id: 'sched-' + Date.now().toString(36), projectId:snapshot.projectId, title, botId, botName, cadence, timezone: tz, paused: false }, ...schedules].slice(0, 20);
      saveSchedules(schedules);
      if (titleInput) titleInput.value = '';
      renderScheduler();
      options.toast?.('Research schedule preset saved.');
    }, { signal });

    renderAll();

    return Object.freeze({
      update(nextSnapshot) { snapshot = nextSnapshot || {}; if (root.dataset.settingsOpen === 'true') renderAll(); },
      refresh: renderAll,
      getState: () => ({ schedules: schedules.map(s => ({ ...s })) }),
      destroy() {
        destroyed = true;
        controller.abort();
        for (const el of Object.values(slots)) el?.remove();
      }
    });
  }

  window.AthenaWorkspaceHub = Object.freeze({ mount });
})();
