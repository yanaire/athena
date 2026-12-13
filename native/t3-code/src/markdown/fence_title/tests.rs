use super::*;
use crate::locale::{Language, activate};
use egui::{Context, Id, Pos2, RawInput, Rect, Shape, vec2};

#[test]
fn label_is_from_meta_not_from_the_language_or_an_unrelated_attribute() {
    for (info, expected) in [
        ("rust", "rust"),
        (
            "json title=\"src/연구 설정.json\" {1,3}",
            "src/연구 설정.json",
        ),
        ("py FILE='results/run 1.py' title=other", "results/run 1.py"),
        ("ts src/a.ts filename=src/b.ts", "src/b.ts"),
        (
            "js {1} @app/components/hello-world.test.js {2}",
            "@app/components/hello-world.test.js",
        ),
        ("bash highlight=foo.rs .env /tmp/no.txt", "bash"),
        (
            "rust note=\"ignore title=other\" path/cue.rs",
            "path/cue.rs",
        ),
        ("rs title=α/β.rs", "α/β.rs"),
        (
            "text\tfile=https://example.invalid/not-a-link",
            "https://example.invalid/not-a-link",
        ),
        ("tex TITLE=\u{22}a=b\u{22}", "a=b"),
        ("title=a.rs", "title=a.rs"),
        ("toml title=\"untitled filename=a.toml", "toml"),
        ("json file=''", "json"),
        ("go file='part'ial.go", "go"),
        ("cpp file=\"a\nb\"", "cpp"),
        ("rs title=\"a\u{202e}b.rs\"", "rs"),
    ] {
        assert_eq!(parts(info).1, expected, "{info:?}");
    }
}

#[test]
fn changing_title_length_does_not_move_copy_wrap_or_the_body() {
    for language in [Language::English, Language::Korean] {
        activate(language);
        let ctx = Context::default();
        crate::theme::apply(&ctx, false, [61, 91, 203]);
        let id = Id::new("reply/code");
        for (syntax, width) in [("ts", 145.), ("json", 152.), ("json", 215.), ("json", 512.)] {
            let draw = |name: &str| {
                let mut toggle = None;
                let output = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 500.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .frame(Frame::NONE)
                            .show(ctx, |ui| {
                                code_block(
                                    ui,
                                    &format!("{syntax} title=\"{name}\""),
                                    "[1]",
                                    Some(id),
                                    false,
                                );
                                toggle = ctx
                                    .read_response(id.with("code-wrap-button"))
                                    .map(|r| r.rect);
                            });
                    },
                );
                assert!(output.platform_output.commands.is_empty());
                let find = |text: &str| {
                    output
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            Shape::Text(t) if t.galley.text() == text => Some(t),
                            _ => None,
                        })
                        .unwrap()
                };
                let rect = |s: &str| {
                    let t = find(s);
                    t.galley.rect.translate(t.pos.to_vec2())
                };
                let shown = output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .unwrap();
                assert!(shown == name || (syntax == "ts" && shown == syntax && name.len() > 200));
                let title = rect(shown);
                let copy = rect(tr("Copy code", "코드 복사"));
                let wrap = toggle.unwrap();
                assert_eq!(find(shown).galley.rows.len(), 1);
                assert!(!title.intersects(copy) && !title.intersects(wrap));
                assert!(copy.right() <= width && wrap.right() <= width);
                if name.len() > 200 && shown == name {
                    assert!(find(name).galley.elided);
                }
                (copy, wrap, rect("[1]"))
            };
            assert_eq!(draw("x"), draw(&"한글/long title.json ".repeat(30)));
        }
    }
}
