/* Pass scoped workspace views to update(), or supply getSnapshot + subscribe.
 * Optional host hooks: openRoom(sessionId), a model-profiles adapter, and
 * getAntigravityEnvironment() returning AntigravityEnvironment::summary().
 * athena:bot-config-changed carries {botId, config} after a local save. */
(() => {
  'use strict';
  const providers = new Map([
    ['openai', 'OpenAI (GPT OAuth / API)'], ['antigravity', 'Google Antigravity (SDK / CLI)'],
    ['gemini', 'Google Gemini API'], ['anthropic', 'Anthropic'], ['local', 'Local']
  ]);
  const efforts = ['low', 'medium', 'high', 'xhigh'];
  const defaults = { provider: 'openai', model: '', reasoningEffort: 'medium' };
  const prefix = 'athena.group-chat.bot.v1.';
  const mounts = new WeakMap();
  let nextModelListId = 0;
  const rows = value => Array.isArray(value) ? value : [];
  const id = value => typeof value === 'string' && value.trim() !== '' && value.length <= 256;
  const scoped = (row, project) => row && (!row.projectId || row.projectId === project);
  const bound = view => !!view.sessionId && view.workspaceBound !== false && view.sessionBound !== false;
  const inRoom = (row, view) => scoped(row, view.projectId) && (!row.sessionId || row.sessionId === view.sessionId);
  function configOf(value) {
    if (!value || !providers.has(value.provider) || !efforts.includes(value.reasoningEffort) ||
        typeof value.model !== 'string' || value.model.length > 160 || /[\x00-\x1f\x7f]/u.test(value.model)) return null;
    return { provider: value.provider, model: value.model.trim(), reasoningEffort: value.reasoningEffort };
  }
  function getBotConfig(botId) {
    if (!id(botId)) return null;
    try { return configOf(JSON.parse(window.localStorage.getItem(prefix + botId))) || { ...defaults }; }
    catch { return { ...defaults }; }
  }
  function node(tag, text, className) {
    const el = document.createElement(tag);
    if (text != null) el.textContent = text;
    if (className) el.className = className;
    return el;
  }
  function button(text, attr, value) {
    const el = node('button', text);
    el.type = 'button';
    el.setAttribute('data-agr-' + attr, value);
    return el;
  }
  function avatar(bot) {
    const initials = bot.name.trim().split(/\s+/).slice(0, 2).map(word => [...word][0]).join('');
    const el = node('span', initials, 'agr-avatar');
    el.setAttribute('aria-hidden', 'true');
    return el;
  }
  function unreadBadge(count) {
    const badge = node('span', String(count), 'agr-unread');
    badge.setAttribute('aria-label', count + ' unread');
    return badge;
  }
  function stateOf(task) {
    if (['verified', 'working', 'waiting'].includes(task?.status)) return task.status;
    if (['running', 'streaming'].includes(task?.status)) return 'working';
    if (['blocked', 'queued', 'delegated', 'pending', 'paused'].includes(task?.status)) return 'waiting';
    return 'idle';
  }
  function roomsOf(view, observed) {
    if (bound(view) && (view.teamMode === 'team' || rows(view.runs).some(run => inRoom(run, view) && run.mode === 'team') ||
        rows(view.tasks).some(task => inRoom(task, view) && (task.delegated || task.parentTaskId)))) observed.add(view.sessionId);
    const rooms = Array.isArray(view.rooms) ? view.rooms : rows(view.sessions).filter(session =>
      session && !session.botId && (session.groupChat === true || session.teamMode === 'team' ||
        observed.has(session.id)));
    return rooms.filter(room => id(room?.id) && scoped(room, view.projectId) && !room.botId && !room.archived);
  }
  function publicMessages(view) {
    // A delegated result's sessionId may identify its child session. The parent
    // projector's timeline is authoritative for membership in the room.
    let messages;
    if (Array.isArray(view.timeline)) {
      messages = view.timeline.filter(item => item?.kind === 'message' && inRoom(item, view)).map(item => item.message);
    } else {
      messages = rows(view.messages).filter(m => inRoom(m, view));
      for (const attempt of rows(view.attempts)) {
        if (!inRoom(attempt, view) || !id(attempt.id) || attempt.status !== 'succeeded' || !attempt.result) continue;
        const agent = rows(view.agents).find(a => inRoom(a, view) && a.runId === attempt.runId && a.taskId === attempt.taskId &&
          a.agentSessionId === attempt.agentSessionId && (!a.attemptId || a.attemptId === attempt.id));
        if (agent) messages.push({ id: 'attempt:' + attempt.id, role: 'assistant', speakerBotId: agent.botId || agent.id,
          text: attempt.result, model: attempt.model?.modelId, reasoningEffort: attempt.model?.thinkingLevel });
      }
    }
    return messages.filter(m => id(m?.id) && scoped(m, view.projectId) &&
      (m.role === 'assistant' || m.role === 'user') && typeof m.text === 'string' && m.text);
  }
  function mount(root, options = {}) {
    const sidebar = root?.querySelector('.ac-sidebar-content');
    const main = root?.querySelector('.ac-conversation-inner');
    if (!sidebar || !main) throw new TypeError('Group chat requires a sidebar and a conversation.');
    mounts.get(root)?.destroy();
    const controller = new AbortController();
    const { signal } = controller;
    const listen = (el, type, fn) => el.addEventListener(type, fn, { signal });
    const roster = node('section', null, 'agr-roster');
    roster.setAttribute('aria-label', 'Research group chat');
    const roomsList = node('div', null, 'agr-rooms');
    const botsList = node('div', null, 'agr-bots');
    const editorSlot = node('div');
    const notice = node('p', '', 'agr-notice');
    notice.setAttribute('role', 'status');
    const oauth = button('Sign in with ChatGPT', 'oauth', 'openai');
    oauth.dataset.authMode = 'chatgpt';
    const authControls = node('div', null, 'agr-auth-controls');
    const environment = node('details', null, 'agr-environment');
    environment.setAttribute('data-agr-antigravity', '');
    environment.append(node('summary', 'Google Antigravity'));
    const checks = node('dl');
    environment.append(checks);
    const setup = node('a', 'Official Antigravity setup');
    setup.href = 'https://antigravity.google/docs/install/';
    setup.target = '_blank'; setup.rel = 'noopener noreferrer';
    environment.append(setup);
    const connections = node('div', null, 'agr-connections');
    connections.append(oauth, authControls, environment);
    const roomsHeading = node('h2', 'Group chat · 단톡방');
    const roomsBlock = node('div', null, 'agr-rooms-block');
    roomsBlock.append(roomsHeading, roomsList);
    roomsBlock.hidden = true;
    const settingsModels = root.querySelector('#ast-panel-models');
    if (settingsModels) {
      settingsModels.append(connections);
      roster.append(roomsBlock, node('h3', 'Agent roster'), botsList, editorSlot, notice);
    } else {
      roster.append(roomsBlock, node('h3', 'Agent roster'), botsList, editorSlot, connections, notice);
    }
    sidebar.prepend(roster);

    const thread = node('section', null, 'agr-thread');
    thread.hidden = true;
    const heading = node('h2');
    const back = button('Back to conversation', 'back', '');
    const header = node('header');
    header.append(heading, back);
    const transcript = node('div', null, 'agr-transcript');
    thread.append(header, transcript);
    main.prepend(thread);
    function revealThread() {
      if (root.dataset.desktopView === 'workspace') {
        const backToChat = root.querySelector('.ac-header-title + button.ac-text-button');
        if (backToChat?.textContent === 'Back to conversation' && !backToChat.hidden) backToChat.click();
      }
      if (root.dataset.leftDrawer === 'true') {
        root.querySelector('#ac-sidebar-collapse')?.click();
        back.focus();
      }
    }

    let view = {}, rooms = [], bots = [], messages = [], selected = null, filter = null, editing = null;
    let pendingRoom = null, roomSignature, botSignature, threadSignature;
    const activity = new Map();
    const reported = new Map();
    const observedRooms = new Set();
    const botById = key => bots.find(bot => bot.id === key);
    const focusRow = (attr, key) => [...roster.querySelectorAll('[data-agr-' + attr + ']')]
      .find(el => el.getAttribute('data-agr-' + attr) === key)?.focus();
    const speaker = m => m.role === 'assistant' ? m.speakerBotId || m.botId : null;
    function closeEditor(restore = false) {
      const previous = editing;
      editing = null;
      editorSlot.replaceChildren();
      if (restore && previous) focusRow('config', previous);
    }
    function edit(botId) {
      if (!botById(botId)) return;
      if (editing === botId) { closeEditor(true); return; }
      editing = botId;
      const saved = getBotConfig(botId);
      const form = node('form', null, 'agr-editor');
      form.setAttribute('data-agr-editor', '');
      form.setAttribute('aria-label', 'Model settings for ' + botById(botId).name);
      function field(label, name, control) {
        const wrapper = node('label', label);
        control.name = name;
        wrapper.append(control);
        form.append(wrapper);
        return control;
      }
      function select(label, name, choices) {
        const el = field(label, name, node('select'));
        for (const [value, title] of choices) {
          const option = node('option', title);
          option.value = value;
          if (value === saved[name]) option.selected = true;
          el.append(option);
        }
        return el;
      }
      form.append(node('strong', botById(botId).name));
      const provider = select('Provider', 'provider', providers);
      const modelPicker = node('select', null, 'agr-model-picker');
      modelPicker.setAttribute('data-agr-model-select', '');
      const pickerWrap = node('label', 'Connected model');
      pickerWrap.append(modelPicker);
      form.append(pickerWrap);
      const model = field('Model ID', 'model', node('input'));
      model.value = saved.model;
      model.maxLength = 160;
      model.placeholder = 'Provider default or custom model ID';
      const suggestions = node('datalist');
      suggestions.id = 'agr-model-options-' + (++nextModelListId);
      model.setAttribute('list', suggestions.id);
      let connectedOpenAiModels = [];
      let connectedLocalModels = [];
      const cachedAuth = window.AthenaChatGptOAuth?.getState?.();
      if (cachedAuth?.logged_in && Array.isArray(cachedAuth.models)) {
        connectedOpenAiModels = cachedAuth.models.filter(id);
        if (provider.value === 'openai' && !model.value && cachedAuth.default_model) {
          model.value = cachedAuth.default_model;
        }
      } else if (root.hasAttribute('data-native-desktop') && provider.value === 'openai') {
        connectedOpenAiModels = ['gpt-6-luna', 'gpt-6.2-astra', 'gpt-5.4', 'gpt-5.3-codex', 'o3', 'o4-mini'];
        if (!model.value) model.value = 'gpt-6-luna';
      }
      function availableModelsFor(prov) {
        const seen = new Set();
        const out = [];
        const add = (mId, label) => {
          if (!id(mId) || seen.has(mId)) return;
          seen.add(mId);
          out.push({ id: mId, label: label || mId });
        };
        if (prov === 'openai') {
          for (const m of connectedOpenAiModels) add(m, m + ' (ChatGPT OAuth)');
        } else if (prov === 'local') {
          for (const m of connectedLocalModels) add(m, m + ' (Local)');
        }
        for (const item of rows(view.models).filter(m => m.provider === prov && id(m.id || m.modelId))) {
          add(item.id || item.modelId, item.label || item.id || item.modelId);
        }
        if (prov === 'gemini' || prov === 'antigravity') {
          for (const m of ['gemini-2.5-pro', 'gemini-2.5-flash']) add(m, m);
        }
        return out;
      }
      function listModels() {
        suggestions.replaceChildren();
        modelPicker.replaceChildren();
        const list = availableModelsFor(provider.value);
        const defOpt = node('option', list.length ? 'Select a connected model…' : 'No connected models detected');
        defOpt.value = '';
        modelPicker.append(defOpt);
        for (const item of list) {
          const choice = node('option');
          choice.value = item.id;
          suggestions.append(choice);
          const opt = node('option', item.label);
          opt.value = item.id;
          if (item.id === model.value) opt.selected = true;
          modelPicker.append(opt);
        }
        pickerWrap.hidden = list.length === 0;
      }
      modelPicker.addEventListener('change', () => {
        if (modelPicker.value) model.value = modelPicker.value;
      });
      model.addEventListener('input', () => {
        const match = [...modelPicker.options].find(o => o.value === model.value);
        modelPicker.value = match ? match.value : '';
      });
      listModels();
      const KNOWN_OPENAI_MODELS = ['gpt-6-luna', 'gpt-6.2-astra', 'gpt-5.4', 'gpt-5.3-codex', 'o3', 'o4-mini'];
      if (window.__TAURI__?.core?.invoke) {
        Promise.resolve(window.__TAURI__.core.invoke('chatgpt_oauth_status'))
          .then(status => {
            if (signal.aborted || editing !== botId) return;
            if (status?.logged_in && Array.isArray(status.models)) {
              const allowed = KNOWN_OPENAI_MODELS.filter(m => status.models.includes(m));
              connectedOpenAiModels = allowed.length ? allowed : [...KNOWN_OPENAI_MODELS];
              const defModel = KNOWN_OPENAI_MODELS.find(m => m === status.default_model) || connectedOpenAiModels[0];
              if (provider.value === 'openai' && !model.value && defModel) {
                model.value = defModel;
              }
              listModels();
            }
          })
          .catch(() => {});
        Promise.resolve(window.__TAURI__.core.invoke('native_list_models'))
          .then(res => {
            if (signal.aborted || editing !== botId) return;
            const list = Array.isArray(res) ? res : (Array.isArray(res?.models) ? res.models : []);
            connectedLocalModels = list.map(m => typeof m === 'string' ? m : (m?.id || m?.name)).filter(id);
            if (provider.value === 'local') listModels();
          })
          .catch(() => {});
      }
      provider.addEventListener('change', () => { model.value = ''; listModels(); });
      form.append(suggestions);
      const effort = select('Reasoning effort', 'reasoningEffort', efforts.map(value => [value, value]));
      const save = node('button', 'Save');
      save.type = 'submit';
      form.append(save, button('Cancel', 'cancel', ''));
      form.addEventListener('submit', event => {
        event.preventDefault();
        if (signal.aborted || editing !== botId || !botById(botId)) return;
        const config = configOf({ provider: provider.value, model: model.value, reasoningEffort: effort.value });
        if (!config) { notice.textContent = 'Choose a provider, model ID and reasoning effort.'; return; }
        try { window.localStorage.setItem(prefix + botId, JSON.stringify(config)); }
        catch { notice.textContent = 'Could not save these settings in local storage.'; return; }
        notice.textContent = 'Saved local model preferences for ' + botById(botId).name + '.';
        closeEditor(true);
        window.dispatchEvent(new CustomEvent('athena:bot-config-changed', { detail: { botId, config } }));
      });
      editorSlot.replaceChildren(form);
      provider.focus();
    }

    function draw() {
      const room = rooms.find(r => r.id === selected);
      if (room && selected === view.sessionId && document.visibilityState !== 'hidden' && !main.closest('[hidden]')) {
        const unread = activity.get(selected)?.unread;
        if (unread) for (const [key, botId] of unread) if (!filter || filter === botId) unread.delete(key);
        if (!filter && reported.has(selected)) reported.get(selected).remaining = 0;
      }
      const roomRows = rooms.map(r => [r.id, r.title || r.name || 'Research conversation',
        Math.max(activity.get(r.id)?.unread.size || 0, reported.get(r.id)?.remaining || 0), r.id === selected && !filter]);
      const botRows = bots.map(bot => {
        const own = bound(view) ? rows(view.tasks).filter(task => inRoom(task, view) &&
          (!task.botRevision || !bot.revision || task.botRevision === bot.revision) &&
          (task.botId === bot.id || bot.taskId === task.id && (!bot.attemptId || bot.attemptId === task.attemptId))) : [];
        const task = own.findLast(t => stateOf(t) === 'working') || own.findLast(t => stateOf(t) === 'waiting') || own.at(-1);
        const status = bound(view) ? stateOf(task || bot) : 'idle';
        const unread = [...(activity.get(view.sessionId)?.unread.values() || [])].filter(key => key === bot.id).length;
        const title = status === 'idle' && task?.title ? 'Last task · ' + task.title : task?.title || (bound(view) && bot.currentTask);
        return [bot.id, bot.name, bot.role, status, title || '', unread, !!room && filter === bot.id];
      });
      const focus = document.activeElement;
      const roomKey = JSON.stringify(roomRows);
      if (roomSignature !== roomKey) {
        roomSignature = roomKey;
        roomsList.replaceChildren(...roomRows.map(([key, title, count, active]) => {
          const el = button(title, 'room', key);
          el.setAttribute('aria-pressed', String(active));
          if (count) el.append(unreadBadge(count));
          return el;
        }));
        if (!rooms.length) roomsList.append(node('p', 'No active research rooms.', 'agr-empty'));
        roomsBlock.hidden = !rooms.length;
        if (focus?.dataset.agrRoom) focusRow('room', focus.dataset.agrRoom);
      }
      const lateSettingsModels = root.querySelector('#ast-panel-models');
      if (lateSettingsModels && connections.parentElement !== lateSettingsModels) {
        lateSettingsModels.append(connections);
      }
      const botKey = JSON.stringify([!!rooms.find(r => r.id === view.sessionId), botRows]);
      if (botSignature !== botKey) {
        botSignature = botKey;
        botsList.replaceChildren(...botRows.map(([key, name, role, status, title, count, active]) => {
          const row = node('div', null, 'agr-bot-row');
          const el = button('', 'bot', key);
          el.disabled = !rooms.some(r => r.id === view.sessionId);
          el.setAttribute('aria-pressed', String(active));
          const copy = node('span', null, 'agr-bot-copy');
          copy.append(node('strong', name), node('small', title || role));
          const state = node('span', status, 'agr-state');
          state.dataset.status = status;
          el.append(avatar({ name }), copy, state);
          if (count) el.append(unreadBadge(count));
          const configure = button('⚙', 'config', key);
          configure.setAttribute('aria-label', 'Model settings for ' + name);
          row.append(el, configure);
          return row;
        }));
        if (!bots.length) botsList.append(node('p', 'No agents reported.', 'agr-empty'));
        if (focus?.dataset.agrConfig) focusRow('config', focus.dataset.agrConfig);
        else if (focus?.dataset.agrBot) focusRow('bot', focus.dataset.agrBot);
      }
      main.classList.toggle('agr-group-open', !!room);
      thread.hidden = !room;
      if (!room) { transcript.replaceChildren(); threadSignature = null; return; }
      heading.textContent = (room.title || room.name || 'Group chat') + (filter ? ' · Messages from ' + botById(filter).name : '');
      const visible = messages.filter(m => !filter || speaker(m) === filter).map(m => {
        const botId = speaker(m), bot = botById(botId);
        const run = rows(view.runs).find(r => r.id === m.runId && r.botId === botId);
        const round = rows(run?.rounds).find(r => r.round === m.round);
        return [m.id, m.role, bot?.name || m.speakerBotName || (botId || 'Assistant'), bot?.role || 'Agent',
          m.model || round?.model || 'Model unreported', m.reasoningEffort || round?.reasoningEffort || 'Effort unreported', m.text];
      });
      const key = JSON.stringify([bound(view), visible]);
      if (threadSignature === key) return;
      threadSignature = key;
      transcript.replaceChildren(...visible.map(([, role, name, badge, model, effort, text]) => {
        const el = node('article', null, 'agr-message');
        const meta = node('header');
        if (role === 'user') meta.append(node('strong', 'You'));
        else meta.append(avatar({ name }), node('strong', name), node('span', badge, 'agr-role'),
          node('span', model, 'agr-model'), node('span', effort, 'agr-effort'));
        el.append(meta, node('p', text));
        return el;
      }));
      if (!visible.length) transcript.append(node('p', bound(view) ? 'No messages yet.' : 'Waiting for this room to connect.', 'agr-empty'));
    }

    function update(next) {
      if (signal.aborted) return;
      next ||= {};
      const previous = view;
      view = next;
      if (previous.projectId !== view.projectId) {
        activity.clear(); reported.clear(); observedRooms.clear(); pendingRoom = selected = filter = null; closeEditor();
      }
      rooms = roomsOf(view, observedRooms);
      const current = rooms.some(room => room.id === view.sessionId);
      const openedPending = current && pendingRoom === view.sessionId;
      if (previous.sessionId !== view.sessionId || !current || openedPending) {
        selected = current && pendingRoom === view.sessionId ? pendingRoom : null;
        if (selected || !rooms.some(r => r.id === pendingRoom)) pendingRoom = null;
        filter = null;
        closeEditor();
      }
      for (const key of activity.keys()) if (!rooms.some(room => room.id === key)) activity.delete(key);
      for (const key of reported.keys()) if (!rooms.some(room => room.id === key)) reported.delete(key);
      for (const room of rooms) {
        const count = room.unreadCount;
        if (!Number.isSafeInteger(count) || count < 0) continue;
        const last = reported.get(room.id);
        reported.set(room.id, { count, remaining: last ? Math.max(0, last.remaining + count - last.count) : count });
      }
      messages = current && bound(view) ? publicMessages(view) : [];
      const source = Array.isArray(view.bots) ? view.bots : bound(view) ? rows(view.agents).filter(a => inRoom(a, view)) : [];
      const byId = new Map();
      for (const bot of source) if (id(bot?.id) && scoped(bot, view.projectId)) {
        const key = id(bot.botId) ? bot.botId : bot.id;
        byId.set(key, { ...bot, id: key, name: id(bot.name) ? bot.name : key, role: bot.profileRole || bot.role || 'Agent' });
      }
      for (const m of messages) {
        const key = speaker(m);
        if (id(key) && !byId.has(key)) byId.set(key, { id: key, name: id(m.speakerBotName) ? m.speakerBotName : key, role: 'Agent' });
      }
      bots = [...byId.values()];
      if (!botById(filter)) filter = null;
      if (editing && !botById(editing)) closeEditor();
      if (current && bound(view)) {
        const old = activity.get(view.sessionId);
        const record = old || { seen: new Set(), unread: new Map() };
        for (const m of messages) {
          if (old && m.role === 'assistant' && !record.seen.has(m.id)) record.unread.set(m.id, speaker(m));
          record.seen.add(m.id);
        }
        activity.set(view.sessionId, record);
      }
      if (!probe) showEnvironment(view.antigravityEnvironment);
      draw();
      if (openedPending) revealThread();
    }
    async function chooseRoom(key) {
      if (!rooms.some(room => room.id === key)) return;
      if (key === view.sessionId) {
        selected = key; filter = pendingRoom = null; draw(); revealThread(); return;
      }
      const open = options.openRoom || window.AthenaApp?.openResearchSession;
      if (!open) { notice.textContent = 'Room switching is unavailable in this host.'; return; }
      pendingRoom = key;
      try {
        const accepted = await open(key);
        if (signal.aborted || (pendingRoom !== key && selected !== key)) return;
        if (pendingRoom === key && options.getSnapshot) update(options.getSnapshot());
        if (accepted === false && pendingRoom === key) {
          pendingRoom = null; notice.textContent = 'The host did not switch rooms.';
        }
        if (selected === key) revealThread();
      } catch {
        if (!signal.aborted && pendingRoom === key) { pendingRoom = null; notice.textContent = 'Could not open this room.'; }
      }
    }

    const adapter = options.adapter;
    let flowId = null, timer, starting = false;
    const endFlow = message => {
      clearTimeout(timer);
      flowId = null;
      starting = false;
      oauth.disabled = false;
      authControls.replaceChildren();
      notice.textContent = message;
    };
    async function cancelHostFlow(key) {
      if (!key || !adapter?.cancelProviderOAuth) return;
      try { await adapter.cancelProviderOAuth(key); } catch { /* The host also expires abandoned flows. */ }
    }
    async function startOAuth() {
      if (starting || flowId) return;
      const app = window.AthenaApp;
      if (app?.openSettings && (document.querySelector('#ast-provider-profiles-slot [data-amp-oauth="openai"]') || !adapter?.startProviderOAuth)) {
        app.openSettings('models');
        const control = document.querySelector('#ast-provider-profiles-slot [data-amp-oauth="openai"]');
        if (control && !control.disabled) control.click();
        else notice.textContent = 'Check ChatGPT sign-in availability in Models & connections.';
        return;
      }
      if (!adapter?.startProviderOAuth) { notice.textContent = 'ChatGPT sign-in requires a connected host.'; return; }
      starting = true;
      oauth.disabled = true;
      notice.textContent = 'Starting ChatGPT sign-in…';
      try {
        const result = await adapter.startProviderOAuth('openai');
        const key = result?.id || result?.flowId;
        if (signal.aborted) { await cancelHostFlow(key); return; }
        if (!id(key)) { endFlow('The host did not return a sign-in flow.'); return; }
        flowId = key;
        let polls = 0;
        async function show(state) {
          if (signal.aborted || flowId !== key) return;
          if (state?.id && state.id !== key) { endFlow('Could not confirm this sign-in flow.'); await cancelHostFlow(key); return; }
          if (state?.status === 'succeeded') { endFlow('Signed in with ChatGPT.'); return; }
          if (['failed', 'cancelled'].includes(state?.status)) { endFlow('ChatGPT sign-in ' + state.status + '.'); return; }
          if (polls++ >= 450) { endFlow('ChatGPT sign-in timed out.'); await cancelHostFlow(key); return; }
          notice.textContent = 'Waiting for ChatGPT sign-in.';
          if (state?.browserReady && adapter.openProviderOAuthBrowser && !authControls.querySelector('[data-agr-browser]')) {
            authControls.prepend(button('Open sign-in in browser', 'browser', ''));
          } else if ((state?.authorizeUrl || state?.authUrl || state?.auth_url) && !authControls.querySelector('a')) {
            const url = new URL(state.authorizeUrl || state.authUrl || state.auth_url);
            if (url.origin === 'https://auth.openai.com' && !url.username && !url.password) {
              const link = node('a', 'Continue to ChatGPT');
              link.href = url.href; link.target = '_blank'; link.rel = 'noopener noreferrer';
              authControls.prepend(link);
            }
          }
          if (adapter.getProviderOAuth) {
            timer = setTimeout(async () => {
              try { await show(await adapter.getProviderOAuth(key)); }
              catch {
                if (!signal.aborted && flowId === key) { endFlow('Could not check sign-in status.'); await cancelHostFlow(key); }
              }
            }, 2000);
          }
        }
        authControls.append(button('Cancel sign-in', 'cancel-auth', ''));
        await show(result);
      } catch { if (!signal.aborted) { const key = flowId; endFlow('Could not start ChatGPT sign-in.'); await cancelHostFlow(key); } }
    }
    function showEnvironment(summary) {
      checks.replaceChildren();
      for (const [field, label, yes] of [
        ['agyInstalled', 'agy CLI', 'Detected'], ['pythonSdkInstalled', 'Python SDK', 'Detected'],
        ['geminiApiKeyConfigured', 'Gemini API key', 'Configured']
      ]) {
        checks.append(node('dt', label), node('dd', summary?.[field] === true ? yes : summary?.[field] === false ? 'Missing' : 'Not checked'));
      }
    }
    const probe = options.getAntigravityEnvironment || adapter?.getAntigravityEnvironment?.bind(adapter);
    async function checkEnvironment() {
      if (!probe) return;
      refresh.disabled = true;
      try {
        const summary = await probe();
        if (!signal.aborted) showEnvironment(summary);
      } catch {
        if (!signal.aborted) { showEnvironment(null); notice.textContent = 'Could not check Antigravity on this host.'; }
      } finally { refresh.disabled = false; }
    }
    const refresh = button('Check installation', 'check', '');
    if (probe) environment.append(refresh);
    showEnvironment(null);
    const handleClick = event => {
      const target = event.target.closest('button');
      if (!target || target.disabled || (!roster.contains(target) && !connections.contains(target))) return;
      if (event.currentTarget === roster && connections.contains(target)) return;
      const d = target.dataset;
      if (d.agrRoom) void chooseRoom(d.agrRoom);
      else if (d.agrBot && botById(d.agrBot)) { pendingRoom = null; selected = view.sessionId; filter = d.agrBot; draw(); revealThread(); }
      else if (d.agrConfig) edit(d.agrConfig);
      else if ('agrCancel' in d) closeEditor(true);
      else if ('agrOauth' in d) void startOAuth();
      else if ('agrCancelAuth' in d) { const key = flowId; endFlow('Stopped waiting for ChatGPT sign-in.'); void cancelHostFlow(key); }
      else if ('agrBrowser' in d && flowId) {
        const key = flowId;
        Promise.resolve().then(() => adapter.openProviderOAuthBrowser(key)).catch(() => {
          if (!signal.aborted) notice.textContent = 'Could not open the sign-in page.';
        });
      } else if ('agrCheck' in d) void checkEnvironment();
    };
    listen(roster, 'click', handleClick);
    listen(connections, 'click', handleClick);
    listen(editorSlot, 'keydown', event => {
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeEditor(true); }
    });
    listen(back, 'click', () => { const key = selected; selected = pendingRoom = filter = null; draw(); focusRow('room', key); });
    listen(document, 'visibilitychange', draw);
    let off;
    const api = Object.freeze({
      update,
      destroy() {
        if (signal.aborted) return;
        controller.abort();
        clearTimeout(timer);
        void cancelHostFlow(flowId);
        flowId = null;
        off?.();
        main.classList.remove('agr-group-open');
        roster.remove(); connections.remove(); thread.remove(); mounts.delete(root); activity.clear();
      }
    });
    mounts.set(root, api);
    update(options.getSnapshot?.() || {});
    off = options.subscribe?.(update);
    void checkEnvironment();
    return api;
  }
  window.AthenaGroupChatRoster = Object.freeze({ mount, getBotConfig });

  // The standalone shells publish an app accessor, but keep their store private.
  // A host with a store can mount explicitly and pass subscribe instead.
  const DEFAULT_NATIVE_BOTS = [
    { id: 'coordinator', name: 'Coordinator', role: 'Research lead & task routing', status: 'idle' },
    { id: 'researcher', name: 'Literature & Data', role: 'Papers, datasets & provenance', status: 'idle' },
    { id: 'cad-matlab', name: 'CAD & MATLAB', role: '3D CAD, MATLAB/Octave & SPICE', status: 'idle' },
    { id: 'browser-agent', name: 'Browser Use', role: 'Web research & PDF capture', status: 'idle' },
    { id: 'reviewer', name: 'Independent QA', role: 'Verification & reproducibility', status: 'idle' },
  ];
  function attachShell() {
    const app = window.AthenaApp;
    const root = document.getElementById('athena-codex');
    if (!root || mounts.has(root)) return;
    if (!app?.getState && !root.hasAttribute('data-native-desktop')) return;
    const team = root.querySelector('#ac-sidebar-team');
    const transcript = root.querySelector('#ac-pi-transcript');
    const projects = root.querySelector('#ac-live-projects');
    if (!root.querySelector('.ac-sidebar-content') || !root.querySelector('.ac-conversation-inner')) return;
    let activeStudyBotId = null;
    function getSnapshot() {
      const state = app?.getState?.() || window.AthenaNativeWorkspaceState?.get?.() || {};
      const view = state.workspace || state;
      const sessions = view.sessions || [...root.querySelectorAll('[data-select-session]')].map(el => ({
        id: el.dataset.selectSession, title: el.title || el.textContent, projectId: view.projectId
      }));
      const domBots = team ? [...team.querySelectorAll('[data-art-bot]')].map(el => {
        const key = el.dataset.artBot;
        const profile = window.AthenaResearchTeam?.BUILTIN_BOTS?.find(bot => bot.id === key);
        return { id: key, name: el.querySelector('strong')?.textContent || key, role: profile?.caption || 'Agent' };
      }) : [];
      const rawBots = (Array.isArray(view.bots) && view.bots.length ? view.bots : null)
        || (domBots.length ? domBots : null)
        || (root.hasAttribute('data-native-desktop') ? DEFAULT_NATIVE_BOTS : undefined);
      const bots = Array.isArray(rawBots) ? rawBots.map(bot => {
        if (!activeStudyBotId) return bot;
        const bid = String(bot.id || '').toLowerCase();
        const bname = String(bot.name || '').toLowerCase().replace(/\s+/g, '-');
        const matches = bid === activeStudyBotId || bname === activeStudyBotId
          || (activeStudyBotId === 'chief' && (bid === 'chief' || bname.startsWith('chief')));
        return matches ? { ...bot, state: 'working' } : bot;
      }) : rawBots;
      // For the hosted shell use only rendered public messages from the bound
      // transcript. The native projector already carries scoped timeline receipts.
      const messages = view.messages || (bound(view) && transcript ? [...transcript.querySelectorAll('.ac-stream-message[data-role]')].map(el => ({
        id: el.dataset.streamKey, role: el.dataset.role, speakerBotId: el.dataset.botId, text: el.querySelector('.ac-stream-text')?.textContent
      })) : []);
      return { ...view, sessions, bots, messages, models: state.piRuntime?.models || view.models };
    }
    mount(root, {
      getSnapshot,
      openRoom(key) {
        if (app?.openResearchSession) return app.openResearchSession(key);
        const control = [...root.querySelectorAll('[data-select-session]')].find(el => el.dataset.selectSession === key);
        if (!control || control.disabled) return false;
        control.click();
      },
      subscribe(update) {
        let frame;
        const scheduleUpdate = () => {
          if (frame != null) return;
          frame = window.requestAnimationFrame(() => { frame = null; update(getSnapshot()); });
        };
        const observer = typeof MutationObserver === 'function' ? new MutationObserver(scheduleUpdate) : null;
        if (observer) {
          for (const host of [team, transcript, projects]) if (host) {
            observer.observe(host, { childList: true, subtree: true, characterData: true });
          }
          // Session changes invalidate the old transcript before its next paint.
          observer.observe(root, { attributes: true, attributeFilter: ['data-session-id','data-project-id'] });
        }
        const onStudyBot = event => {
          const next = event?.detail?.status === 'running' ? (event.detail.activeBotId || null) : null;
          if (next !== activeStudyBotId) {
            activeStudyBotId = next;
            scheduleUpdate();
          }
        };
        window.addEventListener('athena:study-bot-stage', onStudyBot);
        return () => {
          observer?.disconnect();
          window.removeEventListener('athena:study-bot-stage', onStudyBot);
          if (frame != null) window.cancelAnimationFrame(frame);
        };
      }
    });
  }
  window.addEventListener('athena:ready', attachShell, { once: true });
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', attachShell, { once: true });
  else attachShell();
})();
