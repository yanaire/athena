/* Register after the composer and native model controls, before native-desktop mounts them. */
(() => {
  'use strict';
  if (window.AthenaChatGptOAuth) return;
  const invoke = window.__TAURI__?.core?.invoke?.bind(window.__TAURI__.core);
  const root = document.getElementById('athena-codex');
  const q = selector => root?.querySelector(selector);
  const node = (tag, text, cls) => {
    const item = document.createElement(tag);
    if (text != null) item.textContent = text;
    if (cls) item.className = cls;
    return item;
  };
  const strings = values => [...new Set(Array.isArray(values) ? values.filter(s => typeof s === 'string' && s.trim()) : [])];
  const effortsAllowed = ['low', 'medium', 'high', 'xhigh'];
  let account, environment, model = '', effort = '', models = [], efforts = [];
  let busy = false, checking = false, statusError = '', generation = 0;
  let accountCard, environmentCard, badge, modelSelect, effortSelect, login, logout, refreshButton, notice;
  let picker, hostModels, composer, hostBusy = [false], shownScope, selectedOAuthScope;
  let hostStatus = '', statusHidden = false, lastSelection = '';
  const conversations = new Map(), pending = new Set();
  const scope = () => JSON.stringify([root?.dataset.projectId || '', root?.dataset.sessionId || '']);
  const connected = () => account?.logged_in === true && account.account_mode === 'chatgpt';
  const offersOAuth = () => connected() && model && hostModels?.provider === 'ollama';
  const oauthPicker = () => offersOAuth() && (selectedOAuthScope === scope() || !hostModels.models.includes(hostModels.selected));
  const modelLabel = id => hostModels.models.length ? 'ChatGPT · ' + id : id;
  const localLabel = id => 'Ollama · ' + id;
  const modelBlockers = ['Choose a model to begin.', 'Choose a model to send a message.', 'The project model is unavailable.'];
  const plainChat = () => modelBlockers.includes(hostStatus) || ['', 'Local desktop engine', 'Start a conversation in this project.'].includes(hostStatus);
  const fallback = () => oauthPicker() && plainChat() && !hostModels.locked && !busy && !hostBusy[0]
    && q('[aria-label="Execution mode"]')?.value !== 'research' && !q('#ac-composer-slot')?.hidden
    && !q('.ac-draft-file:not([hidden])') && !q('.ac-signal-draft:not(:empty)');
  const detail = () => ({model: model || null, reasoningEffort: effort || null});

  function setOptions(select, values, value) {
    select.replaceChildren(...values.map(s => new Option(s, s)));
    select.value = value;
    select.disabled = !values.length || busy;
  }

  function renderSettings() {
    if (!accountCard) return;
    const signedIn = connected();
    badge.textContent = signedIn ? 'Connected via ChatGPT' : statusError ? 'Status unavailable' : checking && !account ? 'Checking…' : 'Not signed in';
    login.hidden = signedIn;
    logout.hidden = !signedIn;
    login.disabled = !invoke || busy || checking || account?.installed !== true;
    logout.disabled = !invoke || busy || checking;
    refreshButton.disabled = !invoke || busy || checking;
    setOptions(modelSelect, models, model);
    setOptions(effortSelect, efforts, effort);
    notice.textContent = statusError || (!invoke ? 'Open the desktop app to sign in.'
      : busy ? 'Updating ChatGPT sign-in…' : account?.installed === false ? 'Install the Codex CLI to sign in.'
      : account?.account_mode === 'api_key' ? 'Codex is signed in with an API key.'
      : signedIn && !models.length ? 'No models were returned for this account.' : '');
    notice.hidden = !notice.textContent;
    for (const row of environmentCard.querySelectorAll('dd')) {
      const flag = row.dataset.field, value = environment?.[flag];
      row.textContent = typeof value !== 'boolean' ? 'Not checked' : flag === 'gemini_api_key_set'
        ? value ? 'Configured' : 'Not configured' : value ? 'Installed' : 'Not installed';
    }
  }

  function syncPicker() {
    if (!picker || !hostModels) return;
    const use = oauthPicker();
    const key = scope();
    picker.update(offersOAuth() ? {...hostModels, provider:hostModels.models.length ? 'Available models' : 'ChatGPT',
      selected:use ? modelLabel(model) : localLabel(hostModels.selected), models:[...models.map(modelLabel), ...hostModels.models.map(localLabel)],
      loading:false, error:'', locked:busy || pending.has(key) || hostModels.locked} : hostModels);
    const label = q('#native-model-trigger > span');
    if (offersOAuth() && label) label.textContent = use ? [model, effort].filter(Boolean).join(' · ') : hostModels.selected;
    const status = q('#ac-pi-session-status');
    if (status) {
      const clear = use && modelBlockers.includes(hostStatus);
      const text = clear ? '' : hostStatus;
      if (status.textContent !== text) status.textContent = text;
      status.hidden = clear || statusHidden;
    }
    if (key !== shownScope) {
      shownScope = key;
      for (const [id, chat] of conversations) chat.log.hidden = id !== key;
      syncComposer();
    }
  }

  function syncComposer() {
    if (!composer) return;
    if (pending.has(scope())) composer.setBusy(true, 'Waiting for ChatGPT…', {canStop:false});
    else composer.setBusy(...hostBusy);
  }

  function applySelection() {
    renderSettings();
    syncPicker();
    syncComposer();
    const selection = JSON.stringify(detail());
    if (lastSelection !== selection && (model || lastSelection)) {
      window.dispatchEvent(new CustomEvent('athena:chatgpt-model-selected', {detail:detail()}));
      lastSelection = selection;
    }
  }

  async function refresh() {
    if (!invoke) return;
    const request = ++generation;
    checking = true;
    renderSettings();
    const [auth, env] = await Promise.allSettled([invoke('chatgpt_oauth_status'), invoke('antigravity_environment_status')]);
    if (request !== generation) return;
    checking = false;
    statusError = auth.status === 'rejected' ? 'Could not check ChatGPT sign-in. Try refreshing.' : '';
    account = auth.value;
    environment = env.value;
    models = connected() ? strings(account.models) : [];
    efforts = models.length ? strings(account.reasoning_efforts).filter(s => effortsAllowed.includes(s)) : [];
    if (!models.includes(model)) model = (models.includes(account?.default_model) ? account.default_model : models[0]) || '';
    if (!efforts.includes(effort)) effort = (efforts.includes('high') ? 'high' : efforts[0]) || '';
    if (auth.status === 'fulfilled' && !connected()) {
      selectedOAuthScope = undefined;
      for (const {log} of conversations.values()) log.remove();
      conversations.clear();
    }
    applySelection();
  }

  async function authenticate(command) {
    if (busy || !invoke) return;
    busy = true;
    applySelection();
    let failed = false;
    try { await invoke(command); } catch { failed = true; }
    await refresh();
    busy = false;
    if (failed) statusError = command === 'chatgpt_oauth_login' ? 'Sign-in did not complete. Try again.' : 'Sign-out did not complete. Try again.';
    applySelection();
    if (document.activeElement === document.body) (connected() ? logout : login)?.focus();
  }

  function card(id, name) {
    const section = node('section', null, 'anp-card');
    section.id = id;
    const header = node('header', null, 'anp-account-header'), title = node('h3', name);
    title.id = id + '-title';
    section.setAttribute('aria-labelledby', title.id);
    header.append(title);
    section.append(header);
    return section;
  }

  function mountSettings() {
    if (!invoke && !root?.hasAttribute('data-native-desktop')) return;
    const panel = q('#ast-panel-models');
    if (!panel || accountCard?.parentNode === panel) return;
    accountCard = card('anp-chatgpt-account', 'ChatGPT Account (GPT OAuth)');
    badge = node('span', '', 'ast-badge');
    badge.setAttribute('role', 'status');
    accountCard.firstChild.append(badge);
    const fields = node('div', null, 'anp-account-fields');
    const select = (title, change) => {
      const label = node('label'), caption = node('span', title), control = node('select');
      caption.id = title === 'Model' ? 'anp-chatgpt-model-label' : 'anp-chatgpt-effort-label';
      control.setAttribute('aria-labelledby', caption.id);
      control.addEventListener('change', () => { change(control.value); applySelection(); });
      label.append(caption, control);
      fields.append(label);
      return control;
    };
    modelSelect = select('Model', value => {
      if (models.includes(value)) {
        model = value;
        if (offersOAuth()) selectedOAuthScope = scope();
      }
    });
    effortSelect = select('Reasoning effort', value => { if (efforts.includes(value)) effort = value; });
    const actions = node('div', null, 'anp-actions');
    const action = (title, work) => {
      const button = node('button', title);
      button.type = 'button';
      button.addEventListener('click', work);
      actions.append(button);
      return button;
    };
    login = action('Sign in with ChatGPT', () => authenticate('chatgpt_oauth_login'));
    login.className = 'anp-sign-in';
    logout = action('Sign out', () => authenticate('chatgpt_oauth_logout'));
    refreshButton = action('Refresh', refresh);
    notice = node('p', null, 'anp-meta');
    notice.setAttribute('role', 'status');
    accountCard.append(fields, actions, notice);
    environmentCard = card('anp-antigravity', 'Google Antigravity');
    const list = node('dl', null, 'anp-environment');
    for (const [key, name] of [['agy_cli_found','agy CLI'], ['python_sdk_found','google-antigravity Python SDK'], ['gemini_api_key_set','Gemini API key']]) {
      const row = node('div'), value = node('dd');
      value.dataset.field = key;
      row.append(node('dt', name), value);
      list.append(row);
    }
    environmentCard.append(list);
    panel.prepend(accountCard, environmentCard);
    renderSettings();
  }

  async function sendTurn(value) {
    if (!fallback() || pending.has(scope()) || !value.trim()) return;
    const turn = {scope:scope(), model, reasoningEffort:effort || null};
    let chat = conversations.get(turn.scope);
    if (!chat) {
      const log = node('section', null, 'anp-chat-log');
      log.setAttribute('aria-label', 'ChatGPT conversation');
      log.setAttribute('role', 'log');
      const note = root.dataset.sessionId ? 'ChatGPT · History stays in this window'
        : 'Temporary ChatGPT chat · Opening a project or conversation leaves this chat.';
      log.append(node('p', note, 'anp-chat-note'));
      q('.ac-conversation-inner').append(log);
      chat = {log, history:[]};
      conversations.set(turn.scope, chat);
    }
    const {log, history} = chat;
    // The CLI runs each turn independently. Carry only completed exchanges from this conversation.
    const prompt = history.length ? 'Continue this conversation.\n' + JSON.stringify([...history, {role:'user', content:value}]) : value;
    log.querySelector('[role="alert"]')?.remove();
    const message = node('div', value, 'ac-user-message');
    log.append(message);
    pending.add(turn.scope);
    syncComposer();
    syncPicker();
    try {
      const result = await invoke('chatgpt_oauth_chat_turn', {prompt, model:turn.model, reasoningEffort:turn.reasoningEffort});
      if (result?.exit_code !== 0 || typeof result.reply !== 'string' || !result.reply.trim()) throw Error();
      const replyNode = node('div', null, 'ac-response');
      if (window.AthenaMarkdown?.render) replyNode.innerHTML = window.AthenaMarkdown.render(result.reply);
      else replyNode.textContent = result.reply;
      log.append(replyNode);
      history.push({role:'user', content:value}, {role:'assistant', content:result.reply});
      const rootEl = document.getElementById('athena-codex');
      const pid = rootEl?.dataset?.projectId, sid = rootEl?.dataset?.sessionId;
      if (pid && sid) {
        const exportMsgs = history.map(m => ({
          role: m.role,
          content: m.content,
          model: m.role === 'assistant' ? (turn.model || null) : null,
          timestamp: new Date().toISOString(),
        }));
        void invoke('native_sync_chat_history', { projectId: pid, sessionId: sid, messages: exportMsgs }).catch(() => {});
        // Auto-summarize session title on the first turn using the user's selected model.
        if (history.length === 2) {
          const currentLabel = document.querySelector(`[data-select-session="${CSS.escape(sid)}"]`)?.textContent?.trim() || '';
          if (!currentLabel || /^(new conversation|research notes)$/i.test(currentLabel)) {
            const cleanPrompt = value.replace(/^\/research\s+/i, '').trim().replace(/\s+/g, ' ');
            const provisional = cleanPrompt.slice(0, 26) + (cleanPrompt.length > 26 ? '…' : '');
            if (provisional) {
              void invoke('native_rename_session', { projectId: pid, sessionId: sid, name: provisional })
                .then(snap => { window.dispatchEvent(new CustomEvent('athena:session-renamed', { detail: { snapshot: snap } })); })
                .catch(() => {});
            }
            const titlePrompt = `Summarize this user request into one concise sidebar conversation title (8 to 20 characters, same language as the request, no quotes, no trailing period, title only):\n\n${cleanPrompt.slice(0, 400)}`;
            void invoke('chatgpt_oauth_chat_turn', { prompt: titlePrompt, model: turn.model, reasoningEffort: 'low' })
              .then(res => {
                const raw = String(res?.reply || '').split(/\r?\n/)[0].replace(/^["'`#\-\s]+|["'`.\s]+$/g, '').trim();
                const summary = raw.slice(0, 48);
                if (summary.length >= 2) {
                  return invoke('native_rename_session', { projectId: pid, sessionId: sid, name: summary })
                    .then(snap => { window.dispatchEvent(new CustomEvent('athena:session-renamed', { detail: { snapshot: snap } })); });
                }
              })
              .catch(() => {});
          }
        }
      }
      if (turn.scope === scope() && log.isConnected && composer.getValue() === value) composer.setValue('');
    } catch {
      message.remove();
      const error = node('p', 'ChatGPT could not complete this turn. Your draft is available to retry.');
      error.setAttribute('role', 'alert');
      log.append(error);
    } finally {
      pending.delete(turn.scope);
      syncComposer();
      syncPicker();
    }
  }

  // The native shell creates both components privately. Extend their public mount callbacks
  // so Enter, the send button, menu search and keyboard selection keep their usual behavior.
  function bindNative() {
    const originalComposer = window.AthenaComposer, controls = window.AthenaNativeChatControls;
    if (!invoke || !originalComposer || !controls) return;
    window.AthenaComposer = {...originalComposer, mount(slot, options) {
      if (slot.id !== 'ac-composer-slot') return originalComposer.mount(slot, options);
      composer = originalComposer.mount(slot, {...options,
        canSubmit: () => !pending.has(scope()) && (options.canSubmit() || Boolean(fallback())),
        onSubmit: (value, context) => {
          const isResearchMode = root.querySelector('.ac-composer-dock select')?.value === 'research' || /^\/research\b/i.test(String(value || '').trim());
          if (!isResearchMode && fallback() && (selectedOAuthScope === scope() || !options.canSubmit())) return sendTurn(value);
          return options.onSubmit(value, context);
        }
      });
      return {...composer, setBusy(...args) { hostBusy = args; syncComposer(); }};
    }};
    window.AthenaNativeChatControls = {...controls, mount(target, options) {
      picker = controls.mount(target, {...options,
        onChoose(value) {
          if (!offersOAuth()) return options.onChoose(value);
          const local = hostModels.models.find(id => localLabel(id) === value);
          if (local) {
            selectedOAuthScope = undefined;
            return options.onChoose(local);
          }
          const selected = models.find(id => modelLabel(id) === value);
          if (selected) { selectedOAuthScope = scope(); model = selected; applySelection(); }
        },
        readCatalog: () => oauthPicker() ? {} : options.readCatalog(),
        onRefresh: () => oauthPicker() ? refresh() : options.onRefresh()
      });
      return {update(state) {
        hostModels = state;
        const status = q('#ac-pi-session-status');
        hostStatus = status?.textContent || '';
        statusHidden = status?.hidden ?? true;
        syncPicker();
      }};
    }};
  }

  window.AthenaChatGptOAuth = Object.freeze({refresh});
  bindNative();
  function start() { mountSettings(); void refresh(); }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, {once:true});
  else {
    mountSettings();
    if (!accountCard && root && (invoke || root.hasAttribute('data-native-desktop')) && typeof MutationObserver === 'function') {
      const observer = new MutationObserver(() => { mountSettings(); if (accountCard) observer.disconnect(); });
      observer.observe(root, {childList:true, subtree:true});
    }
    void refresh();
  }
})();
