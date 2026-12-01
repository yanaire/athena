/* Project and bot notebooks are read from the selected desktop database. */
(() => {
  'use strict';
  function open({invoke, getContext, openEditor, openEdition, failure}) {
    const initial = getContext();
    if (!initial.projectId || !initial.sessionId) return;
    const element = (tag, text = '') => {
      const node = document.createElement(tag);
      node.textContent = text;
      return node;
    };
    const input = (tag, label, parent) => {
      const container = element('label', label);
      const field = element(tag);
      field.className = 'ac-select'; field.setAttribute('aria-label',label);
      container.append(field); parent.append(container);
      return field;
    };
    const button = (label, parent, action) => {
      const b = element('button', label); b.type = 'button'; b.className = 'art-chip-btn';
      b.addEventListener('click', action); parent.append(b); return b;
    };
    const host = element('section');
    host.className = 'ac-native-knowledge';
    const scope = input('select', 'Notebook', host);
    const addOption = (select, value, label) => {
      const option = element('option', label); option.value = value; select.append(option);
    };
    addOption(scope, '', 'Project');
    for (const bot of initial.bots || []) addOption(scope, bot.id, bot.name);
    scope.value = initial.botId || '';

    const memoryBox = element('fieldset');
    memoryBox.append(element('legend', 'Model context'));
    const memory = input('textarea', 'Operator memory', memoryBox);
    memory.maxLength = 16384; memory.rows = 3;
    const guidance = element('small');
    memoryBox.append(guidance);
    let memoryBase = '';
    const saveMemory = button('Save memory', memoryBox, () => write({kind:'memory', expected:memoryBase, body:memory.value}));
    const savedVersion = element('details');
    savedVersion.append(element('summary','Saved memory changed'));
    const savedText = element('p'); savedVersion.append(savedText);
    button('Use saved memory',savedVersion,() => {memoryBase=state.memory;memory.value=state.memory;controls();});
    memoryBox.append(savedVersion);
    host.append(memoryBox);

    const search = input('input', 'Search notes', host); search.type = 'search';
    const list = element('div'); list.className = 'ac-native-notes-list'; host.append(list);
    const detail = element('article'); detail.className = 'ac-native-note-detail'; host.append(detail);

    const compose = element('fieldset');
    const composeTitle = element('legend','Add a note'); compose.append(composeTitle);
    const title = input('input', 'Note title', compose); title.maxLength = 192;
    const body = input('textarea', 'Note text', compose); body.maxLength = 8192;
    const source = input('select', 'Source edition', compose);
    addOption(source,'','Operator note');
    const more = button('Load project editions',compose,loadSources);
    let edit = null, requestKey = null;
    const add = button('Save note',compose,() => {
      if (!title.value.trim() || !body.value.trim()) { status.textContent='Enter a title and note.'; return; }
      if (edit) {void write({kind:'edit',id:edit.id,revision:edit.revision,title:title.value,body:body.value});return;}
      const fields = {kind:'add',title:title.value,body:body.value,source:editions.get(source.value)||null};
      const signature = JSON.stringify([notebook,fields]);
      if (requestKey?.signature !== signature) requestKey = {signature,id:crypto.randomUUID()};
      void write({...fields,requestId:requestKey.id});
    });
    host.append(compose);
    const status = element('p'); status.setAttribute('role','status'); host.append(status);
    const drafts = new Map(), selections = new Map(), editions = new Map();
    let cursor = null, recordsRequest = 0, sourceRequest = 0, busy = false, state = null, notebook = scope.value;
    const context = () => ({projectId:initial.projectId,sessionId:initial.sessionId,botId:notebook || null});
    const current = () => {
      const live = getContext();
      return host.isConnected && live.projectId === initial.projectId && live.sessionId === initial.sessionId;
    };

    function renderNotes() {
      list.replaceChildren(); detail.replaceChildren();
      if (!state) return;
      const query = search.value.trim().toLocaleLowerCase();
      const matches = state.notes.filter(note => [note.title,note.body,note.sessionName,note.source?.name].join(' ').toLocaleLowerCase().includes(query));
      for (const item of matches) {
        const b = button((item.pinned ? 'Pinned · ' : '') + item.title,list,() => {selections.set(notebook,item.id); renderNotes();});
        b.setAttribute('aria-pressed', String(selections.get(notebook) === item.id));
      }
      if (!matches.length) list.append(element('p', query ? 'No matching notes.' : 'No notes in this notebook.'));
      const note = state.notes.find(item => item.id === selections.get(notebook));
      if (!note) return;
      const recorded = new Date(note.createdAt * 1000).toLocaleString();
      detail.append(element('h3',note.title),element('p',note.body),element('small','Operator · ' + note.sessionName + ' · ' + recorded));
      if (note.source) button('Open ' + note.source.name + ' · v' + note.source.version,detail,() => {
        if (current() && window.AthenaNativeResults.validEdition(note.source,initial.projectId)) openEdition(note.source);
      });
      const pin = button(note.pinned ? 'Unpin note' : 'Pin note',detail,() => write({kind:'pin',id:note.id,revision:note.revision,pinned:!note.pinned}));
      pin.disabled = busy || initial.readOnly;
      const editButton = button('Edit note',detail,() => {
        edit = note; composeTitle.textContent='Edit note'; title.value=note.title;body.value=note.body;
        controls(); title.focus();
      });
      editButton.disabled = busy || initial.readOnly;
    }
    function controls() {
      scope.disabled = busy;
      memory.readOnly = initial.readOnly || busy || !state;
      const changed = state && state.memory !== memoryBase;
      savedVersion.hidden = !changed;
      savedText.textContent = changed ? state.memory : '';
      saveMemory.disabled = memory.readOnly || changed || memory.value === memoryBase;
      compose.disabled = initial.readOnly || busy || !state;
      source.disabled=!!edit;more.disabled=!!edit;
      add.disabled = !title.value.trim() || !body.value.trim();
    }
    function valid(value) {
      return value?.projectId === initial.projectId && value.botId === (notebook || null) &&
        typeof value.memory === 'string' && Array.isArray(value.notes);
    }
    async function read() {
      const token = ++recordsRequest;
      state = null; status.textContent = 'Loading notebook…';
      renderNotes(); controls();
      try {
        const value = await invoke('knowledge_read',context());
        if (token !== recordsRequest || !current()) return;
        if (!valid(value)) throw Error('The host returned a different notebook.');
        state = value;
        const draft = drafts.get(notebook);
        edit=draft?.edit||null;composeTitle.textContent=edit?'Edit note':'Add a note';
        memoryBase = draft?.memory != null ? draft.baseline : state.memory;
        memory.value = draft?.memory ?? state.memory;
        title.value = draft?.title || ''; body.value = draft?.body || ''; source.value = draft?.source || '';
        guidance.textContent = notebook === 'chief' ? 'Used by Chief in this project.' : notebook ? 'Used by this bot in directed conversations.' : 'Used by Chief in this project.';
        status.textContent = ''; renderNotes();
      } catch(error) { if(current()&&token===recordsRequest) status.textContent=failure(error); }
      if(current()&&token===recordsRequest) controls();
    }
    async function write(change) {
      if (!state || busy || !current() || getContext().readOnly) return;
      const token = ++recordsRequest;
      busy = true; controls(); renderNotes();
      try {
        const value = await invoke('knowledge_write',{...context(),change});
        if (!current() || token !== recordsRequest) return;
        if (!valid(value)) throw Error('The host returned a different notebook.');
        state = value;
        if (change.kind === 'add' || change.kind === 'edit') {
          selections.set(notebook, change.kind==='add'?state.notes.find(n=>n.requestId===change.requestId)?.id:change.id);
          edit=null;requestKey=null;composeTitle.textContent='Add a note';
          title.value='';body.value='';source.value='';
        }
        if (change.kind === 'memory' || memory.value === memoryBase) {
          memoryBase=state.memory;memory.value=state.memory;
        }
        status.textContent = 'Saved.';
      } catch(error) {
        if(current()) {
          status.textContent=failure(error);
          if(change.kind==='memory' && error?.code==='knowledge_conflict') {
            const value=await invoke('knowledge_read',context()).catch(()=>null);
            if(current() && token===recordsRequest && valid(value)) state=value;
          }
        }
      }
      finally {busy=false; if(current()){ controls();renderNotes(); }}
    }
    async function loadSources() {
      if (!current() || busy) return;
      const request = ++sourceRequest;
      more.disabled = true;
      try {
        const page = await invoke('publication_list',{projectId:initial.projectId,after:cursor});
        if (!current() || sourceRequest !== request) return;
        for (const edition of page.editions) {
          if (!window.AthenaNativeResults.validEdition(edition, initial.projectId)) continue;
          const key = JSON.stringify([edition.name,edition.version,edition.sha256]);
          if (!editions.has(key)) {editions.set(key,edition);addOption(source,key,edition.name+' · v'+edition.version);}
        }
        cursor = page.nextAfter; more.hidden = !cursor;
        more.textContent = 'Load more editions';
      } catch(error) { if(current()) status.textContent=failure(error); }
      finally {more.disabled=false;}
    }
    scope.addEventListener('change',() => {
      if (state) drafts.set(notebook,{edit,baseline:memoryBase,memory:memory.value===memoryBase?null:memory.value,title:title.value,body:body.value,source:source.value});
      edit=null;notebook=scope.value; search.value=''; memory.value=''; title.value=''; body.value=''; source.value='';
      void read();
    });
    search.addEventListener('input',renderNotes);
    host.addEventListener('input',controls);
    openEditor('Research Knowledge',[host],'Done',async()=>true);
    void read();
  }
  window.AthenaNativeKnowledge = Object.freeze({open});
})();
