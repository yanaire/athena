/* Published editions returned by the desktop host. A tool receipt does not supply an edition. */
(() => {
  'use strict';
  function mount(host, { invoke, failure }) {
    const container = document.createElement('div');
    container.className = 'art-inspector-scroll ac-native-publications';
    let active = false, state = null;
    const element = (tag, label, className) => {
      const node = document.createElement(tag);
      if (label != null) node.textContent = label;
      if (className) node.className = className;
      return node;
    };
    const control = (name, key, action, disabled = false) => {
      const button = element('button', name, 'ac-text-button cursor-interaction');
      button.type = 'button';
      button.dataset.editionAction = key;
      button.disabled = disabled;
      button.addEventListener('click', action);
      return button;
    };
    const validCursor = cursor => typeof cursor?.name === 'string' && cursor.name.length > 0 &&
      Number.isSafeInteger(cursor.version) && cursor.version > 0;
    const validEdition = (entry, projectId) => validCursor(entry) && entry.project === projectId &&
      typeof entry.media_type === 'string' && typeof entry.sha256 === 'string' && /^[a-f0-9]{64}$/.test(entry.sha256) &&
      Number.isSafeInteger(entry.size) && entry.size >= 0;
    const editionKey = edition => edition.name + '@' + edition.version;
    const editionArgs = edition => ({ projectId: edition.project, name: edition.name, version: edition.version, sha256: edition.sha256 });
    const editionTitle = edition => edition.name + ' · v' + edition.version;

    function render() {
      if (!active || !state) return;
      const focused = document.activeElement?.dataset.editionAction;
      const header = element('header', null, 'art-inspector-head');
      header.append(element('h2', 'Published artifacts'));
      if (state.projectId && state.enabled) header.append(control('Refresh', 'refresh', () => void list(null, []), state.loading));
      const body = [header];
      if (!state.enabled) body.push(element('p', 'Published artifacts are unavailable on this host.', 'art-empty-note'));
      else if (!state.projectId) body.push(element('p', 'Select a project to view its published artifacts.', 'art-empty-note'));
      else if (!state.entries.length && !state.error) body.push(element('p', state.loading ? 'Loading published artifacts…' : 'No published artifacts in this project.', 'art-empty-note'));
      if (state.entries.length) {
        const list = element('ul', null, 'ac-native-edition-list');
        for (const edition of state.entries) {
          const key = editionKey(edition);
          const item = element('li');
          const meta = [edition.media_type, edition.size + ' bytes', edition.run ? 'Published run' : 'Project publication'].join(' · ');
          const actions = element('div', null, 'ac-native-edition-actions');
          const reader = control('Read', 'read:' + key, () => void read(edition), state.reading === key || state.loading);
          reader.setAttribute('aria-label', 'Read ' + editionTitle(edition));
          const saver = control('Save…', 'save:' + key, () => void save(edition), state.saving || state.loading);
          saver.setAttribute('aria-label', 'Save ' + editionTitle(edition));
          actions.append(reader, saver);
          item.append(element('strong', editionTitle(edition)), element('p', meta, 'art-mini-meta'), actions);
          list.append(item);
        }
        body.push(list);
      }
      if (state.previous.length || state.next) {
        const controls = element('div', null, 'ac-native-edition-actions');
        if (state.previous.length) controls.append(control('Previous page', 'previous', () => void list(state.previous.at(-1), state.previous.slice(0, -1)), state.loading));
        if (state.next) controls.append(control('Next page', 'next', () => void list(state.next, [...state.previous, state.after]), state.loading));
        body.push(controls);
      }
      if (state.preview) {
        const { receipt, text, truncated } = state.preview;
        const preview = element('section', null, 'ac-native-edition-preview');
        preview.append(element('h3', editionTitle(receipt)), element('p', 'Verified SHA-256', 'art-mini-meta'), element('code', receipt.sha256));
        if (typeof text === 'string') preview.append(element('pre', text));
        else preview.append(element('p', 'Edition verified. Save a copy to open this format.', 'art-empty-note'));
        if (truncated) preview.append(element('p', 'Preview limited to 64 KiB.', 'art-mini-meta'));
        body.push(preview);
      }
      if (state.error || state.message) {
        const status = element('p', state.error || state.message, 'art-empty-note');
        status.setAttribute('role', state.error ? 'alert' : 'status');
        body.push(status);
      }
      container.replaceChildren(...body);
      if (focused) [...container.querySelectorAll('button:not([disabled])')].find(button => button.dataset.editionAction === focused)?.focus({ preventScroll: true });
    }

    async function list(after, previous) {
      const scope = state;
      if (!scope.projectId || !scope.enabled || scope.loading) return;
      scope.loading = true;
      scope.readRequest++;
      scope.reading = null;
      scope.preview = null;
      scope.error = '';
      scope.message = '';
      render();
      try {
        const response = await invoke('publication_list', { projectId: scope.projectId, after });
        if (!Array.isArray(response?.editions) || response.editions.length > 32 ||
          !response.editions.every(entry => validEdition(entry, scope.projectId)) ||
          (response.nextAfter != null && !validCursor(response.nextAfter))) throw new Error('The desktop engine returned an invalid publication page.');
        scope.entries = response.editions;
        scope.next = response.nextAfter ?? null;
        scope.after = after;
        scope.previous = previous;
      } catch (error) {
        scope.error = failure(error);
      } finally {
        scope.loading = false;
        if (scope === state) render();
      }
    }

    async function read(edition) {
      const scope = state;
      const request = ++scope.readRequest;
      scope.reading = editionKey(edition);
      scope.preview = null;
      scope.message = '';
      scope.error = '';
      render();
      try {
        const preview = await invoke('publication_read', editionArgs(edition));
        if (!validEdition(preview?.receipt, scope.projectId) || editionKey(preview.receipt) !== editionKey(edition) ||
          preview.receipt.sha256 !== edition.sha256 || preview.receipt.size !== edition.size ||
          (preview.text !== null && typeof preview.text !== 'string')) throw new Error('The desktop engine returned an invalid verified edition.');
        if (scope.readRequest === request) scope.preview = preview;
      } catch (error) {
        if (scope.readRequest === request) scope.error = failure(error);
      } finally {
        if (scope.readRequest === request) { scope.reading = null; if (scope === state) render(); }
      }
    }

    async function save(edition) {
      const scope = state;
      scope.saving = true;
      scope.error = '';
      scope.message = '';
      render();
      try {
        const saved = await invoke('publication_save', editionArgs(edition));
        if (saved === true) scope.message = editionTitle(edition) + ' saved.';
        else if (saved !== false) throw new Error('The desktop engine did not confirm the save.');
      } catch (error) {
        scope.error = failure(error);
      } finally {
        scope.saving = false;
        if (scope === state) render();
      }
    }

    return Object.freeze({
      show(projectId, enabled) {
        const changed = !state || state.projectId !== projectId || state.enabled !== enabled;
        const wasActive = active;
        active = true;
        if (host.firstElementChild !== container) {
          host.replaceChildren(container);
          delete host.dataset.signature;
        }
        if (changed) {
          state = { projectId, enabled, entries: [], next: null, after: null, previous: [], readRequest: 0, error: '', message: '' };
          if (enabled && projectId) { void list(null, []); return; }
        }
        if (changed || !wasActive || !container.firstElementChild) render();
      },
      hide() { active = false; }
    });
  }
  window.AthenaNativeResults = Object.freeze({ mount });
})();
