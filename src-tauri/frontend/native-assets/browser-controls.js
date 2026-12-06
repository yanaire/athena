(() => {
  'use strict';
  const byId = id => document.getElementById(id);
  const tabs = byId('tabs'), address = byId('url'), issue = byId('issue');
  let selected, revision = 0;
  function button(label, title, action) {
    const control = document.createElement('button');
    control.type = 'button';
    control.textContent = label;
    control.title = title;
    control.setAttribute('aria-label',title);
    control.onclick = () => command(action);
    return control;
  }
  async function command(action) {
    const current = ++revision;
    try {
      const state = await window.__TAURI__.core.invoke('native_browser_control', {action});
      if (current !== revision) return;
      const active = state.tabs.find(tab => tab.id === state.active);
      const focusKey = tabs.contains(document.activeElement) ? document.activeElement.dataset.key : '';
      const rows = state.tabs.map(tab => {
        const row = document.createElement('div');
        row.className = 'tab';
        if (active?.id === tab.id) row.setAttribute('aria-current','page');
        const title = tab.title || tab.address || 'New tab';
        const select = button(title,title,{kind:'select',id:tab.id});
        const close = button('×','Close '+title,{kind:'close',id:tab.id});
        select.dataset.key = tab.id; close.dataset.key = 'close-'+tab.id;
        row.append(select,close);
        return row;
      });
      tabs.replaceChildren(...rows);
      if (focusKey) Array.from(tabs.querySelectorAll('button')).find(b => b.dataset.key === focusKey)?.focus();
      if (document.activeElement !== address || selected !== state.active || action.kind === 'navigate') address.value = active?.address || '';
      selected = state.active;
      for (const id of ['back','reload','url','go']) byId(id).disabled = !active;
      issue.hidden = true;
      if (action.kind === 'new') address.focus();
    } catch (error) {
      if (current !== revision) return;
      issue.textContent = error?.message || String(error);
      issue.hidden = false;
      issue.onclick = () => { issue.hidden = true; address.focus(); };
    }
  }
  for (const [id,kind] of [['back','back'],['new','new'],['chat','conversation'],['reload','reload']]) byId(id).onclick = () => command({kind});
  byId('location').onsubmit = event => { event.preventDefault(); command({kind:'navigate',address:address.value}); };
  window.__TAURI__.event.listen('athena-browser-changed', () => command({kind:'list'})).then(() => command({kind:'list'}));
})();
