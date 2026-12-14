//! The body comes first, matching TimelineAssistantRows. Keep the controls
//! mounted on every pass: revealing them must not move text or steal focus.
use super::*;

pub(super) mod clock;

#[derive(Default, Debug, PartialEq)]
pub(super) struct Actions {
    pub file: Option<String>,
    pub listen: bool,
    pub fork: Option<egui::Id>,
    pub side: bool,
}

fn body<'a>(item: &'a Value, items: &[Value]) -> &'a str {
    let text = s(item, "text");
    if item["streaming"] != false || !text.trim().is_empty() {
        return text;
    }
    // A successful HTML/MCP result is already represented by its own row.
    if item["runId"].as_str().is_some_and(|run| {
        !run.is_empty()
            && items
                .iter()
                .any(|entry| entry["runId"] == run && pages::reference(entry).is_some())
    }) {
        return "";
    }
    crate::locale::tr("(Empty response)", "(빈 응답)")
}

const LIVE_COMPOSER: &str = "outside-timeline-editor";

// read_response rebuilds the response, including surrendering focus on
// outside clicks in egui 0.33. A composer selection may just have returned
// focus to its editor, which is never an action inside a message bubble.
// Tag only this pass's messages UI; do not request focus a second time.
pub(super) fn timeline_info(ui: &Ui, editor: egui::Id) -> egui::UiStackInfo {
    let info = egui::UiStackInfo::default();
    if ui.input(|i| i.pointer.any_click() || i.pointer.any_pressed())
        && ui.memory(|m| m.has_focus(editor))
    {
        info.with_tag_value(LIVE_COMPOSER, editor)
    } else {
        info
    }
}

pub(super) fn engaged(ui: &Ui, area: egui::Rect) -> bool {
    if ui.rect_contains_pointer(area) || ui.input(|i| i.has_touch_screen()) {
        return true;
    }
    let focused = ui.memory(|m| m.focused());
    focused
        .filter(|id| {
            !ui.stack()
                .iter()
                .any(|scope| scope.tags().get_downcast::<egui::Id>(LIVE_COMPOSER) == Some(id))
        })
        .and_then(|id| ui.ctx().read_response(id))
        .is_some_and(|r| r.layer_id == ui.layer_id() && area.contains(r.rect.center()))
}

pub(super) struct Decor<'a> {
    pub(super) copy: Option<egui::Id>,
    pub(super) mark: crate::commands::find::Mark<'a>,
    pub(super) code_owner: egui::Id,
    pub(super) fork_owner: &'a dyn Fn() -> Option<egui::Id>,
}

pub(super) fn show(
    ui: &mut Ui,
    item: &Value,
    items: &[Value],
    Decor {
        copy,
        mark,
        code_owner,
        fork_owner,
    }: Decor<'_>,
    reading: Option<bool>,
    side_allowed: bool,
    provider: impl FnOnce(&mut Ui),
) -> Actions {
    let mut actions = Actions::default();
    let original = s(item, "text");
    let streaming = item["streaming"] == true;
    let finished = item["streaming"] == false;
    let interrupted = item["status"] == "interrupted";
    let menu_id = ui.id().with("reply-menu-open");
    let prev = ui.response().rect;
    Frame::new()
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let message = body(item, items);
            if !message.is_empty() {
                actions.file = if original.trim().is_empty() {
                    crate::markdown::render(ui, message)
                } else {
                    crate::markdown::render_reply_marked(
                        ui,
                        message,
                        mark,
                        code_owner,
                        finished && item["status"] == "completed",
                        copy.filter(|_| {
                            item["updatedAt"]
                                .as_str()
                                .is_some_and(|at| !at.trim().is_empty())
                        }),
                    )
                };
            }
            let visible = !finished
                || interrupted
                || original.trim().is_empty()
                || reading == Some(true)
                || ui.data(|d| d.get_temp::<bool>(menu_id).unwrap_or_default())
                || engaged(ui, prev)
                || engaged(ui, ui.min_rect());
            ui.horizontal_wrapped(|ui| {
                if !visible {
                    ui.set_opacity(0.);
                }
                if interrupted {
                    chip(ui, crate::locale::tr("Interrupted", "중단됨"), muted());
                }
                if streaming {
                    ui.spinner();
                }
                // The timeline supplies an ID for the eligible message revision.
                // Selection, reading, and code-block copy remain independent.
                if let Some(id) = copy.filter(|_| finished && !original.trim().is_empty()) {
                    let (_, rect) = ui.allocate_space(vec2(24., 24.));
                    if copy_button::clicked(ui, rect, id, visible) && copy_button::single_action(ui)
                    {
                        ui.ctx().copy_text(original.into());
                    }
                } else {
                    // Keep the following controls' automatic IDs in their own slots.
                    ui.skip_ahead_auto_ids(1);
                }
                if let Some(on) = reading.filter(|_| !streaming) {
                    actions.listen = button(ui, if on { Icon::Stop } else { Icon::Listen }, "", on)
                        .on_hover_text(if on {
                            crate::locale::tr("Stop reading", "읽기 중지")
                        } else {
                            crate::locale::tr("Read aloud", "소리 내어 읽기")
                        })
                        .clicked()
                        && visible;
                }
                if finished {
                    let menu = ui.menu_button("⋯", |ui| {
                        actions.fork = related::response::pick(ui, fork_owner());
                        if actions.fork.is_some() {
                            ui.close();
                        }
                        if side_allowed
                            && ui
                                .button(crate::locale::tr(
                                    "Ask in side chat",
                                    "사이드 채팅에서 질문",
                                ))
                                .clicked()
                        {
                            actions.side = true;
                            ui.close();
                        }
                    });
                    let open = menu.inner.is_some();
                    ui.data_mut(|d| d.insert_temp(menu_id, open));
                }
                provider(ui);
                // The timeline has already checked which reply owns its metadata.
                if visible
                    && finished
                    && !original.trim().is_empty()
                    && let Some(id) = copy
                {
                    clock::show(ui, item, id);
                }
            });
        });
    actions
}

#[cfg(test)]
mod tests;
