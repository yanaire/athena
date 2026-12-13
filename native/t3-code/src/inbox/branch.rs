//! Recorded metadata, not a live checkout. Neither an absent branch nor an
//! ambiguous row may borrow the active conversation's ref or working path.
use super::{App, Job, Value, awareness, draft_mark, rows, s, tr};
use egui::{Response, Ui};
use std::path::{Component, Path};

fn displayable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && name != "HEAD"
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./".contains(c))
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
        })
}

fn recorded<'a>(app: &App, row: &'a Value) -> Option<&'a str> {
    let name = s(row, "branch");
    if !displayable(name) || !app.query.trim().is_empty() {
        return None;
    }
    awareness::time(row, "latestUserMessageAt")?;
    let instance = s(&row["modelSelection"], "instanceId");
    let clock = app.jobs.provider_clock();
    let current = app.command_target()?;
    let detail = &current.detail["thread"];
    if [
        current.env,
        current.project,
        current.thread,
        s(row, "id"),
        s(row, "projectId"),
        instance,
        s(&row["modelSelection"], "model"),
        s(row, "activeRunId"),
        s(row, "activeProviderThreadId"),
        s(row, "latestRunId"),
    ]
    .contains(&name)
        || row
            .get("pendingGuestMessageCount")
            .is_some_and(|count| count.as_u64() != Some(0))
        || !(row["runtime"].is_null() || row["runtime"].is_object())
        || row["runtime"]
            .get("providerInstanceId")
            .is_some_and(|v| !v.is_null() && v != instance)
    {
        return None;
    }
    if app.pending_sync
        || app.composer_covered()
        || !app.settings.thread_snapshot_ready()
        || app.guest.dialog_open()
        || app.permission_pending()
        || [
            Job::Search,
            Job::Shell,
            Job::Thread,
            Job::Access,
            Job::GrantFolder,
            Job::Guest,
            Job::UpdateProject,
            Job::ApplyPermission,
            Job::Mutate,
        ]
        .into_iter()
        .any(|j| app.jobs.busy(j))
        || !draft_mark::local(detail)
        || detail["createdAt"] != current.row["createdAt"]
        || detail["modelSelection"]["instanceId"] != app.provider
        || current.row["modelSelection"]["instanceId"] != app.provider
        || detail
            .get("providerInstanceId")
            .is_some_and(|v| v != &app.provider)
        || (row["id"] == current.thread && detail["branch"] != name)
    {
        return None;
    }
    app.settings.ready_checkout(&current)?;
    // Reuse the existing local, live, unique and provider-eligible checks.
    // Do not read the draft or require an unsent edit.
    app.mark_scope(current.row)?;
    app.mark_scope(row)?;
    let projects = rows(&app.shell, "projects");
    let project = projects.iter().find(|p| p["id"] == row["projectId"])?;
    let root = s(project, "workspaceRoot");
    let path = Path::new(root);
    (app.jobs.provider_clock() == clock
        && app.jobs.current_revision()? == app.shell["snapshotSequence"].as_u64()?
        && path.is_absolute()
        && !root.chars().any(char::is_control)
        && !path.components().any(|c| c == Component::ParentDir)
        && projects
            .iter()
            .filter(|p| Path::new(s(p, "workspaceRoot")) == path)
            .count()
            == 1)
        .then_some(name)
}

// A very long ref should keep its distinguishing suffix, not grow the
// tooltip off-screen. Measure only while the existing tooltip is visible.
fn line(ui: &Ui, name: &str) -> Option<String> {
    let prefix = tr("Thread branch", "대화 브랜치");
    let width = ui
        .available_width()
        .min(ui.ctx().content_rect().width() - ui.spacing().menu_margin.sum().x - 4.);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let total = name.chars().count();
    let mut keep = total.min(64);
    loop {
        let label = if keep == total {
            format!("{prefix}: {name}")
        } else {
            let head = name.char_indices().nth(keep.div_ceil(2))?.0;
            let tail = name.char_indices().rev().nth(keep / 2 - 1)?.0;
            format!("{prefix}: {}…{}", &name[..head], &name[tail..])
        };
        if ui
            .painter()
            .layout_no_wrap(label.clone(), font.clone(), ui.visuals().text_color())
            .size()
            .x
            <= width
        {
            return Some(label);
        }
        keep = keep * 2 / 3;
        if keep < 4 {
            return None;
        }
    }
}

pub(super) fn hover(r: Response, mut tip: String, source: Option<&App>, row: &Value) -> Response {
    let Some(app) = source else {
        return r.on_hover_text(tip);
    };
    let rect = r.interact_rect;
    r.on_hover_ui(|ui| {
        ui.set_max_width(ui.spacing().tooltip_width);
        if ui.input(|i| {
            i.focused
                && !i.pointer.any_down()
                && i.pointer.hover_pos().is_some_and(|p| rect.contains(p))
        }) && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none())
            && let Some(name) = recorded(app, row)
            && let Some(label) = line(ui, name)
        {
            tip.push('\n');
            tip.push_str(&label);
        }
        ui.label(tip);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_short_plain_ref_names_can_appear_as_metadata() {
        for name in ["main", "release/v1.2", "fix/한글-1", "a_b/c3"] {
            assert!(displayable(name));
        }
        for name in [
            "",
            "HEAD",
            "-",
            "/private/root",
            "~/.config",
            "dir/../name",
            "C:\\path",
            "https://host/path",
            "foo//bar",
            "a/.hidden",
            "name.lock",
            "main.",
            "a\nb",
            "main\\b",
            "label\u{202e}branch",
            "[text](url)",
            "#tag",
            "name with spaces",
        ] {
            assert!(!displayable(name), "{name:?}");
        }
        assert!(!displayable(&"a".repeat(1025)));
    }
}
