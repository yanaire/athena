//! Preserve normal Chat copy behavior, but never fall through from a Forge
//! window to its background chat. Only explicit resolved keys or the palette
//! may obtain this single-pass intent. Event::Copy belongs to text editing.
use super::*;
use egui::Id;

fn target<'a>(app: &'a App, ctx: &Context, palette: bool) -> Option<(Id, &'a str)> {
    if !app.forge.open()
        || app.composer_covered()
        || app.rename.is_some()
        || app.commands.picker.open()
        || app.commands.new_thread.is_some()
        || app.commands.ime_owner.is_some()
        || app.commands.find
        || app.stash_open
        || app.guest.dialog_open()
        || app.inbox.tag_dialog_open()
        || app.tools.review.dialog_open()
        || app.permission_pending()
        || app.pending_sync
        || !ctx.input(|i| i.focused)
        || egui::Popup::is_any_open(ctx)
        || ctx.memory(|m| {
            m.top_modal_layer()
                .is_some_and(|l| !palette || l.id != Id::new("command-palette"))
        })
        || [
            Job::Shell,
            Job::Access,
            Job::Bindings,
            Job::CustomKeys,
            Job::Handoff,
            Job::UpdateProject,
        ]
        .into_iter()
        .any(|j| app.jobs.busy(j))
    {
        return None;
    }
    app.pr_copy_target()
}

pub(super) fn observe(app: &mut App, ctx: &Context) -> Option<Id> {
    let palette = app.commands.palette;
    let current = target(app, ctx, palette).map(|(id, _)| id);
    app.commands.copy_pr.observe(ctx, palette, current)
}

pub(super) fn take<'a>(app: &'a mut App, ctx: &Context) -> Option<&'a str> {
    let (seen, palette) = app.commands.copy_pr.consume(ctx)?;
    let (current, url) = target(app, ctx, palette)?;
    (seen == current).then_some(url)
}
