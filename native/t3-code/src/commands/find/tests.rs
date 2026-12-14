use super::*;
use crate::locale::{Language, activate};
use egui::{ImeEvent, Pos2, RawInput};
use serde_json::json;

fn visit() -> Visit {
    Visit {
        environment: "env".into(),
        project: "p".into(),
        thread: "test".into(),
        generation: 1,
        clock: (1, 2),
        archived: false,
    }
}

struct Frame {
    state: Commands,
    ctx: Context,
    editor: Id,
    other: String,
    other_id: Id,
    covered: bool,
    drawn: Vec<(String, Pos2)>,
    remaining: Vec<Event>,
}
fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        modifiers,
        pressed: true,
        repeat: false,
    }
}

impl Frame {
    fn new() -> Self {
        let mut frame = Self {
            state: Commands::default(),
            ctx: Context::default(),
            editor: Id::NULL,
            other: String::new(),
            other_id: Id::new("other-editor"),
            covered: false,
            drawn: vec![],
            remaining: vec![],
        };
        frame.state.open_find(&frame.ctx, visit());
        frame.state.find_query = "match".into();
        frame.idle();
        frame.editor = frame.ctx.memory(|m| m.focused()).unwrap();
        assert_ne!(frame.editor, frame.other_id);
        frame
    }
    fn frame(&mut self, events: Vec<Event>) {
        let detail = json!({"thread":{"id":"test","projectId":"p"},"turnItems":[{"id":"a","text":"match 한글 하나"},{"id":"b","text":"MATCH 한글 둘"},{"id":"c","text":"match 한글 셋"}]});
        self.state.scroll_to = None;
        let ctx = self.ctx.clone();
        let out = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                self.state.begin_keyboard_frame(ctx, "test");
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut self.other).id(self.other_id));
                });
                if self.state.find {
                    self.state.find_window(ctx, &detail, self.covered, visit());
                }
                self.remaining = ctx.input(|i| i.events.clone());
            },
        );
        assert!(out.platform_output.commands.is_empty());
        self.drawn = out
            .shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                let p = t.pos + t.galley.rect.center().to_vec2();
                shape
                    .clip_rect
                    .contains(p)
                    .then(|| (t.galley.text().to_string(), p))
            })
            .collect();
    }
    fn idle(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }
    fn enter(&mut self, mods: Modifiers) -> Option<String> {
        self.frame(vec![key(Key::Enter, mods)]);
        let target = self.state.find_jump.take().map(|jump| jump.row);
        self.release(Key::Enter, mods);
        target
    }
    fn release(&mut self, k: Key, mods: Modifiers) {
        let mut up = key(k, mods);
        if let Event::Key { pressed, .. } = &mut up {
            *pressed = false;
        }
        self.frame(vec![up]);
    }
    fn focused(&self) -> Option<Id> {
        self.ctx.memory(|m| m.focused())
    }
}

#[test]
fn same_field_wraps_both_ways_and_escape_only_dismisses_its_own_window() {
    let mut f = Frame::new();
    for language in [Language::English, Language::Korean] {
        activate(language);
        assert_eq!(f.enter(Modifiers::SHIFT).as_deref(), Some("c"));
        assert!(f.drawn.iter().any(|(text, _)| text == "3/3"));
        assert_eq!(f.enter(Modifiers::NONE).as_deref(), Some("a"));
        assert_eq!(f.focused(), Some(f.editor));
        assert_eq!(f.state.find_query, "match");
    }
    f.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!f.state.find);
    assert!(f.state.find_jump.is_none());
}

#[test]
fn opening_again_only_refocuses_and_a_real_close_forgets_the_editor() {
    let mut f = Frame::new();
    assert_eq!(f.enter(Modifiers::NONE).as_deref(), Some("b"));
    f.ctx.memory_mut(|m| m.request_focus(f.other_id));
    f.idle();
    f.state.open_find(&f.ctx, visit());
    f.idle();
    assert_eq!(f.focused(), Some(f.editor));
    assert_eq!(f.state.find_query, "match");
    assert_eq!(f.state.find_index, 1);
    assert!(f.state.find_jump.is_none());
    f.frame(vec![Event::Text(" extra".into())]);
    assert!(egui::TextEdit::load_state(&f.ctx, f.editor).is_some());
    f.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!f.state.find);
    assert!(f.state.find_query.is_empty());
    assert_eq!(f.state.find_index, 0);
    assert!(f.state.find_jump.is_none());
    assert!(egui::TextEdit::load_state(&f.ctx, f.editor).is_none());
    f.release(Key::Escape, Modifiers::NONE);
    f.state.open_find(&f.ctx, visit());
    f.idle();
    assert_ne!(f.focused().unwrap(), f.editor);
    f.frame(vec![key(Key::Z, Modifiers::COMMAND)]);
    assert!(f.state.find_query.is_empty());
}

#[test]
fn changing_the_shown_thread_closes_find_without_resetting_unrelated_navigation() {
    for other in [
        Visit {
            environment: "other".into(),
            ..visit()
        },
        Visit {
            project: "other".into(),
            ..visit()
        },
        Visit {
            thread: "other".into(),
            ..visit()
        },
        Visit {
            generation: 3,
            ..visit()
        },
    ] {
        let mut f = Frame::new();
        f.frame(vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(f.state.find_jump.is_some());
        f.state.scroll_to = Some("bookmark".into());
        let _ = f.ctx.run(RawInput::default(), |ctx| {
            if f.state.find {
                f.state.find_window(ctx, &Value::Null, false, other.clone());
            }
        });
        assert!(!f.state.find);
        assert!(f.state.find_query.is_empty());
        assert_eq!(f.state.find_index, 0);
        assert!(f.state.find_jump.is_none());
        assert_eq!(f.state.scroll_to.as_deref(), Some("bookmark"));
        assert!(egui::TextEdit::load_state(&f.ctx, f.editor).is_none());
    }
    let mut f = Frame::new();
    f.covered = true;
    f.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    f.state.open_find(
        &f.ctx,
        Visit {
            clock: (2, 3),
            archived: true,
            ..visit()
        },
    );
    f.covered = false;
    f.idle();
    assert_eq!(f.focused(), Some(f.editor));
    assert_eq!(f.state.find_query, "match");
}

#[test]
fn another_editor_retains_enter_and_escape_and_find_does_not_steal_focus() {
    let mut f = Frame::new();
    f.ctx.memory_mut(|m| m.request_focus(f.other_id));
    f.idle();
    assert_eq!(f.enter(Modifiers::NONE), None);
    assert_eq!(f.other, "\n");
    assert_eq!(f.focused(), Some(f.other_id));
    f.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(f.state.find);
    assert_eq!(f.state.find_index, 0);
}

#[test]
fn tab_then_keyboard_previous_activates_only_that_button() {
    let mut f = Frame::new();
    f.frame(vec![key(Key::Tab, Modifiers::NONE)]);
    f.release(Key::Tab, Modifiers::NONE);
    assert_ne!(f.focused(), Some(f.editor));
    assert_eq!(f.enter(Modifiers::NONE).as_deref(), Some("c"));
    assert_eq!(f.state.find_index, 2);
    assert_ne!(f.focused(), Some(f.editor));
    f.frame(vec![key(Key::Tab, Modifiers::NONE)]);
    f.release(Key::Tab, Modifiers::NONE);
    assert_eq!(f.enter(Modifiers::NONE).as_deref(), Some("a"));
    assert_eq!(f.focused(), Some(f.editor));
}

#[test]
fn no_navigation_on_modifiers_mixed_or_covered_input() {
    for mods in [
        Modifiers::ALT,
        Modifiers::CTRL,
        Modifiers::MAC_CMD,
        Modifiers::COMMAND,
    ] {
        let mut f = Frame::new();
        f.frame(vec![key(Key::Enter, mods)]);
        assert!(f.state.find_jump.is_none());
        assert!(f.remaining.iter().any(|event| matches!(
            event,
            Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            }
        )));
    }
    let mut f = Frame::new();
    f.frame(vec![
        key(Key::Enter, Modifiers::NONE),
        key(Key::Enter, Modifiers::SHIFT),
    ]);
    assert!(f.state.find_jump.is_none());
    f.release(Key::Enter, Modifiers::NONE);
    f.covered = true;
    assert_eq!(f.enter(Modifiers::NONE), None);
    f.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(f.state.find);
    assert_eq!(f.state.find_index, 0);
}

#[test]
fn korean_commit_confirm_does_not_step_or_close_and_next_enter_still_works() {
    for reversed in [false, true] {
        let mut f = Frame::new();
        f.state.find_query.clear();
        f.frame(vec![
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("ㅎ".into())),
        ]);
        f.frame(vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(f.state.find);
        f.release(Key::Escape, Modifiers::NONE);
        f.frame(vec![Event::Ime(ImeEvent::Preedit("한ㄱ".into()))]);
        let mut events = vec![
            Event::Ime(ImeEvent::Commit("한글".into())),
            key(Key::Enter, Modifiers::NONE),
        ];
        if reversed {
            events.reverse();
        }
        f.frame(events);
        assert_eq!(f.state.find_index, 0);
        assert_eq!(f.state.find_query, "한글");
        f.release(Key::Enter, Modifiers::NONE);
        f.frame(vec![Event::Ime(ImeEvent::Disabled)]);
        assert_eq!(f.enter(Modifiers::NONE).as_deref(), Some("b"));
    }
}
#[test]
fn old_clicks_work_and_blocked_keyboard_buttons_do_not_react() {
    let mut f = Frame::new();
    for (label, tid) in [("previous", "c"), ("next", "a")] {
        let pos = f
            .ctx
            .read_response(f.editor.with(label))
            .unwrap()
            .rect
            .center();
        for pressed in [true, false] {
            f.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        assert_eq!(
            f.state.find_jump.as_ref().map(|jump| jump.row.as_str()),
            Some(tid)
        );
    }
    f.frame(vec![key(Key::Tab, Modifiers::NONE)]);
    f.release(Key::Tab, Modifiers::NONE);
    f.covered = true;
    assert_eq!(f.enter(Modifiers::NONE), None);
    assert_eq!(f.state.find_index, 0);
}

#[test]
fn repeat_and_empty_results_do_not_move_or_drop_the_field() {
    let mut f = Frame::new();
    // egui derives repeat from keys held across frames, not the raw flag.
    f.frame(vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(
        f.state.find_jump.as_ref().map(|jump| jump.row.as_str()),
        Some("b")
    );
    f.frame(vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(f.state.find_jump.is_none());
    f.release(Key::Enter, Modifiers::NONE);
    f.state.find_query = "no matching text".into();
    assert_eq!(f.enter(Modifiers::NONE), None);
    assert!(f.drawn.iter().any(|(text, _)| text == "0/0"));
    assert_eq!(f.focused(), Some(f.editor));
}

#[test]
fn only_visible_unique_matches_in_this_thread_are_reachable() {
    let mut detail = json!({
        "thread":{"id":"test","projectId":"p"},
        "runs":[{"id":"q","completedAt":null}],
        "turnItems":[
            {"id":"a","text":"MATCH match"},
            {"id":"later","type":"user_message","inputIntent":"queued_turn","runId":"q","text":"match"},
            {"id":"b","threadId":"test","environmentId":"env","text":"other match"},
            {"id":"dup","text":"not this one"}, {"id":"dup","text":"match"},
            {"id":"","text":"match"}, {"id":" ","text":"match"}, {"text":"match"},
            {"id":"c","threadId":"other","text":"match"},
            {"id":"d","environmentId":"other","text":"match"},
            {"id":"e","projectId":"other","text":"match"}
        ]
    });
    assert_eq!(visit().matches(&detail, "mAtCh"), ["a", "b"]);
    assert!(visit().matches(&detail, "").is_empty());
    detail["runs"][0]["completedAt"] = json!("done");
    assert_eq!(visit().matches(&detail, "match"), ["a", "later", "b"]);
    detail["thread"]["id"] = json!("other");
    assert!(visit().matches(&detail, "match").is_empty());
}

#[test]
fn only_the_immediately_following_pass_may_jump_and_direct_scroll_takes_priority() {
    let detail = json!({"thread":{"id":"test","projectId":"p"},"turnItems":[{"id":"a","text":"match"},{"id":"b","text":"match"}]});
    let mut f = Frame::new();
    f.frame(vec![key(Key::Enter, Modifiers::NONE)]);
    let pass = f.ctx.cumulative_pass_nr();
    let pending = f.state.find_jump.take().unwrap();
    assert_eq!(pending.row, "b");
    let request = || Jump {
        row: pending.row.clone(),
        occurrence: pending.occurrence,
        visit: pending.visit.clone(),
        pass: pending.pass,
    };
    for other in [
        Visit {
            generation: 3,
            ..visit()
        },
        Visit {
            environment: "other".into(),
            ..visit()
        },
        Visit {
            thread: "other".into(),
            ..visit()
        },
        Visit {
            project: "other".into(),
            ..visit()
        },
        Visit {
            clock: (1, 3),
            ..visit()
        },
        Visit {
            archived: true,
            ..visit()
        },
    ] {
        f.state.find_jump = Some(request());
        f.state.claim_find_jump(pass, &detail, other);
        assert!(f.state.find_jump.is_none() && f.state.scroll_to.is_none());
    }
    for (current, rows, open) in [
        (pass + 1, detail.clone(), true),
        (pass, detail.clone(), false),
        (
            pass,
            json!({"thread":{"id":"test","projectId":"p"},"turnItems":[]}),
            true,
        ),
        (
            pass,
            json!({"thread":{"id":"test","projectId":"p"},"turnItems":[{"id":"b","text":"edited"}]}),
            true,
        ),
        (
            pass,
            json!({"thread":{"id":"test","projectId":"p"},"turnItems":[{"id":"b","text":"match"},{"id":"b"}]}),
            true,
        ),
    ] {
        f.state.find = open;
        f.state.find_jump = Some(request());
        f.state.claim_find_jump(current, &rows, visit());
        assert!(f.state.find_jump.is_none() && f.state.scroll_to.is_none());
    }
    f.state.find_jump = Some(request());
    f.state.scroll_to = Some("bookmark".into());
    f.state.claim_find_jump(pass, &detail, visit());
    assert!(f.state.find_jump.is_none());
    assert_eq!(f.state.scroll_to.take().as_deref(), Some("bookmark"));
    f.state.find_jump = Some(pending);
    f.state.claim_find_jump(pass, &detail, visit());
    assert_eq!(f.state.scroll_to.take().as_deref(), Some("b"));
    f.state.claim_find_jump(pass + 1, &detail, visit());
    assert!(f.state.scroll_to.is_none());
}

#[test]
fn matching_ignores_case_and_keyboard_quote_variants_but_not_diacritics() {
    let detail = json!({"thread":{"id":"test","projectId":"p"},"turnItems":[
        {"id":"a","text":"Don’t change “Alpha” or ‘베타’."},
        {"id":"b","text":"İstanbul 😄 ΟΔΟΣ"},
        {"id":"c","text":"\"alpha\" and don't"},
        {"id":"d","text":"베타 Café Γλώσσα"}
    ]});
    for (query, ids) in [
        ("  \u{feff}DON'T\t", vec!["a", "c"]),
        ("“Alpha”", vec!["a", "c"]),
        ("'베타'", vec!["a"]),
        (" İstanbul ", vec!["b"]),
        ("istanb", vec!["b"]),
        ("οδός", vec![]),
        ("οδος", vec!["b"]),
        ("οδοσ", vec!["b"]),
        (" \n \u{feff} ", vec![]),
        ("cafe", vec![]),
        ("café", vec!["d"]),
        ("베", vec![]),
    ] {
        assert_eq!(visit().matches(&detail, query), ids, "{query}");
    }
    let original = "İİİ Ί ό ς: ‘베타’ 😄";
    assert_eq!(
        folded(original).encode_utf16().count(),
        original.encode_utf16().count()
    );
    assert_eq!(
        detail["turnItems"][0]["text"],
        "Don’t change “Alpha” or ‘베타’."
    );
}

fn plain_hits() -> Value {
    json!({"thread":{"id":"test","projectId":"p"},
    "turnItems":[
     {"id":"a","createdBy":"user","type":"user_message","inputIntent":"turn_start","text":"aaaa\n한🍊İ음\n한🍊i음"},
     {"id":"b","type":"assistant_message","text":"aa aa 🍊 ‘가’ ‘가’"},
     {"id":"c","type":"assistant_message","text":"**aa** aa"},
     {"id":"dup","type":"assistant_message","text":"aaaa 🍊"},
     {"id":"dup","type":"assistant_message","text":"Other"}
    ]})
}

#[test]
fn non_overlapping_visible_occurrences_use_row_and_offset() {
    let detail = plain_hits();
    let matches = visit().results(&detail, "  aa   ");
    assert_eq!(matches.len(), 6);
    for (i, target) in [("a", 0), ("a", 1), ("b", 0), ("b", 1), ("c", 0), ("c", 1)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(matches.target(i), Some(target));
    }
    assert_eq!(matches.target(6), None);
    assert_eq!(visit().results(&detail, "한🍊i음").len(), 2);
    assert_eq!(visit().results(&detail, "'가'").target(1), Some(("b", 1)));
    let bounds = std::cell::Cell::new(None);
    // Only the active occurrence decides whether the fold is in the way.
    let hits = visit().results(&detail, "한🍊i음");
    assert!(
        hits.mark(0, 0, true, &bounds)
            .covered_by_preview("aaaa\n한🍊İ음")
    );
    assert!(
        !hits
            .mark(0, 1, true, &bounds)
            .covered_by_preview("aaaa\n한🍊İ음")
    );
    assert!(
        !hits
            .mark(0, 0, true, &bounds)
            .covered_by_preview("aaaa\n한🍊İ")
    );
    assert!(
        !hits
            .mark(0, 0, false, &bounds)
            .covered_by_preview("aaaa\n한🍊İ음")
    );
    assert!(!hits.mark(3, 0, true, &bounds).active());
}

#[test]
fn stale_occurrence_does_not_jump_to_a_different_match_in_the_same_row() {
    let mut detail = plain_hits();
    let request = || Jump {
        visit: visit(),
        row: "b".into(),
        occurrence: 0,
        pass: 8,
    };
    let mut state = Commands {
        find: true,
        find_query: "aa".into(),
        find_index: 2,
        find_jump: Some(request()),
        ..Default::default()
    };
    state.claim_find_jump(9, &detail, visit());
    assert_eq!(state.scroll_to.take().as_deref(), Some("b"));
    detail["turnItems"][0]["text"] = json!("aa");
    state.find_jump = Some(request());
    state.claim_find_jump(9, &detail, visit());
    assert!(state.scroll_to.is_none() && state.find_jump.is_none());
}

#[test]
fn matching_crosses_inline_formatting_but_not_http_destinations() {
    let mut detail = plain_hits();
    detail["turnItems"][2]["text"] =
        json!("한 **신호** [결과](https://example.invalid/hidden-path) 한 **신호 결과**");
    let visits = visit();
    let results = visits.results(&detail, "한 신호 결과");
    assert_eq!(results.len(), 2);
    assert_eq!(results.target(1), Some(("c", 1)));
    for q in ["**", "https://", "hidden-path", "[결과]"] {
        assert!(visits.results(&detail, q).is_empty());
    }
    detail["turnItems"][2]["text"] = json!("first line\n\nnext line");
    assert_eq!(visits.results(&detail, "line").len(), 2);
}

#[test]
fn visible_hits_advance_across_paragraphs_but_never_match_across_them() {
    let mut detail = plain_hits();
    detail["turnItems"][2]["text"] = json!(
        "_Alpha_ 확인\n확인 **Alpha**\n\nAlpha [확인](https://a.invalid/secret)\n\n마지막 ~~Alpha~~ 확인"
    );
    let visit = visit();
    let found = visit.results(&detail, "alpha");
    assert_eq!(found.len(), 4);
    for n in 0..4 {
        assert_eq!(found.target(n), Some(("c", n)));
    }
    assert_eq!(found.target(4), None);
    assert_eq!(visit.results(&detail, "alpha 확인").len(), 3);
    assert_eq!(visit.results(&detail, "확인 확인").len(), 1);
    for invalid in [
        "secret",
        "alpha alpha",
        "alpha\nalpha",
        "확인 마지막",
        "확인\n마지막",
        "~~Alpha~~",
        "_Alpha_",
    ] {
        assert!(visit.results(&detail, invalid).is_empty(), "{invalid}")
    }
}

#[test]
fn inline_code_uses_visible_positions_without_hiding_the_highlight() {
    let mut detail = plain_hits();
    let source = "**기본** `getID`\n\n[기본](https://a.invalid/getid) `getID`";
    detail["turnItems"][2]["text"] = json!(source);
    let scope = visit();
    assert_eq!(scope.results(&detail, "기본 getid").len(), 2);
    assert!(scope.results(&detail, "`").is_empty());
    assert!(scope.results(&detail, "invalid").is_empty());
    let results = scope.results(&detail, "getid");
    assert_eq!(results.len(), 2);
    assert_eq!(results.target(1), Some(("c", 1)));
    for dark in [false, true] {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, dark, [61, 91, 203]);
        let draw = |wanted: Option<usize>| {
            let bounds = std::cell::Cell::new(None);
            let frame = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mark = wanted
                        .map(|index| results.mark(2, index, true, &bounds))
                        .unwrap_or_default();
                    assert!(
                        crate::markdown::render_reply_marked(
                            ui,
                            source,
                            mark,
                            egui::Id::new("sample"),
                            true,
                            None,
                        )
                        .is_none()
                    );
                });
            });
            assert!(frame.platform_output.commands.is_empty());
            let mut runs = vec![];
            for shape in frame.shapes {
                if let egui::Shape::Text(text) = shape.shape
                    && text.galley.text() == "기본 getID"
                {
                    let part = text.galley.job.sections.last().unwrap();
                    let background = part.format.background;
                    assert_eq!(
                        background,
                        if wanted.is_some() {
                            crate::theme::pale_overlay()
                        } else {
                            crate::theme::pale()
                        }
                    );
                    assert_eq!(background.is_opaque(), wanted.is_none());
                    runs.push((text.pos, text.galley.size(), part.format.font_id.clone()));
                }
            }
            assert_eq!(runs.len(), 2);
            (runs, bounds.get())
        };
        let base = draw(None);
        let first = draw(Some(0));
        let second = draw(Some(1));
        assert_eq!(first.0, base.0);
        assert_eq!(second.0, base.0);
        assert!(first.1.unwrap().top() < second.1.unwrap().top());
    }
}

#[test]
fn heading_quote_and_list_hits_skip_numbering_without_moving_glyphs() {
    let source = "## 위치 7.\n\n> 위치 **7.**\n\n7. 위치 7.\n8. [위치](https://a.invalid/7.) 7.\n   - 위치 7.";
    let mut detail = plain_hits();
    detail["turnItems"][2]["text"] = json!(source);
    let scope = visit();
    let results = scope.results(&detail, "7.");
    assert_eq!(results.len(), 5);
    assert!(scope.results(&detail, "invalid").is_empty());
    assert!(scope.results(&detail, "8.").is_empty());
    assert!(scope.results(&detail, "•").is_empty());
    let ctx = egui::Context::default();
    let render = |wanted: Option<usize>| {
        let bounds = std::cell::Cell::new(None);
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(240., 640.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mark = wanted
                        .map(|i| results.mark(2, i, true, &bounds))
                        .unwrap_or_default();
                    let link = crate::markdown::render_reply_marked(
                        ui,
                        source,
                        mark,
                        egui::Id::new("example"),
                        true,
                        None,
                    );
                    assert!(link.is_none());
                });
            },
        );
        assert!(out.platform_output.commands.is_empty());
        let mut labels = vec![];
        for paint in out.shapes {
            if let egui::Shape::Text(t) = paint.shape
                && t.galley.text().contains("위치")
            {
                let g = &t.galley;
                let n = g.text().chars().count() - 2;
                labels.push((g.text().to_owned(), t.pos, g.size(), g.rows[0].x_offset(n)));
            }
        }
        (labels, bounds.get())
    };
    let (base, empty) = render(None);
    assert!(empty.is_none());
    assert_eq!(base.len(), 5);
    assert!(base[2].0.starts_with("7.  "));
    assert!(base[4].0.starts_with("•  "));
    for (i, (_, pos, _, dx)) in base.iter().enumerate() {
        let (labels, active) = render(Some(i));
        assert_eq!(labels, base);
        let rect = active.unwrap();
        assert!(
            (rect.left() - pos.x - dx).abs() < 1.,
            "{i} {rect:?} {pos:?} {dx}"
        );
        assert!((rect.top() - pos.y).abs() < 1.);
    }
}

#[test]
fn a_plan_indexes_the_visible_title_and_prose_not_sources_or_commands() {
    let source = "\u{feff}# 복원 설계 ###\r\n\r\n## Summary\r\n\r\n- **복원** 설계\r\n- [복원 설계](https://host.invalid/private)\r\n";
    let mut detail = json!({"thread":{"id":"test","projectId":"p"},"turnItems":[{
        "type":"proposed_plan","id":"p-1","threadId":"test","markdown":source,"text":"raw-unrendered","status":"completed","streaming":false
    }]});
    let scope = visit();
    for missing in ["private", "summary", "raw-unrendered", "설계\n복원", "###"] {
        assert!(scope.results(&detail, missing).is_empty(), "{missing}");
    }
    let found = scope.results(&detail, "복원 설계");
    assert_eq!(found.len(), 3);
    let ctx = egui::Context::default();
    let draw = |selected: Option<usize>| {
        let bounds = std::cell::Cell::new(None);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(310., 650.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mark = selected
                        .map(|i| found.mark(0, i, true, &bounds))
                        .unwrap_or_default();
                    let result = crate::markdown::plan::show(
                        ui,
                        source,
                        mark,
                        Some(egui::Id::new("plan-search")),
                        true,
                    );
                    assert!(result.is_none());
                });
            },
        );
        assert!(output.platform_output.commands.is_empty());
        let labels = output
            .shapes
            .into_iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = s.shape {
                    Some((t.galley.text().to_owned(), t.pos, t.galley.size()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        (labels, bounds.get())
    };
    let (base, empty) = draw(None);
    assert!(empty.is_none());
    assert_eq!(
        base.iter().filter(|(s, _, _)| s.contains("복원")).count(),
        3
    );
    let mut last = 0.;
    for i in 0..3 {
        let (labels, chosen) = draw(Some(i));
        assert_eq!(labels, base);
        let y = chosen.unwrap().center().y;
        assert!(y > last);
        last = y;
    }
    assert_eq!(detail["turnItems"][0]["markdown"], source);
    detail["turnItems"][0]["streaming"] = json!(true);
    assert!(scope.results(&detail, "복원").is_empty());
    detail["turnItems"][0]["streaming"] = json!(false);
    detail["turnItems"][0]["markdown"] = json!("# 검색\n\n~~~text\n복원\n~~~");
    assert!(scope.results(&detail, "복원").is_empty());
}

#[test]
fn only_a_hidden_occurrence_opens_a_plan_after_a_blank_title_separator() {
    let ctx = egui::Context::default();
    let mut source = String::from("# reference 01\n\nreference 02\n");
    for n in 3..22 {
        source.push_str(&format!("step {n}\n"));
    }
    source.push_str("reference 03\n");
    let detail = json!({"thread":{"id":"test","projectId":"p"},"turnItems":[
        {"type":"proposed_plan","id":"p-1","threadId":"test","markdown":source,"status":"completed","streaming":false}
    ]});
    let scope = visit();
    let found = scope.results(&detail, "reference");
    assert_eq!(found.len(), 3);
    for (chosen, expanded) in [
        (None, false),
        (Some(0), false),
        (Some(1), false),
        (Some(2), true),
        (None, true),
    ] {
        let bounds = std::cell::Cell::new(None);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(540., 620.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mark = chosen
                        .map(|i| found.mark(0, i, true, &bounds))
                        .unwrap_or_default();
                    let result = crate::markdown::plan::show(
                        ui,
                        &source,
                        mark,
                        Some(egui::Id::new("long-plan")),
                        true,
                    );
                    assert!(result.is_none());
                });
            },
        );
        let visible=output.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Text(t) if t.galley.text().contains("reference 03")));
        assert_eq!(visible, expanded, "at index {chosen:?}");
        assert_eq!(bounds.get().is_some(), chosen.is_some());
        assert!(output.platform_output.commands.is_empty());
    }
}

#[test]
fn completed_alert_search_follows_real_body_lines_not_generated_titles() {
    let sample = "Intro.\r\n\r\n> [!WARNING]\r\n> **Signal** A\r\n> one\r\n>\r\n> Signal B\r\n\r\n> [!TIP]\r\n> Signal C\r\n\r\nSignal D";
    let mut detail = plain_hits();
    let set = |detail: &mut Value, source: &str, done: bool| {
        detail["turnItems"][2] = json!({"id":"c","type":"assistant_message",
            "text":source,"status":if done {"completed"}else{"running"},"streaming":!done});
    };
    let scope = visit();
    set(&mut detail, sample, true);
    let found = scope.results(&detail, "Signal");
    assert_eq!(found.len(), 4);
    for chrome in ["WARNING", "TIP", "경고", "팁", "!", "**", "oneSignal"] {
        assert!(scope.results(&detail, chrome).is_empty(), "{chrome}");
    }
    assert!(
        crate::markdown::reply_text(sample).is_none(),
        "not an ordinary plan"
    );
    assert_eq!(
        crate::chat::visible_find_text(&detail["turnItems"][2]).as_deref(),
        Some("Intro.\nSignal A one\nSignal B\nSignal C\nSignal D")
    );
    let ctx = egui::Context::default();
    let draw = |selected: Option<usize>| {
        let bounds = std::cell::Cell::new(None);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(256., 610.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mark = selected
                        .map(|n| found.mark(2, n, true, &bounds))
                        .unwrap_or_default();
                    assert!(
                        crate::markdown::render_reply_marked(
                            ui,
                            sample,
                            mark,
                            egui::Id::new("alert-visit"),
                            true,
                            None
                        )
                        .is_none()
                    );
                });
            },
        );
        assert!(output.platform_output.commands.is_empty());
        let words = output
            .shapes
            .into_iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = s.shape
                    && t.galley.text().starts_with("Signal")
                {
                    Some((t.galley.text().to_owned(), t.pos, t.galley.size()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        (words, bounds.get())
    };
    let (base, no_mark) = draw(None);
    assert_eq!(base.len(), 4);
    assert!(no_mark.is_none());
    for (i, (_, pos, _)) in base.iter().enumerate() {
        let (actual, selected) = draw(Some(i));
        assert_eq!(actual, base);
        let rect = selected.expect("highlighted label");
        assert!(
            (rect.top() - pos.y).abs() < 1. && (rect.left() - pos.x).abs() < 1.,
            "{rect:?} {pos:?}"
        );
    }
    set(&mut detail, sample, false);
    assert!(crate::chat::visible_find_text(&detail["turnItems"][2]).is_none());
    // The legacy search fallback records one row but no painted spans.
    assert_eq!(scope.results(&detail, "Signal").len(), 1);
    for raw in [
        "> [!NOTE]\n> Signal\n\n~~~\ncode\n~~~",
        "> [!WARNING]\n> [Signal](secret.txt)",
        "> > [!NOTE]\n> > Signal",
        "- Item\n  > [!TIP]\n  > Signal",
    ] {
        set(&mut detail, raw, true);
        assert!(
            crate::chat::visible_find_text(&detail["turnItems"][2]).is_none(),
            "{raw}"
        );
        assert_eq!(scope.results(&detail, "Signal").len(), 1, "{raw}");
    }
}
