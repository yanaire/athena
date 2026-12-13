//! Traverse the actual visible conversation stops, not a toggle between
//! two editors. Collect live widget responses only on a requested pass.
use super::{App, Context, Panel, composer_id, s};
use egui::{
    Event, Id, Popup, Rect, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType,
};

const SIDEBAR: usize = 0;
const CONVERSATION: usize = 1;
const COMPOSER: usize = 2;
const DETAILS: usize = 3;
#[derive(Clone, Copy)]
struct Pass {
    owner: Id,
    number: u64,
    reverse: bool,
    focus: Option<Id>,
    area: Option<usize>,
    target: [Option<Id>; 4],
}
impl Pass {
    fn next(self) -> Option<Id> {
        let current = self.area.or_else(|| {
            self.focus
                .and_then(|id| self.target.iter().position(|v| *v == Some(id)))
        });
        let first = if self.reverse { 3 } else { 0 };
        let step = if self.reverse { 3 } else { 1 };
        (0..4)
            .map(|n| {
                let start = current.map_or(first, |i| i + step);
                (start + n * step) % 4
            })
            .find_map(|i| self.target[i])
    }
}

pub(super) fn handles(cmd: &str) -> bool {
    matches!(cmd, "workspace.focusNext" | "workspace.focusPrevious")
}
fn key(ctx: &Context) -> Id {
    Id::new(("chat-focus-pass", ctx.viewport_id()))
}
fn owner(app: &App, ctx: &Context) -> Option<Id> {
    if app.tools.panel != Panel::None
        || app.commands.maximized
        || app.forge.open()
        || app.composer_covered()
        || app.permission_pending()
        || app.stash_open
        || app.awaiting_composer_reply()
        || app.guest.dialog_open()
        || app.inbox.tag_dialog_open()
        || app.tools.review.dialog_open()
        || app.rename.is_some()
        || app.commands.ime_active()
        || app.commands.find
        || app.commands.palette
        || app.commands.picker.open()
        || app.commands.new_thread.is_some()
        || app.commands.permission_request.is_some()
        || Popup::is_any_open(ctx)
        || ctx.memory(|m| m.top_modal_layer().is_some())
    {
        return None;
    }
    let t = app.command_target()?;
    let project = app.settings.ready_checkout(&t)?;
    Some(Id::new((
        t.env,
        t.project,
        s(project, "workspaceRoot"),
        t.thread,
        t.generation,
        app.jobs.provider_clock(),
    )))
}

pub(super) fn begin(app: &App, ctx: &Context, reverse: bool) {
    let Some(owner) = owner(app, ctx) else {
        return;
    };
    if !ctx.input(|i| {
        i.focused
            && !i.pointer.any_down()
            && i.events.iter().all(|event| {
                matches!(
                    event,
                    Event::MouseMoved(_) | Event::PointerMoved(_) | Event::Key { .. }
                )
            })
    }) {
        return;
    }
    let stop = Pass {
        owner,
        number: ctx.cumulative_pass_nr(),
        reverse,
        focus: ctx.memory(|m| m.focused()),
        area: None,
        target: [None; 4],
    };
    let id = key(ctx);
    ctx.data_mut(|d| d.insert_temp(id, stop));
}

fn note(ctx: &Context, area: usize, rect: Rect, target: Option<Id>) {
    let id = key(ctx);
    let Some(mut pass) = ctx.data(|d| d.get_temp::<Pass>(id)) else {
        return;
    };
    if !rect.is_positive() || pass.number != ctx.cumulative_pass_nr() {
        return;
    }
    if let Some(widget) = target
        && (area != DETAILS || pass.target[area].is_none())
    {
        pass.target[area] = Some(widget);
    }
    if let Some(r) = pass.focus.and_then(|id| ctx.read_response(id))
        && (Some(r.id) == target || rect.contains(r.rect.center()))
    {
        pass.area = Some(area);
    }
    ctx.data_mut(|d| d.insert_temp(id, pass));
}

fn usable(r: &Response) -> bool {
    r.enabled() && r.interact_rect.is_positive() && r.sense.is_focusable()
}

pub(crate) fn sidebar(ui: &Ui, search: &Response) {
    if usable(search) {
        note(ui.ctx(), SIDEBAR, ui.max_rect(), Some(search.id));
    }
}

pub(crate) fn row(app: &App, r: &Response, t: &serde_json::Value) {
    let slot = key(&r.ctx);
    if !usable(r)
        || app.archived
        || !app.query.is_empty()
        || !r.interact_rect.contains(r.rect.center())
        || r.ctx.data(|d| d.get_temp::<Pass>(slot)).is_none()
    {
        return;
    }
    if let Some(current) = app.command_target()
        && t == current.row
    {
        note(&r.ctx, SIDEBAR, r.rect, Some(r.id));
    }
}
pub(crate) fn details(r: &Response) {
    if usable(r) {
        note(&r.ctx, DETAILS, r.rect, Some(r.id));
    }
}

pub(crate) fn conversation(ui: &Ui, composer: Rect, editor: Id, generation: u64) {
    let id = ui.make_persistent_id(("f6-conversation", editor, generation));
    let ctx = ui.ctx();
    let pending = key(ctx);
    let request = ctx.data(|d| d.get_temp::<Pass>(pending)).is_some();
    let active = ctx.memory(|m| m.has_focus(id));
    // Do not add a tab stop before keyboard navigation is explicitly requested.
    if !request && !active {
        return;
    }
    let rect = ui.max_rect().intersect(ui.clip_rect());
    if rect.is_positive() {
        let r = ui.interact(rect, id, Sense::focusable_noninteractive());
        r.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Other,
                true,
                crate::locale::tr("Conversation", "대화"),
            )
        });
        if r.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(1.),
                6,
                Stroke::new(1_f32, ui.visuals().selection.stroke.color),
                StrokeKind::Inside,
            );
        }
        if request && usable(&r) {
            note(ctx, CONVERSATION, rect, Some(id));
        }
    }
    if request
        && let Some(r) = ctx.read_response(editor)
        && usable(&r)
    {
        note(ctx, COMPOSER, composer, Some(editor));
    }
}

pub(crate) fn finish(app: &mut App, ctx: &Context) {
    let id = key(ctx);
    let Some(p) = ctx.data_mut(|d| {
        let p = d.get_temp::<Pass>(id);
        if p.is_some() {
            d.remove::<Pass>(id);
        }
        p
    }) else {
        return;
    };
    if p.number != ctx.cumulative_pass_nr() || Some(p.owner) != owner(app, ctx) {
        return;
    }
    let Some(next) = p.next() else {
        return;
    };
    if ctx.read_response(next).is_some_and(|r| usable(&r)) {
        ctx.memory_mut(|m| m.request_focus(next));
        app.commands.composer_focus = next == composer_id(&app.thread);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direction(available: &[usize], at: Option<usize>, reverse: bool) -> Option<usize> {
        let mut pass = Pass {
            owner: Id::NULL,
            number: 1,
            reverse,
            focus: None,
            area: at,
            target: [None; 4],
        };
        for i in available {
            pass.target[*i] = Some(Id::new(*i));
        }
        pass.next()
            .and_then(|id| available.iter().copied().find(|i| Id::new(*i) == id))
    }

    #[test]
    fn focus_cycle_is_ordered_and_cannot_surface_a_collapsed_sidebar() {
        let full = [SIDEBAR, CONVERSATION, COMPOSER, DETAILS];
        for count in 1..16_u8 {
            let stops = full
                .map(|i| (i, count & (1 << i) != 0))
                .into_iter()
                .filter_map(|(i, v)| v.then_some(i))
                .collect::<Vec<_>>();
            assert_eq!(direction(&stops, None, false), stops.first().copied());
            assert_eq!(direction(&stops, None, true), stops.last().copied());
            for (idx, stop) in stops.iter().enumerate() {
                assert_eq!(
                    direction(&stops, Some(*stop), false),
                    Some(stops[(idx + 1) % stops.len()])
                );
                assert_eq!(
                    direction(&stops, Some(*stop), true),
                    Some(stops[(idx + stops.len() - 1) % stops.len()])
                );
            }
        }
        assert_eq!(direction(&[], None, false), None);
    }

    #[test]
    fn explicit_focus_lands_on_a_non_activating_conversation_region() {
        let ctx = Context::default();
        let mut mark = Id::NULL;
        for pass in 0..3 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    mark = ui.make_persistent_id(("f6-conversation", Id::NULL, 1_u64));
                    if pass == 1 {
                        let slot = key(ctx);
                        let jump = Pass {
                            owner: Id::NULL,
                            number: ctx.cumulative_pass_nr(),
                            reverse: false,
                            focus: None,
                            area: None,
                            target: [None; 4],
                        };
                        ctx.data_mut(|d| d.insert_temp(slot, jump));
                    }
                    conversation(ui, Rect::NOTHING, Id::NULL, 1);
                    if pass == 1 {
                        let slot = key(ctx);
                        let p = ctx.data(|d| d.get_temp::<Pass>(slot)).unwrap();
                        let id = p.next().unwrap();
                        assert_eq!(id, mark);
                        ctx.memory_mut(|m| m.request_focus(id));
                        ctx.data_mut(|d| d.remove::<Pass>(slot));
                    }
                });
            });
            if pass == 0 {
                assert!(ctx.read_response(mark).is_none());
            }
            if pass == 2 {
                let area = ctx.read_response(mark).unwrap();
                assert!(area.has_focus());
                assert!(!area.sense.senses_click() && !area.sense.senses_drag());
            }
        }
    }
}
