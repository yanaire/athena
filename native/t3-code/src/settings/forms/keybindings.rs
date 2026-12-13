//! Presentation only: assignment edits the existing draft, and writes still
//! pass through request_binding and the settings reply owner.
use crate::{
    app::{rows, s},
    commands::label,
    locale::tr,
    settings::{
        Settings,
        general_rows::{pressed, section},
    },
    theme::{border, caption, error_color, heading::font, ink, muted, surface},
};
use egui::{
    Align, Button, Frame, Id, Label, Layout, Margin, RichText, Stroke, TextEdit, Ui, UiBuilder,
};
use serde_json::{Value, json};

type Title = for<'a> fn(&'a str, &str, &str) -> Option<&'a str>;
type Write = (&'static str, Value);

// Keep the fork's section order. The server order, including duplicate
// commands with different conditions, remains intact within the reverse view.
const GROUPS: &[(&str, &str, &[&str])] = &[
    (
        "Navigation",
        "탐색",
        &[
            "navigation",
            "sidebar",
            "rightPanel",
            "commandPalette",
            "filePicker",
            "projectSearch",
            "editor",
        ],
    ),
    ("Threads", "대화", &["thread", "chat", "pullRequest"]),
    ("Composer", "작성창", &["composer", "modelPicker"]),
    ("Terminal", "터미널", &["terminal"]),
    (
        "Preview & diff",
        "미리보기 및 변경 사항",
        &["preview", "diff"],
    ),
    (
        "Appearance",
        "모양",
        &["theme", "appearance", "themeEditor"],
    ),
    ("Project scripts", "프로젝트 스크립트", &["script"]),
    ("Other", "기타", &[]),
];

// Resolved shortcuts carry an AST, not the user's editable condition.
// Only render it; never round-trip the rendered string into a save.
fn expression(node: &Value, depth: usize) -> Option<String> {
    if depth > 32 {
        return None;
    }
    let child = |key: &str| expression(&node[key], depth + 1);
    let text = match s(node, "type") {
        "identifier" => {
            return node["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .map(str::to_owned);
        }
        "not" => return Some(format!("!{}", child("node")?)),
        "and" => format!("{} && {}", child("left")?, child("right")?),
        "or" => format!("{} || {}", child("left")?, child("right")?),
        _ => return None,
    };
    Some(if depth == 0 {
        text
    } else {
        format!("({text})")
    })
}

fn action(ui: &mut Ui, id: Id, enabled: bool, name: &str, detail: &str) -> bool {
    ui.scope_builder(UiBuilder::new().id(id), |ui| {
        let r = ui
            .add_enabled(enabled, Button::new(name))
            .on_hover_text(detail);
        pressed(&r) && ui.clip_rect().expand(0.5).contains_rect(r.rect)
    })
    .inner
}

struct Binding<'a> {
    title: &'a str,
    command: &'a str,
    keys: &'a str,
    condition: &'a str,
}

fn row(ui: &mut Ui, id: Id, b: Binding<'_>, ready: bool, button: &str) -> bool {
    let info = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 3.;
        ui.add(
            Label::new(
                RichText::new(b.title)
                    .font(font(ui.painter(), 14., true))
                    .color(ink()),
            )
            .wrap(),
        )
        .on_hover_text(b.command);
        if !b.condition.is_empty() {
            let line = format!("{} {}", tr("When:", "조건:"), b.condition);
            ui.add(
                Label::new(
                    RichText::new(line)
                        .font(font(ui.painter(), 12., false))
                        .color(muted()),
                )
                .wrap(),
            );
        }
    };
    let controls = |ui: &mut Ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let detail = format!("{button}: {} · {}", b.command, b.keys);
            let hit = action(ui, id, ready, button, &detail);
            Frame::new()
                .corner_radius(5)
                .fill(surface())
                .stroke(Stroke::new(1_f32, border()))
                .inner_margin(Margin::symmetric(7, 3))
                .show(ui, |ui| {
                    ui.add(Label::new(RichText::new(b.keys).monospace().size(12.)).wrap());
                });
            hit
        })
        .inner
    };
    if ui.available_width() < 512. {
        info(ui);
        controls(ui)
    } else {
        ui.horizontal(|ui| {
            let width = ui.available_width() - 250.;
            ui.vertical(|ui| {
                ui.set_width(width);
                info(ui);
            });
            controls(ui)
        })
        .inner
    }
}

fn editor(
    ui: &mut Ui,
    st: &mut Settings,
    commands: &[(&str, &str, &str)],
    title: Title,
    target: Id,
    ready: bool,
) -> Option<Write> {
    ui.spacing_mut().item_spacing.y = 3.;
    if ui.available_width() < 512. {
        // Keep the last row actionable in a 460pt modal with wrapped tabs.
        ui.spacing_mut().interact_size.y = 24.;
        ui.spacing_mut().button_padding.y = 4.;
    }
    let selection = if st.command.is_empty() {
        tr("Choose command", "명령 선택")
    } else {
        title(&st.command, "", "").unwrap_or(&st.command)
    };
    egui::ComboBox::from_id_salt("command-choice")
        .width(ui.available_width())
        .truncate()
        .selected_text(selection.to_owned())
        .show_ui(ui, |ui| {
            for &(cmd, en, ko) in commands {
                let r = ui
                    .selectable_label(st.command == cmd, tr(en, ko))
                    .on_hover_text(cmd);
                if pressed(&r) {
                    st.command = cmd.into();
                }
            }
        })
        .response
        .on_hover_text(&st.command);
    let width = ui.available_width();
    let parent = ui.id();
    let field = |ui: &mut Ui, name: &str, text: &mut String, hint: &str, width: f32| {
        let r = ui.add(
            TextEdit::singleline(text)
                .id(parent.with(name))
                .hint_text(hint)
                .desired_width(width),
        );
        if r.gained_focus() {
            r.scroll_to_me(None);
        }
    };
    let narrow = width < 512.;
    if narrow {
        field(ui, "binding-key", &mut st.key, "mod+shift+k", f32::INFINITY);
    }
    let save = ui
        .horizontal(|ui| {
            let slot = if narrow {
                width - 90.
            } else {
                (width - 112.) * 0.5
            };
            if !narrow {
                field(ui, "binding-key", &mut st.key, "mod+shift+k", slot);
            }
            field(
                ui,
                "binding-when",
                &mut st.condition,
                tr("Condition (optional)", "조건 (선택 사항)"),
                slot,
            );
            let id = target.with(("save", &st.command, &st.key, &st.condition));
            action(
                ui,
                id,
                ready && !st.command.is_empty() && !st.key.trim().is_empty(),
                tr("Save", "저장"),
                &st.command,
            )
        })
        .inner;
    caption(
        ui,
        tr(
            "Use mod for ⌘ on macOS and Ctrl elsewhere.",
            "mod 키는 macOS에서 ⌘, 그 외 운영체제에서는 Ctrl입니다.",
        ),
    );
    save.then(|| {
        let mut input = json!({"key":st.key,"command":st.command});
        if !st.condition.trim().is_empty() {
            input["when"] = json!(st.condition.trim());
        }
        ("server.upsertKeybinding", input)
    })
}

pub(crate) struct Scope {
    pub target: Id,
    pub ready: bool,
    pub composing: bool,
}

pub(crate) fn show(
    ui: &mut Ui,
    st: &mut Settings,
    config: &Value,
    scope: Scope,
    commands: &[(&str, &str, &str)],
    title: Title,
) -> Option<Write> {
    // A pointer down that dismisses a menu or confirms IME input is not
    // permission to run a newly exposed action on the matching release.
    let Scope {
        target,
        ready,
        composing,
    } = scope;
    let block = ui.id().with("binding-blocked-press");
    let (down, mut blocked) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            !i.focused
                || i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Ime(egui::ImeEvent::Preedit(_) | egui::ImeEvent::Commit(_))
                            | egui::Event::Key {
                                pressed: true,
                                repeat: true,
                                key: egui::Key::Enter | egui::Key::Space,
                                ..
                            }
                    )
                }),
        )
    });
    blocked |= composing
        || egui::Popup::is_any_open(ui.ctx())
        || ui.data(|d| d.get_temp::<bool>(block).unwrap_or(false));
    ui.data_mut(|d| d.insert_temp(block, blocked && down));
    let ready = ready && !blocked;
    let mut write = None;
    let mut edit_rect = egui::Rect::NOTHING;
    section(ui, tr("Keybindings", "단축키"), |card| {
        card.block(|ui| {
            ui.add(
                TextEdit::singleline(&mut st.query)
                    .id_salt("binding-search")
                    .hint_text(tr(
                        "Search current shortcuts by action or key",
                        "현재 단축키에서 동작 또는 키 검색",
                    ))
                    .desired_width(f32::INFINITY),
            );
            for issue in rows(config, "issues") {
                ui.colored_label(error_color(), s(issue, "message"));
            }
        });
        card.block(|ui| {
            write = editor(ui, st, commands, title, target, ready);
            edit_rect = ui.min_rect();
        });
    });
    let custom = rows(&st.custom, "bindings");
    if !custom.is_empty() {
        section(ui, tr("Custom shortcuts", "사용자 단축키"), |card| {
            for (i, binding) in custom.iter().enumerate() {
                let command = s(binding, "command");
                let b = Binding {
                    title: title(command, "", "").unwrap_or(command),
                    command,
                    keys: s(binding, "key"),
                    condition: s(binding, "when"),
                };
                if card.block(|ui| {
                    row(
                        ui,
                        target.with(("remove", i, binding)),
                        b,
                        ready,
                        tr("Remove", "삭제"),
                    )
                }) {
                    write = Some(("server.removeKeybinding", binding.clone()));
                }
            }
        });
    }
    let query = st.query.trim().to_lowercase();
    let mut groups = vec![Vec::new(); GROUPS.len()];
    for (i, rule) in rows(config, "keybindings").iter().enumerate().rev() {
        let command = s(rule, "command");
        let keys = label(rule);
        if let Some(name) = title(command, &keys, &query) {
            let prefix = command.split('.').next().unwrap_or_default();
            let index = GROUPS
                .iter()
                .position(|(_, _, items)| items.contains(&prefix))
                .unwrap_or(GROUPS.len() - 1);
            groups[index].push((i, rule, command, keys, name));
        }
    }
    let mut assigned = None;
    ui.push_id("shortcuts-grid", |ui| {
        if groups.iter().all(Vec::is_empty) {
            caption(
                ui,
                tr("No matching shortcuts.", "일치하는 단축키가 없습니다."),
            );
        }
        for (&(en, ko, _), entries) in GROUPS.iter().zip(groups) {
            if entries.is_empty() {
                continue;
            }
            section(ui, tr(en, ko), |card| {
                for (i, rule, command, keys, name) in entries {
                    let condition = if rule["whenAst"].is_null() {
                        String::new()
                    } else {
                        expression(&rule["whenAst"], 0)
                            .unwrap_or_else(|| tr("Condition unavailable", "조건 확인 불가").into())
                    };
                    let b = Binding {
                        title: name,
                        command,
                        keys: &keys,
                        condition: &condition,
                    };
                    if card.block(|ui| {
                        row(
                            ui,
                            target.with(("assign", i, rule)),
                            b,
                            !blocked,
                            tr("Assign", "지정"),
                        )
                    }) {
                        assigned = Some(command);
                    }
                }
            });
        }
    });
    if let Some(command) = assigned {
        st.command = command.to_owned();
        ui.scroll_to_rect(edit_rect, Some(Align::Min));
    }
    write
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{
        Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
    };

    #[test]
    fn condition_description_preserves_grouping_without_rewriting_the_ast() {
        let rule = json!({
            "type":"not","node":{"type":"or","left":{"type":"identifier","name":"terminalFocus"},
            "right":{"type":"identifier","name":"editableFocus"}}
        });
        assert_eq!(
            expression(&rule, 0).as_deref(),
            Some("!(terminalFocus || editableFocus)")
        );
        assert_eq!(expression(&json!({"type":"future"}), 0), None);
    }

    fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn center(out: &FullOutput, text: &str) -> Pos2 {
        out.shapes
            .iter()
            .find_map(|shape| {
                let Shape::Text(t) = &shape.shape else {
                    return None;
                };
                let r = t.galley.rect.translate(t.pos.to_vec2());
                (t.galley.text() == text && shape.clip_rect.contains_rect(r)).then_some(r.center())
            })
            .unwrap_or_else(|| panic!("missing or clipped {text}"))
    }

    #[test]
    fn a_reordered_row_or_changed_draft_never_inherits_a_press() {
        crate::locale::activate(crate::locale::Language::English);
        let ctx = Context::default();
        let frame = |st: &mut Settings, events| {
            let mut sent = None;
            let raw = RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380., 770.))),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    // Even a constant visit id must distinguish rows and draft payloads.
                    let scope = Scope {
                        target: Id::new("test"),
                        ready: true,
                        composing: false,
                    };
                    sent = show(ui, st, &Value::Null, scope, &[], |id, _, _| Some(id));
                });
            });
            (out, sent)
        };
        let mut st = Settings {
            command: "chat.new".into(),
            key: "mod+u".into(),
            condition: "  editableFocus  ".into(),
            custom: json!({"bindings":[
                {"command":"chat.new","key":"mod+a","when":"a"},
                {"command":"chat.new","key":"mod+b","when":"b"}
            ]}),
            ..Default::default()
        };
        frame(&mut st, vec![]);
        let out = frame(&mut st, vec![]).0;
        let remove = center(&out, "Remove");
        let save = center(&out, "Save");
        for p in [remove, save] {
            frame(&mut st, vec![Event::PointerMoved(p)]);
            assert!(frame(&mut st, pointer(p, true)).1.is_none());
            if p == remove {
                st.custom["bindings"].as_array_mut().unwrap().swap(0, 1);
            } else {
                st.key = "Mod+N".into();
            }
            assert!(frame(&mut st, pointer(p, false)).1.is_none());
            frame(&mut st, vec![]);
            frame(&mut st, pointer(p, true));
            let (method, input) = frame(&mut st, pointer(p, false)).1.unwrap();
            if p == remove {
                assert_eq!(method, "server.removeKeybinding");
                assert_eq!(input, st.custom["bindings"][0]);
            } else {
                assert_eq!(method, "server.upsertKeybinding");
                assert_eq!(
                    input,
                    json!({"key":"Mod+N","command":"chat.new","when":"editableFocus"})
                );
            }
        }
    }
}
