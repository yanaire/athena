/* Queue one current Workspace snapshot per project across bridge remounts. */
(() => {
  'use strict';
  function connect(invoke, onStatus) {
    const pending = new Map();
    function flush(projectId) {
      const entry = pending.get(projectId);
      if (!entry) return Promise.resolve();
      if (entry.writing) return entry.writing;
      clearTimeout(entry.timer);
      entry.timer = null;
      entry.writing = (async () => {
        while (entry.state) {
          const state = entry.state;
          entry.state = null;
          try { await invoke('workspace_state_save', { projectId, state }); }
          catch (error) {
            entry.state ||= state;
            onStatus(projectId, error);
            throw error;
          }
        }
        pending.delete(projectId);
        onStatus(projectId, null);
      })().finally(() => { entry.writing = null; });
      return entry.writing;
    }
    function queue({ version, projectId, layout, drafts }) {
      const entry = pending.get(projectId) || {};
      const tabs = layout.tabs.map(({ tabId, projectId, kind, resourceRef, pinned, dirty, closable }) =>
        ({ tabId, projectId, kind, resourceRef, pinned, dirty, closable }));
      entry.state = { version, projectId, layout: { ...layout, tabs }, drafts };
      pending.set(projectId, entry);
      if (!entry.timer && !entry.writing) {
        entry.timer = setTimeout(() => { void flush(projectId).catch(() => {}); }, 200);
      }
    }
    async function read(projectId) {
      try {
        await flush(projectId);
        return await invoke('workspace_state_load', { projectId });
      } catch (error) {
        onStatus(projectId, error);
        return pending.get(projectId)?.state || null;
      }
    }
    return Object.freeze({ queue, read, flush });
  }
  window.AthenaNativeWorkspaceState = Object.freeze({ connect });
})();
