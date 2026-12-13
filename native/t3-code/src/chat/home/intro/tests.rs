use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Frame, Pos2, RawInput, Shape};
use serde_json::json;

#[test]
fn fresh_visit_excludes_saved_activity_and_incompatible_work() {
    for name in ["", "New thread", "새 대화"] {
        assert!(fresh(&json!({"id":"a","title":name})));
    }
    assert!(fresh(&json!({
        "title":"New thread", "status":"idle", "latestRunId":null,
        "activeRunId":null, "latestVisibleMessage":null, "itemCount":0,
        "pendingRuntimeRequest":null, "visibleItemCount":0
    })));
    for row in [
        json!({"title":"Kept conversation"}),
        json!({"latestUserMessageAt":"t"}),
        json!({"latestRun":{"status":"complete"}}),
        json!({"status":"running"}),
        json!({"latestRunId":"earlier"}),
        json!({"activeRunId":"current"}),
        json!({"pendingRuntimeRequest":{"kind":"user_input"}}),
        json!({"latestVisibleMessage":{"type":"assistant_message"}}),
        json!({"itemCount":1}),
        json!({"visibleItemCount":2}),
        json!({"guestShare":{}}),
        json!({"deletedAt":"t"}),
        json!({"worktreePath":"/temp/project"}),
        json!({"handoff":{"state":"departing"}}),
    ] {
        assert!(!fresh(&row), "{row}");
    }
}

#[test]
fn draft_composer_uses_the_fork_anchor_and_docks_before_overflow() {
    let lane = Rect::from_min_max(egui::pos2(304., 52.), egui::pos2(976., 656.));
    assert_eq!(top(lane, 112.), Some(274.));
    assert_eq!(top(lane, 510.), None);
    assert_eq!(top(lane, f32::NAN), None);
    for w in [260., 354., 420., 500., 672., 820., 1152.] {
        for h in [260., 340., 400., 500., 604., 900.] {
            for height in [112., 180., 280., 360., 500.] {
                let lane = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
                if let Some(y) = top(lane, height) {
                    assert!(w >= 356. && y >= 120. && y + height + 48. <= h);
                }
            }
        }
    }
}

#[test]
fn hero_keeps_english_and_korean_distinct_and_never_exposes_a_path() {
    for (lang, headline, note) in [
        (
            Language::English,
            "What should we explore in Sample Project?",
            "not connected",
        ),
        (
            Language::Korean,
            "Sample Project에서 무엇을 연구할까요?",
            "연결되어 있지",
        ),
    ] {
        activate(lang);
        for width in [396., 672.] {
            let ctx = Context::default();
            for name in [
                "Sample Project",
                "/private/project",
                "a\\private\\folder",
                &"a".repeat(250),
            ] {
                let lane = Rect::from_min_size(Pos2::ZERO, vec2(width, 212.));
                let out = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024., 656.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .frame(Frame::NONE)
                            .show(ctx, |ui| {
                                let mut sub = ui.new_child(UiBuilder::new().max_rect(lane));
                                hero(&mut sub, &json!({"id":"p","title":name}));
                            });
                    },
                );
                let mut labels = Vec::new();
                for shape in &out.shapes {
                    if let Shape::Text(t) = &shape.shape {
                        let r = t.galley.rect.translate(t.pos.to_vec2());
                        assert!(lane.expand(1.).contains_rect(r), "{width} {name}: {r:?}");
                        labels.push(t.galley.text());
                    }
                }
                assert!(!labels.iter().any(|t| t.contains("private")));
                assert!(labels.iter().any(|t| t.contains(note)));
                if width == 672. && name == "Sample Project" {
                    assert!(labels.contains(&headline), "{labels:?}");
                }
                assert!(out.platform_output.commands.is_empty());
            }
        }
    }
}

#[test]
fn heading_uses_only_the_project_weight_and_reflows_at_the_fork_breakpoint() {
    activate(Language::English);
    let ctx = Context::default();
    let mut fonts = egui::FontDefinitions::default();
    crate::theme::heading::install(&mut fonts);
    ctx.set_fonts(fonts);
    for (w, h, available, inline, short) in [
        (1024., 656., 672., true, false),
        (1023., 656., 671., false, true),
        (1280., 800., 400., false, true),
        (840., 560., 536., false, true),
        (1024., 448., 672., false, false),
    ] {
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        let lane = Rect::from_min_size(Pos2::ZERO, vec2(available, 212.));
                        let mut sub = ui.new_child(UiBuilder::new().max_rect(lane));
                        let single = heading(sub.painter(), "Sample Project");
                        assert_eq!(single.sections.len(), 3);
                        for (i, section) in single.sections.iter().enumerate() {
                            assert_eq!(section.format.font_id, font(sub.painter(), 30., i == 1));
                            assert!((section.format.extra_letter_spacing + 0.9).abs() < 0.001);
                        }
                        assert_ne!(
                            single.sections[0].format.font_id.family,
                            single.sections[1].format.font_id.family
                        );
                        assert_eq!(
                            &single.text[single.sections[1].byte_range.clone()],
                            "Sample Project"
                        );
                        hero(&mut sub, &json!({"id":"demo","title":"Sample Project"}));
                    });
            },
        );
        let mut lines = Vec::new();
        for paint in &out.shapes {
            if let Shape::Text(t) = &paint.shape {
                let bounds = t.galley.rect.translate(t.pos.to_vec2());
                assert!(
                    paint.clip_rect.expand(1.).contains_rect(bounds),
                    "{w} {h} {bounds:?}"
                );
                lines.push(t.galley.text());
            }
        }
        assert_eq!(
            lines.contains(&"What should we explore in Sample Project?"),
            inline
        );
        assert_eq!(lines.contains(&"What should we explore?"), short);
        assert_eq!(lines.contains(&"Sample Project"), !inline);
        assert!(out.platform_output.commands.is_empty());
    }
}
