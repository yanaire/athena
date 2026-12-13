use super::super::super::{Kind, Preview, Tab, index::sample};
use super::super::Visit;
use super::visit;
use crate::locale::{Language, activate};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

struct Screen {
    ctx: Context,
    panel: Preview,
    here: Visit,
    width: f32,
    labels: Vec<(String, Rect)>,
}

impl Screen {
    fn new(width: f32) -> Self {
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        activate(Language::English);
        Self {
            ctx,
            panel: Preview::default(),
            here: visit("env", "project", "a", 1),
            width,
            labels: Vec::new(),
        }
    }

    fn with_samples(width: f32) -> Self {
        let mut s = Self::new(width);
        s.paint();
        s.click("Load sample results");
        s.label("Conversation results");
        s
    }

    fn frame(&mut self, events: Vec<Event>) {
        let here = self.here;
        let data = sample().unwrap();
        let mut quote = None;
        let out = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 656.))),
                events,
                ..Default::default()
            },
            |ctx| {
                self.panel.visit(Some(here.id()));
                let mut snapshot = here.begin(ctx, data);
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(15, 12)))
                    .show(ctx, |ui| {
                        ui.add_space(34.);
                        ui.push_id(here.id(), |ui| {
                            self.panel.render(ui, data, &mut snapshot, None, &mut quote)
                        });
                    });
                assert!(snapshot.commit(ctx, data, Some(here)));
            },
        );
        assert!(quote.is_none() && self.panel.pending.is_none());
        self.labels = out
            .shapes
            .into_iter()
            .filter_map(|c| {
                let Shape::Text(t) = c.shape else { return None };
                let r = t.galley.rect.translate(t.pos.to_vec2());
                c.clip_rect
                    .contains(r.center())
                    .then(|| (t.galley.text().to_owned(), r))
            })
            .collect();
    }

    fn paint(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }

    fn label(&self, s: &str) -> Rect {
        self.labels
            .iter()
            .find(|(text, _)| text == s)
            .unwrap_or_else(|| panic!("Missing {s}: {:?}", self.labels))
            .1
    }

    fn click(&mut self, s: &str) {
        let pos = self.label(s).center();
        self.pointer(pos, true);
        self.pointer(pos, false);
        self.paint();
    }

    fn pointer(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }

    fn go(&mut self, v: Visit) {
        self.here = v;
        self.paint();
        assert_eq!(self.panel.active_tab(), Tab::Conversation);
        assert_eq!(self.panel.opened, None);
    }
}

#[test]
fn only_load_sample_results_reveals_the_three_files() {
    for (language, empty, load) in [
        (Language::English, "No outputs yet", "Load sample results"),
        (
            Language::Korean,
            "아직 결과가 없습니다",
            "예시 결과 불러오기",
        ),
    ] {
        let mut s = Screen::new(408.);
        activate(language);
        let data = sample().unwrap();
        s.paint();
        assert!(!s.here.begin(&s.ctx, data).loaded);
        s.label(empty);
        s.label(load);
        for tab in [
            Tab::Conversation,
            Tab::Library,
            Tab::Cad,
            Tab::Results,
            Tab::Conversation,
        ] {
            s.click(tab.label());
            assert_eq!(s.panel.active_tab(), tab);
            assert!(!s.here.begin(&s.ctx, data).loaded);
            for item in &data.receipts {
                assert!(s.labels.iter().all(|(text, _)| text != item.name));
            }
        }
        s.label(empty);
        s.click(load);
        assert!(s.here.begin(&s.ctx, data).loaded);
        for item in &data.receipts {
            s.label(item.name);
        }
        // Opening the outputs panel again is not a request to reset this thread.
        s.panel = Preview::default();
        s.paint();
        for item in &data.receipts {
            s.label(item.name);
        }
    }
}

#[test]
fn a_late_button_release_does_not_load_another_visit() {
    for back in [false, true] {
        let mut s = Screen::new(368.);
        s.paint();
        let a = s.here;
        let b = visit("env", "project", "b", 2);
        let pos = s.label("Load sample results").center();
        s.pointer(pos, true);
        s.go(b);
        if back {
            s.go(Visit { generation: 3, ..a });
        }
        s.pointer(pos, false);
        s.paint();
        s.label("No outputs yet");
        let data = sample().unwrap();
        assert!(!a.begin(&s.ctx, data).loaded);
        assert!(!b.begin(&s.ctx, data).loaded);
        s.click("Load sample results");
        assert_eq!(a.begin(&s.ctx, data).loaded, back);
        assert_eq!(b.begin(&s.ctx, data).loaded, !back);
    }
}

#[test]
fn tabs_wrap_and_the_sample_viewers_do_not_cross_route() {
    for width in [408., 368., 275.] {
        let mut s = Screen::with_samples(width);
        for (language, labels) in [
            (
                Language::English,
                ["This conversation", "Bookshelf", "CAD", "Results"],
            ),
            (Language::Korean, ["이 대화", "서재", "CAD", "결과"]),
        ] {
            activate(language);
            s.paint();
            let rects = labels.map(|label| s.label(label));
            for (i, rect) in rects.iter().enumerate() {
                // Include the icon and button padding on both sides.
                assert!(rect.left() >= 15. + 24. && rect.right() <= width - 15. - 7.);
                assert!(rects[..i].iter().all(|r| !r.intersects(*rect)));
            }
            if language == Language::English {
                assert!(rects[3].top() > rects[0].bottom());
            }
            s.click("CAD");
            s.label("AthenaModel.step");
            s.label("60 × 40 × 4 mm");
            assert_eq!(s.panel.active_tab(), Tab::Cad);
            s.click(labels[3]);
            s.label("rc_response.csv");
            s.label("−10");
            assert_eq!(s.panel.active_tab(), Tab::Results);
            s.click(labels[1]);
            assert_eq!(s.panel.active_tab(), Tab::Library);
            s.click(labels[0]);
            assert_eq!(s.panel.active_tab(), Tab::Conversation);
        }
    }
}

#[test]
fn opening_outputs_highlights_their_category_and_returns_to_the_conversation() {
    let mut s = Screen::with_samples(408.);
    s.label("Sample only · Research engine disconnected");
    for (name, tab) in [
        ("manuscript-draft.md", Tab::Library),
        ("rc_response.csv", Tab::Results),
        ("AthenaModel.step", Tab::Cad),
    ] {
        s.click(name);
        assert_eq!(s.panel.active_tab(), tab);
        if tab == Tab::Library {
            s.click("2");
            activate(Language::Korean);
            s.paint();
            s.label("How the curve was calculated");
            assert_eq!(s.panel.opened, Some(Kind::Report));
            activate(Language::English);
            s.paint();
        }
        s.click("Add to library");
        s.label("Remove from library");
        s.click("‹ This conversation");
        assert_eq!(s.panel.active_tab(), Tab::Conversation);
    }
    s.click("Bookshelf");
    assert!(
        s.labels
            .iter()
            .all(|(text, _)| text != "rc_response.csv" && text != "AthenaModel.step")
    );
    s.click("manuscript-draft.md");
    s.label("How the curve was calculated");
    s.click("‹ Bookshelf");
    s.label("Saved papers");
}

#[test]
fn viewer_needs_a_loaded_thread_or_a_saved_copy_in_this_project() {
    let mut s = Screen::with_samples(368.);
    s.click("CAD");
    s.click("Add to library");
    let b = visit("env", "project", "b", 2);
    s.go(b);
    s.label("No outputs yet");
    s.click("CAD");
    s.label("AthenaModel.step");
    s.click("Results");
    s.label("No sample data yet.");
    s.click("View conversation outputs");
    s.label("No outputs yet");
    assert!(!b.begin(&s.ctx, sample().unwrap()).loaded);
    let a = visit("env", "project", "a", 3);
    s.go(a);
    s.label("Conversation results");
    s.click("CAD");
    s.label("Remove from library");
    s.go(Visit { generation: 4, ..b });
    s.click("CAD");
    s.click("Remove from library");
    s.label("No sample model yet.");
    s.go(Visit { generation: 5, ..a });
    s.click("CAD");
    s.label("Add to library");
    for other in [
        visit("env", "other", "a", 6),
        visit("second", "project", "a", 7),
    ] {
        s.go(other);
        s.click("CAD");
        s.label("No sample model yet.");
        s.click("View conversation outputs");
        s.click("Load sample results");
        s.click("CAD");
        s.label("Add to library");
    }
}

#[test]
fn a_pressed_tab_cannot_follow_a_thread_switch_or_return() {
    let mut s = Screen::with_samples(368.);
    let pos = s.label("Results").center();
    s.pointer(pos, true);
    s.go(visit("env", "project", "b", 2));
    s.go(visit("env", "project", "a", 3));
    s.pointer(pos, false);
    s.paint();
    assert_eq!(s.panel.active_tab(), Tab::Conversation);
    s.label("Conversation results");
    s.click("Results");
    s.label("rc_response.csv");
}
