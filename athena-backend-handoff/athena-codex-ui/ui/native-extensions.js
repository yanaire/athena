/* Native project settings reuse the declarative extension panel. */
(() => {
  'use strict';

  function mount(root, { invoke, icons, onUseSkill }) {
    const nav = root.querySelector('#ac-inspector-nav');
    const tab = document.createElement('button');
    tab.type = 'button';
    tab.className = 'cursor-interaction';
    tab.dataset.inspectorTab = 'skills';
    tab.setAttribute('aria-pressed', 'false');
    tab.textContent = 'Skills';
    tab.hidden = true;
    nav.append(tab);

    const slot = document.createElement('div');
    slot.className = 'ac-inspector-slot ac-native-extensions';
    slot.hidden = true;
    root.querySelector('#ac-inspector-tools-slot').after(slot);
    let access = false, role = null;
    let workspace = {};
    const change = (projectId, expectedRevision, change) => invoke('extension_change', { projectId, expectedRevision, change });
    const panel = window.AthenaExtensions.mount(slot, {
      icons, onUseSkill, skillsOnly: true,
      getWorkspace: () => workspace,
      canUseSkill: skill => Boolean(workspace.sessionId && skill.roles?.includes(role)),
    });
    const service = {
      getExtensions: projectId => invoke('extension_snapshot', { projectId }),
      installPlugin: (projectId, manifest, revision) => change(projectId, revision, { action: 'install', manifest }),
      setPluginEnabled: (projectId, pluginId, enabled, revision) => change(projectId, revision, { action: 'pluginEnabled', pluginId, enabled }),
      setSkillEnabled: (projectId, skillId, enabled, revision) => change(projectId, revision, { action: 'skillEnabled', skillId, enabled }),
      removePlugin: (projectId, pluginId, revision) => change(projectId, revision, { action: 'remove', pluginId }),
    };

    return {
      sync({ available, open, project, sessionId, role: nextRole }) {
        tab.hidden = !available;
        slot.hidden = !available || !open;
        const accessChanged = access !== (available && open);
        const roleChanged = role !== nextRole;
        role = nextRole;
        access = available && open;
        workspace = { projectId: project?.id, projects: project ? [project] : [], sessionId };
        if (accessChanged && !access) panel.setService(null);
        panel.setWorkspace();
        if (accessChanged && access) panel.setService(service);
        else if (access && roleChanged) panel.render();
      },
      refresh() {
        if (access) void panel.refresh();
      }
    };
  }

  window.AthenaNativeExtensions = Object.freeze({ mount });
})();
