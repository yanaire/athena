use super::*;
use egui::{Context, Event, Id, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, pos2};

#[test]
fn first_fit_then_scroll_without_narrowing_the_longest_word() {
    let c = [
        Column {
            word: 50.,
            natural: 150.,
        },
        Column {
            word: 100.,
            natural: 300.,
        },
    ];
    assert_eq!(fit(&c, 100.), [50., 100.]);
    assert_eq!(fit(&c, 324.), [100., 200.]);
    assert_eq!(fit(&c, 924.), [300., 600.]);
    for lane in 100..920 {
        let sizes = fit(&c, lane as f32);
        assert!(sizes[0] >= 50. && sizes[1] >= 100.);
        assert!((sizes.iter().sum::<f32>() + GAP - (lane as f32).max(174.)).abs() <= 1.);
    }
}

#[test]
fn path_width_is_capped_and_the_budget_has_a_plain_grid_fallback() {
    let ctx = Context::default();
    let _ = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(196., 480.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!((80.0..=200.).contains(&ui.available_width()));
                let build = |chars: usize| LayoutJob {
                    text: "x".repeat(chars),
                    ..Default::default()
                };
                assert!(Plan::for_lane(ui, &[]).is_none());
                assert!(Plan::for_lane(ui, &[vec![]]).is_none());
                assert!(Plan::for_lane(ui, &[vec![build(2); 17]]).is_none());
                assert!(Plan::for_lane(ui, &[vec![build(2); 2], vec![build(3)]]).is_none());
                assert!(Plan::for_lane(ui, &[vec![build(16 * 1024 + 1)]]).is_none());
                assert!(Plan::for_lane(ui, &vec![vec![build(2)]; 513]).is_none());
                assert_eq!(
                    Plan::for_lane(ui, &[vec![build(400)]]).unwrap().widths,
                    [CAP]
                );
            });
        },
    );
}

const MARKDOWN: &str = "Lead\n\nSignal | Notes\n--- | ---\nsample | Some text that will wrap across several lines on small screens.\nChannel | Last row\n\nTail";

struct Seen {
    labels: Vec<(String, Rect, usize)>,
    copies: Vec<String>,
    after: Id,
}

impl Seen {
    fn find(&self, name: &str) -> (Rect, usize) {
        self.labels
            .iter()
            .find(|(text, _, _)| text.starts_with(name))
            .map(|(_, r, n)| (*r, *n))
            .unwrap_or_else(|| panic!("missing {name:?} {:?}", self.labels))
    }
}

fn present(ctx: &Context, width: f32, complete: bool, events: Vec<Event>) -> Seen {
    let mut after = Id::NULL;
    let out = ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 780.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(
                    super::super::render_reply_marked(
                        ui,
                        MARKDOWN,
                        Default::default(),
                        Id::new("source"),
                        complete,
                        Some(Id::new("owner"))
                    )
                    .is_none()
                );
                after = ui.small_button("After").id;
            });
        },
    );
    Seen {
        labels: out
            .shapes
            .into_iter()
            .filter_map(|s| {
                if let Shape::Text(t) = s.shape {
                    Some((
                        t.galley.text().to_owned(),
                        t.galley.rect.translate(t.pos.to_vec2()),
                        t.galley.rows.len(),
                    ))
                } else {
                    None
                }
            })
            .collect(),
        copies: out
            .platform_output
            .commands
            .into_iter()
            .map(|cmd| {
                if let egui::OutputCommand::CopyText(text) = cmd {
                    text
                } else {
                    panic!("unexpected platform action")
                }
            })
            .collect(),
        after,
    }
}

#[test]
fn rows_start_together_in_both_themes_and_following_controls_keep_their_ids() {
    for dark in [false, true] {
        for width in [240., 420., 740.] {
            let ctx = Context::default();
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            let before = present(&ctx, width, false, vec![]);
            let now = present(&ctx, width, true, vec![]);
            assert_eq!(before.after, now.after);
            let head = now.find("Signal").0;
            let left = now.find("sample").0;
            let (right, count) = now.find("Some text");
            assert!((head.left() - now.find("Lead").0.left()).abs() < 1.);
            assert!((left.left() - head.left()).abs() < 1.);
            assert!((left.top() - right.top()).abs() < 1.);
            assert!((now.find("Notes").0.left() - right.left()).abs() < 1.);
            assert!(right.left() - left.right() > 18.);
            assert!(now.find("Last row").0.top() - right.bottom() > 12.);
            assert!(now.find("Tail").0.top() > now.find("Channel").0.bottom());
            if width < 400. {
                assert!(count > 1);
            }
            assert!(now.copies.is_empty());
        }
    }
}

#[test]
fn dragging_an_individual_cell_selects_text_without_a_table_export() {
    let ctx = Context::default();
    let tick = |event| present(&ctx, 600., true, event);
    let bounds = tick(vec![]).find("Channel").0;
    let from = pos2(bounds.left() + 0.5, bounds.center().y);
    let to = pos2(bounds.right() - 0.5, bounds.center().y);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    tick(vec![Event::PointerMoved(from)]);
    tick(vec![press(from, true)]);
    tick(vec![Event::PointerMoved(to)]);
    tick(vec![press(to, false)]);
    assert_eq!(tick(vec![Event::Copy]).copies, ["Channel"]);
}
