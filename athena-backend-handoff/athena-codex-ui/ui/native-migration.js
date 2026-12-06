/* Explicit workspace migration for the native desktop. */
(() => {
  'use strict';

  const inventory = {
    projects: 'Projects', conversations: 'Conversations', branches: 'Branches', bots: 'Bots',
    memory: 'Memory and knowledge notes', provider_profiles: 'Provider profiles', artifacts: 'Attachments, artifacts and manuscripts',
    extensions: 'Disabled MCP servers, plugins and skills', permission_grants: 'Permission grants awaiting approval',
    schedules: 'Paused schedules', legacy_archive: 'Read-only archive entries',
    reauth_required: 'Provider sign-ins required',
  };
  const statusLabels = { completed: 'Completed', rolled_back: 'Rolled back', failed: 'Failed' };
  const pageSize = 25;
  const validHash = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);

  const node = (tag, value, className) => {
    const element = document.createElement(tag);
    if (value != null) element.textContent = value;
    if (className) element.className = className;
    return element;
  };
  const meta = value => node('p', value, 'anp-meta');
  const actions = (...buttons) => {
    const group = node('div', null, 'anp-actions');
    group.append(...buttons);
    return group;
  };
  function fields(entries, className = 'ast-about-details') {
    const list = node('dl', null, className);
    for (const [label, value] of entries) {
      const row = node('div');
      row.append(node('dt', label), node('dd', value == null ? 'Unavailable' : value));
      list.append(row);
    }
    return list;
  }
  const counts = values => fields(Object.entries(inventory).map(([key, label]) => [label, values?.[key]]), 'ast-about-details anp-grid');

  function mount(slot, { noticeAnchor, invoke, mutate, failure, openFiles, openModels, onDismiss, getDismissals, onSaveDismissal }) {
    let detection = null, detectError = '', detecting = false, dismissed = false, open = false;
    let plan = null, approved = false, rollbackId = null, busy = false, issue = '';
    let runs = [], selectedId = null, archive = null;
    const selectedRun = () => runs.find(run => run.migration_id === selectedId);
    const sourceArgs = () => detection?.source_dir ? { sourceDir: detection.source_dir } : {};
    const dismissalKey = hash => 'athena.native.migration.dismissed.' + hash;

    function button(label, handler, id, disabled = busy) {
      const control = node('button', label, 'ast-button cursor-interaction');
      control.type = 'button';
      if (id) control.id = 'anm-' + id;
      control.disabled = disabled;
      control.addEventListener('click', handler);
      return control;
    }
    const notice = node('section', null, 'ac-bot-direct-banner');
    notice.id = 'anm-notice';
    notice.setAttribute('aria-label', 'Workspace migration available');
    const noticeText = node('div', 'Previous workspace found');
    noticeText.setAttribute('role', 'status');
    const reviewButton = button('Review', openFiles, 'review', false);
    reviewButton.setAttribute('aria-label','Review migration');
    reviewButton.setAttribute('aria-haspopup', 'dialog');
    notice.append(noticeText, actions(reviewButton, button('Dismiss', () => {
      dismissed = true;
      if (validHash(detection?.source_fingerprint)) {
        onSaveDismissal?.(detection.source_fingerprint);
        try { localStorage.setItem(dismissalKey(detection.source_fingerprint), '1'); }
        catch (_) { /* Dismiss for this session when storage is unavailable. */ }
      }
      renderNotice();
      onDismiss();
    }, 'dismiss', false)));
    notice.hidden = true;
    noticeAnchor.before(notice);

    slot.style.overflowWrap = 'anywhere';
    const heading = node('h3', 'Workspace migration');
    heading.id = 'anm-heading';
    const assistant = node('section', null, 'anp-card');
    assistant.setAttribute('aria-labelledby', heading.id);
    const progress = node('p', '', 'anp-notice');
    progress.setAttribute('role', 'status');
    progress.tabIndex = -1;
    const error = node('p', '', 'anp-notice anp-error');
    error.setAttribute('role', 'alert');
    error.tabIndex = -1;
    const content = node('div');
    assistant.append(heading, progress, error, content);
    slot.append(assistant);

    function renderNotice() {
      notice.hidden = !detection?.detected || dismissed;
    }
    function card(title, id) {
      const section = node('section', null, 'anp-card');
      const titleNode = node('h4', title);
      if (id) {
        titleNode.id = 'anm-' + id;
        titleNode.tabIndex = -1;
        section.setAttribute('aria-labelledby', titleNode.id);
      }
      section.append(titleNode);
      return section;
    }
    function requirements(value) {
      const container = node('div');
      if (value.reauth_required?.length) {
        const credentials = card('Provider sign-in required');
        credentials.append(meta('Athena imports provider profile settings and requires fresh credentials.'));
        const list = node('ul', null, 'ac-native-edition-list');
        for (const item of value.reauth_required) {
          const row = node('li');
          row.append(node('strong', item.profile_name || item.provider_id), meta([item.provider_id, item.reason].filter(Boolean).join(' · ')));
          list.append(row);
        }
        credentials.append(list, actions(button('Open Models & connections', openModels)));
        container.append(credentials);
      }
      if (value.reapproval_required?.length) {
        const pending = card('Items awaiting approval');
        pending.append(meta('Extensions, permission grants and schedules listed here stay disabled until explicitly approved.'));
        const list = node('ul', null, 'ac-native-edition-list');
        for (const item of value.reapproval_required) {
          const row = node('li');
          row.append(node('strong', item.label || item.item_key), meta(`${item.item_kind.replaceAll('_', ' ')} · Disabled`));
          list.append(row);
        }
        pending.append(list);
        container.append(pending);
      }
      return container;
    }

    function planCard() {
      const section = card('Dry-run inventory', 'plan-title');
      section.append(fields([['Plan SHA-256', plan.plan_sha256], ['Source snapshot SHA-256', plan.source_snapshot_sha256]]), counts(plan.counts));
      if (plan.warnings?.length) {
        const warnings = node('ul', null, 'ac-native-edition-list');
        for (const warning of plan.warnings) warnings.append(node('li', warning));
        section.append(meta('Dry-run warnings'), warnings);
      }
      section.append(requirements(plan));
      const consent = node('input');
      consent.type = 'checkbox';
      consent.id = 'anm-approve';
      consent.checked = approved;
      consent.disabled = busy;
      const label = node('label', 'I confirm creating a backup and migrating the reviewed workspace data to Athena Native.');
      label.className = 'ac-native-edition-actions';
      label.prepend(consent);
      const start = button('Start verified migration', execute, 'start', busy || !approved);
      consent.addEventListener('change', () => {
        approved = consent.checked;
        start.disabled = busy || !approved;
      });
      section.append(actions(label, start));
      return section;
    }

    function receiptCard(receipt) {
      const section = card('Migration receipt', 'receipt-title');
      const check = value => value === true ? 'Passed' : value === false ? 'Failed' : 'Unavailable';
      if (runs.length > 1) {
        const select = node('select', null, 'ams-input');
        select.id = 'anm-run';
        select.disabled = busy;
        for (const run of runs) select.add(new Option(`${run.source_dir_label} · ${statusLabels[run.status] || run.status} · ${run.migration_id}`, run.migration_id));
        select.value = selectedId;
        select.addEventListener('change', () => void loadHistory(select.value));
        const label = node('label', 'Migration run');
        label.append(select);
        section.append(label);
      }
      if (receipt.already_migrated) section.append(meta('This workspace snapshot was already migrated.'));
      section.append(fields([
        ['Status', statusLabels[receipt.status] || receipt.status], ['Migration ID', receipt.migration_id],
        ['Source', receipt.source_dir_label], ['Source snapshot SHA-256', receipt.source_snapshot_sha256],
        ['Plan SHA-256', receipt.plan_sha256], ['Backup path', receipt.backup_path], ['Backup SHA-256', receipt.backup_sha256],
        ['Foreign key check', check(receipt.foreign_key_ok)], ['QuickCheck', check(receipt.quick_check_ok)],
        ['Duplicates created', receipt.duplicates_created],
      ]));
      if (receipt.status === 'completed') {
        section.append(requirements(receipt));
        section.append(actions(button('Roll back migration', () => {
          rollbackId = receipt.migration_id;
          render();
          focus('cancel-rollback');
        }, 'rollback')));
      }
      if (rollbackId === receipt.migration_id) {
        const confirm = card('Confirm rollback', 'rollback-title');
        const detail = meta('Rollback removes data created by this import from Athena and retains the original workspace and backup. Athena blocks rollback when imported records are already in use.');
        detail.id = 'anm-rollback-detail';
        confirm.append(detail);
        const submit = button('Confirm rollback', rollback, 'confirm-rollback');
        submit.setAttribute('aria-describedby', detail.id);
        confirm.append(actions(button('Cancel rollback', () => {
          rollbackId = null;
          render();
          focus('rollback');
        }, 'cancel-rollback'), submit));
        section.append(confirm);
      }
      return section;
    }

    function archiveCard() {
      const section = card('Read-only archive', 'archive-title');
      if (!archive) return section;
      if (archive.items.length === 0) {
        section.append(meta('No archive entries for this migration.'));
        return section;
      }
      section.append(meta(`Showing ${archive.offset + 1}–${archive.offset + archive.items.length} of ${archive.total}.`));
      const list = node('ul', null, 'ac-native-edition-list');
      for (const item of archive.items) {
        const details = node('details');
        const summary = node('summary', `${item.category.replaceAll('_', ' ')} · ${item.source_id || 'Entry ' + item.seq}`, 'cursor-interaction');
        summary.tabIndex = 0;
        const preview = node('div', null, 'ac-native-edition-preview');
        const body = typeof item.redacted_body === 'string' ? item.redacted_body : JSON.stringify(item.redacted_body, null, 2);
        preview.append(meta(item.reason), meta('Source SHA-256 ' + item.source_sha256), node('pre', body));
        details.append(summary, preview);
        const row = node('li');
        row.append(details);
        list.append(row);
      }
      section.append(list);
      if (archive.total > archive.limit) {
        section.append(actions(
          button('Previous archive page', () => void loadArchivePage(Math.max(0, archive.offset - archive.limit)), 'archive-previous', busy || archive.offset === 0),
          button('Next archive page', () => void loadArchivePage(archive.offset + archive.limit), 'archive-next', busy || archive.offset + archive.limit >= archive.total),
        ));
      }
      return section;
    }

    function focus(id) {
      if (open && id) slot.querySelector('#anm-' + id)?.focus();
    }
    function render() {
      renderNotice();
      const focused = assistant.contains(document.activeElement) ? document.activeElement.id : '';
      const errorText = [detectError, issue].filter(Boolean).join(' ');
      if (error.textContent !== errorText) error.textContent = errorText;
      content.replaceChildren();
      if (detection?.detected) {
        content.append(meta(`Source workspace · ${detection.source_dir_label || 'Detected local workspace'}`));
        content.append(meta('The dry run reads the source workspace. Migration creates a verified backup before copying data into Athena and preserves the original files.'));
        content.append(actions(button(plan ? 'Inspect again (Dry-run)' : 'Inspect legacy workspace (Dry-run)', dryRun, 'dry-run')));
      } else if (detectError) {
        content.append(actions(button('Check for a workspace again', () => void detect(), 'retry-detect', busy || detecting)));
      } else {
        content.append(meta(detecting ? 'Checking for a previous workspace…' : 'No legacy workspace detected.'));
      }
      if (plan) content.append(planCard());
      const receipt = selectedRun();
      if (receipt) content.append(receiptCard(receipt));
      if (archive) content.append(archiveCard());
      if (open && issue && !busy) content.append(actions(button('Refresh migration history', () => void loadHistory(selectedId), 'refresh-history')));
      if (open && focused && document.activeElement === document.body) slot.querySelector('#' + focused)?.focus({ preventScroll: true });
    }

    async function readHistory(migrationId, offset, recent) {
      const result = await invoke('migration_status', { ...(migrationId ? { migrationId } : {}), offset, limit: pageSize });
      if (!Array.isArray(result?.runs)) throw Error('The desktop returned invalid migration history.');
      runs = recent ? [recent, ...result.runs.filter(run => run.migration_id !== recent.migration_id)] : result.runs;
      selectedId = migrationId || runs[0]?.migration_id || null;
      archive = result.legacy_archive;
    }

    async function perform(message, work, resultFocus, takeFocus = true) {
      if (busy || !open) return;
      busy = true;
      issue = '';
      progress.textContent = message;
      if (takeFocus) progress.focus({ preventScroll: true });
      render();
      let succeeded = false;
      try {
        await work();
        succeeded = true;
      } catch (error) {
        issue = failure(error);
      } finally {
        busy = false;
        progress.textContent = '';
        render();
        if (open && document.activeElement === progress) {
          if (succeeded) focus(resultFocus);
          else error.focus();
        }
      }
    }

    function loadHistory(migrationId, offset = 0, takeFocus = true) {
      return perform('Loading migration history…', () => readHistory(migrationId, offset), 'receipt-title', takeFocus);
    }

    function loadArchivePage(offset) {
      return perform('Loading the read-only archive…', () => readHistory(selectedId, offset), 'archive-title');
    }

    async function detect() {
      if (detecting || detection) return;
      detecting = true;
      detectError = '';
      render();
      try {
        const result = await invoke('migration_detect');
        if (typeof result?.detected !== 'boolean') throw Error('The desktop returned an invalid workspace detection result.');
        if (result.detected && validHash(result.source_fingerprint)) {
          try { dismissed = localStorage.getItem(dismissalKey(result.source_fingerprint)) === '1'; }
          catch (_) { /* Continue detection without a saved dismissal. */ }
          dismissed ||= getDismissals?.().includes(result.source_fingerprint) === true;
          if (!dismissed) {
            const history = await invoke('migration_status', { offset: 0, limit: 1 }).catch(() => null);
            dismissed = Array.isArray(history?.runs) && history.runs.some(run =>
              run.status === 'completed' && run.source_fingerprint === result.source_fingerprint);
          }
        }
        detection = result;
      } catch (error) {
        detectError = 'Workspace detection failed. ' + failure(error);
      } finally {
        detecting = false;
        render();
      }
    }

    function dryRun() {
      void perform('Preparing the dry-run inventory…', async () => {
        plan = null;
        approved = false;
        rollbackId = null;
        const source = sourceArgs();
        const result = await invoke('migration_plan', source);
        if (!validHash(result?.plan_sha256)) throw Error('The desktop returned an invalid migration plan.');
        plan = result;
      }, 'plan-title');
    }

    async function apply(command, args) {
      const receipt = await mutate(command, args);
      if (!receipt?.migration_id) throw Error('The desktop returned an invalid migration receipt.');
      plan = null;
      rollbackId = null;
      dismissed = true;
      archive = null;
      selectedId = receipt.migration_id;
      runs = [receipt, ...runs.filter(run => run.migration_id !== selectedId)];
      progress.textContent = 'Loading the read-only archive…';
      render();
      await readHistory(selectedId, 0, receipt);
    }

    function execute() {
      if (!approved || !validHash(plan?.plan_sha256)) return;
      const args = { ...sourceArgs(), planSha256: plan.plan_sha256, approve: true };
      approved = false;
      void perform('Backing up and importing the workspace…', () => apply('migration_execute', args), 'receipt-title');
    }

    function rollback() {
      if (!rollbackId || rollbackId !== selectedId || selectedRun()?.status !== 'completed') return;
      const args = { migrationId: rollbackId, approve: true };
      rollbackId = null;
      void perform('Rolling back the imported workspace…', () => apply('migration_rollback', args), 'receipt-title');
    }

    render();
    return {
      detect,
      restoreDismissal(hashes) { if (detection && hashes.includes(detection.source_fingerprint)) { dismissed = true; renderNotice(); } },
      show(next) {
        if (open === next) return;
        open = next;
        approved = false;
        rollbackId = null;
        if (open) void loadHistory(selectedId, archive?.offset || 0, false);
        render();
      },
    };
  }

  window.AthenaNativeMigration = Object.freeze({ mount });
})();
