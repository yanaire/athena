/* U7: Marketplace Browser, Provider Engine Support Matrix,
 * Memory 5-Scope Manager, and Research Scheduler UI.
 * Mounts cleanly into existing Settings sections without altering existing RPC flows.
 */
(() => {
  'use strict';

  const SCHEDULES_KEY = 'athena.ui.schedules.v1';
  const esc = value => String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  }[ch]));
  const icon = name => '<i data-lucide="' + name + '" aria-hidden="true"></i>';

  const MARKETPLACE_ITEMS = Object.freeze([
    { id: 'worker-csv', name: 'CSV Statistics Worker', kind: 'MCP', category: 'Data Analysis', installed: true, connectedLegacy: true, connectedNative: false, desc: 'Built-in bounded statistical worker with SHA-256 verified artifact receipts.' },
    { id: 'worker-rc', name: 'RC Circuit Analysis Worker', kind: 'MCP', category: 'Engineering', installed: true, connectedLegacy: true, connectedNative: false, desc: 'Frequency response and cutoff verification worker for linear RC networks.' },
    { id: 'adapter-crossref', name: 'Crossref Bibliography Adapter', kind: 'Plugin', category: 'Literature', installed: true, connectedLegacy: true, connectedNative: false, desc: 'Bounded DOI and bibliographic query adapter with cached source editions.' },
    { id: 'numeric-m1', name: 'Native Numeric Statistics Tool', kind: 'Tool', category: 'Data Analysis', installed: false, connectedLegacy: false, connectedNative: true, desc: 'Rust Native Engine M1 bounded numeric statistics tool (structured receipts).' },
    { id: 'skill-paper-review', name: 'Independent Verification & Review Skills', kind: 'Skills', category: 'Research', installed: true, connectedLegacy: true, connectedNative: false, desc: '12 version-pinned research skills selectable per project via $skill in composer.' },
    { id: 'code-mode-ro', name: 'Read-Only JavaScript Code Mode', kind: 'Tool', category: 'Productivity', installed: false, connectedLegacy: false, connectedNative: false, desc: 'Sandboxed QuickJS result analysis tracked in PR #31 and Native Engine M2.' }
  ]);

  const PROVIDER_MATRIX = Object.freeze([
    { id: 'ollama', name: 'Ollama (Local)', legacy: 'Legacy Supported', native: 'Native Supported (M1)', auth: 'Local endpoint' },
    { id: 'openai', name: 'OpenAI', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key / Official Sign-in' },
    { id: 'anthropic', name: 'Anthropic', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key' },
    { id: 'gemini', name: 'Google Gemini', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key' },
    { id: 'vertex', name: 'Vertex AI', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'Cloud credentials' },
    { id: 'azure', name: 'Azure OpenAI', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'Endpoint + Key' },
    { id: 'bedrock', name: 'AWS Bedrock', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'IAM / Profile' },
    { id: 'openrouter', name: 'OpenRouter', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key' },
    { id: 'deepseek', name: 'DeepSeek', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key' },
    { id: 'xai', name: 'xAI', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key' },
    { id: 'mistral', name: 'Mistral', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key' },
    { id: 'groq', name: 'Groq', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'API Key' },
    { id: 'lmstudio', name: 'LM Studio / llama.cpp / MLX', legacy: 'OpenAI-compatible', native: 'M2+ Pending', auth: 'Local endpoint' },
    { id: 'custom', name: 'Custom OpenAI-Compatible Endpoint', legacy: 'Legacy Supported', native: 'M2+ Pending', auth: 'Masked API Key' }
  ]);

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
    let marketTab = 'all';
    let marketCategory = 'All';
    let marketQuery = '';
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

    function getCaps() {
      return window.AthenaEngineAdapter?.resolveCapabilities
        ? window.AthenaEngineAdapter.resolveCapabilities(snapshot)
        : { engineKind: snapshot?.mode === 'runtime' ? 'legacy-pi' : 'disconnected', engineLabel: 'Athena Host', scheduler: false, connected: snapshot?.mode === 'runtime' };
    }

    function renderMarketplace() {
      const host = slots.marketplace;
      if (!host) return;
      const caps = getCaps();
      const isNative = caps.engineKind === 'native-m1';
      const q = marketQuery.trim().toLocaleLowerCase();
      const items = MARKETPLACE_ITEMS.filter(item => {
        if (marketTab === 'installed' && !item.installed) return false;
        if (marketTab === 'available' && item.installed) return false;
        if (marketCategory !== 'All' && item.category !== marketCategory) return false;
        if (!q) return true;
        return [item.name, item.kind, item.category, item.desc].join(' ').toLocaleLowerCase().includes(q);
      });

      host.innerHTML = '<div class="awh-head"><h3>Marketplace &amp; Capabilities</h3><span class="awh-pill">' + esc(caps.engineLabel) + '</span></div>'
        + '<p class="awh-note">Installed packages and active host connections are shown separately. Only verified host registries execute tools.</p>'
        + '<div class="awh-toolbar">'
        + '<div class="awh-seg" role="group" aria-label="Marketplace filter">'
        + [['all', 'All'], ['installed', 'Installed'], ['available', 'Available']].map(([id, lbl]) => '<button type="button" class="awh-tab cursor-interaction' + (marketTab === id ? ' is-active' : '') + '" data-awh-mtab="' + id + '">' + lbl + '</button>').join('')
        + '</div>'
        + '<input type="search" class="awh-input" data-awh-msearch value="' + esc(marketQuery) + '" placeholder="Search MCP, plugins, skills…" aria-label="Search marketplace">'
        + '</div>'
        + '<div class="awh-cats">'
        + ['All', 'Engineering', 'Research', 'Literature', 'Data Analysis', 'Productivity'].map(cat => '<button type="button" class="awh-cat cursor-interaction' + (marketCategory === cat ? ' is-active' : '') + '" data-awh-mcat="' + esc(cat) + '">' + esc(cat) + '</button>').join('')
        + '</div>'
        + '<div class="awh-grid">'
        + (items.length ? items.map(item => {
          const connected = isNative ? item.connectedNative : (caps.connected && item.connectedLegacy);
          const statusLabel = connected ? 'Connected' : item.installed ? (isNative ? 'Legacy only (M2 pending)' : 'Installed (preview)') : (item.connectedNative ? 'Native M1' : 'Backend pending');
          return '<article class="awh-card"><div class="awh-card-top"><strong>' + esc(item.name) + '</strong><span class="awh-badge" data-ok="' + connected + '">' + esc(statusLabel) + '</span></div>'
            + '<div class="awh-card-meta"><span>' + esc(item.kind) + '</span><span>' + esc(item.category) + '</span></div>'
            + '<p>' + esc(item.desc) + '</p></article>';
        }).join('') : '<p class="awh-empty">No matching packages in this category.</p>')
        + '</div>';
    }

    function renderProviderMatrix() {
      const host = slots.providers;
      if (!host) return;
      const caps = getCaps();
      host.innerHTML = '<details class="awh-details">'
        + '<summary class="cursor-interaction">' + icon('shield-check') + '<span>Provider Engine Support Matrix (Legacy Pi vs Native Rust Engine)</span></summary>'
        + '<p class="awh-note">Catalog presence does not imply Native Rust M1 support. API keys are masked and owned exclusively by the host credential store.</p>'
        + '<div class="awh-table-wrap"><table class="awh-table"><thead><tr><th>Provider</th><th>Legacy Host</th><th>Native Rust Engine</th><th>Auth</th></tr></thead><tbody>'
        + PROVIDER_MATRIX.map(p => '<tr><td><strong>' + esc(p.name) + '</strong></td><td>' + esc(p.legacy) + '</td><td><span class="awh-badge" data-ok="' + (p.native.includes('M1')) + '">' + esc(p.native) + '</span></td><td>' + esc(p.auth) + '</td></tr>').join('')
        + '</tbody></table></div>'
        + '<p class="awh-note">Active engine: <strong>' + esc(caps.engineLabel) + '</strong>. Assign per-bot worker models in the Role Models section above.</p>'
        + '</details>';
    }

    function renderMemoryScopes() {
      const host = slots.memory;
      if (!host) return;
      const knowledgeState = options.getKnowledgeState?.() || {};
      const knowledgeCount = Array.isArray(knowledgeState.sources) ? knowledgeState.sources.length : 0;
      const sessionCount = Array.isArray(snapshot?.sessions) ? snapshot.sessions.length : 0;
      const scopes = [
        { name: 'Bot Memory', status: 'Backend pending (M3)', desc: 'Persistent per-bot learnings isolated by bot identity and project permissions.' },
        { name: 'Project Memory', status: 'Project scoped', desc: 'Shared project decisions and conventions; isolated across projects.' },
        { name: 'Research Books', status: 'Hyra 2.0 structured', desc: 'Observation, Verified Knowledge, Convention, Methods & Evidence records.' },
        { name: 'Knowledge Library', status: knowledgeCount + (knowledgeCount === 1 ? ' source' : ' sources'), desc: 'Uploaded papers, notes, and datasets scoped to the active project.' },
        { name: 'Conversation History', status: sessionCount ? sessionCount + ' session(s)' : 'Session scoped', desc: 'Durable chat transcripts and execution traces restored on reload.' }
      ];
      host.innerHTML = '<div class="awh-head"><h3>Memory &amp; Knowledge Scopes</h3><span class="awh-pill">Project-isolated</span></div>'
        + '<p class="awh-note">Private records from one project are never mixed into another project’s context.</p>'
        + '<div class="awh-list">'
        + scopes.map(s => '<div class="awh-row"><div><strong>' + esc(s.name) + '</strong><small>' + esc(s.desc) + '</small></div><span class="awh-badge">' + esc(s.status) + '</span></div>').join('')
        + '</div>';
    }

    function renderSchedulerList(host) {
      const listHost = host.querySelector('[data-awh-sched-list]');
      if (!listHost) return;
      const tz = (() => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || 'Local'; } catch (_) { return 'Local'; } })();
      listHost.innerHTML = schedules.length
        ? '<div class="awh-list">' + schedules.map(item => '<div class="awh-row">'
          + '<div><strong>' + esc(item.title) + '</strong><small>' + esc(item.botName + ' · ' + item.cadence + ' · ' + (item.timezone || tz)) + ' · ' + (item.paused ? 'Paused' : 'Preset active') + '</small></div>'
          + '<div class="awh-row-actions">'
          + '<button type="button" class="awh-mini-btn cursor-interaction" data-awh-sched-toggle="' + esc(item.id) + '">' + (item.paused ? 'Resume' : 'Pause') + '</button>'
          + '<button type="button" class="awh-mini-btn awh-danger cursor-interaction" data-awh-sched-del="' + esc(item.id) + '">Remove</button>'
          + '</div></div>').join('') + '</div>'
        : '<p class="awh-empty">No recurring research schedules configured yet.</p>';
    }

    function renderScheduler() {
      const host = slots.scheduler;
      if (!host) return;
      const caps = getCaps();
      const bots = typeof options.getBots === 'function' ? options.getBots() : [{ id: 'chief', name: 'Chief' }];

      // Mount scheduler shell ONCE so incoming workspace snapshots never wipe user draft inputs or focus.
      if (!host.querySelector('[data-awh-sched-form]')) {
        host.innerHTML = '<div class="awh-head"><h3>Research Scheduler</h3><span class="awh-badge" data-awh-sched-badge></span></div>'
          + '<p class="awh-note" data-awh-sched-note></p>'
          + '<form class="awh-sched-form" data-awh-sched-form>'
          + '<input type="text" name="title" class="awh-input" placeholder="e.g. Weekly arXiv literature scan" maxlength="64" required aria-label="Schedule title">'
          + '<select name="botId" class="awh-select" aria-label="Assigned research bot"></select>'
          + '<select name="cadence" class="awh-select" aria-label="Repeat cadence"><option value="Daily">Daily</option><option value="Weekly" selected>Weekly</option><option value="On new data">On new data</option></select>'
          + '<button type="submit" class="awh-btn cursor-interaction">' + icon('plus') + '<span>Add schedule</span></button>'
          + '</form>'
          + '<div data-awh-sched-list></div>';
      }

      const badge = host.querySelector('[data-awh-sched-badge]');
      if (badge) {
        badge.dataset.ok = String(Boolean(caps.scheduler));
        badge.textContent = caps.scheduler ? 'Connected' : 'Local presets · M6 pending';
      }
      const note = host.querySelector('[data-awh-sched-note]');
      if (note) {
        note.textContent = caps.scheduler
          ? 'Recurring schedules run via the connected scheduler service.'
          : 'Local schedule presets only. Running scheduled research while Athena is closed requires a separate headless scheduler service (Native Engine M6).';
      }
      const botSelect = host.querySelector('[data-awh-sched-form] [name="botId"]');
      if (botSelect) {
        const nextSig = bots.map(b => b.id + ':' + b.name).join('|');
        if (botSelect.dataset.botSig !== nextSig) {
          const prevVal = botSelect.value;
          botSelect.innerHTML = bots.map(b => '<option value="' + esc(b.id) + '">' + esc(b.name) + '</option>').join('');
          if (prevVal && bots.some(b => b.id === prevVal)) botSelect.value = prevVal;
          botSelect.dataset.botSig = nextSig;
        }
      }
      renderSchedulerList(host);
    }

    function renderAll() {
      if (destroyed) return;
      slots.marketplace = ensureSlot('#ast-panel-tools', 'awh-marketplace-slot', 'prepend');
      slots.providers = ensureSlot('#ast-panel-models', 'awh-providers-slot', 'append');
      slots.memory = ensureSlot('#ast-files-contract-slot', 'awh-memory-slot', 'append');
      slots.scheduler = ensureSlot('#ast-panel-execution', 'awh-scheduler-slot', 'append');
      renderMarketplace();
      renderProviderMatrix();
      renderMemoryScopes();
      renderScheduler();
      options.icons?.();
    }

    root.addEventListener('click', event => {
      if (destroyed) return;
      if (event.target.closest('[data-action="settings"], [data-action="marketplace"], [data-action="programs"], [data-ast-section]')) {
        renderAll();
      }
      const mtab = event.target.closest('[data-awh-mtab]');
      if (mtab) { marketTab = mtab.dataset.awhMtab; renderMarketplace(); return; }
      const mcat = event.target.closest('[data-awh-mcat]');
      if (mcat) { marketCategory = mcat.dataset.awhMcat; renderMarketplace(); return; }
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

    root.addEventListener('input', event => {
      if (destroyed) return;
      if (event.target.matches('[data-awh-msearch]')) {
        marketQuery = event.target.value;
        renderMarketplace();
        const input = root.querySelector('[data-awh-msearch]');
        if (input) { input.focus(); input.setSelectionRange(marketQuery.length, marketQuery.length); }
      }
    }, { signal });

    root.addEventListener('submit', event => {
      if (destroyed) return;
      if (!event.target.matches('[data-awh-sched-form]')) return;
      event.preventDefault();
      const form = event.target;
      const titleInput = form.querySelector('[name="title"]');
      const title = titleInput?.value?.trim();
      if (!title) return;
      const botSelect = form.querySelector('[name="botId"]');
      const botId = botSelect?.value || 'chief';
      const botName = botSelect?.options?.[botSelect.selectedIndex]?.textContent || botId;
      const cadence = form.querySelector('[name="cadence"]')?.value || 'Weekly';
      const tz = (() => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || 'Local'; } catch (_) { return 'Local'; } })();
      schedules = [{ id: 'sched-' + Date.now().toString(36), title, botId, botName, cadence, timezone: tz, paused: false }, ...schedules].slice(0, 20);
      saveSchedules(schedules);
      if (titleInput) titleInput.value = '';
      renderScheduler();
      options.toast?.('Research schedule preset saved.');
    }, { signal });

    renderAll();

    return Object.freeze({
      update(nextSnapshot) { snapshot = nextSnapshot || {}; if (root.dataset.settingsOpen === 'true') renderAll(); },
      refresh: renderAll,
      getState: () => ({ schedules: schedules.map(s => ({ ...s })), marketTab, marketCategory }),
      destroy() {
        destroyed = true;
        controller.abort();
        for (const el of Object.values(slots)) el?.remove();
      }
    });
  }

  window.AthenaWorkspaceHub = Object.freeze({ mount, MARKETPLACE_ITEMS, PROVIDER_MATRIX });
})();
