/* Approval and committed receipts for the selected immutable measurement plan. */
(() => {
  'use strict';
  const maxSeconds = 0xffffffff;
  const element = (tag, text, className) => {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    if (className) node.className = className;
    return node;
  };
  const action = (label, handle) => {
    const button = element('button', label, 'ac-text-button cursor-interaction');
    button.type = 'button';
    button.addEventListener('click', handle);
    return button;
  };
  const seconds = value => Number.isSafeInteger(value) && value > 0 && value <= maxSeconds;
  const timestamp = value => Number.isSafeInteger(value) && value >= 0 && Number.isFinite(new Date(value * 1000).getTime());
  const date = value => new Date(value * 1000).toLocaleString();
  const id = value => typeof value === 'string' && /^[a-zA-Z0-9-]{1,64}$/.test(value);

  function create(edition, { invoke, failure, visible, setReady, onOpenEdition }) {
    const projectId = edition.project;
    const args = { projectId, version: edition.version, sha256: edition.sha256 };
    const validEdition = value => window.AthenaNativeResults.validEdition(value, projectId);
    const onPlan = value => value?.projectId === projectId && value.planVersion === edition.version && value.planSha256 === edition.sha256;
    const validSchedule = value => onPlan(value) && id(value.id) && seconds(value.intervalSeconds) && timestamp(value.nextDueAt) && typeof value.enabled === 'boolean';
    const validReceipt = value => onPlan(value) && id(value.scheduleId) && Number.isSafeInteger(value.seq) && value.seq > 0 &&
      timestamp(value.dueAt) && timestamp(value.recordedAt) && (value.outcome?.state === 'published'
        ? validEdition(value.outcome.publication) && value.outcome.publication.media_type === 'application/json' &&
          value.outcome.publication.name === 'scheduled-statistics-' + value.scheduleId + '-' + value.dueAt + '.json'
        : value.outcome?.state === 'failed' && typeof value.outcome.code === 'string');
    let loading = false, mutating = false, ready = false, scheduleAfter = null, receiptAfter = null;
    const content = element('div', '', 'ac-native-measurements');
    const plan = element('section');
    const interval = element('input', '', 'ac-select');
    interval.id = 'ac-native-measurement-interval';
    interval.type = 'number';
    interval.min = '1';
    interval.max = String(maxSeconds);
    interval.step = '1';
    interval.value = '3600';
    const intervalLabel = element('label', 'Repeat every (seconds)', 'ac-field-label');
    intervalLabel.htmlFor = interval.id;
    const status = element('p', '', 'art-mini-meta');
    status.setAttribute('role', 'status');
    const refresh = action('Refresh schedules and receipts', () => { if (!mutating) void load(); });
    const schedules = element('section');
    const receipts = element('section');
    content.append(plan, intervalLabel, interval, element('p', 'Athena records due results while the app is open. After reopening, each overdue schedule records one catch-up occurrence.', 'art-mini-meta'),
      status, refresh, schedules, receipts);

    function render(view) {
      plan.replaceChildren(element('h3', edition.name + ' · v' + edition.version), element('p', view.goal),
        element('p', 'Units · ' + view.units), element('p', (view.synthetic ? 'Synthetic inputs · ' : 'Inputs · ') + view.values.join(', '), 'ac-native-measurement-values'),
        element('p', 'Method · Descriptive statistics of these fixed observations', 'art-mini-meta'), element('code', edition.sha256));

      const scheduleList = element('ul', '', 'ac-native-edition-list');
      if (!view.schedules.length) scheduleList.append(element('li', 'No measurement schedules on this page.'));
      for (const entry of view.schedules) {
        const row = element('li');
        row.append(element('strong', 'Every ' + entry.intervalSeconds + ' sec'), element('p', entry.enabled ? 'Next due · ' + date(entry.nextDueAt) : 'Stopped', 'art-mini-meta'),
          element('p', 'Schedule ID · ' + entry.id, 'art-mini-meta'));
        if (entry.enabled) {
          const stop = action('Stop measurement', async event => {
            if (!event.isTrusted || !visible(content) || loading || mutating) return;
            mutating = true;
            setReady(false);
            stop.disabled = true;
            try {
              const stopped = await invoke('measurement_stop', { ...args, scheduleId: entry.id });
              if (!visible(content)) return;
              if (typeof stopped !== 'boolean') throw new Error('The desktop engine returned an invalid stop receipt.');
              await load(stopped ? 'Measurement schedule stopped.' : 'Measurement schedule was already stopped.');
            } catch (error) {
              if (visible(content)) { status.textContent = failure(error); stop.disabled = false; }
            } finally {
              mutating = false;
              if (visible(content)) setReady(ready);
            }
          });
          row.append(stop);
        }
        scheduleList.append(row);
      }
      schedules.replaceChildren(element('h3', 'Schedules'), scheduleList);
      if (scheduleAfter) schedules.append(action('First schedules', () => movePage(null, receiptAfter)));
      if (view.nextScheduleAfter) schedules.append(action('More schedules', () => movePage(view.nextScheduleAfter, receiptAfter)));

      const receiptList = element('ul', '', 'ac-native-edition-list');
      if (!view.receipts.length) receiptList.append(element('li', 'No measurement receipts on this page.'));
      for (const entry of view.receipts) {
        const row = element('li');
        row.append(element('p', 'Due · ' + date(entry.dueAt)), element('p', 'Recorded · ' + date(entry.recordedAt), 'art-mini-meta'));
        if (entry.outcome.state === 'published') {
          const publication = entry.outcome.publication;
          row.append(element('strong', publication.name + ' · v' + publication.version), action('Open measurement result', () => {
            if (visible(content)) onOpenEdition(publication);
          }));
        } else row.append(element('strong', 'Measurement failed · ' + entry.outcome.code));
        receiptList.append(row);
      }
      receipts.replaceChildren(element('h3', 'Recorded measurement receipts'), receiptList);
      if (receiptAfter) receipts.append(action('First receipts', () => movePage(scheduleAfter, null)));
      if (view.nextReceiptAfter) receipts.append(action('More receipts', () => movePage(scheduleAfter, view.nextReceiptAfter)));
    }

    function movePage(nextSchedule, nextReceipt) {
      if (loading || mutating) return;
      scheduleAfter = nextSchedule;
      receiptAfter = nextReceipt;
      void load();
    }

    async function load(success = '') {
      if (loading || !visible(content)) return;
      loading = true;
      setReady(false);
      refresh.disabled = true;
      status.textContent = 'Loading measurement schedules and receipts…';
      try {
        const view = await invoke('measurement_snapshot', { ...args, scheduleAfter, receiptAfter });
        if (!visible(content)) return;
        if (!validEdition(view?.plan) || view.plan.name !== edition.name || view.plan.version !== edition.version || view.plan.sha256 !== edition.sha256 || view.plan.size !== edition.size ||
          typeof view.goal !== 'string' || typeof view.units !== 'string' || !view.units || typeof view.synthetic !== 'boolean' ||
          !Array.isArray(view.values) || view.values.length < 1 || view.values.length > 128 || !view.values.every(Number.isFinite) ||
          !Array.isArray(view.schedules) || view.schedules.length > 32 || !view.schedules.every(validSchedule) ||
          !Array.isArray(view.receipts) || view.receipts.length > 128 || !view.receipts.every(validReceipt) ||
          !(view.nextScheduleAfter === null || id(view.nextScheduleAfter) && view.nextScheduleAfter > (scheduleAfter ?? '')) ||
          !(view.nextReceiptAfter === null || Number.isSafeInteger(view.nextReceiptAfter) && view.nextReceiptAfter > (receiptAfter ?? 0))) {
          throw new Error('The desktop engine returned an invalid measurement plan or history.');
        }
        render(view);
        ready = true;
        status.textContent = success;
      } catch (error) {
        if (visible(content)) status.textContent = success ? success + ' ' + failure(error) : failure(error);
      } finally {
        loading = false;
        refresh.disabled = false;
        if (visible(content)) setReady(ready && !mutating);
      }
    }

    async function approve() {
      if (!ready || !visible(content) || loading || mutating) throw new Error('Wait for the selected plan to load.');
      const intervalSeconds = Number(interval.value);
      if (!seconds(intervalSeconds)) throw new Error('Enter a positive whole-number repeat interval in seconds.');
      mutating = true;
      interval.disabled = true;
      try {
        const admitted = await invoke('measurement_create', { ...args, intervalSeconds });
        if (!visible(content)) return;
        if (!validSchedule(admitted) || !admitted.enabled || admitted.intervalSeconds !== intervalSeconds) throw new Error('The desktop engine returned an invalid approval receipt.');
        scheduleAfter = null;
        await load('Approved every ' + intervalSeconds + ' sec.');
      } finally { mutating = false; interval.disabled = false; }
    }
    return Object.freeze({ content, load, approve });
  }

  window.AthenaNativeMeasurements = Object.freeze({ create });
})();
