use super::*;
use egui::{Context, Pos2, RawInput, Rect, RichText, vec2};

#[test]
fn exact_single_literal_preserves_unicode_offsets_and_backticks() {
    for (left, code, right) in [
        ("", "foo", ""),
        ("설명 ", "변수", " 확인."),
        ("😀 check ", "items[0]*_x", " now!"),
    ] {
        let raw = format!("{left}`{code}`{right}");
        let span = inner(&raw).unwrap();
        assert_eq!(span.start, left.chars().count() + 1);
        assert_eq!(
            raw.chars()
                .take(span.end)
                .skip(span.start)
                .collect::<String>(),
            code
        );
        assert_eq!(raw.chars().nth(span.end), Some('`'));
    }
}

#[test]
fn ambiguous_or_mixed_prompts_stay_plain() {
    for raw in [
        "    `code`",
        "plain",
        "``",
        "` `",
        " ` x`",
        "`x `",
        "`x",
        "x`",
        "``x``",
        "`x` `y`",
        "`x`\nnext",
        "`x\ny`",
        "\\`foo`",
        "*bold* `x`",
        "1. item `a`",
        "# `x`",
        "```x```",
        "```\nfoo\n```",
        "<b>`x`</b>",
        "[label](link) `x`",
        "see `https://example.invalid/`",
        "example.invalid `x`",
        "see `a.rs`",
        "see `C:\\foo`",
        "`src/lib`",
        "`/tmp`",
        "`a#b`",
        "@ref `x`",
        "`a\u{202e}b`",
        "`left\u{fffc}right`",
        "`x`\r",
        "`x` `",
        "`x` &amp;",
        "_x_ `x`",
    ] {
        assert!(inner(raw).is_none());
    }
    assert!(inner(&("x".repeat(1024) + "`y`")).is_none());
    assert!(inner(&format!("`{}`", "x".repeat(129))).is_none());
}

#[test]
fn tint_only_between_delimiters_never_changes_label_or_focus() {
    for dark in [true, false] {
        for right in [true, false] {
            for text in ["abc `items[0]*_x` after", "한글 `변수` 확인", "😀 `foo`"] {
                let ctx = Context::default();
                crate::theme::apply(&ctx, dark, [61, 91, 203]);
                let mut chosen = false;
                let mut fill = egui::Color32::TRANSPARENT;
                let out = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 160.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            ui.with_layout(
                                egui::Layout::top_down(if right {
                                    Align::RIGHT
                                } else {
                                    Align::LEFT
                                }),
                                |ui| {
                                    let galley = egui::WidgetText::from(RichText::new(text))
                                        .into_galley(ui, None, 640., egui::TextStyle::Body);
                                    fill = ui.visuals().text_color().gamma_multiply(0.10);
                                    chosen = show(ui, &galley);
                                    assert!(chosen);
                                },
                            );
                        });
                    },
                );
                assert!(chosen && out.platform_output.commands.is_empty());
                assert!(ctx.memory(|m| m.focused().is_none()));
                let mut bg = None;
                let mut labels = 0;
                for paint in out.shapes {
                    match paint.shape {
                        Shape::Rect(r) if r.fill == fill => {
                            assert!(bg.replace(r.rect).is_none());
                        }
                        Shape::Text(t) => {
                            labels += 1;
                            assert_eq!(t.galley.text(), text);
                            let row = &t.galley.rows[0];
                            let range = inner(text).unwrap();
                            let rect = bg.unwrap();
                            let x = t.pos.x + row.pos.x;
                            assert!(
                                (rect.left() - (x + row.glyphs[range.start].pos.x)).abs() < 0.01
                            );
                            assert!(
                                (rect.right() - (x + row.glyphs[range.end].pos.x)).abs() < 0.01
                            );
                            assert!((rect.top() - t.pos.y).abs() < 0.01);
                        }
                        _ => {}
                    }
                }
                assert_eq!(labels, 1);
            }
        }
    }
}
