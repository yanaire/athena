/* Native provider settings. The desktop host owns validation and credentials. */
(() => {
  'use strict';

  const AUTH = { none: 'No credential', api_key: 'API key', env_var: 'Host environment variable', oauth_official_unavailable: 'OAuth unavailable' };
  const STATUS = { configured: 'Configured', missing: 'Key missing', expired: 'Key expired', revoked: 'Key revoked', unavailable: 'Unavailable', not_required: 'No key required' };
  const FEATURES = [['supportsTools', 'Tools'], ['supportsReasoningLevel', 'Reasoning levels'], ['supportsStructuredOutput', 'Structured output'], ['supportsImageInput', 'Image input']];

  function mount(slot, { invoke, mutate, getContext, failure }) {
    slot.innerHTML = `
      <div class="anp" hidden>
        <header class="ast-section-heading"><h2>Provider profiles</h2><p>The active provider supplies models for this workspace. Each project selects its own model.</p></header>
        <div class="anp-grid">
          <label>Provider profile<select class="ams-input" data-anp-profile></select></label>
          <div class="anp-actions">
            <button type="button" class="ams-button cursor-interaction" data-anp-new>New profile</button>
            <button type="button" class="ams-button cursor-interaction" data-anp-load>Refresh profiles</button>
          </div>
        </div>
        <p class="anp-meta" data-anp-summary></p>
        <div class="anp-actions" data-anp-management hidden>
          <button type="button" class="ams-button cursor-interaction" data-anp-edit>Edit profile</button>
          <button type="button" class="ams-button cursor-interaction" data-anp-activate>Activate profile</button>
          <button type="button" class="ams-button cursor-interaction" data-anp-remove>Remove profile</button>
        </div>
        <div class="anp-confirm" data-anp-confirm hidden>
          <p data-anp-confirm-copy></p>
          <div class="anp-actions">
            <button type="button" class="ams-button cursor-interaction" data-anp-confirm-action></button>
            <button type="button" class="ams-button cursor-interaction" data-anp-confirm-cancel>Cancel</button>
          </div>
        </div>
        <form class="anp-card" data-anp-edit-form hidden>
          <h3 data-anp-form-title></h3>
          <div class="anp-grid">
            <label>Provider adapter<select class="ams-input" data-anp-adapter required></select></label>
            <label>Profile name<input class="ams-input" data-anp-name maxlength="80" autocomplete="off" required></label>
            <label data-anp-endpoint-field>API base URL<input class="ams-input" type="url" data-anp-endpoint maxlength="2048" autocomplete="off" autocapitalize="none" spellcheck="false" aria-describedby="anp-endpoint-note"></label>
            <label data-anp-auth-field>Authentication<select class="ams-input" data-anp-auth aria-describedby="anp-auth-note"></select></label>
            <label data-anp-origin-field>Approved key origin<input class="ams-input" type="url" data-anp-origin maxlength="2048" autocomplete="off" autocapitalize="none" spellcheck="false" aria-describedby="anp-endpoint-note"></label>
            <label data-anp-env-field>Environment variable name<input class="ams-input" data-anp-env maxlength="128" autocomplete="off" autocapitalize="none" spellcheck="false" aria-describedby="anp-auth-note"></label>
          </div>
          <p class="anp-meta" id="anp-endpoint-note"></p>
          <p class="anp-meta" id="anp-auth-note"></p>
          <p class="anp-meta" data-anp-key-change>Changing the adapter, API base, approved origin or authentication clears the saved key.</p>
          <div class="anp-actions">
            <button type="submit" class="ams-button cursor-interaction" data-anp-save>Save profile</button>
            <button type="button" class="ams-button cursor-interaction" data-anp-cancel>Cancel editing</button>
          </div>
        </form>
        <section class="anp-card" data-anp-credentials aria-labelledby="anp-credential-title" hidden>
          <h3 id="anp-credential-title">Credentials</h3>
          <p class="anp-meta" data-anp-credential-status></p>
          <p class="anp-meta" data-anp-oauth-note></p>
          <form data-anp-key-form hidden>
            <label>API key<input class="ams-input" type="password" data-anp-key required maxlength="8192" autocomplete="off" autocapitalize="none" spellcheck="false" aria-describedby="anp-key-note"></label>
            <p class="anp-meta" id="anp-key-note">The desktop host stores the key. Only credential status is displayed after saving.</p>
            <div class="anp-actions">
              <button type="submit" class="ams-button cursor-interaction" data-anp-save-key>Save key</button>
              <button type="button" class="ams-button cursor-interaction" data-anp-revoke>Revoke saved key</button>
            </div>
          </form>
        </section>
        <section class="anp-card" data-anp-models aria-labelledby="anp-model-title">
          <h3 id="anp-model-title">Connection and models</h3>
          <div class="anp-actions">
            <button type="button" class="ams-button cursor-interaction" data-anp-test>Test connection</button>
            <button type="button" class="ams-button cursor-interaction" data-anp-discover>Discover models</button>
          </div>
          <form data-anp-model-form hidden>
            <div class="anp-grid">
              <label>Discovered model<select class="ams-input" data-anp-model required></select></label>
              <label data-anp-level-field hidden>Reasoning level<select class="ams-input" data-anp-level></select></label>
            </div>
            <p class="anp-meta" data-anp-model-meta></p>
            <p class="anp-meta" data-anp-model-scope></p>
            <div class="anp-actions"><button type="submit" class="ams-button cursor-interaction" data-anp-select>Use for this project</button></div>
          </form>
        </section>
        <p class="anp-notice" role="status" data-anp-status></p>
        <p class="anp-notice anp-error" role="alert" data-anp-error></p>
      </div>`;
    const root = slot.firstElementChild;
    const q = name => root.querySelector('[data-anp-' + name + ']');
    const profileSelect = q('profile'), editForm = q('edit-form'), adapterSelect = q('adapter'), authSelect = q('auth');
    const endpoint = q('endpoint'), origin = q('origin'), env = q('env'), key = q('key');
    const modelSelect = q('model'), levelSelect = q('level');
    let catalog = [], profiles = [], discovered = null, editing = null, confirmation = null;
    let loaded = false, busy = false, open = false;
    const profile = () => profiles.find(item => item.id === profileSelect.value);
    const adapter = id => catalog.find(item => item.adapterId === id);
    function activeId() {
      const selectedId = getContext().activeProfileId;
      return selectedId === undefined ? profiles.find(item => item.isActive)?.id ?? null : selectedId;
    }
    const pin = () => ({ profileId: profile()?.id ?? null, revision: profile()?.revision ?? null });
    const model = () => discovered?.find(item => item.id === modelSelect.value);
    const authRequired = item => item?.authMode === 'oauth_official_unavailable' || (item?.authMode === 'api_key' && !item.hasCredential);
    const levels = () => model()?.supportsReasoningLevel && Array.isArray(model().reasoningLevels) ? model().reasoningLevels : [];
    const copy = (element, value) => { if (element.textContent !== value) element.textContent = value; };
    const message = (text, error = false) => {
      copy(q('status'), error ? '' : text);
      copy(q('error'), error ? text : '');
    };
    const clearSecret = () => { key.value = ''; };
    const clearDiscovery = () => { discovered = null; modelSelect.replaceChildren(); levelSelect.replaceChildren(); };
    const canUseModel = () => getContext().project && getContext().modelSelection && (profile()?.id ?? null) === activeId();

    function render() {
      const current = profile(), { available, providerId, project, locked } = getContext();
      const saved = Boolean(current), active = current?.id === activeId();
      root.hidden = !available;
      q('management').hidden = !saved || Boolean(editing);
      q('confirm').hidden = !confirmation;
      editForm.hidden = !editing;
      q('credentials').hidden = !saved || Boolean(editing);
      q('key-form').hidden = current?.authMode !== 'api_key' || Boolean(confirmation);
      q('models').hidden = Boolean(editing);
      q('model-form').hidden = !discovered?.length;
      q('level-field').hidden = !levels().length || !saved || !canUseModel();
      copy(q('summary'), !loaded ? '' : current ? [adapter(current.adapterId)?.displayName || current.adapterId, current.endpoint, active ? 'Active' : 'Inactive'].filter(Boolean).join(' · ')
        : activeId() ? 'The desktop uses the launcher configuration when no saved profile is active.'
          : [providerId || 'ollama', 'Active', profiles.length ? '' : 'No saved profiles'].filter(Boolean).join(' · '));
      copy(q('credential-status'), current ? [AUTH[current.authMode], current.authMode === 'none' ? '' : STATUS[current.credentialStatus], current.apiKeyEnv].filter(Boolean).join(' · ') : '');
      copy(q('oauth-note'), adapter(current?.adapterId)?.oauthNote || '');
      copy(q('model-scope'), !project ? 'Create or select a project to use a model.' : !canUseModel() ? 'Activate this provider profile to select a model for the project.'
        : !saved && levels().length ? 'Save and activate a provider profile to choose a reasoning level.' : 'Project · ' + project.name);
      for (const control of root.querySelectorAll('button, input, select')) control.disabled = busy;
      profileSelect.disabled ||= !loaded || Boolean(editing);
      q('new').disabled ||= !catalog.length || Boolean(editing) || locked;
      q('load').disabled ||= Boolean(editing);
      for (const name of ['edit', 'activate', 'remove', 'confirm-action', 'save', 'save-key', 'revoke', 'select']) q(name).disabled ||= locked;
      q('activate').disabled ||= active || authRequired(current);
      q('revoke').disabled ||= !current?.hasCredential;
      q('test').disabled ||= !loaded || (!saved && Boolean(activeId())) || authRequired(current);
      q('discover').disabled ||= q('test').disabled;
      q('select').disabled ||= !canUseModel() || !model();
    }

    async function run(progress, work, secret = false) {
      if (busy) return;
      const focused = document.activeElement;
      busy = true;
      message(progress);
      render();
      try { message(await work()); }
      catch (error) {
        if (error?.code === 'provider_credential_cleanup') {
          editing = null;
          confirmation = null;
          clearDiscovery();
          try {
            profiles = await invoke('list_provider_profiles');
            syncProfiles();
          } catch (_) { loaded = false; }
          message('The provider change was saved. Athena will retry removing the old key file on restart.', true);
        } else {
          message(secret ? 'The desktop host could not save the key. Check this profile and try again.' : failure(error), true);
        }
      } finally {
        busy = false;
        render();
        if (open && getContext().available && document.activeElement === document.body) {
          const next = focused?.closest('.anp') && !focused.closest('[hidden]') && !focused.disabled ? focused : profileSelect;
          next.focus({ preventScroll: true });
        }
      }
    }

    function syncProfiles(selection = profileSelect.value) {
      profileSelect.replaceChildren(new Option('Launcher configuration', ''), ...profiles.map(item => new Option(item.displayName, item.id)));
      profileSelect.value = profiles.some(item => item.id === selection) ? selection : '';
    }

    function updateProfile(value) {
      if (profiles.some(item => item.id === value.id)) profiles = profiles.map(item => item.id === value.id ? value : item);
      else profiles.push(value);
      syncProfiles(value.id);
    }

    function updateCredential(current, { revision, hasCredential, credentialStatus }) {
      updateProfile({ ...current, revision, hasCredential, credentialStatus });
    }

    async function load() {
      await run('Loading provider profiles…', async () => {
        const selection = loaded ? profileSelect.value : null;
        [catalog, profiles] = await Promise.all([invoke('provider_catalog'), invoke('list_provider_profiles')]);
        loaded = true;
        clearSecret();
        clearDiscovery();
        confirmation = null;
        syncProfiles(selection ?? activeId());
        return '';
      });
    }

    function syncForm() {
      const spec = adapter(adapterSelect.value);
      const needsOrigin = ['custom', 'azure'].includes(spec?.endpointMode) && ['api_key', 'env_var'].includes(authSelect.value);
      const needsEnv = authSelect.value === 'env_var';
      q('endpoint-field').hidden = spec?.endpointMode === 'fixed';
      q('auth-field').hidden = spec?.apiKey === 'none';
      q('origin-field').hidden = !needsOrigin;
      q('env-field').hidden = !needsEnv;
      endpoint.required = !q('endpoint-field').hidden;
      origin.required = needsOrigin;
      env.required = needsEnv;
      env.placeholder = spec?.apiKeyEnvDefault || '';
      copy(root.querySelector('#anp-endpoint-note'), needsOrigin ? 'Approve the HTTPS origin of the API base, including the port when specified. Omit the path from the origin.'
        : spec?.endpointMode === 'fixed' ? spec.defaultEndpoint || 'This adapter uses the provider’s official endpoint.'
          : spec?.endpointMode === 'loopback' ? 'Enter the API base of the local server.' : 'Enter the full API base, including its API path.');
      copy(root.querySelector('#anp-auth-note'), [needsEnv ? spec?.apiKeyEnvDefault ? 'Use ' + spec.apiKeyEnvDefault + ' in the desktop host’s environment.' : 'Use the credential binding already configured in the desktop launcher.' : '', spec?.oauthNote].filter(Boolean).join(' '));
    }

    function syncAdapter(selectedAuth) {
      const spec = adapter(adapterSelect.value);
      const choices = spec?.apiKey === 'none' ? ['none'] : ['api_key', 'env_var'];
      if (spec?.apiKey === 'optional') choices.unshift('none');
      if (selectedAuth === 'oauth_official_unavailable') choices.push(selectedAuth);
      authSelect.replaceChildren(...choices.map(value => new Option(AUTH[value], value)));
      if (choices.includes(selectedAuth)) authSelect.value = selectedAuth;
      syncForm();
    }

    function edit(current) {
      editing = { id: current?.id ?? null, revision: current?.revision ?? null };
      confirmation = null;
      clearSecret();
      copy(q('form-title'), current ? 'Edit provider profile' : 'New provider profile');
      q('key-change').hidden = current?.authMode !== 'api_key' || !current.hasCredential;
      adapterSelect.replaceChildren(...catalog.map(item => new Option(item.displayName, item.adapterId)));
      adapterSelect.value = current?.adapterId || catalog[0].adapterId;
      q('name').value = current?.displayName || '';
      endpoint.value = current?.endpoint ?? adapter(adapterSelect.value)?.defaultEndpoint ?? '';
      origin.value = current?.apiKeyOrigin || '';
      env.value = current?.apiKeyEnv || '';
      syncAdapter(current?.authMode);
      message('');
      render();
      (current ? q('name') : adapterSelect).focus();
    }

    function syncModel() {
      const selected = model(), { project } = getContext();
      const efforts = levels();
      levelSelect.replaceChildren(new Option('Provider default', ''), ...efforts.map(value => new Option(value, value)));
      const level = selected && project?.model === selected.id ? project.reasoningLevel : null;
      if (efforts.includes(level)) levelSelect.value = level;
      copy(q('model-meta'), selected ? [...FEATURES.filter(([flag]) => selected[flag]).map(([, label]) => label),
        selected.contextWindow ? new Intl.NumberFormat().format(selected.contextWindow) + ' tokens of context' : ''].filter(Boolean).join(' · ') : '');
      render();
    }

    function confirm(kind) {
      confirmation = kind;
      const removing = kind === 'remove';
      copy(q('confirm-copy'), removing ? 'Remove this profile and any key saved for it?' : 'Revoke the key saved for this profile?');
      copy(q('confirm-action'), removing ? 'Confirm removal' : 'Confirm revocation');
      clearSecret();
      render();
      q('confirm-action').focus();
    }

    q('new').addEventListener('click', () => edit());
    q('load').addEventListener('click', load);
    q('edit').addEventListener('click', () => edit(profile()));
    q('cancel').addEventListener('click', () => { editing = null; message(''); render(); (profile() ? q('edit') : q('new')).focus(); });
    q('remove').addEventListener('click', () => confirm('remove'));
    q('revoke').addEventListener('click', () => confirm('revoke'));
    q('confirm-cancel').addEventListener('click', () => {
      const prior = q(confirmation);
      confirmation = null;
      render();
      prior.focus();
    });
    q('confirm-action').addEventListener('click', () => void run('Updating provider profile…', async () => {
      const current = profile();
      if (confirmation === 'remove') {
        await mutate('remove_provider_profile', pin());
        profiles = profiles.filter(item => item.id !== current.id);
        syncProfiles(activeId());
      } else {
        updateCredential(current, await mutate('revoke_provider_key', pin()));
      }
      const removed = confirmation === 'remove';
      confirmation = null;
      clearDiscovery();
      return removed ? 'Provider profile removed.' : 'Saved key revoked.';
    }));
    profileSelect.addEventListener('change', () => { confirmation = null; clearSecret(); clearDiscovery(); message(''); render(); });
    adapterSelect.addEventListener('change', () => {
      endpoint.value = adapter(adapterSelect.value)?.defaultEndpoint || '';
      origin.value = '';
      env.value = '';
      syncAdapter();
    });
    authSelect.addEventListener('change', syncForm);
    editForm.addEventListener('submit', event => {
      event.preventDefault();
      if (!editing || q('save').disabled) return;
      const draft = { ...editing, adapterId: adapterSelect.value, displayName: q('name').value.trim(), authMode: authSelect.value,
        endpoint: endpoint.required ? endpoint.value.trim() : null, apiKeyOrigin: origin.required ? origin.value.trim() : null,
        apiKeyEnv: env.required ? env.value.trim() : null };
      if (!draft.displayName) { message('Enter a profile name.', true); q('name').focus(); return; }
      void run('Saving provider profile…', async () => {
        updateProfile(await mutate('save_provider_profile', { profile: draft }));
        editing = null;
        clearDiscovery();
        return 'Provider profile saved.';
      });
    });
    q('key-form').addEventListener('submit', event => {
      event.preventDefault();
      if (q('save-key').disabled) return;
      const apiKey = key.value;
      clearSecret();
      if (!apiKey || /\s|[\x00-\x1f\x7f]/u.test(apiKey)) { message('Enter an API key without whitespace.', true); key.focus(); return; }
      void run('Saving API key…', async () => {
        const current = profile();
        updateCredential(current, await mutate('set_provider_key', { ...pin(), apiKey, expiresAt: null }));
        clearDiscovery();
        return 'API key saved.';
      }, true);
    });
    q('activate').addEventListener('click', () => void run('Activating provider profile…', async () => {
      const selected = profile().id;
      await mutate('activate_provider_profile', pin());
      profiles = await invoke('list_provider_profiles');
      syncProfiles(selected);
      return 'Provider profile activated.';
    }));
    q('test').addEventListener('click', () => void run('Testing provider connection…', async () => {
      const { modelCount } = await invoke('test_provider_connection', pin());
      return 'Connection succeeded. ' + modelCount + (modelCount === 1 ? ' model returned.' : ' models returned.');
    }));
    q('discover').addEventListener('click', () => void run('Discovering provider models…', async () => {
      clearDiscovery();
      discovered = await invoke('discover_provider_models', pin());
      modelSelect.replaceChildren(...discovered.map(item => new Option(item.id, item.id)));
      const selected = getContext().project?.model || profile()?.defaultModel;
      if (discovered.some(item => item.id === selected)) modelSelect.value = selected;
      syncModel();
      return discovered.length ? discovered.length + (discovered.length === 1 ? ' model discovered.' : ' models discovered.') : 'The provider returned no models.';
    }));
    modelSelect.addEventListener('change', syncModel);
    q('model-form').addEventListener('submit', event => {
      event.preventDefault();
      if (q('select').disabled) return;
      const projectId = getContext().project.id, selected = model().id;
      void run('Selecting project model…', async () => {
        if (profile()) {
          const reasoningLevel = levels().includes(levelSelect.value) ? levelSelect.value : null;
          await mutate('select_provider_model', { ...pin(), projectId, model: selected, reasoningLevel });
          profiles = await invoke('list_provider_profiles');
          syncProfiles();
        } else await mutate('select_model', { projectId, model: selected });
        return 'Project model selected.';
      });
    });

    return {
      update(nextOpen) {
        const entering = nextOpen && !open;
        if (open && !nextOpen) {
          clearSecret();
          if (!busy) confirmation = null;
        }
        open = nextOpen;
        render();
        if (open && getContext().available && !busy && !editing && (entering || (!loaded && !q('error').textContent))) void load();
      }
    };
  }

  window.AthenaNativeProviderSettings = Object.freeze({ mount });
})();
