// The Browser Use / Workflow drawer supplies the mount point.
(() => {
  'use strict';

  async function invoke(command, payload) {
    const core = window.__TAURI__?.core;
    if (!core?.invoke) throw new Error('Open the Athena desktop app to check permissions.');
    return core.invoke(command, payload);
  }

  const status = () => invoke('computer_use_status');
  const resolveRoute = (toolName, installedPlugins = []) =>
    invoke('computer_use_resolve_route', {toolName, installedPlugins});
  const primaryApps = ['MATLAB', 'FreeCAD', 'KiCad', 'LTspice'];
  let moveControls;

  function element(tag, text, className) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (className) node.className = className;
    return node;
  }

  function option(value, label = value) {
    const node = element('option', label);
    node.value = value;
    return node;
  }

  function field(label, control, name) {
    control.name = name;
    const wrapper = element('label', label);
    wrapper.append(control);
    return wrapper;
  }

  function button(label) {
    const node = element('button', label);
    node.type = 'button';
    return node;
  }

  function mountControls(container) {
    if (moveControls) return moveControls(container);

    const card = element('section');
    card.style.cssText = 'display:grid;gap:12px;min-width:0;padding:14px;border:1px solid var(--sv-line,#ddd);border-radius:10px';
    const title = 'Approved-App Computer Use Fallback';
    card.setAttribute('aria-label', title);
    const heading = element('h3', title);
    heading.style.margin = '0';
    const permissions = element('div', null, 'sv-note');
    permissions.setAttribute('role', 'status');
    const refresh = button('Refresh');
    const toolbar = element('div', null, 'sv-tools');
    toolbar.append(refresh);

    const app = element('select');
    app.append(...primaryApps.map(name => option(name)), option('custom', 'Custom Approved App'));
    app.value = primaryApps[0];
    const custom = element('select');
    const customField = field('Custom approved app', custom, 'customApp');
    const action = element('select');
    for (const [key, label] of [
      ['capture', 'Capture window'], ['focus_app', 'Focus app'], ['click', 'Click'],
      ['type', 'Type text'], ['hotkey', 'Send shortcut'], ['wait', 'Wait']
    ]) action.append(option(key, label));
    action.value = 'capture';
    const x = element('input'), y = element('input'), ms = element('input');
    for (const control of [x, y, ms]) {
      control.type = 'number';
      control.min = '0';
      control.step = '1';
      control.value = '0';
    }
    ms.max = '3000';
    ms.value = '500';
    const text = element('input');
    text.type = 'text';
    text.maxLength = 1000;
    text.autocomplete = 'off';
    const hotkey = element('select');
    const navigation = ['Left', 'Right', 'Up', 'Down', 'Home', 'End', 'PageUp', 'PageDown'];
    const macKeys = [...navigation, 'Escape', 'Backspace', 'Delete', 'Shift+Left', 'Shift+Right',
      'Shift+Up', 'Shift+Down', 'Command+A', 'Command+C', 'Command+F', 'Command+S', 'Command+Z', 'Command+Shift+Z'];
    const units = element('p', '', 'sv-note');
    const fields = [
      ['click', field('X from window left', x, 'x')], ['click', field('Y from window top', y, 'y')],
      ['wait', field('Wait (ms)', ms, 'ms')], ['type', field('Text to type', text, 'text')],
      ['hotkey', field('Shortcut', hotkey, 'hotkey')]
    ];
    const inputs = element('div');
    inputs.style.cssText = 'display:grid;gap:8px;grid-template-columns:repeat(auto-fit,minmax(min(100%,155px),1fr))';
    inputs.append(field('Approved engineering app', app, 'app'), customField, field('Action', action, 'action'),
      ...fields.map(([, wrapper]) => wrapper));
    for (const control of [app, custom, action, x, y, ms, text, hotkey]) {
      control.style.cssText = 'display:block;width:100%;min-height:34px;box-sizing:border-box;margin-top:3px';
    }

    const approval = element('input');
    approval.type = 'checkbox';
    approval.name = 'approval';
    const approvalLabel = element('label');
    approvalLabel.append(approval, ' Approve this step');
    const run = button('Run step'), stop = button('Emergency Stop'), resume = button('Resume controls');
    run.className = 'sv-primary';
    stop.style.cssText = 'background:#a61b26;color:white;border-color:#a61b26;font-weight:700';
    const buttons = element('div', null, 'sv-row');
    buttons.style.flexWrap = 'wrap';
    buttons.append(run, stop, resume);
    const message = element('p', '', 'sv-status');
    message.setAttribute('role', 'status');

    const preview = element('img');
    preview.style.cssText = 'width:100%;height:auto;border-radius:6px';
    const figure = element('figure');
    figure.style.margin = '0';
    figure.hidden = true;
    const caption = element('figcaption', '', 'sv-note');
    figure.append(preview, caption);
    const log = element('ol', null, 'sv-list');
    log.setAttribute('aria-label', 'SHA-256 action receipts');
    card.append(heading, permissions, toolbar, inputs, units, approvalLabel, buttons, message, figure,
      element('strong', 'SHA-256 action receipts'), log);

    let report, approvedApps = [], busy = false, checking = false, stopped = false, stopping = false;
    let approvedStep = '', observedWindow = '';
    const target = () => app.value === 'custom' ? custom.value : app.value;

    function params() {
      if (action.value === 'click') return {x: x.value === '' ? NaN : Number(x.value), y: y.value === '' ? NaN : Number(y.value)};
      if (action.value === 'type') return {text: text.value};
      if (action.value === 'wait') return {ms: ms.value === '' ? NaN : Number(ms.value)};
      if (action.value === 'hotkey') return {keys: hotkey.value.toLowerCase().split('+')};
      return {};
    }
    const stepKey = () => JSON.stringify([target(), action.value, params(), observedWindow]);

    function update() {
      const ready = report?.enabled_for_approved_apps === true && report.requires_user_approval === true
        && (report.os !== 'darwin' || (report.screen_recording_ready === true && report.accessibility_ready === true));
      const editable = !busy && !stopped && !checking;
      for (const control of [app, custom, action, x, y, ms, text, hotkey]) control.disabled = !editable;
      customField.hidden = app.value !== 'custom';
      for (const [name, wrapper] of fields) wrapper.hidden = action.value !== name;
      units.hidden = action.value !== 'click';
      units.textContent = report?.os === 'win32' ? 'Coordinates use window pixels.' : 'Coordinates use window points.';
      const values = params();
      const valid = Object.values(values).every(v => typeof v !== 'number' || (Number.isSafeInteger(v) && v >= 0))
        && (action.value !== 'wait' || values.ms <= 3000)
        && (action.value !== 'type' || (values.text.length > 0 && values.text.length <= 1000));
      approval.disabled = !(ready && editable && valid && approvedApps.includes(target()));
      run.disabled = approval.disabled || !approval.checked || approvedStep !== stepKey();
      refresh.disabled = checking || busy || stopping;
      stop.disabled = stopped;
      resume.hidden = !stopped;
      resume.disabled = busy || stopping;
    }

    function disarm() {
      approval.checked = false;
      approvedStep = '';
    }

    function clearPreview() {
      observedWindow = '';
      figure.hidden = true;
      preview.removeAttribute('src');
    }

    async function check() {
      if (checking || busy || stopping) return;
      checking = true;
      report = null;
      disarm();
      permissions.textContent = 'Checking desktop permissions…';
      update();
      try {
        report = await status();
        if (report.emergency_stopped === true && !stopped) {
          stopped = true;
          clearPreview();
          message.textContent = 'Emergency stop active.';
        }
        approvedApps = Array.isArray(report.default_approved_apps)
          ? report.default_approved_apps.filter(name => typeof name === 'string') : [];
        const extras = approvedApps.filter(name => !primaryApps.includes(name));
        custom.replaceChildren(...extras.map(name => option(name)));
        if (extras.length) custom.value = extras[0];
        const state = ready => ready === true ? 'ready' : 'unavailable';
        const backends = Array.isArray(report.backends) ? report.backends.join(', ') : '';
        const mac = report.os === 'darwin';
        hotkey.replaceChildren(...(mac ? macKeys : navigation).map(keys => option(keys)));
        hotkey.value = 'Left';
        permissions.textContent = [report.os, (mac ? 'Screen Recording' : 'Window capture') + ' · ' + state(report.screen_recording_ready),
          (mac ? 'Accessibility' : 'Targeted input') + ' · ' + state(report.accessibility_ready),
          'Backends · ' + (backends || 'none detected')].join('  |  ');
      } catch (error) {
        report = null;
        approvedApps = [];
        permissions.textContent = error?.message || String(error);
      } finally {
        checking = false;
        update();
      }
    }

    function record(result, appName, actionName) {
      const hash = result?.receipt_sha256;
      if (!/^[a-f0-9]{64}$/i.test(hash ?? '')) throw new Error('The desktop returned no valid action receipt.');
      const row = element('li');
      row.append(element('strong', appName + ' · ' + actionName),
        element('span', result.message), element('code', hash));
      if (result.receipt) {
        const details = element('details');
        details.append(element('summary', 'Receipt details'), element('pre', JSON.stringify(result.receipt, null, 2)));
        row.append(details);
      }
      log.append(row);
    }

    approval.addEventListener('change', () => {
      approvedStep = approval.checked && !approval.disabled ? stepKey() : '';
      update();
    });
    for (const control of [app, custom, action, x, y, ms, text, hotkey]) {
      const changed = () => {
        disarm();
        if (control === app || control === custom) clearPreview();
        update();
      };
      control.addEventListener('input', changed);
      control.addEventListener('change', changed);
    }
    refresh.addEventListener('click', check);
    run.addEventListener('click', async () => {
      update();
      if (run.disabled) return;
      const appName = target(), actionName = action.value;
      const request = {app_name: appName, action: actionName, params: params(), user_approved: true, emergency_stop: false};
      if (observedWindow && actionName !== 'capture') request.expected_window = observedWindow;
      disarm();
      busy = true;
      update();
      message.textContent = 'Running approved step…';
      if (actionName === 'capture') clearPreview();
      try {
        const result = await invoke('computer_use_execute_step', {request});
        record(result, appName, actionName);
        if (stopped) return;
        message.textContent = result.message;
        if (result.ok && result.action === 'capture' && actionName === 'capture' && result.app_name === appName) {
          const png = result.screenshot_base64;
          if (typeof png !== 'string' || png.length > 16 * 1024 * 1024 || !png.startsWith('iVBORw0KGgo')
            || png.length % 4 || !/^[A-Za-z0-9+/]+={0,2}$/.test(png)) throw new Error('The desktop returned an invalid PNG preview.');
          preview.alt = 'Observed ' + appName + ' window';
          observedWindow = /^[a-f0-9]{64}$/.test(result.window_token ?? '') ? result.window_token : '';
          preview.src = 'data:image/png;base64,' + png;
          caption.textContent = 'Last observed window · ' + appName;
          figure.hidden = false;
        }
      } catch (error) {
        if (!stopped) message.textContent = error?.message || String(error);
      } finally {
        busy = false;
        update();
      }
    });
    stop.addEventListener('click', async () => {
      if (stopped) return;
      stopped = stopping = true;
      disarm();
      clearPreview();
      message.textContent = 'Emergency stop active.';
      update();
      try {
        const appName = target() || primaryApps[0];
        const result = await invoke('computer_use_execute_step', {request: {
          app_name: appName, action: 'wait', params: {}, user_approved: false, emergency_stop: true
        }});
        record(result, appName, 'Emergency Stop');
      } catch (error) {
        message.textContent = 'Controls stopped. ' + (error?.message || String(error));
      } finally {
        stopping = false;
        update();
      }
    });
    resume.addEventListener('click', async () => {
      if (!stopped || busy || stopping) return;
      stopping = true;
      disarm();
      update();
      try {
        const appName = target() || primaryApps[0];
        const result = await invoke('computer_use_execute_step', {request: {
          app_name: appName, action: 'resume_controls', params: {}, user_approved: true, emergency_stop: false
        }});
        record(result, appName, 'Resume controls');
        if (result.ok === true && result.action === 'resume_controls') {
          stopped = false;
          message.textContent = 'Controls resumed. Approve a step to continue.';
        } else message.textContent = result.message;
      } catch (error) {
        message.textContent = 'Controls stopped. ' + (error?.message || String(error));
      } finally {
        stopping = false;
        update();
      }
    });
    moveControls = host => {
      if (card.parentNode !== host) {
        disarm();
        update();
        host.append(card);
      }
      return card;
    };
    check();
    return moveControls(container);
  }

  window.AthenaComputerUse = Object.freeze({status, resolveRoute, mountControls});
})();
