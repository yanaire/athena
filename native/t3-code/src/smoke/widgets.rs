//! Opt-in smoke replay through eframe's raw input hook, never through App actions.
//! The text event is committed Korean text, not an OS input-method test.
use crate::{
    app::{App, rows},
    commands::composer_id,
    jobs::Job,
};
use anyhow::{Context as _, Result, ensure};
use egui::{Context, Event, Id, Key, Modifiers, PointerButton, Pos2, RawInput, ViewportCommand};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    time::{Duration, Instant},
};

const PROMPT: &str = "로컬 예시로 한 문장만 답해 주세요.";
const ANSWER: &str = "이 답변은 오프라인 예시입니다.";

#[derive(Debug, Default, PartialEq)]
pub(super) enum Stage {
    #[default]
    Home,
    New,
    Focus,
    Draft,
    Model,
    Dismiss,
    Refocus,
    Reply,
    Done,
}

#[derive(Default)]
pub(super) struct Walk {
    pub(super) stage: Stage,
    pub(super) button: Option<Id>,
    events: VecDeque<Event>,
    delivered: usize,
    initial: String,
    project: String,
    thread: String,
    selection: Option<Value>,
    stable: Option<Instant>,
    requested: bool,
    frames: Vec<Value>,
}

fn target(ctx: &Context, id: Id) -> Result<Pos2> {
    let r = ctx.read_response(id).context("missing widget")?;
    ensure!(
        r.enabled() && r.interact_rect.is_positive(),
        "unavailable widget"
    );
    Ok(r.interact_rect.center())
}

fn verified_reply(detail: &Value, thread: &str) -> bool {
    let [run] = rows(detail, "runs") else {
        return false;
    };
    let [user, assistant] = rows(detail, "messages") else {
        return false;
    };
    let [prompt, reply] = rows(detail, "turnItems") else {
        return false;
    };
    prompt["type"] == "user_message"
        && reply["type"] == "assistant_message"
        && run["id"].as_str().is_some_and(|id| !id.is_empty())
        && run["status"] == "completed"
        && user["role"] == "user"
        && user["text"] == PROMPT
        && assistant["role"] == "assistant"
        && assistant["text"] == ANSWER
        && [user, assistant]
            .iter()
            .all(|m| m["threadId"] == thread && m["runId"] == run["id"])
        && rows(detail, "runtimeRequests").is_empty()
        && rows(detail, "subagents").is_empty()
}

impl Walk {
    // eframe calls the hook once per frame, outside egui's repeatable layout
    // passes. Never stack a press and release or text and Enter in one frame.
    pub(super) fn raw_input(&mut self, input: &mut RawInput) {
        if input.focused
            && let Some(event) = self.events.pop_front()
        {
            input.events.push(event);
            self.delivered += 1;
        }
    }

    fn click(&mut self, pos: Pos2) {
        self.events.push_back(Event::PointerMoved(pos));
        self.events
            .extend([true, false].map(|pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }));
    }

    fn key(&mut self, key: Key) {
        self.events.extend([true, false].map(|pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }));
    }

    fn capture(&mut self, ctx: &Context, out: &Path, name: &str) -> Result<bool> {
        let wait = if self.stage == Stage::Reply { 500 } else { 200 };
        if self.stable.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(wait) {
            return Ok(false);
        }
        if !self.requested {
            self.requested = true;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
            return Ok(false);
        }
        let Some(image) = ctx.input(|i| {
            i.events.iter().find_map(|event| match event {
                Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        }) else {
            return Ok(false);
        };
        std::fs::create_dir_all(out)?;
        let rgba = image
            .pixels
            .iter()
            .flat_map(|p| p.to_array())
            .collect::<Vec<_>>();
        image::save_buffer(
            out.join(name),
            &rgba,
            image.width() as u32,
            image.height() as u32,
            image::ColorType::Rgba8,
        )?;
        self.frames
            .push(json!({"file":name,"pixels":image.size,"events":self.delivered}));
        println!("Rendered {name} after {} raw events", self.delivered);
        self.stable = None;
        self.requested = false;
        Ok(true)
    }

    pub(super) fn tick(
        &mut self,
        app: &App,
        ctx: &Context,
        out: &Path,
        elapsed: Duration,
    ) -> Result<()> {
        ensure!(
            elapsed < Duration::from_secs(60),
            "timeout after {} events ({} threads, {} runs, {} messages)",
            self.delivered,
            rows(&app.shell, "threads").len(),
            rows(&app.detail, "runs").len(),
            rows(&app.detail, "messages").len()
        );
        ensure!(app.error.is_none(), "application error");
        ensure!(
            !app.jobs.busy(Job::PtyOpen) && !app.jobs.busy(Job::PtyWrite),
            "unexpected terminal"
        );
        if self.stage == Stage::Done
            || !self.events.is_empty()
            || app.config.is_null()
            || app.detail.is_null()
            || app.shell.is_null()
            || app.jobs.busy(Job::Create)
            || app.detail["thread"]["id"] != app.thread
        {
            return Ok(());
        }
        ensure!(
            !app.thread.is_empty()
                && !app.project.is_empty()
                && app.detail["thread"]["projectId"] == app.project,
            "wrong selection"
        );
        ensure!(
            app.provider == "codex" && app.runtime == "approval-required" && !app.plan,
            "unexpected provider or permission mode"
        );
        ensure!(
            app.draft.attachments.is_empty() && rows(&app.detail, "runtimeRequests").is_empty(),
            "unexpected attachment or approval"
        );
        let threads = rows(&app.shell, "threads");
        if self.stage != Stage::Reply {
            ensure!(
                app.sending.is_none()
                    && rows(&app.detail, "runs").is_empty()
                    && rows(&app.detail, "messages").is_empty(),
                "turn started before Enter"
            );
        }
        if self.stage != Stage::Home {
            ensure!(
                self.project == app.project && threads.len() <= 2,
                "project changed or duplicate thread"
            );
            if self.stage == Stage::New && (app.thread == self.initial || threads.len() < 2) {
                return Ok(());
            }
            ensure!(
                app.thread != self.initial
                    && threads.len() == 2
                    && [self.initial.as_str(), app.thread.as_str()]
                        .iter()
                        .all(|id| threads
                            .iter()
                            .any(|t| t["id"] == *id && t["projectId"] == self.project)),
                "unexpected shell members"
            );
            if self.stage != Stage::New {
                ensure!(app.thread == self.thread, "thread changed");
            }
        }
        if let Some(selection) = &self.selection {
            ensure!(
                app.selection() == *selection,
                "model or options changed while browsing"
            );
        }
        let editor = composer_id(&app.thread);
        match self.stage {
            Stage::Home => {
                ensure!(
                    threads.len() == 1
                        && threads[0]["id"] == app.thread
                        && app.draft.text.is_empty(),
                    "expected fresh fixture"
                );
                if !ctx.input(|i| i.focused) {
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    return Ok(());
                }
                if self.capture(ctx, out, "01-home.png")? {
                    self.initial.clone_from(&app.thread);
                    self.project.clone_from(&app.project);
                    self.click(target(
                        ctx,
                        self.button.context("missing new thread button")?,
                    )?);
                    self.stage = Stage::New;
                }
            }
            Stage::New => {
                ensure!(app.draft.text.is_empty(), "unexpected new draft");
                if self.capture(ctx, out, "02-new.png")? {
                    self.thread.clone_from(&app.thread);
                    self.click(target(ctx, editor)?);
                    self.stage = Stage::Focus;
                }
            }
            Stage::Focus => {
                ensure!(
                    app.draft.text.is_empty() && ctx.memory(|m| m.has_focus(editor)),
                    "editor not focused"
                );
                self.events.push_back(Event::Text(PROMPT.to_owned()));
                self.stage = Stage::Draft;
            }
            Stage::Draft => {
                ensure!(
                    app.draft.text == PROMPT && ctx.memory(|m| m.has_focus(editor)),
                    "draft changed or focus lost"
                );
                let picker = &app.commands.picker;
                let Some(id) = picker.trigger_id else {
                    return Ok(());
                };
                // The catalog can still be loading when the editor first gains focus.
                if !ctx
                    .read_response(id)
                    .is_some_and(|r| r.enabled() && r.interact_rect.is_positive())
                {
                    self.stable = None;
                    return Ok(());
                }
                if self.capture(ctx, out, "03-draft.png")? {
                    self.selection = Some(app.selection());
                    self.click(target(ctx, id)?);
                    self.stage = Stage::Model;
                }
            }
            Stage::Model => {
                ensure!(
                    app.commands.picker.open() && app.draft.text == PROMPT,
                    "model picker did not open with the draft intact"
                );
                if self.capture(ctx, out, "03-model.png")? {
                    self.key(Key::Escape);
                    self.stage = Stage::Dismiss;
                }
            }
            Stage::Dismiss => {
                ensure!(
                    !app.commands.picker.open() && app.draft.text == PROMPT,
                    "Escape did not dismiss the picker with the draft intact"
                );
                self.click(target(ctx, editor)?);
                self.stage = Stage::Refocus;
            }
            Stage::Refocus => {
                ensure!(
                    !app.commands.picker.open()
                        && app.draft.text == PROMPT
                        && ctx.memory(|m| m.has_focus(editor)),
                    "composer did not regain the same draft"
                );
                self.key(Key::Enter);
                self.stage = Stage::Reply;
            }
            Stage::Reply => {
                ensure!(
                    rows(&app.detail, "runs").len() <= 1
                        && rows(&app.detail, "messages").len() <= 2,
                    "duplicate turn or message"
                );
                if app.sending.is_some()
                    || app.jobs.busy(Job::Send)
                    || app.detail["runs"][0]["status"] != "completed"
                {
                    self.stable = None;
                    return Ok(());
                }
                ensure!(
                    app.draft.text.is_empty() && verified_reply(&app.detail, &self.thread),
                    "unexpected transcript"
                );
                if self.capture(ctx, out, "04-reply.png")? {
                    ensure!(
                        self.delivered == 17 && self.frames.len() == 5 && self.selection.is_some(),
                        "unexpected input count"
                    );
                    let trace = json!({"driver":"egui-raw-input","newThreads":1,"turns":1,"provider":"offline","pickerDismissed":true,"frames":self.frames});
                    std::fs::write(out.join("input.json"), serde_json::to_vec_pretty(&trace)?)?;
                    self.stage = Stage::Done;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            Stage::Done => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::take_send,
        settings::SendShortcut,
        theme::{Icon, primary},
    };

    #[test]
    fn separate_frames_hit_primary_and_commit_korean_text_once() {
        let ctx = Context::default();
        let mut walk = Walk::default();
        let mut draft = String::new();
        let mut clicks = 0;
        let mut sent = Vec::new();
        let editor = composer_id("fixture");
        for step in 0..16 {
            let mut raw = RawInput::default();
            walk.raw_input(&mut raw);
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    walk.button = Some(ui.next_auto_id());
                    let new = primary(ui, Icon::Plus, "새 대화");
                    assert_eq!(walk.button, Some(new.id));
                    if new.clicked() {
                        clicks += 1;
                    }
                    let shortcut = take_send(ctx, editor, SendShortcut::Enter, &draft);
                    let r = ui.add(egui::TextEdit::multiline(&mut draft).id(editor));
                    if shortcut && r.has_focus() {
                        sent.push(std::mem::take(&mut draft));
                    }
                });
            });
            match step {
                1 => walk.click(target(&ctx, walk.button.unwrap()).unwrap()),
                5 => walk.click(target(&ctx, editor).unwrap()),
                9 => walk.events.push_back(Event::Text(PROMPT.to_owned())),
                11 => {
                    assert_eq!(draft, PROMPT);
                    assert!(sent.is_empty());
                    walk.key(Key::Enter);
                }
                _ => {}
            }
        }
        assert_eq!(clicks, 1);
        assert_eq!(walk.delivered, 9);
        assert_eq!(sent, [PROMPT]);
        assert!(draft.is_empty());
    }

    #[test]
    fn picker_roundtrip_keeps_input_frame_boundaries() {
        let mut walk = Walk::default();
        let pos = egui::pos2(20., 45.);
        let editor = egui::pos2(110., 20.);
        walk.click(pos);
        walk.key(Key::Escape);
        walk.click(editor);
        walk.key(Key::Enter);
        // Losing focus must not let the next app receive the remaining keys.
        let mut raw = RawInput {
            focused: false,
            ..Default::default()
        };
        walk.raw_input(&mut raw);
        assert!(raw.events.is_empty());
        assert_eq!(walk.delivered, 0);
        let mut actions = Vec::new();
        while !walk.events.is_empty() {
            let mut active = RawInput::default();
            walk.raw_input(&mut active);
            assert_eq!(active.events.len(), 1);
            match active.events.pop().unwrap() {
                Event::PointerMoved(to) => actions.push((to, None, None)),
                Event::PointerButton { pos, pressed, .. } => {
                    actions.push((pos, None, Some(pressed)))
                }
                Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                    ..
                } => actions.push((Pos2::ZERO, Some(key), Some(pressed))),
                event => panic!("unexpected event: {event:?}"),
            }
        }
        assert_eq!(
            actions,
            [
                (pos, None, None),
                (pos, None, Some(true)),
                (pos, None, Some(false)),
                (Pos2::ZERO, Some(Key::Escape), Some(true)),
                (Pos2::ZERO, Some(Key::Escape), Some(false)),
                (editor, None, None),
                (editor, None, Some(true)),
                (editor, None, Some(false)),
                (Pos2::ZERO, Some(Key::Enter), Some(true)),
                (Pos2::ZERO, Some(Key::Enter), Some(false))
            ]
        );
        assert_eq!(walk.delivered, 10);
    }

    #[test]
    fn rejects_wrong_scope_duplicates_and_approvals() {
        let transcript = json!({"turnItems":[{"type":"user_message"},{"type":"assistant_message"}],"runs":[{"status":"completed","id":"run"}],"messages":[
            {"threadId":"fixture","runId":"run","role":"user","text":PROMPT},
            {"threadId":"fixture","runId":"run","role":"assistant","text":ANSWER}]});
        assert!(verified_reply(&transcript, "fixture"));
        assert!(!verified_reply(&transcript, "other"));
        for extra in [
            "messages",
            "runs",
            "runtimeRequests",
            "subagents",
            "turnItems",
        ] {
            let mut changed = transcript.clone();
            if let Some(items) = changed[extra].as_array_mut() {
                items.push(json!({"type":"command_execution"}));
            } else {
                changed[extra] = json!([{}]);
            }
            assert!(!verified_reply(&changed, "fixture"));
        }
    }
}
