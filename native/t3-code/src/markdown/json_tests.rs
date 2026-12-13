use super::*;
use egui::{Context, Id, Shape};

fn show(ctx: &Context, markdown: &str, state: Option<bool>) -> Vec<LayoutJob> {
    let out = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let prose = reply_prose(ui, markdown);
            let owner = state.map(|done| (Id::new("reply"), done));
            assert!(
                render_with_prose(ui, markdown, Some(&prose), owner, Default::default()).is_none()
            );
        });
    });
    assert!(out.platform_output.commands.is_empty());
    out.shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            Shape::Text(t)
                if t.galley
                    .job
                    .sections
                    .first()
                    .is_some_and(|s| s.format.font_id == FontId::monospace(13.)) =>
            {
                Some((*t.galley.job).clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn original_spelling_and_pierre_dark_or_readable_light_palette() {
    // Duplicate keys, quoted digits, escaped quotes and astral Unicode are
    // deliberately not representable as an equivalent pretty-print.
    let src = r#"{"이름":"🙂\"한글\u0021","x":"1","x":-1.20e+3,"on":true,"q":null}"#;
    for dark in [false, true] {
        let ctx = Context::default();
        crate::theme::apply(&ctx, dark, [61, 91, 203]);
        let blocks = show(
            &ctx,
            &format!("~~~json title=test\n{src}\n~~~~"),
            Some(true),
        );
        assert_eq!(blocks.len(), 1);
        let job = &blocks[0];
        assert_eq!(job.text, src);
        let palette = if dark {
            [0xffa359, 0x5ecc71, 0x61d5c0, 0x68cdf2, 0xffd452]
        } else {
            [0x8f4e17, 0x106a2b, 0x0b685b, 0x0b5267, 0x735b02]
        };
        for (i, name) in [
            (0, "\"이름\""),
            (1, "\"1\""),
            (2, r#"\""#),
            (2, r"\u0021"),
            (3, "-1.20e+3"),
            (3, "true"),
            (4, "null"),
        ] {
            let section = job
                .sections
                .iter()
                .find(|s| &src[s.byte_range.clone()] == name)
                .unwrap();
            let c = section.format.color;
            assert_eq!(u32::from_be_bytes([0, c.r(), c.g(), c.b()]), palette[i]);
            assert_eq!(section.format.line_height, Some(19.));
        }
    }
}

#[test]
fn eof_invalid_uncertain_and_shared_code_are_unchanged() {
    let ctx = Context::default();
    crate::theme::apply(&ctx, false, [0, 0, 0]);
    let title = "```json";
    for (open, src, close) in [
        (title, r#"{"x":1}"#, ""),
        ("````json", "false", "```"),
        (title, "true", "~~~"),
        ("```jsonc", "true", "```"),
        ("```JSON", "true", "```"),
        ("```", "true", "```"),
        (title, "true\u{a0}", "```"),
        (title, r#"{"k":true,}"#, "```"),
        (title, r#""\uD800""#, "```"),
        (title, "-01", "```"),
    ] {
        let m = format!("{open}\n{src}\n{close}");
        let actual = show(&ctx, &m, Some(true));
        assert_eq!(actual.len(), 1);
        assert_eq!(actual, show(&ctx, &m, Some(false)));
    }
    let m = "```json\r\ntrue\r\n```";
    let shared = show(&ctx, m, None);
    let streaming = show(&ctx, m, Some(false));
    assert_eq!(shared[0].text, streaming[0].text);
    assert_eq!(shared[0].sections, streaming[0].sections);
    assert_ne!(show(&ctx, m, Some(true)), show(&ctx, m, Some(false)));
}

#[test]
fn work_limits_apply_to_whole_blocks_and_reset_per_reply() {
    let ctx = Context::default();
    crate::theme::apply(&ctx, true, [0, 0, 0]);
    let block = |src: &str| format!("```json\n{src}\n```\n\n");
    let full = block(&format!("{}true", " ".repeat(8192 - 5)));
    let extra = block("false");
    for message in [
        block(&format!("{}true", " ".repeat(8192 - 4))),
        block(&format!("[{}0]", "1,".repeat(128))),
        block(&format!("\"{}\"", "\\t".repeat(257))),
    ] {
        let actual = show(&ctx, &message, Some(true));
        assert_eq!(actual.len(), 1);
        assert_eq!(actual, show(&ctx, &message, Some(false)));
    }
    for (message, limit) in [(full.repeat(2) + &extra, 2), (extra.repeat(5), 4)] {
        let blocks = show(&ctx, &message, Some(true));
        let raw = show(&ctx, &message, Some(false));
        assert_eq!(blocks.len(), limit + 1);
        for (i, b) in blocks.iter().enumerate() {
            assert_eq!(b != &raw[i], i < limit);
        }
        assert_eq!(blocks, show(&ctx, &message, Some(true)));
    }
}
