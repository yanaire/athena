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
        ("`code`", "code"),
        ("Double ``a`b``", "Double a`b"),
        ("**신호** [`value`](https://a.invalid)", "신호 value"),
        ("x `a * b` and `한글 🙂`", "x a * b and 한글 🙂"),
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
        "hard  \nbreak",
        "A &amp; B",
        r"a\*b",
        "[Note](notes.md)",
        "![image](notes.md)",
        "<b>inline</b>",
        "# Heading ![asset](notes.md)",
        "> Quote [local](notes.md)",
        "- Item [local](notes.md)",
        "`src/main.rs`",
        "`result.pdf#L8`",
        "`line\nbreak`",
        "` padded `",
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
        "[**bold**](https://a.invalid) then `C:\\demo.txt`",
        "[ok](https://a.invalid) and [file](local.md)",
        "**visible** :codex-followup[go]{prompt=\"hidden\"}",
        ":codex-file-citation[path]{path=\"a.md\"}",
        "::artifact-template{displayName=\"draft\"}",
    ] {
        assert!(reply_text(source).is_none(), "{source:?}");
    }
}

#[test]
fn visible_paragraphs_have_hard_boundaries_and_real_soft_breaks() {
    for (source, shown) in [
        ("trailing\n", "trailing"),
        ("soft\nbreak", "soft break"),
        ("first\n\nsecond", "first\nsecond"),
        ("*italic*", "italic"),
        ("~~strike~~", "strike"),
        (
            "[ok](https://a.invalid) and\n\n**second**",
            "ok and\nsecond",
        ),
        ("FIRST _a_\r\nb", "FIRST a b"),
        (
            "첫 **단어**\r\n또 [봄](https://example.invalid/hidden)\r\n\r\n_마침_ ~~끝~~\r\n",
            "첫 단어 또 봄\n마침 끝",
        ),
        ("A\n\n\nB\n\nC\n", "A\nB\nC"),
    ] {
        assert_eq!(reply_text(source).as_deref(), Some(shown), "{source:?}");
        let ctx = Context::default();
        let frame = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(render_reply(ui, source).is_none());
            });
        });
        let labels = frame
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                Shape::Text(t) if !t.galley.text().starts_with("https://") => {
                    Some(t.galley.text().to_owned())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(labels.join("\n"), shown, "{source:?}");
    }
}

#[test]
fn late_non_prose_blocks_leave_the_whole_reply_unmapped() {
    for end in [
        "# Heading [x](local.md)",
        "- [ ] item",
        "    indented",
        "> Quote ![image](local.md)",
        "~~~\ncode\n~~~",
        "[file](note.rs)",
        "![asset](m)",
        "a|b\n--|--\nc|d",
        "<p>omit</p>",
        ":codex-followup[go]{prompt=\"private\"}",
    ] {
        let source = format!("**right** [here](https://example.invalid)\n\n{end}");
        assert!(reply_text(&source).is_none(), "{source:?}");
    }
}

#[test]
fn simple_blocks_share_the_prose_index_without_markers_or_destinations() {
    for (raw, shown) in [
        ("# Heading", "Heading"),
        ("> Quote", "Quote"),
        ("- Item", "Item"),
        (
            "## **한글** 📚\n\n> *운동* 에너지\n> 두 번째 줄\n\n- 문장\n- [본문](https://a.invalid/path)",
            "한글 📚\n운동 에너지 두 번째 줄\n문장\n본문",
        ),
        (
            "First\n\n3. foo\n   - bar\n4. last\n\n> End",
            "First\nfoo\nbar\nlast\nEnd",
        ),
        (
            "# Before\n\n7. number 7.\n8. • actual",
            "Before\nnumber 7.\n• actual",
        ),
        (
            "## title\n\n> First\n>\n> second\n\n- x\n\n- y\n",
            "title\nFirst\nsecond\nx\ny",
        ),
    ] {
        assert_eq!(reply_text(raw).as_deref(), Some(shown), "{raw:?}");
    }
    for raw in [
        "# Heading\n\n> [local](x.rs)",
        "- **item**\n\n~~~\nvalue\n~~~",
        "> [ ]\n\n![x](pic.jpg)",
        "# Late :codex-followup[Go]{prompt=\"value\"}",
    ] {
        assert!(reply_text(raw).is_none(), "{raw:?}");
    }
}
