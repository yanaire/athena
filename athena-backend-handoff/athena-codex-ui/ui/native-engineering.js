(() => {
  'use strict';
  function open({ invoke, getContext, openEditor, node, failure, onCommitted }) {
    const scope = getContext();
    if (!scope.capabilities?.engineeringRuns || !scope.projectId || !scope.sessionId) return;
    const picker = node('select');
    picker.append(new Option('FreeCAD · block with through-hole', 'freecad_block'), new Option('ngspice · RC low-pass filter', 'rc_low_pass'));
    picker.setAttribute('aria-label', 'Engineering operation');
    const fields = node('div'), status = node('p');
    status.setAttribute('role', 'status');
    const definitions = {
      freecad_block: [['length', 'Length (mm)', 40], ['width', 'Width (mm)', 25], ['height', 'Height (mm)', 10], ['diameter', 'Through-hole diameter (mm)', 6]],
      rc_low_pass: [['resistanceOhms', 'Resistance (Ω)', 1000], ['capacitanceFarads', 'Capacitance (F)', 0.000001], ['frequencyHz', 'Frequency (Hz)', 159.154943]]
    };
    function render() {
      fields.replaceChildren();
      for (const [key, caption, initial] of definitions[picker.value]) {
        const label = node('label', caption);
        const input = node('input');
        input.type = 'number';
        input.step = 'any';
        input.required = true;
        input.name = key;
        input.value = String(initial);
        label.append(input);
        fields.append(label);
      }
    }
    picker.addEventListener('change', render);
    render();
    openEditor('Engineering workspace', [picker, fields, status], 'Review and run', async () => {
      const operation = { kind: picker.value };
      for (const input of fields.querySelectorAll('input')) {
        if (!input.reportValidity()) return false;
        operation[input.name] = input.valueAsNumber;
      }
      try {
        const published = await invoke('engineering_run', { projectId: scope.projectId, sessionId: scope.sessionId, operation });
        if (!Array.isArray(published?.files) || !published.files.length || !published.files.every(pin => window.AthenaNativeResults.validEdition(pin, scope.projectId))) throw new Error('Invalid engineering publication');
        status.textContent = published.files.map(file => file.name + ' · v' + file.version).join(', ');
        onCommitted?.();
        return true;
      } catch (error) {
        status.textContent = failure(error);
        return false;
      }
    }, false, true);
  }
  window.AthenaNativeEngineering = Object.freeze({ open });
})();
