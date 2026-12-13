use super::*;
use egui::{CentralPanel, Event, Key, PointerButton, Pos2, RawInput, TextEdit, vec2};

struct Harness {
    ctx: Context,
    state: State,
    owner: Option<Id>,
    requested: bool,
    safe: bool,
    size: Vec2,
    focused: bool,
    editor: Id,
    text: String,
    forced: bool,
    dismissals: usize,
    activations: usize,
    keys: usize,
    background: usize,
    under: Pos2,
    close: Id,
    launch: Id,
    launch_pos: Pos2,
    sheet_rect: Rect,
    lane: Rect,
    other: bool,
    other_escape: usize,
}

impl Harness {
    fn new() -> Self {
        let mut this = Self {
            ctx: Context::default(),
            state: State::default(),
            owner: Some(Id::new("test-visit")),
            requested: false,
            safe: true,
            size: vec2(840., 560.),
            focused: true,
            editor: Id::new("existing-editor"),
            text: "Keep this draft.".into(),
            forced: false,
            dismissals: 0,
            activations: 0,
            keys: 0,
            background: 0,
            under: Pos2::ZERO,
            close: Id::NULL,
            launch: Id::NULL,
            launch_pos: Pos2::ZERO,
            sheet_rect: Rect::NOTHING,
            lane: Rect::NOTHING,
            other: false,
            other_escape: 0,
        };
        this.frame(vec![]);
        this.focus(this.editor);
        this.frame(vec![]);
        this
    }

    fn focus(&self, id: Id) {
        self.ctx.memory_mut(|m| m.request_focus(id));
    }

    fn frame(&mut self, events: Vec<Event>) {
        let ctx = self.ctx.clone();
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            focused: self.focused,
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            let (_shield, close) = self.state.show(
                ctx,
                self.owner,
                self.requested,
                self.safe,
                Color32::from_black_alpha(60),
                |ui| {
                    self.sheet_rect = ui.max_rect();
                    let button = ui.button("Close");
                    self.close = button.id;
                    let run = ui.button("Load sample");
                    self.launch = run.id;
                    self.launch_pos = run.rect.center();
                    if run.clicked() {
                        self.activations += 1;
                    }
                    button
                },
            );
            if close {
                self.dismissals += 1;
                self.requested = false;
            }
            // Mirrors App::shortcuts before the header/sidebar, and a normal
            // keyboard owner plus pointer targets behind the sheet.
            if ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, Event::Key { pressed: true, .. }))
            }) {
                self.keys += 1;
            }
            egui::SidePanel::left("test-rail")
                .exact_width(208.)
                .show(ctx, |ui| {
                    let r = ui.button("Other thread");
                    self.under = r.rect.center();
                    if r.clicked() {
                        self.background += 1;
                    }
                });
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                self.lane = ui.max_rect();
                let editor = ui.add(TextEdit::singleline(&mut self.text).id(self.editor));
                if self.forced {
                    editor.request_focus();
                }
                if editor.has_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
                    self.background += 1;
                }
            });
            if self.other {
                let dialog = Modal::new(Id::new("other")).show(ctx, |ui| {
                    if ui.button("Another modal").clicked() {
                        self.background += 1;
                    }
                });
                if dialog.should_close() {
                    self.other_escape += 1;
                }
            }
        });
    }

    fn open(&mut self) {
        self.requested = true;
        self.frame(vec![]);
        self.frame(vec![]);
        assert!(self.state.visible());
    }
    fn key(&mut self, key: Key) {
        self.frame(vec![key_event(key, true, Modifiers::NONE)]);
        self.frame(vec![key_event(key, false, Modifiers::NONE)]);
    }
    fn click(&mut self, pos: Pos2) {
        self.frame(pointer(pos, true));
        self.frame(pointer(pos, false));
    }
}

fn key_event(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}
fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn sheet_width_comes_from_viewport_without_reserving_the_chat_lane() {
    for (w, want) in [
        (980., 411.6),
        (840., 352.8),
        (760., 320.),
        (759., 384.),
        (320., 281.6),
    ] {
        let mut h = Harness::new();
        h.size.x = w;
        h.frame(vec![]);
        let lane = h.lane;
        h.open();
        assert_eq!(h.lane, lane);
        assert!(
            (h.sheet_rect.width() - want).abs() <= 0.51,
            "{w} {:?}",
            h.sheet_rect
        );
        assert!((h.sheet_rect.right() - w).abs() <= 0.51);
        assert_eq!(h.sheet_rect.height(), 560.);
    }
}

#[test]
fn outside_release_and_escape_do_not_activate_or_edit_the_underlying_window() {
    let mut h = Harness::new();
    h.open();
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(h.close));
    h.frame(vec![
        Event::Text("wrong".into()),
        Event::Paste("wrong".into()),
        key_event(Key::O, true, Modifiers::COMMAND),
        key_event(Key::Enter, true, Modifiers::COMMAND),
    ]);
    h.frame(vec![
        key_event(Key::O, false, Modifiers::COMMAND),
        key_event(Key::Enter, false, Modifiers::COMMAND),
    ]);
    assert_eq!(h.text, "Keep this draft.");
    assert_eq!((h.keys, h.dismissals, h.background), (0, 0, 0));
    h.click(h.under);
    assert_eq!((h.dismissals, h.background), (1, 0));
    h.frame(vec![]);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(h.editor));
    h.open();
    h.key(Key::Escape);
    assert_eq!((h.keys, h.dismissals, h.background), (0, 2, 0));
    h.click(h.under);
    assert_eq!(h.background, 1);
}

#[test]
fn only_the_sheet_handles_buttons_tab_enter_and_forced_background_focus() {
    let mut h = Harness::new();
    h.open();
    h.forced = true;
    h.click(h.launch_pos);
    assert_eq!((h.activations, h.dismissals, h.background), (1, 0, 0));
    h.focus(h.close);
    h.key(Key::Tab);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(h.launch));
    h.key(Key::Enter);
    assert_eq!(
        (h.activations, h.keys, h.dismissals, h.background),
        (2, 0, 0, 0)
    );
    h.key(Key::Tab);
    h.frame(vec![]);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(h.close));
    h.key(Key::Enter);
    assert_eq!(
        (h.activations, h.keys, h.dismissals, h.background),
        (2, 0, 1, 0)
    );
}

#[test]
fn resize_new_visit_and_lost_focus_cancel_in_flight_pointer_activation() {
    for crossing in 0..4 {
        let mut h = Harness::new();
        h.open();
        let pos = h.launch_pos;
        h.frame(pointer(pos, true));
        match crossing {
            0 => h.size.x += 1.,
            1 => h.owner = Some(Id::new("new-account")),
            2 => h.focused = false,
            _ => h.requested = false,
        }
        h.frame(pointer(pos, false));
        h.focused = true;
        h.frame(vec![]);
        assert_eq!(
            (h.activations, h.background, h.dismissals),
            (0, 0, 0),
            "crossing {crossing}"
        );
        if h.requested {
            h.click(h.launch_pos);
            assert_eq!(h.activations, 1);
        }
    }
}

#[test]
fn a_conflicting_modal_gets_only_its_own_next_input() {
    let mut h = Harness::new();
    h.open();
    h.safe = false;
    h.other = true;
    h.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Escape, false, Modifiers::NONE)]);
    assert!(!h.state.visible());
    assert_eq!(
        (h.dismissals, h.other_escape, h.background, h.keys),
        (0, 0, 0, 0)
    );
    h.key(Key::Escape);
    assert_eq!(
        (h.dismissals, h.other_escape, h.background, h.keys),
        (0, 1, 0, 1)
    );
    h.safe = true;
    h.frame(vec![]);
    assert!(!h.state.visible());
    h.other = false;
    h.frame(vec![]);
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.state.visible());
}

#[test]
fn existing_editor_composition_is_not_intercepted_and_sheet_ime_never_confirms() {
    let mut h = Harness::new();
    h.requested = true;
    h.frame(vec![
        Event::Ime(egui::ImeEvent::Enabled),
        Event::Ime(egui::ImeEvent::Preedit("ㅇ".into())),
    ]);
    assert!(!h.state.visible());
    h.frame(vec![
        Event::Ime(egui::ImeEvent::Commit("예".into())),
        Event::Ime(egui::ImeEvent::Disabled),
    ]);
    assert!(!h.state.visible());
    assert!(h.text.contains("예"));
    let draft = h.text.clone();
    h.open();
    h.focus(h.launch);
    h.frame(vec![
        Event::Ime(egui::ImeEvent::Commit("침투".into())),
        key_event(Key::Enter, true, Modifiers::NONE),
    ]);
    h.frame(vec![key_event(Key::Enter, false, Modifiers::NONE)]);
    h.frame(vec![
        Event::Ime(egui::ImeEvent::Disabled),
        key_event(Key::Escape, true, Modifiers::NONE),
    ]);
    h.frame(vec![key_event(Key::Escape, false, Modifiers::NONE)]);
    assert_eq!(h.text, draft);
    assert_eq!(
        (h.activations, h.dismissals, h.background, h.keys),
        (0, 0, 0, 0)
    );
}

#[test]
fn delayed_and_repeated_escape_cannot_dismiss_two_surfaces() {
    let mut h = Harness::new();
    h.open();
    h.focused = false;
    h.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    h.focused = true;
    h.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Escape, false, Modifiers::NONE)]);
    assert_eq!(h.dismissals, 0);
    h.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Escape, false, Modifiers::NONE)]);
    assert_eq!((h.dismissals, h.background, h.keys), (1, 0, 0));
    h.key(Key::Escape);
    assert_eq!(h.keys, 1);
}

#[test]
fn blocked_or_unavailable_sheet_leaves_input_alone() {
    for mode in 0..3 {
        let mut h = Harness::new();
        h.requested = true;
        match mode {
            0 => h.safe = false,
            1 => h.owner = None,
            _ => h.requested = false,
        }
        h.frame(vec![Event::Text("ABC".into())]);
        assert!(h.text.contains("ABC"));
        h.key(Key::F1);
        h.click(h.under);
        assert_eq!(h.keys, 1);
        assert_eq!(h.background, 1);
        assert!(!h.state.visible());
    }
}

#[test]
fn only_nonmaximized_outputs_at_or_below_980_are_eligible() {
    for width in [
        320., 759., 760., 800., 840., 980., 980.5, 981., 1023., 1024., 1280.,
    ] {
        assert_eq!(wants_sheet(true, false, width), width <= 980.);
        assert!(!wants_sheet(false, false, width));
        assert!(!wants_sheet(false, true, width));
        assert!(!wants_sheet(true, true, width));
    }
}

#[test]
fn reverse_tab_stays_inside_and_held_enter_does_not_double_activate() {
    let mut h = Harness::new();
    h.open();
    h.frame(vec![key_event(Key::Tab, true, Modifiers::SHIFT)]);
    h.frame(vec![key_event(Key::Tab, false, Modifiers::SHIFT)]);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(h.launch));
    h.frame(vec![key_event(Key::Enter, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Enter, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Enter, false, Modifiers::NONE)]);
    assert_eq!(
        (h.activations, h.dismissals, h.background, h.keys),
        (1, 0, 0, 0)
    );
    h.frame(vec![
        key_event(Key::Escape, true, Modifiers::NONE),
        key_event(Key::Enter, true, Modifiers::NONE),
    ]);
    h.frame(vec![
        key_event(Key::Escape, false, Modifiers::NONE),
        key_event(Key::Enter, false, Modifiers::NONE),
    ]);
    assert_eq!(
        (h.activations, h.dismissals, h.background, h.keys),
        (1, 1, 0, 0)
    );
}

#[test]
fn replacing_all_tools_while_dismissing_must_not_forward_the_in_flight_press() {
    let mut h = Harness::new();
    h.open();
    h.frame(pointer(h.under, true));
    // A switch discards Tools wholesale, before App::shortcuts.
    h.state = State::default();
    h.requested = false;
    h.owner = Some(Id::new("other-thread"));
    let mut input = pointer(h.under, false);
    input.push(key_event(Key::Enter, true, Modifiers::NONE));
    h.frame(input);
    h.frame(vec![key_event(Key::Enter, true, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::Enter, false, Modifiers::NONE)]);
    assert_eq!(
        (h.activations, h.dismissals, h.background, h.keys),
        (0, 0, 0, 0)
    );
    h.key(Key::F1);
    assert_eq!(h.keys, 1);
}

#[test]
fn focus_loss_between_press_and_release_invalidates_the_old_press() {
    let mut h = Harness::new();
    h.open();
    h.frame(pointer(h.launch_pos, true));
    h.focused = false;
    h.frame(vec![Event::WindowFocused(false)]);
    h.focused = true;
    let mut release = pointer(h.launch_pos, false);
    release.insert(0, Event::WindowFocused(true));
    h.frame(release);
    assert_eq!(
        (h.activations, h.dismissals, h.background, h.keys),
        (0, 0, 0, 0)
    );
    h.click(h.launch_pos);
    assert_eq!(h.activations, 1);
}

#[test]
fn outside_drag_or_right_click_is_not_dismissal() {
    let mut h = Harness::new();
    h.open();
    h.frame(pointer(h.under, true));
    h.frame(pointer(h.launch_pos, false));
    h.frame(pointer(h.launch_pos, true));
    h.frame(pointer(h.under, false));
    for pressed in [true, false] {
        h.frame(vec![Event::PointerButton {
            pos: h.under,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
    assert_eq!(
        (h.activations, h.dismissals, h.background, h.keys),
        (0, 0, 0, 0)
    );
}

#[test]
fn outgoing_overlay_never_runs_narrow_or_wide_global_shortcuts_on_transition() {
    let mut h = Harness::new();
    h.open();
    h.size.x = 1024.;
    h.requested = false;
    h.frame(vec![key_event(Key::Comma, true, Modifiers::COMMAND)]);
    h.frame(vec![key_event(Key::Comma, false, Modifiers::COMMAND)]);
    assert_eq!(h.keys, 0);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(h.editor));
    h.frame(vec![key_event(Key::Comma, true, Modifiers::COMMAND)]);
    assert_eq!(h.keys, 1);
}

#[test]
fn profile_replacement_with_focus_loss_and_delayed_release_stays_inert() {
    let mut h = Harness::new();
    h.open();
    h.frame(pointer(h.launch_pos, true));
    h.focused = false;
    h.frame(vec![Event::WindowFocused(false)]);
    h.focused = true;
    h.frame(vec![Event::WindowFocused(true)]);
    h.frame(pointer(h.launch_pos, false));
    assert_eq!((h.activations, h.background, h.dismissals), (0, 0, 0));
    h.frame(vec![key_event(Key::O, true, Modifiers::COMMAND)]);
    h.click(h.under);
    h.frame(vec![key_event(Key::O, true, Modifiers::COMMAND)]);
    h.frame(vec![key_event(Key::O, false, Modifiers::COMMAND)]);
    assert_eq!((h.keys, h.dismissals), (0, 1));
    h.frame(vec![key_event(Key::O, true, Modifiers::COMMAND)]);
    assert_eq!(h.keys, 1);
}

#[test]
fn simultaneous_pointer_release_and_enter_do_not_compete_for_two_buttons() {
    let mut h = Harness::new();
    h.open();
    h.frame(pointer(h.launch_pos, true));
    let mut release = pointer(h.launch_pos, false);
    release.push(key_event(Key::Enter, true, Modifiers::COMMAND));
    h.frame(release);
    h.frame(vec![key_event(Key::Enter, false, Modifiers::COMMAND)]);
    assert_eq!(
        (h.activations, h.dismissals, h.background, h.keys),
        (0, 0, 0, 0)
    );
    h.click(h.launch_pos);
    assert_eq!(h.activations, 1);
}

#[test]
fn a_preexisting_popup_keeps_the_editor_and_the_first_escape() {
    let mut h = Harness::new();
    h.requested = true;
    let menu = Id::new("priority-window");
    egui::Popup::open_id(&h.ctx, menu);
    h.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    assert!(!h.state.visible());
    assert_eq!((h.keys, h.dismissals), (1, 0));
    egui::Popup::close_id(&h.ctx, menu);
    h.frame(vec![key_event(Key::Escape, false, Modifiers::NONE)]);
    h.frame(vec![]);
    assert!(h.state.visible());
}

#[test]
fn a_window_already_above_the_page_is_never_replaced_by_the_sheet() {
    let mut h = Harness::new();
    h.other = true;
    h.frame(vec![]);
    h.frame(vec![]);
    h.requested = true;
    h.key(Key::Escape);
    assert!(!h.state.visible());
    assert_eq!((h.other_escape, h.dismissals), (1, 0));
}
