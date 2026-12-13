//! A settle/unsettle shortcut or palette pick must still refer to the
//! conversation and direction that were visible before activation.
use super::*;
use egui::{Event, Id, PointerButton, Response};

#[derive(Clone, Default)]
pub(super) struct Guard {
    shown: Option<(u64, Id)>,
    menu: Option<(u64, Id)>,
    pressed: Option<u64>,
    intent: Option<(u64, Id, bool)>,
}

// NativeHost owns this in-process Workspace. The capability and local
// watches are freshness checks, not grants for a remote session.
pub(super) fn scope(app: &App, ctx: &Context, palette: bool) -> Option<Id> {
    if egui::Popup::is_any_open(ctx) {
        return None;
    }
    shared_scope(app, ctx, palette)
}

pub(super) fn title_scope(app: &App, ctx: &Context, popup: Id) -> Option<Id> {
    if app.commands.palette || !egui::Popup::is_id_open(ctx, popup) {
        return None;
    }
    shared_scope(app, ctx, false)
}

fn shared_scope(app: &App, ctx: &Context, palette: bool) -> Option<Id> {
    let clock = app.jobs.provider_clock();
    if !app.jobs.provider_catalog_ready(clock)
        || app.pending_sync
        || app.composer_covered()
        || app.commands.picker.open()
        || app.commands.new_thread.is_some()
        || app.commands.ime_owner.is_some()
        || app.commands.find
        || app.rename.is_some()
        || app.forge.open()
        || app.stash_open
        || app.guest.dialog_open()
        || app.inbox.tag_dialog_open()
        || app.tools.review.dialog_open()
        || app.tools.panel == Panel::Device
        || (app.tools.panel != Panel::None && app.commands.maximized)
        || (app.tools.panel == Panel::Terminal && app.tools.terminals.focused)
        || (app.tools.panel == Panel::Browser && app.tools.browser.focused)
        || app.outputs_sheet_layout(ctx)
        || app.permission_pending()
        || app.sending.is_some()
        || app.voice.busy()
        || !ctx.input(|i| i.focused)
        || ctx.memory(|m| {
            m.top_modal_layer()
                .is_some_and(|l| !palette || l.id != Id::new("command-palette"))
        })
        || [
            Job::Shell,
            Job::Thread,
            Job::Access,
            Job::Bindings,
            Job::Setup,
            Job::ApplyPermission,
            Job::Create,
            Job::Mutate,
            Job::MoveThread,
            Job::Open,
            Job::Focus,
            Job::GrantFolder,
            Job::UpdateProject,
            Job::Handoff,
            Job::Send,
            Job::Guest,
            Job::Rewind,
            Job::Attachment,
            Job::ModeLimits,
            Job::CustomKeys,
            Job::NewProject,
        ]
        .into_iter()
        .any(|j| app.jobs.busy(j))
    {
        return None;
    }
    let t = &app.detail["thread"];
    let mut providers = rows(&app.config, "providers")
        .iter()
        .filter(|p| p["instanceId"] == app.provider);
    let provider = providers.next()?;
    if providers.next().is_some()
        || !picker::eligible(&app.config, provider, &app.project)
        || crate::chat::known_mode_label(&app.runtime).is_none()
        || crate::settings::Policy::from_config(&app.config).mode_denied(&app.runtime)
    {
        return None;
    }
    Some(Id::new((
        app.generation,
        clock,
        s(&app.config["environment"], "environmentId"),
        &app.project,
        &app.thread,
        (&app.provider, s(provider, "driver")),
        &app.model,
        &app.runtime,
        app.shell["snapshotSequence"].as_u64()?,
        s(app.project_row(), "workspaceRoot"),
        s(t, "worktreePath"),
        (
            t["updatedAt"].as_str()?,
            t["settledOverride"].as_str(),
            rows(&app.detail, "runs").last().map(|r| s(r, "id")),
        ),
    )))
}

fn owner(app: &App, ctx: &Context, palette: bool) -> Option<Id> {
    if app.archived || app.config["environment"]["capabilities"]["threadSettlement"] != true {
        return None;
    }
    scope(app, ctx, palette)
}

#[derive(PartialEq)]
enum Gesture {
    Key(Key, Modifiers),
    Press,
    Release,
    Click,
    Quiet,
    Mixed,
}

// TextEdit can consume part of a mixed input before the palette row runs.
fn gesture(ctx: &Context) -> Gesture {
    ctx.input(|i| {
        let mut g = Gesture::Quiet;
        for e in &i.raw.events {
            g = match e {
                Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    ..
                } if g == Gesture::Quiet && !i.pointer.any_down() => Gesture::Key(*key, *modifiers),
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                    ..
                } if *modifiers == Modifiers::NONE => match (g, *pressed) {
                    (Gesture::Quiet, true) => Gesture::Press,
                    (Gesture::Quiet, false) => Gesture::Release,
                    (Gesture::Press, false) => Gesture::Click,
                    _ => return Gesture::Mixed,
                },
                Event::Key { pressed: true, .. }
                | Event::PointerButton { .. }
                | Event::Ime(_)
                | Event::WindowFocused(_)
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Copy
                | Event::Cut
                | Event::PointerGone => return Gesture::Mixed,
                _ => continue,
            };
        }
        g
    })
}

pub(super) fn observe(app: &mut App, ctx: &Context) -> Option<Id> {
    let palette = app.commands.palette;
    let current = owner(app, ctx, palette);
    app.commands.settle.observe(ctx, palette, current)
}

impl Guard {
    pub(super) fn observe(
        &mut self,
        ctx: &Context,
        palette: bool,
        current: Option<Id>,
    ) -> Option<Id> {
        let pass = ctx.cumulative_pass_nr();
        let previous = self.shown.take();
        self.shown = current.map(|id| (pass, id));
        self.intent = None;
        let same = previous
            .is_some_and(|(last, id)| last.checked_add(1) == Some(pass) && Some(id) == current);
        if !palette || !same || self.menu.map(|(_, id)| id) != current {
            self.menu = None;
            self.pressed = None;
        }
        current.filter(|_| !palette && same && matches!(gesture(ctx), Gesture::Key(..)))
    }

    pub(super) fn consume(&mut self, ctx: &Context) -> Option<(Id, bool)> {
        let (pass, id, palette) = self.intent.take()?;
        (pass == ctx.cumulative_pass_nr()).then_some((id, palette))
    }

    pub(super) fn shortcut(&mut self, ctx: &Context, owner: Id) {
        self.intent = Some((ctx.cumulative_pass_nr(), owner, false));
    }

    pub(super) fn open_palette(&mut self) {
        self.menu = self.shown;
        self.intent = None;
        self.pressed = None;
    }

    pub(super) fn listed(&self) -> bool {
        self.menu.is_some()
    }

    pub(super) fn palette_pick(&mut self, r: &Response, picked: bool) -> bool {
        self.pick(r, picked, gesture(&r.ctx))
    }

    pub(super) fn title_pick(&mut self, r: &Response, picked: bool) -> bool {
        // egui-winit may emit both events for a single Space keypress.
        // This exception applies to the focused menu button, never a text field.
        let paired_space = r.has_focus() && r.ctx.input(|i| {
            !i.pointer.any_down() && matches!(i.raw.events.as_slice(),
                [Event::Key { key: Key::Space, pressed:true, repeat:false, modifiers, .. }, Event::Text(s)]
                if *modifiers == Modifiers::NONE && s == " ")
        });
        let input = if paired_space {
            Gesture::Key(Key::Space, Modifiers::NONE)
        } else {
            gesture(&r.ctx)
        };
        self.pick(r, picked, input)
    }

    fn pick(&mut self, r: &Response, picked: bool, input: Gesture) -> bool {
        let pass = r.ctx.cumulative_pass_nr();
        let held = self
            .pressed
            .take()
            .is_some_and(|p| p.checked_add(1) == Some(pass));
        let Some((_, id)) = self.menu.filter(|(opening, _)| *opening < pass) else {
            return false;
        };
        let valid = match input {
            Gesture::Press | Gesture::Quiet if r.is_pointer_button_down_on() => {
                if held || r.ctx.input(|i| i.pointer.primary_pressed()) {
                    self.pressed = Some(pass);
                }
                false
            }
            Gesture::Click => r.clicked_by(PointerButton::Primary),
            Gesture::Release => held && r.clicked_by(PointerButton::Primary),
            Gesture::Key(Key::Enter | Key::Space, mods) => mods == Modifiers::NONE,
            _ => false,
        };
        if picked && valid {
            self.intent = Some((pass, id, true));
            return true;
        }
        false
    }
}

fn consistent(row: &Value, detail: &Value) -> bool {
    let t = &detail["thread"];
    let Some(runs) = detail["runs"].as_array() else {
        return false;
    };
    let Some(latest) = row.get("latestRunId") else {
        return false;
    };
    [
        "updatedAt",
        "settledOverride",
        "modelSelection",
        "providerInstanceId",
        "runtimeMode",
    ]
    .iter()
    .all(|field| row[*field] == t[*field])
        && (matches!(t.get("settledOverride"), Some(Value::Null))
            || matches!(t["settledOverride"].as_str(), Some("active" | "settled")))
        && [row, t]
            .iter()
            .all(|v| v["guestShare"].is_null() && v["handoff"].is_null())
        && row["activeRunId"].is_null()
        && !crate::chat::prompt_pending(row, detail)
        && runs.iter().all(|r| r["completedAt"].is_string())
        && match runs.last() {
            None => latest.is_null(),
            Some(last) => latest
                .as_str()
                .is_some_and(|id| !id.trim().is_empty() && last["id"] == id),
        }
}

pub(super) fn take(app: &mut App, ctx: &Context) -> Option<Value> {
    let (id, palette) = app.commands.settle.consume(ctx)?;
    if owner(app, ctx, palette)? != id {
        return None;
    }
    let target = app.command_target()?;
    app.settings.ready_checkout(&target)?;
    let row = target.row;
    if row["providerInstanceId"] != app.provider
        || row["modelSelection"]["instanceId"] != app.provider
        || row["modelSelection"]["model"] != app.model
        || app.model.trim().is_empty()
        || row["runtimeMode"] != app.runtime
        || !consistent(row, target.detail)
    {
        return None;
    }
    Some(crate::inbox::settlement_action(row))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settle_uses_the_shell_override_and_the_last_completed_turn() {
        let mut row = json!({"updatedAt":"time","settledAt":"older","settledOverride":"active","latestRunId":"a"});
        let mut detail = json!({"thread":{"updatedAt":"time","settledOverride":"active"},"runs":[{"id":"a","completedAt":"time"}]});
        assert!(consistent(&row, &detail));
        assert_eq!(
            crate::inbox::settlement_action(&row),
            json!({"type":"thread.settle","expectedLatestRunId":"a"})
        );
        row["settledOverride"] = json!("settled");
        assert!(!consistent(&row, &detail));
        detail["thread"]["settledOverride"] = json!("settled");
        assert!(consistent(&row, &detail));
        assert_eq!(
            crate::inbox::settlement_action(&row),
            json!({"type":"thread.unsettle","reason":"user"})
        );
        detail["runs"][0]["id"] = json!("b");
        assert!(!consistent(&row, &detail));
        row["latestRunId"] = json!("b");
        detail["runs"][0]["completedAt"] = Value::Null;
        assert!(!consistent(&row, &detail));
    }

    #[test]
    fn only_one_fresh_gesture_can_activate_a_settle_choice() {
        let ctx = Context::default();
        let key = Event::Key {
            key: Key::S,
            physical_key: None,
            pressed: true,
            modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
            repeat: false,
        };
        let press = |pressed| Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for events in [
            vec![key.clone(), key.clone()],
            vec![key.clone(), Event::Copy],
            vec![key.clone(), press(true)],
            vec![press(false), press(true)],
            vec![press(true), Event::Paste("x".into()), press(false)],
            vec![Event::Ime(egui::ImeEvent::Commit("가".into())), key],
        ] {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    assert!(gesture(ctx) == Gesture::Mixed);
                },
            );
        }
    }
}
