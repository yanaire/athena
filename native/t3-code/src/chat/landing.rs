use super::{App, Job, Panel, RichText, Ui, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waiting,
    Unavailable,
    NoThread,
    PickThread,
    EmptyArchive,
}

// bootstrapThreadId is optional. A finished shell read without a selection
// does not imply a disabled account, or permission to create a new thread.
fn state(loading: bool, selected: bool, project: &Value, shell: &Value, archived: bool) -> State {
    if loading {
        return State::Waiting;
    }
    let Some(threads) = shell["threads"].as_array() else {
        return State::Unavailable;
    };
    if selected
        || project["id"].as_str().is_none_or(str::is_empty)
        || !project["archivedAt"].is_null()
        || !project["deletedAt"].is_null()
    {
        return State::Unavailable;
    }
    if !threads.is_empty() {
        State::PickThread
    } else if archived {
        State::EmptyArchive
    } else {
        State::NoThread
    }
}

pub(super) fn show(app: &App, ui: &mut Ui) -> bool {
    let loading = [Job::Shell, Job::Thread, Job::Create]
        .into_iter()
        .any(|job| app.jobs.busy(job));
    let view = state(
        loading,
        !app.thread.is_empty(),
        app.project_row(),
        &app.shell,
        app.archived,
    );
    // A narrow window hides the sidebar while a tool panel is open, even
    // when the user's own collapsed preference is false.
    let compact = app.tools.panel != Panel::None && ui.ctx().content_rect().width() <= 800.;
    draw(ui, view, app.hidden, compact)
}

fn draw(ui: &mut Ui, view: State, hidden: bool, compact: bool) -> bool {
    let (title, hint) = match view {
        State::Waiting => {
            ui.centered_and_justified(|ui| ui.spinner());
            return false;
        }
        State::Unavailable => (
            crate::locale::tr("Couldn’t load this thread", "대화를 불러오지 못했어요"),
            crate::locale::tr(
                "Check your projects and threads in the sidebar.",
                "사이드바에서 프로젝트와 대화 목록을 확인하세요.",
            ),
        ),
        State::NoThread => (
            crate::locale::tr("No open threads", "열린 대화가 없어요"),
            crate::locale::tr(
                "Find older threads in the sidebar archive.\nIf a new thread won’t open, check the default model in Settings → Providers.",
                "지난 대화는 사이드바의 보관함에서 찾아보세요.\n새 대화가 열리지 않으면 설정 → 제공자에서 기본 모델을 확인하세요.",
            ),
        ),
        State::PickThread => (
            crate::locale::tr("No thread selected", "선택한 대화가 없어요"),
            crate::locale::tr(
                "Select a thread in the sidebar.",
                "사이드바에서 대화를 선택하세요.",
            ),
        ),
        State::EmptyArchive => (
            crate::locale::tr("No archived threads", "보관된 대화가 없어요"),
            crate::locale::tr(
                "Close the sidebar archive to return to your threads.",
                "사이드바에서 보관함을 닫으면 대화 목록으로 돌아갑니다.",
            ),
        ),
    };
    let mut expand = false;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_space(((ui.available_height() - 130.) * 0.45).max(0.));
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(title).size(21.).strong());
            ui.add_space(6.);
            ui.label(hint);
            ui.add_space(10.);
            if compact {
                ui.label(crate::locale::tr(
                    "Close the tools panel or widen the window to show the sidebar.",
                    "사이드바를 보려면 도구 패널을 닫거나 창을 넓히세요.",
                ));
            } else if hidden {
                expand = ui
                    .button(crate::locale::tr("Show sidebar", "사이드바 보기"))
                    .clicked();
            }
        });
    });
    expand
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn no_bootstrap_thread_is_neither_loading_nor_a_failed_read() {
        let project = json!({"id":"p"});
        let shell = json!({"threads":[]});
        assert_eq!(
            state(true, false, &project, &Value::Null, false),
            State::Waiting
        );
        assert_eq!(state(true, true, &project, &shell, false), State::Waiting);
        assert_eq!(
            state(false, false, &project, &shell, false),
            State::NoThread
        );
        assert_eq!(
            state(false, false, &project, &shell, true),
            State::EmptyArchive
        );
        let listed = json!({"threads":[{"id":"available"}]});
        assert_eq!(
            state(false, false, &project, &listed, false),
            State::PickThread
        );
        assert_eq!(
            state(false, true, &project, &listed, false),
            State::Unavailable
        );
        assert_eq!(
            state(false, false, &project, &Value::Null, false),
            State::Unavailable
        );
        for invalid in [
            Value::Null,
            json!({"id":"p","archivedAt":"then"}),
            json!({"id":"p","deletedAt":"then"}),
        ] {
            assert_eq!(
                state(false, false, &invalid, &shell, false),
                State::Unavailable
            );
        }
    }

    #[test]
    fn a_hidden_sidebar_requires_an_explicit_click() {
        use egui::{Context, Event, PointerButton, RawInput, Shape};
        let ctx = Context::default();
        let frame = |hidden, compact, events| {
            let mut expand = false;
            let out = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        expand |= draw(ui, State::NoThread, hidden, compact);
                    });
                },
            );
            let button = out.shapes.into_iter().find_map(|item| match item.shape {
                Shape::Text(text)
                    if text.galley.text() == crate::locale::tr("Show sidebar", "사이드바 보기") =>
                {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            });
            (expand, button)
        };
        assert_eq!(frame(false, false, vec![]), (false, None));
        assert_eq!(frame(true, true, vec![]), (false, None));
        let (expand, button) = frame(true, false, vec![]);
        assert!(!expand);
        let pos = button.expect("reveal sidebar");
        for pressed in [true, false] {
            let input = vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            assert_eq!(frame(true, false, input).0, !pressed);
        }
    }
}
