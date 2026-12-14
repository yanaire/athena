use super::super::{Mark, render_with_prose};
use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Event as Raw, Key, Modifiers, PointerButton, Pos2, RawInput, Shape};

const DOC: &str = "```markdown\n# Release notes\n\nThis is **ready**.\n\n- 한글\n```";
const BODY: &str = "# Release notes\n\nThis is **ready**.\n\n- 한글";

fn fixture() -> Id {
    Id::new("fixture/owner")
}
fn toggle_id(owner: Id, doc: &str) -> Id {
    owner.with(0_usize).with(("md-preview", doc))
}

#[test]
fn only_small_closed_single_inert_fences() {
    let eligible = |value: &str, lang: &str| {
        let raw = format!("~~~{lang}\n{value}\n~~~~");
        key(fixture(), &raw, &raw, lang, &format!("{value}\n")).is_some()
    };
    for syntax in ["md", "MARKDOWN", "mD"] {
        assert!(eligible(
            "# 제목 📚\n\nThis is **ready**.\n\n- *one*\n- `two`",
            syntax
        ));
    }
    for bad in ["", "mdx", "md title=test.md", "rust", "markdown-it"] {
        assert!(!eligible("**example**", bad));
    }
    for source in [
        "",
        "---\na: b\n---\ntext",
        "- item\n   - nested",
        "## header\n\n<em>tag</em>",
        "![caption](asset)",
        "[label](notes.md)",
        "[a]: other.md\n\n# Heading",
        "https://example.invalid",
        "1|2\n---|---\na|b",
        "- [ ] task",
        "> quoted",
        "```md\n# nested\n```",
        "    code",
        "::artifact-template",
        "[ref][a]",
        "# a\u{202e}b",
        "# a\0b",
        "**begin**\n\n<script>x</script>",
        &"한".repeat(2800),
        &"a\n".repeat(130),
        &"*word* ".repeat(100),
    ] {
        assert!(!eligible(source, "md"), "unexpected preview");
    }
    for raw in [
        "```md\n# title\n",
        "```md\n# title\n~~~",
        "````md\n# title\n```",
        "```md\n# title\n``` x",
    ] {
        assert!(key(fixture(), raw, raw, "md", "# title\n").is_none());
    }
    let raw = "```md\n# title\n```";
    assert!(key(fixture(), raw, raw, "md", "# other\n").is_none());
    for doc in [
        format!("{raw}\n{raw}"),
        format!("before\n{raw}"),
        format!("{raw}\nafter"),
    ] {
        assert!(key(fixture(), &doc, raw, "md", "# title\n").is_none());
    }
}

struct Shot {
    labels: Vec<String>,
    copy: Pos2,
    view: Option<Rect>,
    wrap: Option<Rect>,
    copied: Vec<String>,
}

fn draw(ctx: &Context, doc: &str, owner: Option<(Id, bool)>, events: Vec<Raw>) -> Shot {
    let mut view = None;
    let mut wrap = None;
    let frame = ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(510., 590.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    assert!(render_with_prose(ui, doc, None, owner, Mark::default()).is_none());
                    let id = owner.map_or_else(fixture, |o| o.0);
                    view = ctx.read_response(toggle_id(id, doc)).map(|r| r.rect);
                    wrap = ctx
                        .read_response(id.with(0_usize).with("code-wrap-button"))
                        .map(|r| r.rect);
                });
        },
    );
    let mut copy = None;
    let labels = frame
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => {
                let value = t.galley.text();
                if value == tr("Copy code", "코드 복사") {
                    copy = Some(t.galley.rect.translate(t.pos.to_vec2()).center());
                }
                Some(value.to_owned())
            }
            _ => None,
        })
        .collect();
    let copied = frame
        .platform_output
        .commands
        .into_iter()
        .map(|o| match o {
            egui::OutputCommand::CopyText(text) => text,
            _ => panic!("unexpected platform command"),
        })
        .collect();
    Shot {
        labels,
        copy: copy.unwrap(),
        view,
        wrap,
        copied,
    }
}

fn mouse(pos: Pos2, pressed: bool) -> Vec<Raw> {
    vec![
        Raw::PointerMoved(pos),
        Raw::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn press(key: Key) -> Vec<Raw> {
    [true, false]
        .into_iter()
        .map(|pressed| Raw::Key {
            key,
            physical_key: None,
            modifiers: Modifiers::NONE,
            pressed,
            repeat: false,
        })
        .collect()
}

#[test]
fn source_first_preview_is_local_and_copy_does_not_use_rendered_text() {
    for language in [Language::English, Language::Korean] {
        activate(language);
        for state in [None, Some((fixture(), false))] {
            let frame = draw(&Context::default(), DOC, state, vec![]);
            assert!(frame.view.is_none() && frame.labels.iter().any(|s| s == BODY));
            assert!(frame.copied.is_empty());
        }
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        let show = |events| draw(&ctx, DOC, Some((fixture(), true)), events);
        let initial = show(vec![]);
        let view = initial.view.unwrap();
        assert!(initial.labels.iter().any(|t| t == BODY));
        assert!(!view.intersects(initial.wrap.unwrap()) && !view.contains(initial.copy));
        let click = |at| {
            assert!(show(mouse(at, true)).copied.is_empty());
            show(mouse(at, false))
        };
        let preview = click(view.center());
        assert!(preview.copied.is_empty());
        assert!(preview.labels.iter().any(|s| s == "Release notes"));
        assert!(preview.labels.iter().any(|s| s == "This is ready."));
        assert!(preview.labels.iter().any(|s| s.ends_with("한글")));
        assert!(!preview.labels.iter().any(|s| s == BODY));
        // read_response may see a widget from the preceding pass.
        show(vec![]);
        let shown = show(vec![]);
        assert!(shown.wrap.is_none());
        assert_eq!((shown.view, shown.copy), (initial.view, initial.copy));
        assert_eq!(click(shown.copy).copied, [BODY]);
        let source = click(view.center());
        assert!(source.copied.is_empty() && source.labels.iter().any(|s| s == BODY));
        assert_eq!(show(vec![]).wrap, initial.wrap);
    }
}

#[test]
fn tab_after_copy_and_wrap_retains_wrap_preference_and_source() {
    activate(Language::English);
    let ctx = Context::default();
    let show = |e| draw(&ctx, DOC, Some((fixture(), true)), e);
    let wrapped = fixture().with(0_usize).with("code-wrapped");
    show(vec![]);
    show(press(Key::Tab));
    assert_eq!(show(press(Key::Enter)).copied, [BODY]);
    show(press(Key::Tab));
    assert!(show(press(Key::Enter)).copied.is_empty());
    assert_eq!(ctx.data(|d| d.get_temp::<bool>(wrapped)), Some(false));
    show(press(Key::Tab));
    assert_eq!(ctx.memory(|m| m.focused()), Some(toggle_id(fixture(), DOC)));
    let preview = show(press(Key::Enter));
    assert!(preview.labels.iter().any(|s| s == "Release notes") && preview.copied.is_empty());
    let mut space = press(Key::Space);
    space.insert(1, Raw::Text(" ".into()));
    let back = show(space);
    assert!(back.labels.iter().any(|s| s == BODY) && back.copied.is_empty());
    assert_eq!(ctx.data(|d| d.get_temp::<bool>(wrapped)), Some(false));
}

#[test]
fn late_release_or_mixed_input_never_switches_or_copies() {
    let ctx = Context::default();
    let a = Some((fixture(), true));
    let show = |events| draw(&ctx, DOC, a, events);
    let initial = show(vec![]);
    let at = initial.view.unwrap().center();
    for pos in [at, initial.copy, initial.wrap.unwrap().center()] {
        show(vec![]);
        show(mouse(pos, true));
        draw(&ctx, DOC, Some((Id::new("another"), true)), vec![]);
        let back = show(mouse(pos, false));
        assert!(back.copied.is_empty() && back.labels.iter().any(|s| s == BODY));
        assert_eq!(
            ctx.data(|d| d.get_temp::<bool>(fixture().with(0_usize).with("code-wrapped"))),
            None
        );
        for (doc, owner) in [
            (DOC, Some((Id::new("another"), true))),
            ("```markdown\n# Changed\n```", a),
            (DOC, Some((fixture(), false))),
        ] {
            show(vec![]);
            show(mouse(pos, true));
            let other = draw(&ctx, doc, owner, mouse(pos, false));
            assert!(other.copied.is_empty());
            assert!(other.labels.iter().any(|s| s.starts_with("# ")));
        }
    }
    show(vec![]);
    let mut repeat = press(Key::Enter);
    if let Raw::Key { repeat, .. } = &mut repeat[0] {
        *repeat = true;
    }
    for extra in [
        vec![Raw::Ime(egui::ImeEvent::Commit("글".into()))],
        vec![Raw::Copy],
        press(Key::Enter),
        repeat,
        vec![Raw::Paste("x".into())],
        mouse(initial.copy, true),
    ] {
        let mut batch = mouse(at, true);
        batch.extend(mouse(at, false));
        batch.extend(extra);
        let after = show(batch);
        assert!(after.copied.is_empty() && after.labels.iter().any(|s| s == BODY));
    }
}
