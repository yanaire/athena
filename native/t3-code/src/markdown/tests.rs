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

#[test]
fn unchanged_plain_paragraphs_borrow_the_source() {
    for source in [
        "A single line that can wrap naturally.",
        "한글 🙂 e\u{301} İς ‘quoted’",
        "left [literal] and _unterminated",
        "1 + 2 < 4 & 4 > 0",
    ] {
        assert!(matches!(reply_text(source), Some(Cow::Borrowed(text)) if text == source));
    }
}

#[test]
fn one_paragraph_indexes_only_its_shown_body() {
    for (source, shown) in [
        ("**bold**", "bold"),
        (
            "prefix __강조__ 사이 [🙂](https://a.invalid/secret) 끝",
            "prefix 강조 사이 🙂 끝",
        ),
        (
            "a **b** [c](http://a.invalid/hidden \"tooltip\") d",
            "a b c d",
        ),
        (
            "[A **B**](https://a.invalid/a_(b)) and **[C](https://b.invalid/?hidden)**",
            "A B and C",
        ),
        ("[x](http://a.invalid)[x](http://b.invalid) **x**", "xx x"),
    ] {
        assert_eq!(reply_text(source).as_deref(), Some(shown), "{source:?}");
        let ctx = Context::default();
        let frame = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(render_reply(ui, source).is_none());
            });
        });
        assert!(frame.platform_output.commands.is_empty());
        // The first text galley is the whole paragraph. Any URL actions
        // follow it as separate widgets, not more matches in that paragraph.
        let body = frame
            .shapes
            .into_iter()
            .find_map(|shape| match shape.shape {
                Shape::Text(text) => Some(text.galley),
                _ => None,
            });
        assert_eq!(body.unwrap().text(), shown);
    }
}

#[test]
fn unsupported_or_late_markup_keeps_the_regular_renderer() {
    for source in [
        "",
        "    ",
        " leading",
        "trailing ",
        "trailing\n",
        "soft\nbreak",
        "hard  \nbreak",
        "first\n\nsecond",
        "A &amp; B",
        r"a\*b",
        "[Note](notes.md)",
        "![image](notes.md)",
        "<b>inline</b>",
        "# Heading",
        "> Quote",
        "- Item",
        "*italic*",
        "~~strike~~",
        "`code`",
        "~~~\nblock\n~~~",
        "a | b\n--|--\nc | d",
        "<http://a.invalid>",
        "[ref][1]\n\n[1]: https://a.invalid",
        "[](__local__)",
        "[a](https://)",
        "[](https://a.invalid)",
        "[  ](http://a.invalid)",
        "[label](t3-context://item)",
        "[mail](mailto:a@example.invalid)",
        "[local](file:///demo.md)",
        "[user](https://user@a.invalid/demo)",
        "[link](https:///empty)",
        "![image](https://a.invalid)",
        "[**bold**](https://a.invalid) then `code`",
        "[ok](https://a.invalid) and [file](local.md)",
        "[ok](https://a.invalid) and\n\n**second**",
        "**visible** :codex-followup[go]{prompt=\"hidden\"}",
        ":codex-file-citation[path]{path=\"a.md\"}",
        "::artifact-template{displayName=\"draft\"}",
    ] {
        assert!(reply_text(source).is_none(), "{source:?}");
    }
}
