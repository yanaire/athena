/* Phase 2: Collaborative Research Team sidebar, Direct Bot Focus,
 * Header Execution Mode switcher, and 4-tab Research Inspector (Team / Flow / Results / Tools).
 * All execution states come strictly from real workspaceStore snapshots; unimplemented
 * backend contracts are disclosed transparently without mock execution or fake messages.
 */
(() => {
  'use strict';

  const BOTS_STORAGE_KEY = 'athena.ui.team-bots.v1';
  const MODE_STORAGE_KEY = 'athena.ui.delegation-scope.v1';
  const MODES = Object.freeze([
    { id: 'single', label: 'This bot only' },
    { id: 'team', label: 'Allow team delegation' }
  ]);

  const BUILTIN_BOTS = Object.freeze([
    { id: 'chief', name: 'Chief', role: 'researcher', workerRoles: ['coordinator'], seed: 'bot-chief-coordinator', caption: 'Research coordinator', builtIn: true },
    { id: 'paper-explorer', name: 'Paper Explorer', role: 'researcher', workerRoles: ['literature'], seed: 'bot-paper-explorer', caption: 'Literature & Crossref', builtIn: true },
    { id: 'data-analyst', name: 'Data Analyst', role: 'analyst', workerRoles: ['experiment', 'worker'], seed: 'bot-data-analyst', caption: 'Datasets & statistics', builtIn: true },
    { id: 'engineering-bot', name: 'Engineering Bot', role: 'writer', workerRoles: ['mission', 'writer', 'editor'], seed: 'bot-engineering', caption: 'Modeling & manuscripts', builtIn: true },
    { id: 'research-verifier', name: 'Research Verifier', role: 'reviewer', workerRoles: ['verification', 'reviewer'], seed: 'bot-verifier', caption: 'Evidence verification', builtIn: true }
  ]);

  const esc = value => String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  }[ch]));
  const icon = name => '<i data-lucide="' + name + '" aria-hidden="true"></i>';

  function loadCustomBots() {
    try {
      const raw = window.localStorage.getItem(BOTS_STORAGE_KEY);
      const parsed = raw ? JSON.parse(raw) : [];
      if (!Array.isArray(parsed)) return [];
      return parsed
        .filter(item => item && typeof item.id === 'string' && typeof item.name === 'string' && item.name.trim())
        .slice(0, 12)
        .map(item => ({
          id: item.id,
          name: item.name.trim().slice(0, 48),
          role: ['researcher', 'analyst', 'reviewer', 'writer', 'mission', 'experiment', 'editor', 'custom'].includes(item.role) ? item.role : 'analyst',
          workerRoles: Array.isArray(item.workerRoles) ? item.workerRoles : ['worker'],
          seed: String(item.seed || item.id),
          caption: String(item.caption || 'Local role preset').slice(0, 64),
          instructions: String(item.instructions || '').slice(0, 1200),
          modelProfile: String(item.modelProfile || '').slice(0, 80),
          reasoningLevel: ['off', 'minimal', 'low', 'medium', 'high', 'max'].includes(item.reasoningLevel) ? item.reasoningLevel : 'medium',
          tools: Array.isArray(item.tools) ? item.tools.slice(0, 8) : ['mcp', 'skills'],
          memoryPolicy: ['session', 'project', 'persistent'].includes(item.memoryPolicy) ? item.memoryPolicy : 'project',
          permissionPolicy: ['read-only', 'ask-before-write', 'approved-workspace'].includes(item.permissionPolicy) ? item.permissionPolicy : 'ask-before-write',
          avatarShape: ['circle', 'triangle', 'squircle', 'diamond'].includes(item.avatarShape) ? item.avatarShape : null,
          avatarColor: /^#[0-9a-f]{6}$/i.test(String(item.avatarColor || '')) ? item.avatarColor : null,
          source: 'local-preset',
          builtIn: false
        }));
    } catch (_) {
      return [];
    }
  }

  function saveCustomBots(list) {
    try { window.localStorage.setItem(BOTS_STORAGE_KEY, JSON.stringify(list)); } catch (_) { /* ignore */ }
  }

  function loadMode() {
    try {
      const saved = window.localStorage.getItem(MODE_STORAGE_KEY);
      if (MODES.some(m => m.id === saved)) return saved;
    } catch (_) { /* ignore */ }
    return 'team';
  }

  const BOT_SHAPES = Object.freeze({
    chief: { shape: 'circle', color: '#469e8a' },
    'paper-explorer': { shape: 'circle', color: '#d99335' },
    'data-analyst': { shape: 'triangle', color: '#7e6bc4' },
    'engineering-bot': { shape: 'squircle', color: '#4d82c4' },
    'research-verifier': { shape: 'circle', color: '#c96442' }
  });
  const ROLE_SHAPES = Object.freeze({
    researcher: { shape: 'circle', color: '#469e8a' },
    analyst: { shape: 'triangle', color: '#7e6bc4' },
    writer: { shape: 'squircle', color: '#4d82c4' },
    reviewer: { shape: 'diamond', color: '#c96442' },
    mission: { shape: 'diamond', color: '#3b8278' },
    experiment: { shape: 'triangle', color: '#9c7232' },
    editor: { shape: 'squircle', color: '#5c7c9e' },
    custom: { shape: 'circle', color: '#6b7064' }
  });

  function botMarkHTML(bot, status = 'waiting', size = 24) {
    const base = BOT_SHAPES[bot?.id] || ROLE_SHAPES[bot?.role] || { shape: 'circle', color: '#6b7064' };
    const spec = {
      shape: bot?.avatarShape || base.shape,
      color: bot?.avatarColor || base.color
    };
    const s = Math.max(16, Math.min(40, Math.round(size)));
    const shapeSvg = spec.shape === 'triangle'
      ? '<path d="M12 2.5 L21.5 19.5 Q22 20.5 21 20.5 L3 20.5 Q2 20.5 2.5 19.5 Z" fill="' + spec.color + '"/>'
      : spec.shape === 'squircle'
        ? '<rect x="3" y="3" width="18" height="18" rx="5.5" fill="' + spec.color + '"/>'
        : spec.shape === 'diamond'
          ? '<path d="M12 2.5 L21.5 12 L12 21.5 L2.5 12 Z" fill="' + spec.color + '"/>'
          : '<circle cx="12" cy="12" r="9.5" fill="' + spec.color + '"/>';
    const barsY = spec.shape === 'triangle' ? 12.2 : 9.4;
    return '<span class="art-bot-mark" data-bot-status="' + esc(status) + '" style="width:' + s + 'px;height:' + s + 'px" aria-hidden="true">'
      + '<svg viewBox="0 0 24 24" width="' + s + '" height="' + s + '" focusable="false" aria-hidden="true">'
      + shapeSvg
      + '<rect x="9.3" y="' + barsY + '" width="1.8" height="5.2" rx="0.9" fill="#ffffff" opacity="0.92"/>'
      + '<rect x="12.9" y="' + barsY + '" width="1.8" height="5.2" rx="0.9" fill="#ffffff" opacity="0.92"/>'
      + '</svg></span>';
  }
  const avatarHTML = botMarkHTML;

  function matchBotForTask(task, bots) {
    if (!task) return null;
    if (task.botId) return bots.find(bot => bot.id === task.botId) || null;
    // Legacy workers have attempt identities. A role or title cannot establish a persistent bot.
    return task.parentTaskId ? null : bots.find(bot => bot.id === 'chief') || null;
  }

  function getCapabilities(snapshot) {
    if (typeof window.AthenaEngineAdapter?.resolveCapabilities === 'function') {
      return window.AthenaEngineAdapter.resolveCapabilities(snapshot);
    }
    const runtime = snapshot?.mode === 'runtime';
    return {
      engineKind: runtime ? 'legacy-pi' : 'disconnected',
      engineLabel: runtime ? 'Athena Host' : 'Disconnected preview',
      connected: runtime,
      singleAgent: runtime,
      multiBotDelegation: runtime,
      botRegistry: false,
      mentionRouting: false,
      steering: false,
      approvals: Boolean(snapshot?.capabilities?.decideApproval),
      numericTool: runtime,
      mcp: runtime,
      plugins: runtime,
      skills: runtime,
      browserLinks: runtime,
      files: false,
      device: false,
      computerUse: false,
      codeMode: false
    };
  }

  function computeBotState(bot, snapshot, caps) {
    const tasks = Array.isArray(snapshot?.tasks) ? snapshot.tasks : [];
    const ownTasks = tasks.filter(task => task.botId === bot.id && (!task.operation || task.botRevision === bot.revision));
    const actorRun = caps.engineKind === 'native-m1' ? ownTasks.findLast(task => task.status === 'running') || ownTasks.at(-1) : snapshot?.run;
    const runStatus = actorRun?.status || 'idle';
    if (bot.id === 'chief') {
      if (runStatus === 'running') {
        const workingWithOthers = caps.engineKind === 'native-m1'
          ? tasks.some(task => task.runId === actorRun.runId && task.delegated && task.status === 'running') ||
            snapshot.tools?.some(tool => tool.runId === actorRun.runId && tool.name === 'delegate_team' && tool.members?.length)
          : tasks.some(task => task.parentTaskId && ['queued','running'].includes(task.status));
        return {status:'working', label:workingWithOthers ? 'Coordinating' : 'Running'};
      }
      if (runStatus === 'blocked') return { status: 'waiting', label: 'Waiting' };
      if (runStatus === 'failed') return { status: 'stopped', label: 'Needs attention' };
      if (runStatus === 'cancelled') return { status: 'stopped', label: 'Cancelled' };
      if (runStatus === 'interrupted') return { status: 'stopped', label: 'Interrupted' };
      if (runStatus === 'succeeded' && tasks.length) return { status: 'done', label: caps.engineKind === 'legacy-pi' && caps.multiBotDelegation ? 'Coordinated' : 'Completed' };
      return { status: 'waiting', label: bot.caption };
    }
    if (bot.nativeProfile) {
      const delegated = snapshot?.teamResults?.findLast(member => member.botId === bot.id);
      if (delegated?.state === 'run.completed') return { status: 'done', label: 'Completed' };
      if (delegated) return { status: delegated.state === 'delegated' ? 'waiting' : 'stopped', label: memberStatus(delegated.state) };
      if (actorRun?.operation && runStatus === 'unreported') return {status:'stopped',label:'No terminal receipt'};
      if (actorRun?.operation && runStatus === 'succeeded') return {status:'done',label:'Completed'};
      if (runStatus === 'running') return { status: 'working', label: 'Running' };
      if (runStatus === 'failed' || runStatus === 'cancelled' || runStatus === 'interrupted') return { status: 'stopped', label: runStatus === 'failed' ? 'Needs attention' : runStatus === 'cancelled' ? 'Cancelled' : 'Interrupted' };
      if (!bot.enabled) return { status: 'waiting', label: 'Disabled' };
      if (!bot.model) return { status: 'waiting', label: snapshot?.activeModel ? 'Uses project model' : 'Choose a model' };
      if (runStatus === 'succeeded') return { status: 'done', label: 'Completed' };
      return { status: 'waiting', label: bot.model };
    }
    // A runtime without delegation can only report work performed by its lead.
    if (caps?.engineKind === 'native-m1' && !caps.multiBotDelegation) {
      return { status: 'waiting', label: 'Routing unavailable' };
    }
    const matching = tasks.filter(task => task.parentTaskId && matchBotForTask(task, BUILTIN_BOTS)?.id === bot.id);
    if (!matching.length) {
      return { status: 'waiting', label: caps.engineKind === 'legacy-pi' && !caps.botRegistry ? (bot.builtIn ? 'Role preview' : 'Local preset') : bot.caption };
    }
    const active = matching.find(t => ['running', 'queued'].includes(t.status));
    if (active) {
      const label = window.AthenaActivityLabels?.task?.(active, tasks, 'Running') || 'Running';
      return { status: 'working', label: 'Running · ' + label, taskId: active.id };
    }
    const failed = matching.find(t => ['failed', 'timed_out'].includes(t.status));
    if (failed) return { status: 'stopped', label: 'Needs attention', taskId: failed.id };
    const done = matching.filter(t => t.status === 'succeeded');
    if (done.length) return { status: 'done', label: 'Completed (' + done.length + ')', taskId: done[done.length - 1].id };
    return { status: 'waiting', label: 'Available' };
  }

  function memberStatus(value) {
    return ({
      delegated: 'Delegated', unreported: 'No result receipt', 'run.completed': 'Completed',
      'run.failed': 'Failed', 'run.cancelled': 'Cancelled', 'run.interrupted': 'Interrupted',
      not_started: 'Did not start', result_unavailable: 'Result unavailable'
    })[value] || 'Result unavailable';
  }

  function mount(root, options = {}) {
    if (!root) return null;
    const controller = new AbortController();
    const { signal } = controller;
    const q = sel => root.querySelector(sel);
    const qa = sel => Array.from(root.querySelectorAll(sel));

    const sidebarHost = q('#ac-sidebar-team');
    const modeHost = q('#ac-mode-switcher');
    const directBanner = q('#ac-bot-direct-banner');
    const inspectorNav = q('#ac-inspector-nav');
    const expandBtn = q('#ac-panel-expand');
    const teamSlot = q('#ac-inspector-team-slot');
    const toolsSlot = q('#ac-inspector-tools-slot');

    let customBots = loadCustomBots();
    let activeBotId = null;
    let mode = options.nativeDesktop ? 'single' : loadMode();
    let expanded = false;
    let activeInspectorTab = null;
    let lastSnapshot = options.getSnapshot?.() || {};
    let destroyed = false;

    const currentCaps = () => getCapabilities(lastSnapshot);
    const canManageBots = () => currentCaps().engineKind !== 'native-m1' || (currentCaps().botRegistry && !!lastSnapshot.projectId);
    const managedBots = () => currentCaps().engineKind === 'native-m1' && currentCaps().botRegistry;
    const optimizeAvailable = () => options.nativeDesktop && lastSnapshot.optimizeAvailable === true;
    const modeChoices = () => optimizeAvailable()
      ? [{ id: 'single', label: 'Single' }, { id: 'team', label: 'Team' }, { id: 'optimize', label: 'Optimize' }]
      : MODES;
    const modeAvailable = (selected, caps = currentCaps()) => selected === 'single' || (selected === 'optimize' ? optimizeAvailable() : caps.engineKind === 'native-m1'
      ? selected === 'team' && caps.multiBotDelegation
      : !caps.connected || caps.multiBotDelegation);
    const effectiveMode = () => modeAvailable(mode) ? mode : 'single';
    const allBots = () => {
      if (managedBots()) {
        const profiles = lastSnapshot.bots || [];
        const chief = profiles.find(bot => bot.id === 'chief');
        const roster = [{...BUILTIN_BOTS[0], ...chief, role:'researcher', profileRole:'overall', builtIn:true, nativeProfile:!!chief}];
        for (const bot of profiles.filter(profile => profile.id !== 'chief')) {
          roster.push({...bot, nativeProfile:true, profileRole:bot.role,
            role:({reviewer:'reviewer',worker:'analyst',mission:'researcher',overall:'researcher'})[bot.role]});
        }
        return roster;
      }
      return currentCaps().engineKind === 'native-m1' ? [BUILTIN_BOTS[0]] : [...BUILTIN_BOTS, ...customBots];
    };

    function syncRootDataset() {
      const caps = currentCaps();
      root.dataset.researchMode = effectiveMode();
      root.dataset.engineKind = caps.engineKind;
      root.dataset.panelExpanded = String(expanded);
      if (activeBotId) root.dataset.activeBot = activeBotId;
      else delete root.dataset.activeBot;
    }

    function renderModeSwitcher() {
      if (!modeHost) return;
      const caps = currentCaps();
      const selected = effectiveMode();
      const supported = options.nativeDesktop && (caps.multiBotDelegation || optimizeAvailable());
      modeHost.hidden = !supported;
      if (!supported) { modeHost.replaceChildren(); return; }
      let select = q('#ac-mode-select');
      if (!select || select.dataset.optimize !== String(optimizeAvailable())) {
        const label = document.createElement('label');
        label.className = 'ac-sr-only';
        label.htmlFor = 'ac-mode-select';
        label.textContent = optimizeAvailable() ? 'Chat mode' : 'Delegation scope';
        select = document.createElement('select');
        select.id = 'ac-mode-select';
        select.className = 'art-mode-select cursor-interaction';
        select.setAttribute('aria-label', label.textContent);
        select.dataset.optimize = String(optimizeAvailable());
        for (const scope of modeChoices()) {
          const option = document.createElement('option');
          option.value = scope.id; option.textContent = scope.label; select.append(option);
        }
        modeHost.replaceChildren(label, select);
      }
      select.querySelector('[value="team"]').disabled = !caps.multiBotDelegation;
      select.value = selected;
      select.disabled = !!lastSnapshot.teamLocked;
    }

    function renderSidebar() {
      if (!sidebarHost) return;
      const bots = allBots();
      const caps = currentCaps();
      sidebarHost.innerHTML = '<div class="ac-sidebar-label art-team-heading"><span>Research Team</span>'
        + (canManageBots() ? '<button type="button" class="ac-icon-button cursor-interaction" data-art-action="create-bot" aria-label="Create or configure research bot" title="Create or configure bot">' + icon('plus') + '</button>' : '') + '</div>'
        + '<div class="art-bot-list" role="' + (managedBots() ? 'group' : 'list') + '" aria-label="Research bots">'
        + bots.map(bot => {
          const st = computeBotState(bot, lastSnapshot, caps);
          const selected = (activeBotId || 'chief') === bot.id;
          return '<button type="button"' + (managedBots() ? '' : ' role="listitem"') + ' class="art-bot-item cursor-interaction' + (selected ? ' art-bot-selected' : '') + '" data-art-bot="' + esc(bot.id) + '" aria-pressed="' + selected + '" title="' + esc(bot.name + ' · ' + st.label) + '">'
            + '<span class="art-bot-avatar">' + avatarHTML(bot, st.status, 24) + '</span>'
            + '<span class="art-bot-copy"><strong>' + esc(bot.name) + '</strong><small data-art-state="' + st.status + '">' + esc(st.label) + '</small></span>'
            + (st.status === 'working' ? '<span class="art-live-dot" aria-hidden="true"></span>' : '')
            + '</button>';
        }).join('')
        + '</div>';
      options.icons?.();
    }

    function renderDirectBanner() {
      if (!directBanner) return;
      if (!activeBotId) {
        directBanner.hidden = true;
        directBanner.replaceChildren();
        return;
      }
      const bot = allBots().find(b => b.id === activeBotId);
      if (!bot) { activeBotId = null; directBanner.hidden = true; return; }
      const caps = currentCaps();
      const st = computeBotState(bot, lastSnapshot, caps);
      const routingNote = caps.botDirect && bot.nativeProfile
        ? bot.enabled ? 'Messages go to ' + bot.name + (bot.model ? ' · ' + bot.model : '') : 'This bot is disabled.'
        : caps.mentionRouting
        ? 'Direct routing active via connected host.'
        : caps.connected
          ? 'Role preview · This host sends messages to Chief.'
          : 'Local workspace preview · Bot routing requires a connected host.';
      directBanner.hidden = false;
      directBanner.innerHTML = '<div class="art-direct-inner">'
        + '<span class="art-bot-avatar">' + avatarHTML(bot, st.status, 26) + '</span>'
        + '<div class="art-direct-copy"><strong>Chat with ' + esc(bot.name) + '</strong>'
        + '<small>' + esc(st.label + ' · ' + routingNote) + '</small></div>'
        + '<div class="art-direct-actions">'
        + (canManageBots() ? '<button type="button" class="art-chip-btn cursor-interaction" data-art-action="bot-settings">' + icon('sliders-horizontal') + '<span>Configure role</span></button>' : '')
        + '<button type="button" class="art-chip-btn cursor-interaction" data-art-action="exit-direct">' + icon('users') + '<span>' + (caps.botDirect ? 'Back to Chief' : 'Team chat') + '</span></button>'
        + '</div></div>';
      options.icons?.();
    }

    function renderTeamInspector() {
      if (!teamSlot) return;
      const focusedMember = document.activeElement?.dataset.artTeamMember;
      const snapshot = lastSnapshot || {};
      const caps = currentCaps();
      const isNative = caps.engineKind === 'native-m1';
      const bots = allBots();
      const tasks = Array.isArray(snapshot.tasks) ? snapshot.tasks : [];
      const artifacts = Array.isArray(snapshot.artifacts) ? snapshot.artifacts : [];
      const approvals = (Array.isArray(snapshot.approvals) ? snapshot.approvals : []).filter(a => a.status === 'pending');
      const botStates = bots.map(bot => ({ bot, state: computeBotState(bot, snapshot, caps) }));
      const runningCount = botStates.filter(entry => entry.state.status === 'working').length;
      const doneCount = tasks.filter(t => t.status === 'succeeded').length;
      const hasQuestion = Boolean(q('#ac-research-question') && !q('#ac-research-question').hidden);

      // Deduplicated recent collaboration items from real tasks
      const seenTasks = new Set();
      const collabRows = [];
      for (const task of isNative ? tasks.slice().reverse() : tasks) {
        if (!task?.id || seenTasks.has(task.id)) continue;
        seenTasks.add(task.id);
        const owner = caps.engineKind === 'native-m1'
          ? bots.find(bot => bot.id === task.botId && (!task.operation || task.botRevision === bot.revision)) || (task.botId ? { name: 'Research bot', role: 'researcher' } : BUILTIN_BOTS[0])
          : matchBotForTask(task, bots) || { name: task.agentName || task.workerRole || task.role || 'Assigned worker', role: 'worker' };
        const title = task.operation ? task.title : window.AthenaActivityLabels?.task?.(task, tasks, 'Research task') || 'Research task';
        const taskArtifacts = artifacts.filter(a => a.taskId === task.id);
        collabRows.push({ task, owner, title, taskArtifacts });
      }

      const selectedBotEntry = activeBotId ? botStates.find(b => b.bot.id === activeBotId) : null;
      const selectedDetailHTML = selectedBotEntry ? (() => {
        const { bot, state } = selectedBotEntry;
        const persistence = bot.nativeProfile ? 'Project bot' : bot.builtIn ? 'Workspace role' : 'Local preset';
        const botTasks = tasks.filter(t => matchBotForTask(t, bots)?.id === bot.id);
        const modelText = bot.model || bot.modelProfile || caps.activeModel || 'Workspace / role default';
        return '<section class="art-bot-detail" aria-label="Selected bot details">'
          + '<div class="art-bot-detail-head">'
          + '<span class="art-bot-avatar">' + avatarHTML(bot, state.status, 28) + '</span>'
          + '<div><strong>' + esc(bot.name) + '</strong><small>' + esc(persistence) + ' · ' + esc(bot.role) + '</small></div>'
          + '<button type="button" class="art-chip-btn cursor-interaction" data-art-action="' + (bot.builtIn || bot.nativeProfile ? 'bot-settings' : 'edit-bot') + '" data-art-bot-id="' + esc(bot.id) + '">' + icon('sliders-horizontal') + '<span>Advanced configuration</span></button>'
          + '</div>'
          + '<dl class="art-bot-meta">'
          + '<div><dt>Model</dt><dd>' + esc(modelText) + '</dd></div>'
          + '<div><dt>Reasoning</dt><dd>' + esc(bot.reasoningLevel || 'Session default') + '</dd></div>'
          + '<div><dt>Memory</dt><dd>' + esc(bot.memoryPolicy === 'persistent' ? 'Bot memory requested' : bot.memoryPolicy === 'session' ? 'Session only' : 'Project scoped') + '</dd></div>'
          + '<div><dt>Tasks</dt><dd>' + botTasks.length + ' recorded</dd></div>'
          + '</dl>'
          + (bot.instructions ? '<p class="art-bot-instructions">' + esc(bot.instructions) + '</p>' : '')
          + '</section>';
      })() : '';

      teamSlot.innerHTML = '<div class="art-inspector-scroll">'
        + '<section class="art-inspector-section">'
        + '<header class="art-inspector-head"><div><h2>Research team</h2><p>' + bots.length + ' roles · ' + runningCount + ' active</p></div>'
        + (canManageBots() ? '<button type="button" class="art-chip-btn cursor-interaction" data-art-action="create-bot">' + icon('plus') + '<span>Add bot</span></button>' : '') + '</header>'
        + '<div class="art-team-cards">'
        + botStates.map(({ bot, state }) => '<button type="button" class="art-team-card cursor-interaction' + (activeBotId === bot.id ? ' art-bot-selected' : '') + '" data-art-bot="' + esc(bot.id) + '">'
          + '<span class="art-bot-avatar">' + avatarHTML(bot, state.status, 26) + '</span>'
          + '<span class="art-bot-copy"><strong>' + esc(bot.name) + '</strong><small>' + esc(state.label) + '</small></span>'
          + '<span class="art-status-pill" data-state="' + state.status + '">' + (bot.nativeProfile && !bot.enabled ? 'Disabled' : isNative && !caps.botRegistry && !caps.multiBotDelegation && bot.id !== 'chief' ? 'Unavailable' : state.status === 'working' ? 'Running' : state.status === 'done' ? 'Completed' : state.status === 'stopped' ? 'Attention' : !isNative && bot.id !== 'chief' && !caps.botRegistry ? 'Preview' : 'Ready') + '</span>'
          + '</button>').join('')
        + '</div>'
        + selectedDetailHTML
        + '</section>'

        + '<section class="art-inspector-section">'
        + '<header class="art-inspector-subhead"><h3>' + (isNative ? 'Recorded runs' : 'Workflow overview') + '</h3><button type="button" class="art-link-btn cursor-interaction" data-inspector-tab="flow">' + (isNative ? 'Open run history' : 'Open DAG') + icon('arrow-up-right') + '</button></header>'
        + (collabRows.length
          ? '<div class="art-collab-list">' + collabRows.slice(0, 6).map(({ task, owner, title, taskArtifacts }) =>
            '<div class="art-collab-item">'
            + '<span class="art-bot-avatar">' + avatarHTML(owner, task.status === 'running' ? 'working' : task.status === 'succeeded' ? 'done' : task.status === 'failed' ? 'stopped' : 'waiting', 18) + '</span>'
            + '<div class="art-collab-copy"><strong>' + esc(owner.name) + '<em class="art-scope-tag">' + (task.operation ? (task.delegated ? 'Delegated task' : 'Direct task') : task.parentTaskId ? 'Subagent' : 'Coordinator') + '</em></strong><span>' + esc(title) + '</span>'
            + (taskArtifacts.length ? '<div class="art-inline-files">' + taskArtifacts.map(a => '<button type="button" class="art-file-pill cursor-interaction" data-art-artifact="' + esc(a.id) + '" data-art-version="' + esc(a.version || '') + '">' + icon('file-text') + '<span>' + esc(a.file?.name || a.title || 'Result') + '</span></button>').join('') + '</div>' : '')
            + '</div><span class="art-status-pill" data-state="' + (task.status === 'running' ? 'working' : task.status === 'succeeded' ? 'done' : task.status === 'failed' ? 'stopped' : 'waiting') + '">' + esc(task.status || 'recorded') + '</span></div>'
          ).join('') + '</div>'
          : '<p class="art-empty-note">' + (isNative ? 'No runs recorded in this conversation.' : 'No delegated tasks in this session yet. Send a research prompt to see live execution status.') + '</p>')
        + (tasks.length ? '<p class="art-mini-meta">' + doneCount + ' / ' + tasks.length + ' recorded tasks complete</p>' : '')
        + '</section>'

        + '<section class="art-inspector-section">'
        + '<header class="art-inspector-subhead"><h3>Pending approvals</h3></header>'
        + (approvals.length
          ? '<div class="art-approval-list">' + approvals.map(req =>
            '<div class="art-approval-card"><div><strong>' + esc(req.title || 'Permission request') + '</strong><p>' + esc(req.description || 'Review this action before continuing.') + '</p></div>'
            + '<button type="button" class="art-chip-btn cursor-interaction" data-art-approval="' + esc(req.id) + '">Review</button></div>'
          ).join('') + '</div>'
          : hasQuestion
            ? '<p class="art-empty-note">A research decision prompt is waiting in the conversation.</p>'
            : '<p class="art-empty-note">No pending approvals.</p>')
        + '</section>'
        + '</div>';
      const inspector = teamSlot.firstElementChild;
      if (options.nativeDesktop && effectiveMode() === 'team') inspector.prepend(renderTeamMembers(snapshot));
      if (snapshot.run?.mode === 'team') inspector.append(renderTeamResults(snapshot.teamResults || [], bots));
      if (snapshot.study?.study) {
        const team = document.createElement('section');
        team.className = 'art-inspector-section';
        const heading = document.createElement('h3');
        heading.textContent = 'Autonomous research';
        const model = document.createElement('p');
        model.textContent = snapshot.study.study.model + ' · Selected local model';
        const link = document.createElement('button');
        link.type = 'button';
        link.className = 'art-chip-btn cursor-interaction';
        link.dataset.inspectorTab = 'flow';
        link.textContent = 'Open research progress';
        team.append(heading, model, link);
        inspector.prepend(team);
      }
      if (focusedMember) qa('[data-art-team-member]').find(input => input.dataset.artTeamMember === focusedMember)?.focus({ preventScroll: true });
      options.icons?.();
    }

    function renderTeamMembers(snapshot) {
      const section = document.createElement('fieldset');
      section.className = 'art-inspector-section art-native-members';
      const title = document.createElement('legend');
      title.textContent = 'Team members';
      section.append(title);
      const guidance = document.createElement('p');
      guidance.className = 'art-mini-meta';
      guidance.textContent = 'Choose which bots the lead can ask for help.';
      section.append(guidance);
      for (const member of snapshot.teamOptions || []) {
        const label = document.createElement('label');
        const input = document.createElement('input');
        input.type = 'checkbox';
        input.dataset.artTeamMember = member.id;
        input.checked = member.selected;
        input.disabled = member.disabled;
        const copy = document.createElement('span');
        copy.textContent = member.name + (member.note ? ' · ' + member.note : '');
        label.append(input, copy);
        section.append(label);
      }
      if (!snapshot.teamOptions?.length) {
        const empty = document.createElement('p');
        empty.className = 'art-empty-note';
        empty.textContent = 'Add a project bot to choose Team members.';
        section.append(empty);
      }
      return section;
    }

    function renderTeamResults(members, bots) {
      const section = document.createElement('section');
      section.className = 'art-inspector-section';
      const title = document.createElement('h3');
      title.textContent = 'Team delegation';
      section.append(title);
      if (!members.length) {
        const empty = document.createElement('p');
        empty.className = 'art-empty-note';
        empty.textContent = 'No delegation receipt recorded.';
        section.append(empty);
      }
      for (const member of members) {
        const row = document.createElement('article');
        row.className = 'art-team-result';
        const name = document.createElement('strong');
        name.textContent = (bots.find(bot => bot.id === member.botId)?.name || 'Research bot') + ' · ' + memberStatus(member.state);
        row.append(name);
        if (member.text || member.code) {
          const detail = document.createElement('p');
          detail.textContent = member.text || member.code;
          row.append(detail);
        }
        section.append(row);
      }
      return section;
    }

    function renderToolsInspector() {
      if (!toolsSlot) return;
      const caps = currentCaps();
      const isNativeM1 = caps.engineKind === 'native-m1';
      const tools = [
        ...(options.openKnowledge && lastSnapshot.capabilities?.researchKnowledge && lastSnapshot.sessionId ? [{id:'knowledge', label:'Research Knowledge', icon:'library', available:true, detail:'Project notes, pinned sources and bot memory.',action:'knowledge'}] : []),
        ...(lastSnapshot.capabilities?.engineeringRuns && options.openEngineering && lastSnapshot.projectId ? [{
          id: 'engineering', label: 'Engineering workspace', icon: 'cpu', available: true,
          detail: 'Run engineering analyses with project inputs.', action: 'engineering'
        }] : []),
        ...(isNativeM1 ? [{ id: 'stats', label: 'Descriptive statistics', icon: 'calculator', available: caps.numericTool, detail: 'Count, range and mean from supplied measurements.' }] : []),
        { id: 'browser', label: 'Browser', icon: 'globe', available: caps.browserLinks,
          detail: 'Browse saved references and approve navigation requests to public pages.', action: 'surface:browser' },
        ...(isNativeM1 ? [
          { id: 'literature', label: 'Literature Search', icon: 'search', available: lastSnapshot.capabilities?.paperDiscovery,
            detail: 'Search public paper metadata and inspect source editions. Autonomous research uses this discovery service.', action:'literature' },
          { id: 'reader', label: 'Paper Reader', icon: 'book-open', available: lastSnapshot.capabilities?.pdfPreview,
            detail: 'Open a published PDF from Artifacts.', action:'results' },
        ] : []),
        { id: 'files', label: 'Files', icon: 'files', available: caps.files, detail: 'Read files granted to this project.', action: 'surface:files' },
        { id: 'terminal', label: 'Terminal', icon: 'terminal', available: false, detail: 'Interactive command execution.' },
        { id: 'device', label: 'Device', icon: 'smartphone', available: caps.device, detail: 'Connect a workspace device.', action: 'surface:device' },
        { id: 'computer-use', label: 'Computer Use', icon: 'mouse-pointer-click', available: caps.computerUse, detail: 'Observe and control an approved application.' },
        { id: 'code-mode', label: 'Code Mode', icon: 'code-2', available: caps.codeMode, detail: 'Run project analysis in an isolated runtime.', action: options.openCodeMode ? 'code-mode' : 'none' },
        { id: 'mcp', label: 'MCP Servers', icon: 'plug', available: caps.mcp, detail: 'Inspect server registrations and project grants.', action: 'settings:tools' },
        { id: 'plugins', label: 'Plugins', icon: 'package', available: caps.plugins, detail: 'Inspect installed packages and permissions.', action: 'settings:tools' },
        { id: 'skills', label: 'Skills', icon: 'sparkles', available: caps.skills || Boolean(lastSnapshot.capabilities?.extensions), detail: 'Inspect the skills enabled for this project.', action: options.openExtensions ? 'extensions' : 'settings:tools' }
      ].map(tool => ({
        ...tool,
        action: tool.available && tool.action || 'none',
        status: tool.available ? 'Ready' : tool.id === 'terminal' || tool.id === 'computer-use' ? 'Unsupported' : 'Unavailable',
        tone: tool.available ? 'ok' : 'idle',
      }));
      toolsSlot.innerHTML = '<div class="art-inspector-scroll">'
        + '<header class="art-inspector-head"><div><h2>Research tools</h2></div></header>'
        + '<div class="art-tools-grid">'
        + tools.map(tool => '<button type="button" class="art-tool-card cursor-interaction" data-art-tool-nav="' + esc(tool.action) + '"' + (tool.action === 'none' ? ' disabled' : '') + '>'
          + '<span class="art-tool-icon">' + icon(tool.icon) + '</span>'
          + '<span class="art-tool-copy"><strong>' + esc(tool.label) + '<span class="art-status-pill" data-tone="' + tool.tone + '">' + esc(tool.status) + '</span></strong>'
          + '<small>' + esc(tool.detail) + '</small></span>'
          + (tool.action !== 'none' ? icon('arrow-up-right') : '')
          + '</button>').join('')
        + '</div></div>';
      options.icons?.();
    }

    function syncInspectorTabs(sideView, workspaceView) {
      if (!inspectorNav) return;
      let tab = activeInspectorTab;
      if (sideView === 'team' || sideView === 'optimize') tab = sideView;
      else if (sideView === 'tools') tab = 'tools';
      else if (sideView === 'surface') tab = 'tools';
      else if (sideView === 'workbench') tab = workspaceView === 'artifacts' ? 'results' : 'flow';
      else if (sideView === 'research') {
        const activeFlow = q('#ac-flow-nav [aria-pressed="true"]')?.dataset.flowTab;
        tab = activeFlow === 'progress' ? 'flow' : 'results';
      } else if (sideView === 'knowledge') tab = 'results';
      activeInspectorTab = tab;
      for (const btn of qa('#ac-inspector-nav [data-inspector-tab]')) {
        btn.setAttribute('aria-pressed', String(btn.dataset.inspectorTab === tab));
      }
    }

    function setExpanded(next) {
      expanded = Boolean(next);
      syncRootDataset();
      if (expandBtn) {
        expandBtn.setAttribute('aria-pressed', String(expanded));
        expandBtn.setAttribute('aria-label', expanded ? 'Restore inspector width' : 'Expand inspector');
        expandBtn.title = expanded ? 'Restore inspector width' : 'Expand inspector';
        expandBtn.innerHTML = icon(expanded ? 'minimize-2' : 'maximize-2');
        options.icons?.();
      }
      options.onLayoutChange?.();
    }

    function openCreateBotDialog(existingBot = null) {
      const editing = existingBot && !existingBot.builtIn ? existingBot : null;
      const html = '<p class="art-studio-lead">' + 'Saved as a local role preset on this device.' + '</p>'
        + '<form id="art-create-bot-form" class="art-bot-form">'
        + '<div class="art-bot-grid-2">'
        + '<label>Bot name<input type="text" id="art-bot-name" maxlength="48" value="' + esc(editing?.name || '') + '" placeholder="e.g. Spectroscopy Bot" required></label>'
        + '<label>Role<select id="art-bot-role">'
        + [['researcher', 'Researcher (literature)'], ['analyst', 'Data Analyst (statistics)'], ['reviewer', 'Verifier (independent audit)'], ['writer', 'Engineering / Writer'], ['mission', 'Mission Agent'], ['experiment', 'Experiment Agent'], ['editor', 'Manuscript Editor'], ['custom', 'Custom Research Bot']]
          .map(([val, lbl]) => '<option value="' + val + '"' + ((editing?.role || 'analyst') === val ? ' selected' : '') + '>' + lbl + '</option>').join('')
        + '</select></label>'
        + '</div>'
        + '<label>Short description<input type="text" id="art-bot-caption" maxlength="64" value="' + esc(editing?.caption || '') + '" placeholder="e.g. Raman spectrum baseline &amp; peak fitting"></label>'
        + '<label>System instructions<textarea id="art-bot-instructions" rows="3" maxlength="1200" placeholder="Role boundaries, verification criteria, preferred output format…">' + esc(editing?.instructions || '') + '</textarea></label>'
        + '<div class="art-bot-grid-2">'
        + '<label>Model / Profile preference<input type="text" id="art-bot-model" maxlength="80" value="' + esc(editing?.modelProfile || '') + '" placeholder="e.g. openai/gpt-5 or local Ollama"></label>'
        + '<label>Reasoning level<select id="art-bot-reasoning">'
        + [['off', 'Off'], ['low', 'Low'], ['medium', 'Medium'], ['high', 'High'], ['max', 'Max']]
          .map(([val, lbl]) => '<option value="' + val + '"' + ((editing?.reasoningLevel || 'medium') === val ? ' selected' : '') + '>' + lbl + '</option>').join('')
        + '</select></label>'
        + '</div>'
        + '<div class="art-bot-grid-2">'
        + '<label>Memory scope<select id="art-bot-memory">'
        + [['session', 'Session only'], ['project', 'Project scoped'], ['persistent', 'Bot memory preference']]
          .map(([val, lbl]) => '<option value="' + val + '"' + ((editing?.memoryPolicy || 'project') === val ? ' selected' : '') + '>' + lbl + '</option>').join('')
        + '</select></label>'
        + '<label>Execution permission<select id="art-bot-permission">'
        + [['read-only', 'Read-only analysis'], ['ask-before-write', 'Ask before writes / external tools'], ['approved-workspace', 'Approved project workspace']]
          .map(([val, lbl]) => '<option value="' + val + '"' + ((editing?.permissionPolicy || 'ask-before-write') === val ? ' selected' : '') + '>' + lbl + '</option>').join('')
        + '</select></label>'
        + '</div>'
        + '<div class="art-bot-grid-2">'
        + '<label>Avatar shape<select id="art-bot-shape">'
        + [['circle', 'Circle'], ['triangle', 'Triangle'], ['squircle', 'Squircle'], ['diamond', 'Diamond']]
          .map(([val, lbl]) => '<option value="' + val + '"' + ((editing?.avatarShape || 'circle') === val ? ' selected' : '') + '>' + lbl + '</option>').join('')
        + '</select></label>'
        + '<label>Avatar accent<select id="art-bot-color">'
        + [['#469e8a', 'Teal'], ['#7e6bc4', 'Slate Violet'], ['#4d82c4', 'Steel Blue'], ['#c96442', 'Terracotta'], ['#d99335', 'Amber'], ['#6b7064', 'Warm Stone']]
          .map(([val, lbl]) => '<option value="' + val + '"' + ((editing?.avatarColor || '#469e8a') === val ? ' selected' : '') + '>' + lbl + '</option>').join('')
        + '</select></label>'
        + '</div>'
        + '<div class="art-form-links">'
        + '<button type="button" class="ac-text-button cursor-interaction" data-art-action="open-model-settings">' + icon('cpu') + 'Assign provider models in Settings</button>'
        + (editing ? '<button type="button" class="ac-text-button art-danger-link cursor-interaction" data-art-action="delete-bot" data-art-bot-id="' + esc(editing.id) + '">' + icon('trash-2') + 'Delete preset</button>' : '')
        + '</div>'
        + '</form>';
      options.openDialog?.(editing ? 'Configure research bot' : 'Research Bot Studio', html, editing ? 'Save preset' : 'Add local preset', () => {
        const name = q('#art-bot-name')?.value?.trim();
        if (!name) { options.toast?.('Enter a bot name.'); return false; }
        const entry = {
          id: editing ? editing.id : 'custom-' + name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') + '-' + Date.now().toString(36),
          name,
          role: q('#art-bot-role')?.value || 'analyst',
          workerRoles: ['worker'],
          seed: editing ? editing.seed : name,
          caption: q('#art-bot-caption')?.value?.trim() || 'Local role preset',
          instructions: q('#art-bot-instructions')?.value?.trim() || '',
          modelProfile: q('#art-bot-model')?.value?.trim() || '',
          reasoningLevel: q('#art-bot-reasoning')?.value || 'medium',
          tools: ['mcp', 'skills'],
          memoryPolicy: q('#art-bot-memory')?.value || 'project',
          permissionPolicy: q('#art-bot-permission')?.value || 'ask-before-write',
          avatarShape: q('#art-bot-shape')?.value || 'circle',
          avatarColor: q('#art-bot-color')?.value || '#469e8a',
          source: 'local-preset',
          builtIn: false
        };
        customBots = editing ? customBots.map(b => b.id === editing.id ? entry : b) : [...customBots, entry];
        saveCustomBots(customBots);
        renderSidebar();
        renderDirectBanner();
        renderTeamInspector();
        options.onBotsChange?.(allBots());
        options.toast?.(name + (editing ? ' updated.' : ' added to Research Team.'));
        return true;
      });
    }

    function selectBot(botId) {
      if (options.nativeDesktop && lastSnapshot.teamLocked) return;
      if (!allBots().some(bot => bot.id === botId)) return;
      activeBotId = botId === 'chief' ? null : botId;
      syncRootDataset();
      renderSidebar();
      renderDirectBanner();
      renderTeamInspector();
      if (activeBotId) {
        const bot = allBots().find(b => b.id === activeBotId);
        if (bot) options.onSelectBot?.(bot);
      }
      options.onBotFocusChange?.();
    }

    function clearBotSelection() {
      if (!activeBotId) return;
      activeBotId = null;
      syncRootDataset();
      renderSidebar();
      renderDirectBanner();
      renderTeamInspector();
      options.onBotFocusChange?.();
    }

    root.addEventListener('click', event => {
      if (destroyed) return;
      const botBtn = event.target.closest('[data-art-bot]');
      if (botBtn && root.contains(botBtn)) {
        selectBot(botBtn.dataset.artBot);
        return;
      }
      const actionBtn = event.target.closest('[data-art-action]');
      if (actionBtn && root.contains(actionBtn)) {
        const act = actionBtn.dataset.artAction;
        if (act === 'create-bot') { if (managedBots()) options.onCreateBot?.(); else openCreateBotDialog(); return; }
        if (act === 'edit-bot') {
          const bot = customBots.find(b => b.id === actionBtn.dataset.artBotId);
          if (bot) openCreateBotDialog(bot);
          return;
        }
        if (act === 'delete-bot') {
          const targetId = actionBtn.dataset.artBotId;
          customBots = customBots.filter(b => b.id !== targetId);
          if (activeBotId === targetId) activeBotId = null;
          saveCustomBots(customBots);
          options.closeDialog?.();
          syncRootDataset();
          renderSidebar();
          renderDirectBanner();
          renderTeamInspector();
          options.onBotsChange?.(allBots());
          options.toast?.('Local bot preset removed.');
          return;
        }
        if (act === 'exit-direct') { clearBotSelection(); return; }
        if (act === 'bot-settings' && managedBots()) { options.onConfigureBot?.(activeBotId); return; }
        if (act === 'bot-settings' || act === 'open-model-settings') { options.closeDialog?.(); options.openSettings?.('models'); return; }
      }
      const inspectorBtn = event.target.closest('[data-inspector-tab]');
      if (inspectorBtn && root.contains(inspectorBtn)) {
        const tab = inspectorBtn.dataset.inspectorTab;
        activeInspectorTab = tab;
        options.onInspectorTab?.(tab, inspectorBtn);
        return;
      }
      const toolBtn = event.target.closest('[data-art-tool-nav]');
      if (toolBtn && !toolBtn.disabled && root.contains(toolBtn)) {
        const target = toolBtn.dataset.artToolNav;
        if (target === 'literature') { options.openLiterature?.(); return; }
        if (target === 'results') { options.onInspectorTab?.('results'); return; }
        if (target === 'knowledge') options.openKnowledge?.();
        else if (target === 'code-mode') options.openCodeMode?.();
        else if (target === 'engineering') options.openEngineering?.(toolBtn);
        else if (target === 'extensions') options.openExtensions?.(toolBtn);
        else if (target.startsWith('surface:')) options.openSurface?.(target.slice(8), toolBtn);
        else if (target.startsWith('settings:')) options.openSettings?.(target.slice(9));
        return;
      }
      const artifactBtn = event.target.closest('[data-art-artifact]');
      if (artifactBtn && root.contains(artifactBtn)) {
        options.openWorkspace?.('artifacts', { artifactId: artifactBtn.dataset.artArtifact, version: artifactBtn.dataset.artVersion || undefined }, artifactBtn);
        return;
      }
      const approvalBtn = event.target.closest('[data-art-approval]');
      if (approvalBtn && root.contains(approvalBtn)) {
        options.openApproval?.(approvalBtn.dataset.artApproval);
        return;
      }
      if (event.target.closest('[data-action="toggle-panel-expand"]')) {
        setExpanded(!expanded);
      }
    }, { signal });

    root.addEventListener('change', event => {
      if (destroyed) return;
      if (event.target?.dataset.artTeamMember) {
        options.onTeamMemberChange?.(event.target.dataset.artTeamMember, event.target.checked);
        return;
      }
      if (event.target?.id === 'ac-mode-select') {
        setMode(event.target.value, event.target);
      }
    }, { signal });

    function setMode(next, from = null) {
      if (from && (lastSnapshot.teamLocked || options.canChangeMode?.() === false)) { from.value = effectiveMode(); return; }
      if (next === mode || !modeChoices().some(m => m.id === next) || !modeAvailable(next)) return;
      mode = next;
      if (!options.nativeDesktop) {
        try { window.localStorage.setItem(MODE_STORAGE_KEY, mode); } catch (_) { /* ignore */ }
      }
      syncRootDataset();
      options.onModeChange?.(mode, from);
      options.toast?.('Switched to ' + modeChoices().find(m => m.id === mode).label + '.');
    }

    syncRootDataset();
    renderModeSwitcher();
    renderSidebar();
    renderTeamInspector();
    renderToolsInspector();

    return Object.freeze({
      getBots: allBots,
      getActiveBot: () => allBots().find(b => b.id === activeBotId) || null,
      getMode: effectiveMode,
      setMode,
      isExpanded: () => expanded,
      selectBot,
      clearBotSelection,
      syncInspectorTabs,
      setExpanded,
      update(snapshot) {
        if (destroyed) return;
        const previousProject = lastSnapshot.projectId;
        lastSnapshot = snapshot || {};
        if (previousProject !== lastSnapshot.projectId || !allBots().some(bot => bot.id === activeBotId)) activeBotId = null;
        if (options.nativeDesktop && modeChoices().some(scope => scope.id === lastSnapshot.teamMode)) mode = lastSnapshot.teamMode;
        syncRootDataset();
        renderModeSwitcher();
        renderSidebar();
        renderDirectBanner();
        renderTeamInspector();
        renderToolsInspector();
      },
      destroy() {
        if (destroyed) return;
        destroyed = true;
        controller.abort();
        delete root.dataset.researchMode;
        delete root.dataset.engineKind;
        delete root.dataset.panelExpanded;
        delete root.dataset.activeBot;
        sidebarHost?.replaceChildren();
        modeHost?.replaceChildren();
        if (directBanner) { directBanner.hidden = true; directBanner.replaceChildren(); }
        teamSlot?.replaceChildren();
        toolsSlot?.replaceChildren();
      }
    });
  }

  window.AthenaResearchTeam = Object.freeze({ mount, BUILTIN_BOTS, MODES, botMarkHTML });
})();
