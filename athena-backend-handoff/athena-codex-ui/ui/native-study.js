/* Live research activity projected from the native checkpoint. */
(() => {
  'use strict';
  const stages = {
    discovery: 'Literature search', review: 'Evidence and topic selection', design: 'Hypothesis and experiment design',
    baseline: 'Baseline experiment', proposed: 'Proposed experiment', verify: 'Independent verification',
    report: 'Research outputs',
  };
  const statuses = {
    ready: 'Ready to continue', running: 'Running', blocked: 'Blocked', paused: 'Paused',
    cancelled: 'Cancelled', completed: 'Completed',
  };
  const label = value => String(value || '').replaceAll('_', ' ');
  const fileLabel = edition => edition.name.replace(/^study-[a-f0-9]{64}-/, '');
  const element = (tag, content) => {
    const e = document.createElement(tag);
    if (content != null) e.textContent = content;
    return e;
  };
  const button = (content, action) => {
    const control = element('button', content);
    control.type = 'button';
    control.className = 'ac-text-button cursor-interaction';
    control.onclick = action;
    return control;
  };
  const wantsStudy = goal => /^(?:\/research(?:\s|$)|(?:please\s+)?(?:research|investigate|conduct\s+a\s+study)\b)|(?:연구|조사)\s*(?:해\s*(?:줘|주세?요|주실)|해\s*주세요|를?\s*(?:시작|진행)\s*해)/iu.test(goal.trim());

  function mount(container, options) {
    let signature = '', pending = false, warning = '';
    const cockpit = window.AthenaResearchCockpit?.mount(options);
    const render = () => {
      const ctx = options.context();
      const view = ctx?.view, study = view?.study;
      const projectId = ctx?.projectId || (ctx?.session && window.AthenaApp?.getState?.().projectId);
      const next = JSON.stringify([projectId, ctx?.session, view, options.following?.(), options.followNote?.(), pending, warning]);
      if (next === signature) return;
      signature = next;
      const activeElement = container.querySelector(':focus');
      const focused = activeElement?.dataset.studyAction;
      const checkpointFocus = activeElement?.closest('[data-cockpit-key]')?.dataset.cockpitKey;
      container.replaceChildren();
      cockpit?.update({...ctx, projectId});
      container.hidden = !study && !options.always;
      if (container.hidden) return;
      const heading = element('h3', 'Live research');
      container.append(heading);
      if (!study) {
        container.append(element('p', 'Start a study from this conversation.'));
        if (options.start) container.append(button('Start research', options.start));
        if (options.artifacts) container.append(button('Open artifacts', options.artifacts));
        if (cockpit) container.append(cockpit.body);
        return;
      }
      const state = !view.live && study.status === 'running' ? 'Interrupted during dispatch' : statuses[study.status] || label(study.status);
      const status = element('p', state + (view.pause_requested ? ' · Pausing after this task' : ''));
      status.setAttribute('role', 'status');
      status.className = 'ac-checkpoint-status';
      heading.className = 'ac-study-heading';
      const goal = element('p', study.goal);
      goal.className = 'ac-study-goal';
      container.append(status, goal);
      if (study.selection) {
        const selection = study.selection;
        container.append(element('p', selection.artifactId + ' · edition ' + selection.artifactVersion +
          ' · ' + selection.range.join('–') + ' s · ' + selection.channels.join(', ')));
      } else if (study.dataset?.origin === 'synthetic' || (!cockpit && !study.dataset)) {
        container.append(element('p', 'Synthetic dataset'));
      }
      if (cockpit) container.append(window.AthenaResearchCockpit.routing(study, view));
      else container.append(element('p', study.model + ' · ' + study.tokens_used + '/' + study.limits.tokens +
        ' tokens · ' + study.experiments_used + '/' + study.limits.experiments + ' experiment runs · local inference'));
      if (!cockpit && Number.isFinite(study.remaining_seconds) && !['completed','cancelled'].includes(study.status)) {
        container.append(element('p', 'Remaining at checkpoint: ' + study.remaining_seconds + ' s'));
      }
      if (study.reason) container.append(element('p', study.reason));
      if (!view.live && study.active.length && study.status !== 'cancelled') {
        container.append(element('p', 'The last task has no confirmed outcome. Retrying preserves existing artifacts and prior budget charges.'));
      }
      const actions = element('div');
      actions.className = 'ac-native-edition-actions';
      const add = (key, title, disabled = false) => {
        const control = button(title, async () => {
          if (pending) return;
          pending = true; warning = ''; render();
          try { await options.action(key); }
          catch (error) { warning = options.failure(error); }
          finally { pending = false; render(); }
        });
        control.dataset.studyAction = key;
        control.disabled = pending || disabled;
        actions.append(control);
      };
      if (view.live) add('pause', 'Pause after current task', view.pause_requested);
      if (!view.live && ['paused', 'blocked', 'ready', 'running'].includes(study.status)) {
        add('resume', study.active.length ? 'Retry interrupted task' : 'Resume research');
      }
      if (!['completed', 'cancelled'].includes(study.status)) add('cancel', 'Stop research');
      if (!cockpit && options.following) {
        const follow = button('Follow AI', () => { options.setFollow(!options.following()); render(); });
        follow.setAttribute('aria-pressed', String(options.following()));
        follow.dataset.studyAction = 'follow';
        actions.append(follow);
      }
      container.append(actions);
      if (cockpit) container.append(cockpit.body);
      if (!cockpit && options.followNote?.()) container.append(element('p', options.followNote()));
      if (warning) {
        const alert = element('p', warning);
        alert.setAttribute('role', 'alert');
        container.append(alert);
      }
      const active = element('ul');
      active.setAttribute('aria-label', 'Active research tasks');
      for (const stage of study.active) active.append(element('li', stages[stage] || label(stage)));
      if (active.childElementCount) container.append(active);
      const records = element('div');
      for (const task of study.tasks) {
        const item = element('details');
        item.dataset.studyStage = task.stage + ':' + task.attempt;
        const data = task.output || {};
        const signalStage = study.selection && {baseline: 'Selected-window RMS',
          proposed: 'Movement classification', verify: 'Exact-edition verification'}[task.stage];
        const title = (signalStage || stages[task.stage] || label(task.stage)) + (task.attempt > 1 ? ' · experiment ' + task.attempt : '');
        item.append(element('summary', title + (data.failure ? ' · Failed' : '')));
        if (data.failure) item.append(element('p', data.failure.message));
        if (Array.isArray(data.records)) {
          for (const paper of data.records) {
            const row = element('div');
            row.append(element('p', paper.title + ' · ' + label(paper.coverage) + (paper.doi ? ' · ' + paper.doi : '')));
            if (paper.edition) row.append(button('Open evidence', () => options.open(paper.edition)));
            item.append(row);
          }
        }
        for (const candidate of data.candidates || []) {
          const row = element('div');
          row.append(element('strong', candidate.title + (candidate.id === data.selected ? ' · Selected' : '')),
            element('p', candidate.question), element('p', candidate.gap), element('p', candidate.feasibility));
          item.append(row);
        }
        if (data.hypothesis) item.append(element('p', data.hypothesis));
        if (data.method) item.append(element('p', data.method + (data.python_version ? ' · Python ' + data.python_version : '')));
        if (data.reason && data.classification === 'unavailable') item.append(element('p', data.reason));
        for (const row of data.range_seconds && Array.isArray(data.rows) ? data.rows : []) {
          item.append(element('p', row.channel + ' · RMS ' + row.rms.toPrecision(5) +
            ' ' + row.unit + ' · ' + row.samples + ' samples'));
          if (Number.isFinite(row.early_rms) && Number.isFinite(row.late_rms)) {
            item.append(element('p', 'Early → late RMS ' + row.early_rms.toPrecision(5) + ' → ' +
              row.late_rms.toPrecision(5) + ' ' + row.unit));
          }
        }
        if (Number.isFinite(data.metrics?.balanced_accuracy)) {
          item.append(element('p', 'Balanced accuracy ' + data.metrics.balanced_accuracy.toFixed(4)));
        }
        if (typeof data.reproduced === 'boolean') {
          const replay = study.selection ? 'Exact-edition replay' : 'Independent Python replay';
          item.append(element('p', replay + (data.reproduced ? ' matched' : ' differed')));
          if (Number.isFinite(data.baseline_balanced_accuracy) && Number.isFinite(data.proposed_balanced_accuracy)) item.append(element('p', 'Balanced accuracy ' + data.baseline_balanced_accuracy.toFixed(4) + ' → ' +
            data.proposed_balanced_accuracy.toFixed(4) + (data.reproduced ? (data.supported ? ' · Synthetic gain reached the threshold' : ' · Threshold not met') : '')));
        }
        for (const edition of task.artifacts || []) {
          const title = fileLabel(edition);
          item.append(button(title.endsWith('.athena') ? 'Save ' + title : title, () => options.open(edition)));
        }
        item.open = task.stage === 'report' || task.stage === 'verify';
        records.append(item);
      }
      container.append(records);
      if (checkpointFocus) {
        const control = [...container.querySelectorAll('[data-cockpit-key]')].find(el => el.dataset.cockpitKey === checkpointFocus);
        (control?.matches('details') ? control.firstChild : control)?.focus({preventScroll:true});
      } else if (focused) container.querySelector('[data-study-action="' + focused + '"]')?.focus({preventScroll:true});
    };
    return { render };
  }
  window.AthenaNativeStudy = {
    mount, wantsStudy, fileLabel,
    stageLabel: stage => stages[stage] || label(stage),
    statusLabel: status => statuses[status] || label(status),
  };
})();
