/* Cursor-inspired Command Palette (⌘K / Ctrl+K) for Athena Desktop.
 * Surfaces only real, capability-gated workspace actions, inspector tabs,
 * live sessions, research bots, and settings sections.
 */
(() => {
  'use strict';

  const esc = value => String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  }[ch]));
  const icon = name => '<i data-lucide="' + name + '" aria-hidden="true"></i>';

  function mount(root, options = {}) {
    if (!root) return null;
    const controller = new AbortController();
    const { signal } = controller;

    const backdrop = document.createElement('div');
    backdrop.className = 'acp-backdrop';
    backdrop.id = 'ac-command-palette';
    backdrop.hidden = true;
    backdrop.innerHTML = '<div class="acp-dialog" role="dialog" aria-modal="true" aria-label="Command palette">'
      + '<div class="acp-input-row">'
      + icon('search')
      + '<input type="text" id="acp-search-input" class="acp-input" role="combobox" aria-autocomplete="list" aria-expanded="true" aria-controls="acp-results" placeholder="Search commands, conversations, or bots…" autocomplete="off" spellcheck="false">'
      + '<kbd class="acp-kbd">ESC</kbd>'
      + '</div>'
      + '<div class="acp-results" id="acp-results" role="listbox" aria-label="Commands"></div>'
      + '<footer class="acp-footer"><span><kbd>↑↓</kbd> Navigate</span><span><kbd>↵</kbd> Run</span><span><kbd>Esc</kbd> Close</span></footer>'
      + '</div>';
    root.appendChild(backdrop);

    const input = backdrop.querySelector('#acp-search-input');
    const resultsEl = backdrop.querySelector('#acp-results');

    let isOpen = false;
    let destroyed = false;
    let opener = null;
    let activeIndex = 0;
    let currentItems = [];

    function buildCommands() {
      const snap = options.getSnapshot?.() || {};
      const caps = window.AthenaEngineAdapter?.resolveCapabilities
        ? window.AthenaEngineAdapter.resolveCapabilities(snap)
        : { engineKind: snap.mode === 'runtime' ? 'legacy-pi' : 'disconnected', engineLabel: 'Athena Host', connected: snap.mode === 'runtime', multiBotDelegation: snap.mode === 'runtime', mentionRouting: false };

      const list = [
        { id: 'cmd:new-research', group: 'Workspace', label: 'New conversation', hint: 'Start a new conversation', keywords: 'new research thread session chat 새 연구 대화', icon: 'square-pen', run: () => options.newResearch?.() },
        { id: 'cmd:new-project', group: 'Workspace', label: 'New project', hint: 'Projects & workspace isolation', keywords: 'new project folder repo 새 프로젝트', icon: 'folder-plus', run: () => options.newProject?.() },
        { id: 'cmd:inspector-team', group: 'Research Inspector', label: 'Open Team Inspector', hint: 'Participants, roles, approvals', keywords: 'team bots agents approvals 팀 연구팀', icon: 'users', run: () => options.openInspectorTab?.('team') },
        { id: 'cmd:inspector-flow', group: 'Research Inspector', label: 'Open Flow', hint: 'Task graph, dependencies & timeline', keywords: 'flow dag workflow graph timeline 워크플로우 그래프', icon: 'workflow', run: () => options.openInspectorTab?.('flow') },
        { id: 'cmd:inspector-results', group: 'Research Inspector', label: 'Open Results & Artifacts', hint: 'Datasets, charts, verification & files', keywords: 'results artifacts files csv plot 결과 산출물', icon: 'panels-top-left', run: () => options.openInspectorTab?.('results') },
        { id: 'cmd:inspector-tools', group: 'Research Inspector', label: 'Open Tools Directory', hint: 'Browser, Computer Use, Files, MCP, Skills', keywords: 'tools browser files mcp plugins skills computer use 도구', icon: 'wrench', run: () => options.openInspectorTab?.('tools') },
        { id: 'cmd:knowledge', group: 'Workspace', label: 'Open Research Knowledge', hint: 'Project-scoped references & notes', keywords: 'knowledge memory books notes 지식 메모리', icon: 'library', run: () => options.openKnowledge?.() },
        { id: 'cmd:marketplace', group: 'Settings & Tools', label: 'Open Marketplace & Tools', hint: 'MCP servers, Plugins & Skills', keywords: 'marketplace mcp plugins skills extensions 마켓플레이스', icon: 'sparkles', run: () => options.openSettings?.('tools') },
        { id: 'cmd:settings-models', group: 'Settings & Tools', label: 'Models & Provider Connections', hint: 'API keys, OAuth, profiles & per-bot models', keywords: 'models provider openai anthropic gemini ollama api key 모델 설정', icon: 'cpu', run: () => options.openSettings?.('models') },
        { id: 'cmd:settings-execution', group: 'Settings & Tools', label: 'Agents, Execution & Scheduler', hint: 'Queues, steering & recurring schedules', keywords: 'scheduler agents execution queue steering 스케줄 실행', icon: 'clock', run: () => options.openSettings?.('execution') },
        { id: 'cmd:settings-appearance', group: 'Settings & Tools', label: 'Appearance & Theme', hint: 'Light, warm charcoal Dark, text size', keywords: 'theme dark light appearance settings 테마 다크 라이트', icon: 'sun', run: () => options.openSettings?.('appearance') },
        { id: 'cmd:toggle-theme', group: 'Appearance', label: 'Toggle Light / Dark Theme', hint: 'Switch workspace theme immediately', keywords: 'toggle dark light mode 테마 전환 다크모드', icon: 'contrast', run: () => options.toggleTheme?.() },
        { id: 'cmd:toggle-left', group: 'Layout', label: 'Toggle Left Navigation Sidebar', hint: 'Show or collapse Research Navigation', keywords: 'sidebar left toggle collapse 사이드바', icon: 'panel-left', run: () => options.toggleLeft?.() },
        { id: 'cmd:toggle-expand', group: 'Layout', label: 'Toggle Inspector Fullscreen Expand', hint: 'Expand or restore Research Inspector width', keywords: 'fullscreen expand inspector split view 전체화면 확장', icon: 'maximize-2', run: () => options.toggleExpand?.() }
      ];

      const handlers = {
        'cmd:new-research': 'newResearch', 'cmd:new-project': 'newProject',
        'cmd:inspector-team': 'openInspectorTab', 'cmd:inspector-flow': 'openInspectorTab',
        'cmd:inspector-results': 'openInspectorTab', 'cmd:inspector-tools': 'openInspectorTab',
        'cmd:knowledge': 'openKnowledge', 'cmd:marketplace': 'openSettings',
        'cmd:settings-models': 'openSettings', 'cmd:settings-execution': 'openSettings',
        'cmd:settings-appearance': 'openSettings', 'cmd:toggle-theme': 'toggleTheme',
        'cmd:toggle-left': 'toggleLeft', 'cmd:toggle-expand': 'toggleExpand'
      };
      const available = list.filter(item => typeof options[handlers[item.id]] === 'function' &&
        (item.id !== 'cmd:knowledge' || caps.engineKind !== 'native-m1' || snap.capabilities?.researchKnowledge && (snap.sessionId || snap.selectedSessionId)));
      if (snap.capabilities?.code_mode && (snap.sessionId || snap.selectedSessionId) && options.openCodeMode) {
        available.push({id:'cmd:code-mode',group:'Tools',label:'Code Mode',hint:'Run a project analysis',keywords:'analysis python',icon:'code-2',run:options.openCodeMode});
      }
      if (snap.capabilities?.engineeringRuns && (snap.projectId || snap.selectedProjectId) && options.openEngineering) {
        available.push({ id: 'cmd:engineering', group: 'Tools', label: 'Engineering workspace',
          hint: 'Run a project analysis', keywords: 'circuit simulation measurement', icon: 'cpu', run: options.openEngineering });
      }
      // Add live sessions if connected
      const sessions = Array.isArray(snap.sessions) ? snap.sessions : [];
      for (const sess of (options.openSession ? sessions.slice(0, 8) : [])) {
        if (!sess?.id) continue;
        available.push({
          id: 'session:' + sess.id,
          group: 'Sessions',
          label: sess.title || sess.name || 'Untitled session',
          hint: sess.id === snap.sessionId ? 'Active session' : 'Switch session',
          keywords: 'session thread ' + (sess.title || ''),
          icon: 'message-square',
          run: () => options.openSession?.(sess.id)
        });
      }

      // Add Research Team bots
      const bots = typeof options.getBots === 'function' ? options.getBots() : [];
      for (const bot of (options.selectBot ? bots : [])) {
        if (!bot?.id) continue;
        available.push({
          id: 'bot:' + bot.id,
          group: 'Research Team',
          label: 'Focus @' + bot.name,
          hint: caps.mentionRouting ? (bot.caption || 'Direct bot routing') : (bot.caption || 'Bot') + ' · display focus',
          keywords: 'bot mention ' + bot.name + ' ' + (bot.caption || '') + ' ' + (bot.role || ''),
          icon: 'bot',
          run: () => options.selectBot?.(bot.id)
        });
      }

      return available;
    }

    function render(query = '') {
      const q = String(query || '').trim().toLocaleLowerCase();
      const all = buildCommands();
      currentItems = q
        ? all.filter(item => [item.label, item.hint, item.group, item.keywords].join(' ').toLocaleLowerCase().includes(q))
        : all;
      activeIndex = Math.min(activeIndex, Math.max(0, currentItems.length - 1));

      if (!currentItems.length) {
        resultsEl.innerHTML = '<div class="acp-empty">No matching commands for “' + esc(query) + '”.</div>';
        return;
      }

      let html = '';
      let lastGroup = '';
      currentItems.forEach((item, idx) => {
        if (item.group !== lastGroup) {
          lastGroup = item.group;
          html += '<div class="acp-group-label">' + esc(lastGroup) + '</div>';
        }
        const selected = idx === activeIndex;
        html += '<button type="button" role="option" id="acp-opt-' + idx + '" class="acp-item' + (selected ? ' is-active' : '') + '" data-acp-index="' + idx + '" aria-selected="' + selected + '">'
          + '<span class="acp-item-icon">' + icon(item.icon) + '</span>'
          + '<span class="acp-item-copy"><strong>' + esc(item.label) + '</strong><small>' + esc(item.hint) + '</small></span>'
          + '</button>';
      });
      resultsEl.innerHTML = html;
      input.setAttribute('aria-activedescendant', currentItems.length ? 'acp-opt-' + activeIndex : '');
      options.icons?.();
    }

    function open(trigger = null) {
      if (destroyed) return;
      opener = trigger || document.activeElement;
      isOpen = true;
      activeIndex = 0;
      input.value = '';
      backdrop.hidden = false;
      root.dataset.commandPaletteOpen = 'true';
      render('');
      input.focus({ preventScroll: true });
    }

    function close(restoreFocus = true) {
      if (!isOpen) return;
      isOpen = false;
      backdrop.hidden = true;
      delete root.dataset.commandPaletteOpen;
      if (restoreFocus && opener && opener.isConnected && !opener.closest('[hidden]')) {
        opener.focus({ preventScroll: true });
      }
      opener = null;
    }

    function execute(index) {
      const item = currentItems[index];
      if (!item) return;
      close(false);
      try { item.run?.(); } catch (_) { /* caller handles errors */ }
    }

    input.addEventListener('input', () => {
      activeIndex = 0;
      render(input.value);
    }, { signal });

    backdrop.addEventListener('click', event => {
      if (event.target === backdrop) { close(true); return; }
      const btn = event.target.closest('[data-acp-index]');
      if (btn) execute(Number(btn.dataset.acpIndex));
    }, { signal });

    backdrop.addEventListener('keydown', event => {
      if (!isOpen) return;
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); close(true); return; }
      if (event.key === 'Tab') { event.preventDefault(); input.focus(); return; }
      if (!currentItems.length) return;
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        activeIndex = (activeIndex + 1) % currentItems.length;
        render(input.value);
        resultsEl.querySelector('#acp-opt-' + activeIndex)?.scrollIntoView?.({ block: 'nearest' });
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        activeIndex = (activeIndex - 1 + currentItems.length) % currentItems.length;
        render(input.value);
        resultsEl.querySelector('#acp-opt-' + activeIndex)?.scrollIntoView?.({ block: 'nearest' });
      } else if (event.key === 'Enter') {
        event.preventDefault();
        execute(activeIndex);
      }
    }, { signal });

    return Object.freeze({
      open,
      close,
      isOpen: () => isOpen,
      destroy() {
        destroyed = true;
        close(false);
        controller.abort();
        backdrop.remove();
      }
    });
  }

  window.AthenaCommandPalette = Object.freeze({ mount });
})();
