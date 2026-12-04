/* Trusted desktop host. Only AthenaSurfaceSdk creates frames or speaks to guests. */
(() => {
  'use strict';
  const pinOf = item => ({ pluginId: item.manifest.plugin_id, packageSha256: item.packageSha256 });
  const sameGrant = (a, b) => a.grantId === b.grantId && a.scopeDigest === b.scopeDigest;
  const match = (g, capability, scope) => g.capability.capabilityId === capability && g.capability.scope === scope;
  function check(ok, message) { if (!ok) throw new Error(message); }

  function create({ invoke, getProjectId, onSelection }) {
    const mounts = new Set();
    let closed = false;
    function active(projectId) {
      check(!closed && projectId && projectId === getProjectId(), 'The active project changed.');
    }
    async function command(projectId, name, request) {
      active(projectId);
      const args = request === undefined ? { projectId } : { projectId, request };
      const result = await invoke('native_plugin_sdk_' + name, args);
      active(projectId);
      return result;
    }
    function unmount(pluginId, projectId) {
      for (const m of mounts) {
        if (!pluginId || (m.pluginId === pluginId && m.projectId === projectId)) m.dispose();
      }
    }
    async function mountSurface(container, { pin, surfaceId, placement, invocationId }) {
      const projectId = getProjectId();
      const surface = structuredClone({ pin, surfaceId, placement, invocationId });
      const query = () => command(projectId, 'surface_html', surface);
      const snapshot = await query();
      const { manifest, grants, html, artifact } = snapshot;
      check(snapshot.packageSha256 === surface.pin.packageSha256 && manifest.plugin_id === surface.pin.pluginId &&
        !manifest.network_requirements?.length && manifest.surfaces.every(s => !s.csp.connect_domains.length && !s.csp.resource_domains.length),
        'Invalid offline package snapshot.');
      check(artifact?.project === projectId && grants.length, 'Select an approved tool output.');
      for (const m of mounts) if (m.container === container) m.dispose();
      let live = true;
      const report = { projectId, pluginId: manifest.plugin_id, container, dispose };
      // The broker fixes the project, installation and edition. No guest field selects a command or a file.
      const handle = window.AthenaSurfaceSdk.mount(container, {
        plugin: { manifest, html }, placement, surfaceId, getProjectId,
        artifactRef: { projectId, artifactId: artifact.name, version: artifact.version, sha256: artifact.sha256, sizeBytes: artifact.size },
        data: snapshot.data,
        getGrants: (project, id) => live && !closed && project === projectId && id === manifest.plugin_id ? grants : [],
        async readArtifact({ artifactId, version, sha256, offset, length }) {
          const grant = grants.find(g => match(g, 'artifact.read', surfaceId));
          check(live && grant, 'Artifact permission required.');
          const bytes = await command(projectId, 'read_artifact', { surface, grant, artifactId, version, sha256, offset, length });
          check(live, 'Surface closed.');
          return Uint8Array.from(bytes);
        },
        onSelection(selection) {
          // A second panel or process may have revoked/replaced this approval.
          const original = grants.find(g => match(g, 'selection.send', surfaceId));
          void query().then(current => {
            if (!live || !original || !current.grants.some(g => sameGrant(g, original))) return;
            if (current.artifact?.sha256 !== selection.sha256 || current.artifact.name !== selection.artifactId ||
                current.artifact.version !== selection.artifactVersion) return;
            onSelection?.(structuredClone(selection));
          }).catch(() => {});
        }
      });
      function dispose() {
        if (!live) return;
        live = false;
        handle.dispose();
        mounts.delete(report);
      }
      mounts.add(report);
      return Object.freeze({ dispose, resize: handle.resize });
    }

    return Object.freeze({
      discover: () => command(getProjectId(), 'discover'),
      validate: pin => command(getProjectId(), 'validate', pin),
      install: pin => command(getProjectId(), 'install', pin),
      async setEnabled(pin, enabled) {
        const project = getProjectId();
        if (!enabled) unmount(pin.pluginId, project);
        return command(project, 'set_enabled', { pin, enabled });
      },
      async requestPermission(pin) {
        const project = getProjectId();
        const listing = await command(project, 'validate', pin);
        const result = await command(project, 'request_permission', { pin, capabilities: listing.manifest.required_permissions });
        unmount(pin.pluginId, project);
        return result;
      },
      async invokeTool(pin, toolName, args, { invocationId = crypto.randomUUID(), selection = null } = {}) {
        const projectId = getProjectId();
        const listing = await command(projectId, 'validate', pin);
        const grant = listing.installed?.grants.find(g => match(g, 'tool.run', toolName));
        check(grant, 'Approve this tool before running it.');
        return command(projectId, 'invoke', {
          invocationId, projectId, pluginId: pin.pluginId, toolName, arguments: args, grant, selection
        });
      },
      mountSurface,
      uninstall(pin) {
        const project = getProjectId();
        unmount(pin.pluginId, project);
        return command(project, 'uninstall', pin);
      },
      dispose() { closed = true; unmount(); }
    });
  }

  function mount(container, options) {
    const sdk = options.sdk || create(options);
    const list = document.createElement('div');
    const status = document.createElement('p');
    status.setAttribute('role', 'status');
    const fallback = document.createElement('div');
    container.replaceChildren(list, status, fallback);
    let generation = 0;
    let renderedProject;
    function button(parent, label, action) {
      const b = document.createElement('button');
      b.type = 'button';
      b.textContent = label;
      b.onclick = async () => {
        if (options.getProjectId() !== renderedProject) { await refresh(); return; }
        b.disabled = true;
        try { await action(); }
        catch (e) { status.textContent = e.message || String(e); }
        finally { b.disabled = false; }
      };
      parent.append(b);
    }
    function render(item) {
      const pin = pinOf(item);
      const section = document.createElement('section');
      const title = document.createElement('h3');
      title.textContent = pin.pluginId + ' ' + item.manifest.version;
      section.append(title);
      const mutate = async action => { await action(); await refresh(); };
      button(section, 'Validate', async () => {
        const validated = await sdk.validate(pin);
        status.textContent = 'Verified SHA-256 ' + validated.packageSha256;
      });
      const state = item.installed;
      if (!state) button(section, 'Install', () => mutate(() => sdk.install(pin)));
      else {
        button(section, state.enabled ? 'Disable' : 'Enable', () => mutate(async () => {
          await sdk.setEnabled(pin, !state.enabled);
          if (state.enabled) options.onUnavailable?.(pin);
        }));
        if (state.enabled) {
          button(section, 'Review permissions', () => mutate(() => sdk.requestPermission(pin)));
          for (const tool of item.manifest.tools) {
            const label = document.createElement('label');
            label.textContent = tool.name + ' arguments (JSON)';
            const input = document.createElement('textarea');
            input.value = '{}';
            label.append(input);
            section.append(label);
            if (state.grants.some(g => match(g, 'tool.run', tool.name))) {
              button(section, 'Run ' + tool.name, async () => {
                const result = await sdk.invokeTool(pin, tool.name, JSON.parse(input.value));
                await refresh();
                status.textContent = tool.name + ' · ' + result.receipt.status + ' · ' + result.receipt.receiptId;
              });
            }
          }
          if (state.latestInvocation && state.grants.length) {
            for (const s of item.manifest.surfaces) {
              button(section, 'Open ' + s.id + ' in ' + s.placement, () => {
                const request = { pin, surfaceId: s.id, placement: s.placement, invocationId: state.latestInvocation };
                if (s.placement === 'workspace' && options.openWorkspaceSurface) return options.openWorkspaceSurface(request);
                return sdk.mountSurface(options.surfaceContainer?.(s.placement) || fallback, request);
              });
            }
          }
        }
        button(section, 'Uninstall', () => mutate(async () => {
          await sdk.uninstall(pin);
          options.onUnavailable?.(pin);
        }));
      }
      list.append(section);
    }
    async function refresh() {
      const ticket = ++generation;
      renderedProject = options.getProjectId();
      list.replaceChildren();
      status.textContent = '';
      if (!renderedProject) return;
      try {
        const entries = await sdk.discover();
        if (ticket === generation) entries.forEach(render);
      } catch (e) { if (ticket === generation) status.textContent = e.message || String(e); }
    }
    const ready = refresh();
    return Object.freeze({ ready, refresh, sdk, dispose() { generation++; sdk.dispose(); container.replaceChildren(); } });
  }
  window.AthenaNativePluginSdk = Object.freeze({ create, mount, pinOf });
})();
