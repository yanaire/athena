/* Native menus operate on the same composer and provider selection as the session. */
window.AthenaNativeChatControls = (() => {
  function menu(root, trigger, label) {
    const panel = document.createElement('section');
    panel.className = 'ac-chat-menu';
    panel.setAttribute('popover','auto');
    panel.setAttribute('role','dialog');
    panel.setAttribute('aria-label',label);
    panel.id = trigger.id + '-menu';
    trigger.setAttribute('aria-controls',panel.id);
    trigger.setAttribute('aria-haspopup','dialog');
    trigger.setAttribute('aria-expanded','false');
    root.append(panel);
    function place() {
      if (trigger.getAttribute('aria-expanded') !== 'true') return;
      const rect = trigger.getBoundingClientRect();
      panel.style.left = Math.max(8,Math.min(rect.left,window.innerWidth - panel.offsetWidth - 8)) + 'px';
      panel.style.top = Math.max(8, rect.top - panel.offsetHeight - 6) + 'px';
    }
    trigger.onclick = () => panel.togglePopover();
    panel.addEventListener('toggle', e => {
      trigger.setAttribute('aria-expanded',String(e.newState === 'open'));
      if (e.newState !== 'open') return;
      place(); (panel.querySelector('input') || panel.querySelector('button:not(:disabled)'))?.focus();
    });
    window.addEventListener('resize',place);
    return {panel,place,close:() => panel.hidePopover()};
  }

  function mount(root, {button, node, onChoose, onSettings, readCatalog, onRefresh, attach, removeAttachment, limits, tools, mcp}) {
    const find = sel => root.querySelector(sel);
    const bar = find('.acm-tools'), modelSlot = find('#ac-model-picker-slot'), engineSelect = find('#ac-native-model');
    const send = find('.acm-send'), mode = find('#ac-mode-switcher');
    const icon = (name, glyph) => {
      const el = button('', 'ac-toolbar-button');
      const i = node('i'); i.dataset.lucide = glyph;
      el.append(i); el.setAttribute('aria-label',name); el.title = name;
      return el;
    };
    const add = icon('Add attachment or tool','plus');
    add.id = 'ac-chat-add';
    const addMenu = menu(root,add,'Attachments and tools');
    const mcpAction = button('Run an MCP tool','ac-menu-item');
    const useTools = icon('Side View (Workflow & Tools)','sliders-horizontal');
    useTools.onclick = () => {
      if (window.AthenaSideView?.toggle) {
        window.AthenaSideView.toggle('workflow');
        return;
      }
      if (window.AthenaSideView?.open) {
        window.AthenaSideView.open('workflow');
        return;
      }
      window.dispatchEvent(new CustomEvent('athena:open-side-view', { detail: { tab: 'workflow' } }));
    };
    mcpAction.onclick = mcp;
    for (const action of [attach,removeAttachment,mcpAction,limits]) {
      action.classList.add('ac-menu-item');
      addMenu.panel.append(action);
      action.addEventListener('click',() => addMenu.close(),{capture:true});
    }
    const model = button('Select model','ac-toolbar-button ac-model-trigger');
    model.id = 'native-model-trigger'; model.setAttribute('aria-label','Select model'); model.title = 'Select model';
    const modelName = node('span'); const chevron = node('i'); chevron.dataset.lucide = 'chevron-down';
    model.replaceChildren(modelName,chevron);
    const picker = menu(root,model,'Select model');
    const query = node('input'); query.type = 'search'; query.placeholder = 'Search models'; query.setAttribute('aria-label','Search models');
    const choices = node('div','','ac-model-choices'), info = node('p','','ac-model-info');
    info.setAttribute('role','status');
    const manage = button('Manage models','ac-menu-item'), refresh = button('Refresh models','ac-menu-item');
    manage.onclick = () => { picker.close(); onSettings(); };
    refresh.onclick = async () => { await onRefresh(); await fetchCatalog(); };
    const footer = node('footer'); footer.append(manage,refresh);
    picker.panel.classList.add('ac-model-menu'); picker.panel.append(query,info,choices,footer);
    engineSelect.hidden = true;
    modelSlot.querySelector('button').hidden = true;
    modelSlot.append(model);
    bar.prepend(add,useTools);
    bar.append(mode,modelSlot,send);
    find('.acm-input-row').classList.add('ac-text-row');
    let state = {}, catalog = {}, revision = 0;
    function display() {
      const term = query.value.toLowerCase().trim();
      const selected = state.selected;
      const profile = catalog.profiles?.find(p => p.id === state.activeId);
      const groupLabel = p => {
        const mode = catalog.adapters?.find(a => a.adapterId === (p?.adapterId || state.provider))?.endpointMode;
        if (mode === 'fixed' || mode === 'azure') return 'Cloud';
        if (p?.endpoint) {
          try { const host = new URL(p.endpoint).hostname;
            const local = host === 'localhost' || host === '[::1]' || /^127\.\d+\.\d+\.\d+$/.test(host);
            return local ? 'Local' : 'Remote';
          } catch (_) { return 'Configured'; }
        }
        return mode === 'loopback' ? 'Local' : 'Provider';
      };
      const group = groupLabel(profile) + ' · ' + (profile?.displayName || state.provider || 'Provider');
      const rows = [];
      for (const id of state.models || []) {
        if (!(group + ' ' + id).toLowerCase().includes(term)) continue;
        const item = button('', 'ac-model-choice');
        item.setAttribute('aria-label',id); item.setAttribute('aria-pressed',String(id === selected));
        const desc = catalog.models?.find(m => m.id === id);
        const features = desc ? ['Streaming', desc.supportsTools && 'Tools',desc.supportsReasoningLevel && 'Reasoning',desc.supportsStructuredOutput && 'Structured output',desc.supportsImageInput && 'Images'].filter(Boolean) : [];
        item.append(node('strong',id),node('small',features.join(' · ')));
        if (id === selected) item.append(node('span','✓','ac-model-check'));
        item.disabled = !!state.locked;
        item.onclick = () => { picker.close(); onChoose(id); model.focus(); };
        rows.push(item);
      }
      choices.replaceChildren(node('h3',group),...rows);
      if (!rows.length) choices.append(node('p',term ? 'No matching models.' : 'No models available.'));
      for (const p of catalog.profiles || []) {
        if (p.id === state.activeId || !(p.displayName + ' ' + p.adapterId).toLowerCase().includes(term)) continue;
        choices.append(node('p',groupLabel(p) + ' · ' + p.displayName + ' · Inactive'));
      }
      info.textContent = state.error || (state.loading ? 'Checking provider…' : state.models?.length ? 'Catalog available' : 'Provider returned no available models');
      picker.place();
    }
    async function fetchCatalog() {
      const n = ++revision;
      const next = await readCatalog();
      if (n === revision) { catalog = next; display(); }
    }
    query.oninput = display;
    picker.panel.addEventListener('toggle', e => {
      if (e.newState === 'open') { query.value = ''; display(); void fetchCatalog(); }
    });
    picker.panel.onkeydown = event => {
      if (!['ArrowDown','ArrowUp'].includes(event.key)) return;
      const items = [...choices.querySelectorAll('button:not(:disabled)')];
      if (!items.length) return;
      event.preventDefault();
      const from = items.indexOf(document.activeElement), step = event.key === 'ArrowDown' ? 1 : -1;
      items[(from < 0 ? (step > 0 ? 0 : items.length-1) : (from + step + items.length) % items.length)].focus();
    };
    return {update(next) {
      const changed = state.provider !== next.provider || state.activeId !== next.activeId;
      if (changed) { catalog = {}; revision++; }
      state = next; modelName.textContent = state.selected || 'Select model';
      mcpAction.hidden = !state.canMcp;
      if (model.getAttribute('aria-expanded') === 'true') {
        if (changed) void fetchCatalog();
        if (document.activeElement?.closest('.ac-model-choice') == null) display();
      }
    }};
  }
  return Object.freeze({mount});
})();
