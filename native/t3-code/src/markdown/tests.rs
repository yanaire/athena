use super::*;
use egui::{Context, FontFamily, Shape, TextStyle};

fn formats(
    renderer: fn(&mut Ui, &str) -> Option<String>,
    message: &str,
    modify: impl Fn(&mut egui::Style),
) -> Vec<(String, TextFormat)> {
    let ctx = Context::default();
    let mut fonts = egui::FontDefinitions::default();
    heading::install(&mut fonts);
    ctx.set_fonts(fonts);
    ctx.style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.));
        modify(s);
    });
    let out = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            assert!(renderer(ui, message).is_none());
        });
    });
    assert!(out.platform_output.commands.is_empty());
    let mut spans = vec![];
    for shape in out.shapes {
        if let Shape::Text(t) = shape.shape {
            let job = &t.galley.job;
            for section in &job.sections {
                spans.push((
                    job.text[section.byte_range.clone()].to_string(),
                    section.format.clone(),
                ));
            }
        }
    }
    spans
}

#[test]
fn plain_reply_uses_body_metrics_and_respects_explicit_typography() {
    let reply = |style: fn(&mut egui::Style)| formats(render_reply, "Hello", style).remove(0).1;
    let body = reply(|_| {});
    assert!(matches!(body.font_id.family, FontFamily::Name(_)));
    assert_eq!(body.font_id.size, 14.);
    assert_eq!(body.line_height, Some(22.75));
    assert_eq!(body.color, ink().gamma_multiply(0.9));
    let custom = reply(|s| s.override_font_id = Some(FontId::proportional(18.)));
    assert_eq!(custom.font_id, FontId::proportional(18.));
    assert_eq!(custom.line_height, Some(18. * 1.625));
    let mono = reply(|s| {
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(20.));
        s.override_text_style = Some(TextStyle::Monospace);
    });
    assert_eq!(mono.font_id, FontId::monospace(20.));
    assert_eq!(
        formats(render, "Hello", |_| {})[0].1.font_id,
        FontId::proportional(15.)
    );
}

#[test]
fn separate_markdown_styles_keep_their_original_formats() {
    let styled = "# Heading\n\n> Quote\n\n- Entry\n\n**Bold** *Italic* ~~Strike~~ [Link](notes.md) `Inline`\n\n~~~\nblock\n~~~\n\n| A | B |\n|---|---|\n| c | d |";
    let marked = |renderer| {
        formats(renderer, styled, |_| {})
            .into_iter()
            .filter(|(s, _)| !s.trim().is_empty())
            .collect::<Vec<_>>()
    };
    let original = marked(render);
    for expected in [
        "Heading", "Quote", "Entry", "Bold", "Italic", "Strike", "Link", "Inline", "block", "c",
    ] {
        assert!(
            original.iter().any(|(s, _)| s.trim() == expected),
            "{expected}"
        );
    }
    assert_eq!(marked(render_reply), original);
}
