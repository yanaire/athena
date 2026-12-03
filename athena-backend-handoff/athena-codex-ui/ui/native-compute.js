/* Project-owned Devices, Settings and Execution Panel controls for native compute. */
(() => {
  'use strict';

  function mount({ devices, settings, execution }, { projectId, signal, invoke, workspace }) {
    const node = (tag, text) => {
      const el = document.createElement(tag);
      if (text != null) el.textContent = text;
      return el;
    };
    const sections = [devices, settings, execution].map(host => {
      const section = node('section');
      host.append(section);
      return section;
    });
    const [devicePanel, settingsPanel, jobPanel] = sections;
    let closed = false, timer, job, published, generation = 0, targetList = [];
    function ensure() {
      if (closed || signal?.aborted || workspace.projectId !== projectId) throw Error('Compute project closed.');
    }
    async function call(name, args = {}) {
      ensure();
      const result = await invoke('native_compute_' + name, { ...args, projectId });
      ensure();
      return result;
    }
    function scoped(value) {
      if (value?.projectId !== projectId) throw Error('Foreign compute response.');
      return value;
    }
    function field(host, label, name, value = '') {
      const wrap = node('label', label), input = node('input');
      input.name = name;
      input.value = value;
      wrap.append(input);
      host.append(wrap);
      return input;
    }
    function select(host, label, name, options) {
      const wrap = node('label', label), el = node('select');
      el.name = name;
      for (const [value, text] of options) {
        const option = node('option', text);
        option.value = value;
        el.append(option);
      }
      wrap.append(el);
      host.append(wrap);
      return el;
    }
    function action(host, title, id, run) {
      const button = node('button', title);
      button.type = 'button';
      button.dataset.computeAction = id;
      button.onclick = async () => {
        if (button.disabled || closed) return;
        button.disabled = true;
        try { ensure(); await run(); }
        catch (e) { if (!closed) message.textContent = e.message || String(e); }
        finally { button.disabled = false; }
      };
      host.append(button);
      return button;
    }

    devicePanel.append(node('h3', 'Compute devices'));
    const picker = select(devicePanel, 'Target', 'target', []);
    const connection = node('output'), environment = node('pre');
    devicePanel.append(connection, environment);
    const selected = () => targetList.find(t => t.registration.targetId === picker.value);
    function targetId() {
      const id = selected()?.registration.targetId;
      if (!id) throw Error('Select a compute target.');
      return id;
    }
    const badge = origin => ({
      RealSlurmCluster: 'Real Slurm cluster · execution pending',
      RealRemoteSsh: 'Real SSH · execution pending',
      SimulatedFixture: 'Simulated Slurm fixture',
      LocalDirect: 'Direct local process'
    })[origin];
    function paintTarget() {
      const t = selected();
      connection.textContent = t ? [badge(t.origin), t.connection, t.fingerprint].filter(Boolean).join(' · ') : 'No target registered';
      environment.textContent = '';
      pinPanel.hidden = !t?.registration.endpoint;
      pinLine.value = fingerprint.value = '';
    }
    picker.onchange = paintTarget;
    async function list(preferred) {
      const result = await call('list_targets');
      if (!Array.isArray(result)) throw Error('Invalid compute target list.');
      targetList = result.map(scoped);
      const id = preferred || picker.value;
      picker.replaceChildren(...targetList.map(t => {
        const option = node('option', t.registration.targetId);
        option.value = t.registration.targetId;
        return option;
      }));
      const value = targetList.find(t => t.registration.targetId === id) || targetList[0];
      if (value) picker.value = value.registration.targetId;
      paintTarget();
    }
    action(devicePanel, 'Refresh devices', 'list', () => list());
    action(devicePanel, 'Discover environment', 'discover', async () => {
      const id = targetId();
      let probe;
      try { probe = await call('discover_environment', { targetId: id }); }
      finally { if (!closed && picker.value === id) await list(id); }
      if (picker.value !== id) return;
      if (scoped(probe.target).registration.targetId !== id) throw Error('Wrong discovery target.');
      environment.textContent = [probe.platform, probe.architecture, ...probe.gpuDevices,
        probe.schedulerAvailable ? 'Scheduler tools present' : 'Scheduler tools unavailable'].join(' · ');
    });

    settingsPanel.append(node('h3', 'Register compute target'));
    const name = field(settingsPanel, 'Target ID', 'targetId');
    const kind = select(settingsPanel, 'Target type', 'kind', [
      ['LocalCpu', 'Local CPU'], ['LocalGpu', 'Local GPU'], ['RemoteSsh', 'Remote SSH'],
      ['SlurmCluster', 'Slurm cluster'], ['Fixture', 'Simulated Slurm fixture']
    ]);
    const remoteFields = node('fieldset');
    settingsPanel.append(remoteFields);
    const host = field(remoteFields, 'SSH host', 'host'), user = field(remoteFields, 'SSH user', 'user');
    const port = field(remoteFields, 'Port', 'port', '22'), root = field(remoteFields, 'Remote workspace root', 'remoteRoot');
    const remote = () => ['RemoteSsh', 'SlurmCluster'].includes(kind.value);
    kind.onchange = () => { remoteFields.hidden = !remote(); };
    kind.onchange();
    action(settingsPanel, 'Register target', 'register', async () => {
      const fixture = kind.value === 'Fixture';
      const registration = { targetId: name.value.trim(), kind: fixture ? 'SlurmCluster' : kind.value, fixture,
        endpoint: remote() ? { host: host.value.trim(), user: user.value.trim(), port: Number(port.value), remoteRoot: root.value.trim() } : null };
      const target = scoped(await call('register_target', { registration }));
      await list(target.registration.targetId);
    });
    const pinPanel = node('fieldset');
    pinPanel.hidden = true;
    pinPanel.append(node('legend', 'Approve the selected SSH host'));
    settingsPanel.append(pinPanel);
    const pinLine = field(pinPanel, 'Exact known_hosts record', 'knownHosts');
    const fingerprint = field(pinPanel, 'SHA-256 fingerprint confirmed with the operator', 'fingerprint');
    action(pinPanel, 'Approve this host key', 'approve', async () => {
      const id = targetId();
      scoped(await call('approve_host_key', { targetId: id, knownHosts: pinLine.value.trim(), fingerprint: fingerprint.value.trim() }));
      if (picker.value === id) await list(id);
    });

    jobPanel.append(node('h3', 'Clock sampling job'));
    const jobId = field(jobPanel, 'Job ID', 'jobId', crypto.randomUUID());
    const samples = field(jobPanel, 'Samples', 'samples', '1000');
    const interval = field(jobPanel, 'Sample interval (ms)', 'intervalMs', '0');
    const status = node('output'), stdout = node('pre'), stderr = node('pre'), message = node('output');
    message.setAttribute('role', 'status');
    const quota = field(jobPanel, 'Approved download limit (bytes)', 'approvedBytes', '1048576');
    const key = 'athena:compute:last-job:' + projectId;
    try { jobId.value = window.localStorage?.getItem(key) || jobId.value; } catch { /* Optional session convenience. */ }
    function clearJob() {
      clearTimeout(timer);
      generation++;
      job = published = null;
      status.textContent = stdout.textContent = stderr.textContent = '';
      open.hidden = true;
    }
    jobId.oninput = clearJob;
    const current = (id, version) => !closed && jobId.value === id && generation === version;
    function accept(row, id, version) {
      if (!current(id, version)) return false;
      if (scoped(row).jobId !== id) throw Error('Wrong compute job.');
      job = row;
      status.textContent = [id, badge(row.origin), row.state, row.resultSha256, row.resultBytes == null ? '' : row.resultBytes + ' bytes']
        .filter(Boolean).join(' · ');
      return true;
    }
    async function observe(command) {
      clearTimeout(timer);
      const id = jobId.value, version = ++generation;
      const row = await call(command, { jobId: id });
      if (!accept(row, id, version)) return;
      const logs = await call('job_logs', { jobId: id });
      if (!accept(logs.job, id, version)) return;
      stdout.textContent = logs.stdout;
      stderr.textContent = logs.stderr;
      if (job.state === 'Running') timer = setTimeout(() => {
        observe('job_status').catch(e => { if (!closed) message.textContent = e.message; });
      }, 300);
    }
    action(jobPanel, 'New job ID', 'new', () => { clearJob(); jobId.value = crypto.randomUUID(); });
    action(jobPanel, 'Submit sampling job', 'submit', async () => {
      clearJob();
      const id = jobId.value, version = generation;
      try { window.localStorage?.setItem(key, id); } catch { /* The visible ID also supports recovery. */ }
      const row = await call('submit_job', { request: { jobId: id, targetId: targetId(),
        samples: Number(samples.value), intervalMs: Number(interval.value) } });
      if (accept(row, id, version)) await observe('job_status');
    });
    action(jobPanel, 'Refresh progress and logs', 'status', () => observe('job_status'));
    action(jobPanel, 'Cancel job', 'cancel', () => observe('cancel_job'));
    action(jobPanel, 'Reconnect to job', 'reconnect', () => observe('reconnect'));
    jobPanel.append(status, node('h4', 'Standard output'), stdout, node('h4', 'Standard error'), stderr);
    action(jobPanel, 'Download verified result', 'download', async () => {
      if (job?.jobId !== jobId.value || job.state !== 'Completed') throw Error('Select a completed job.');
      const { jobId: id, resultSha256: sha256, resultBytes: size } = job;
      const approvedBytes = Number(quota.value), version = generation;
      if (!Number.isSafeInteger(approvedBytes) || size > approvedBytes) throw Error('Result exceeds the approved byte limit.');
      let previous = -1;
      while (current(id, version)) {
        const part = scoped(await call('download_result', { jobId: id, sha256, approvedBytes }));
        if (!current(id, version)) return;
        if (part.jobId !== id || !Number.isSafeInteger(part.offset) || part.offset <= previous || part.offset > size)
          throw Error('Invalid download checkpoint.');
        previous = part.offset;
        message.textContent = 'Downloaded ' + part.offset + ' of ' + size + ' bytes';
        if (part.receipt) {
          const r = part.receipt;
          if (part.offset !== size || r.project !== projectId || r.sha256 !== sha256 || r.size !== size ||
              !r.name || !Number.isSafeInteger(r.version) || r.version < 1) throw Error('Publication receipt mismatch.');
          published = r;
          open.hidden = false;
          return;
        }
      }
    });
    const open = action(jobPanel, 'Open result in Workspace', 'open', () => {
      if (!published || published.project !== projectId) throw Error('No verified result.');
      const { name, version, sha256 } = published;
      return workspace.onOpenSurfaceTab({ projectId, name, version, sha256 }, { receipt: published });
    });
    open.hidden = true;
    jobPanel.append(message);
    function destroy() {
      closed = true;
      clearTimeout(timer);
      for (const section of sections) section.remove();
      signal?.removeEventListener('abort', destroy);
    }
    signal?.addEventListener('abort', destroy, { once: true });
    return Object.freeze({ ready: list(), destroy });
  }
  window.AthenaNativeCompute = Object.freeze({ mount });
})();
