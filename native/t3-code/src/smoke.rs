//! Opt-in, local rendering test. Only exercises the temporary profile supplied
//! to this binary, with no model request or provider setup.
use crate::{app::App, jobs::Job, panels::Panel};
use egui::{Context, Event, ViewportCommand};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

mod widgets;

pub struct Smoke {
    widgets: Option<widgets::Walk>,
    out: PathBuf,
    stage: usize,
    frames: usize,
    issued: bool,
    start: Instant,
    offline: bool,
    since: Instant,
}

impl App {
    pub fn with_smoke(mut self, out: Option<PathBuf>) -> Self {
        let offline = std::env::var_os("T3_TEST_PROVIDER").is_some_and(|dir| {
            let path = PathBuf::from(dir);
            let Some(exe) = std::env::current_exe().ok() else {
                return false;
            };
            let candidate = path.join(format!("codex{}", std::env::consts::EXE_SUFFIX));
            let peer = exe.with_file_name(format!(
                "t3-offline-provider{}",
                std::env::consts::EXE_SUFFIX
            ));
            candidate.is_file()
                && peer.is_file()
                && candidate.canonicalize().ok() == peer.canonicalize().ok()
                && std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).next()
                    == Some(path)
        });
        self.smoke = out.map(|out| Smoke {
            widgets: std::env::var_os("T3_SMOKE_WIDGETS").map(|_| {
                assert!(offline, "widget input requires the isolated fixture binary");
                widgets::Walk::default()
            }),
            out,
            stage: 0,
            frames: 0,
            issued: false,
            start: Instant::now(),
            since: Instant::now(),
            offline,
        });
        self
    }
}

impl Smoke {
    pub(crate) fn observe_new_button(&mut self, id: egui::Id) {
        if let Some(walk) = &mut self.widgets {
            walk.button = Some(id);
        }
    }

    pub(crate) fn raw_input(&mut self, input: &mut egui::RawInput) {
        if let Some(walk) = &mut self.widgets {
            walk.raw_input(input);
        }
    }

    pub fn tick(&mut self, app: &mut App, ctx: &Context) {
        ctx.request_repaint_after(Duration::from_millis(60));
        if let Some(walk) = &mut self.widgets {
            if let Err(e) = walk.tick(app, ctx, &self.out, self.start.elapsed()) {
                eprintln!("Desktop widget input failed at {:?}: {e}", walk.stage);
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        if self.start.elapsed() > Duration::from_secs(150) {
            eprintln!("Timed out at native test stage {}", self.stage);
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if let Some(error) = &app.error {
            eprintln!("Native test failed: {error}");
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|event| match event {
                Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let stages = [
            "workspace",
            "files",
            "diff",
            "terminal",
            "narrow",
            "branches",
            "commit",
            "split",
            "approval",
            "chat",
            "settings",
            "palette",
            "dark",
            "shortcuts",
            "providers",
            "provider_profile",
            "tasks",
            "webhook",
            "webhook_narrow",
            "workflow",
            "sidechat",
            "rewind",
            "source",
            "issues",
            "issue",
            "new_issue",
            "pulls",
            "pull",
            "pull_diff",
            "pull_checks",
            "pull_manage",
            "pull_narrow",
            "private_input",
            "private_declined",
            "mcp",
            "mcp_editor",
            "mcp_thread",
            "text_generation",
            "session_import",
            "provider_setup",
            "provider_key",
            "limits",
            "limit_source",
            "acp_registry",
            "acp_package",
            "access",
            "access_scopes",
            "peer",
            "handoff",
            "diagnostic",
            "browser",
            "browser_wide",
            "inline_html",
            "inline_app",
            "device_list",
            "device",
            "device_actions",
            "device_options",
            "device_expo",
            "device_narrow",
            "connect",
            "guest",
            "voice",
            "voice_models",
            "voice_narrow",
            "voice_recording",
            "voice_text",
            "thread_tags",
            "thread_later",
        ];
        if let Some(frame) = image {
            std::fs::create_dir_all(&self.out).unwrap();
            let pixels = frame
                .pixels
                .iter()
                .flat_map(|p| p.to_array())
                .collect::<Vec<_>>();
            let image =
                image::RgbaImage::from_raw(frame.width() as u32, frame.height() as u32, pixels)
                    .unwrap();
            let scale = ctx.pixels_per_point().max(1.);
            image::imageops::resize(
                &image,
                (frame.width() as f32 / scale) as u32,
                (frame.height() as f32 / scale) as u32,
                image::imageops::FilterType::Triangle,
            )
            .save(self.out.join(format!("{}.png", stages[self.stage])))
            .unwrap();
            println!("Rendered {}", stages[self.stage]);
            self.stage += 1;
            self.since = Instant::now();
            self.frames = 0;
            self.issued = false;
            if self.stage == 65 && std::env::var_os("T3_VOICE_CACHE").is_none() {
                self.stage = 67;
            }
            if self.stage == 10 && std::env::var_os("T3_TEST_INBOX_ONLY").is_some() {
                self.stage = 67;
            }
            if self.stage == 10 && std::env::var_os("T3_TEST_VOICE_ONLY").is_some() {
                self.stage = 62;
            }
            if self.stage == 10 && std::env::var_os("T3_TEST_DEVICE_ONLY").is_some() {
                self.stage = 54;
            }
            if self.stage == 10 && std::env::var_os("T3_TEST_BROWSER_ONLY").is_some() {
                self.stage = 50;
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(895., 655.)));
            }
            match self.stage {
                1 => app.toggle_panel(Panel::Files),
                2 => app.toggle_panel(Panel::Diff),
                3 => app.toggle_panel(Panel::Terminal),
                4 => ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(895., 655.))),
                5 => {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1280., 820.)));
                    app.show_branches();
                }
                6 => {
                    app.tools.review.close_branches();
                    app.open_commit();
                }
                7 => {
                    app.tools.review.close_commit();
                    app.new_terminal(
                        Some(false),
                        Some("printf '\\033[32mReady\\033[0m\\n'".to_string()),
                    );
                }
                8 if self.offline => {
                    app.toggle_panel(Panel::Terminal);
                    app.draft.text = "프로젝트 구조와 실행 방법을 알려주세요.".to_owned();
                    app.send_message(false);
                }
                9 => {
                    let request = app.detail["runtimeRequests"][0]["id"].clone();
                    app.command(Job::Mutate,serde_json::json!({"type":"runtime-request.respond","requestId":request,"decision":"accept"}));
                }
                10 => app.open_settings(1),
                11 => {
                    app.settings.visible = false;
                    app.show_palette();
                }
                12 => {
                    app.commands.palette = false;
                    app.settings.prefs.theme = "dark".into();
                }
                13 => app.open_settings(3),
                14 => app.open_settings(2),
                15 => app.test_provider_form(),
                16 => {
                    app.settings.prefs.theme = "light".into();
                    app.open_settings(7);
                }
                17 => {
                    app.new_scheduled_task();
                    if let Some(form) = &mut app.settings.tasks.editor {
                        form["title"] = serde_json::json!("실패한 빌드 검토");
                        form["prompt"] =
                            serde_json::json!("{{body.branch}}의 최신 테스트 결과를 정리하세요.");
                        form["schedule"] = serde_json::json!({"type":"webhook","signature":{"header":"x-hub-signature-256","prefix":"sha256=","encoding":"hex"},
                            "dedupe":{"replayKey":"{{body.id}}"},"filters":[{"op":"equals","path":"body.status","value":"failed"}]});
                    }
                }
                18 => ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(895., 655.))),
                19 => {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1280., 820.)));
                    app.open_settings(8);
                    app.test_flow_form();
                }
                20 => {
                    app.settings.visible = false;
                    app.fork_thread(true, None, None);
                }
                21 => {
                    app.close_side();
                    let item = app.detail["messages"][0].clone();
                    app.begin_rewind(&item);
                }
                22..=31 if self.offline && std::env::var_os("T3_TEST_FORGE").is_some() => {
                    if self.stage == 31 {
                        ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(895., 655.)));
                    }
                    app.test_inbox(self.stage);
                }
                32 => {
                    app.close_forge();
                    app.draft.text = "비공개 입력을 요청해 주세요.".into();
                    app.send_message(false);
                }
                33 => {
                    let key = &crate::app::rows(&app.detail, "turnItems")
                        .iter()
                        .find(|v| v["secretStatus"] == "pending")
                        .unwrap()["id"];
                    app.load(Job::Mutate,"secrets.answerRequest",serde_json::json!({"threadId":app.thread,"turnItemId":key,"answer":{"type":"decline"}}));
                }
                34 => app.open_settings(9),
                35 => app.test_mcp_form(),
                36 => {
                    app.reset_agent_tools();
                    app.open_agent_tools();
                }
                37 => {
                    app.open_settings(2);
                    app.open_writing();
                }
                38 => app.show_session_import(),
                39 => app.test_login(false),
                40 => app.test_login(true),
                41 => app.open_limits(),
                42 => app.test_limit_form(),
                43 => app.test_registry(0),
                44 => app.test_registry(1),
                45 => app.test_access(false),
                46 => app.test_access(true),
                47 => app.test_peer(),
                48 => app.smoke_handoff(),
                49 => {
                    app.moving = None;
                    app.open_settings(5);
                    app.collector_form();
                }
                61 => app.test_guest(),
                67 | 68 => {
                    if self.stage == 67 {
                        ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1180., 810.)));
                    }
                    app.inbox_smoke(self.stage);
                }
                62..=66 => {
                    if self.stage == 62 {
                        ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1130., 850.)));
                    }
                    if self.stage == 64 {
                        ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(790., 670.)));
                    }
                    if !app.voice_smoke(ctx, self.stage) {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        return;
                    }
                }
                60 => {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1120., 820.)));
                    app.test_connect();
                }
                54..=59 if self.offline && std::env::var_os("T3_TEST_DEVICES").is_some() => {
                    if self.stage == 59 {
                        ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(895., 655.)));
                    }
                    app.smoke_device(self.stage);
                }
                50 => app.smoke_browser(),
                51 => {
                    app.commands.maximized = true;
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1280., 820.)));
                }
                52 | 53
                    if self.offline
                        && app.config["environment"]["capabilities"]["serverBrowser"] == true =>
                {
                    app.tools.panel = Panel::None;
                    app.commands.maximized = false;
                    app.draft.text = if self.stage == 52 {
                        "이번 주 테스트 결과를 시각화해 주세요."
                    } else {
                        "테스트 이력을 열어 주세요."
                    }
                    .to_string();
                    app.send_message(false);
                }
                _ => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
            }
        }
        let ready = !app.detail.is_null()
            && !app.shell.is_null()
            && !app.config.is_null()
            && ![Job::Files, Job::Diff, Job::PtyOpen]
                .iter()
                .any(|&job| app.jobs.busy(job));
        if !ready {
            return;
        }
        if self.stage == 67 && app.detail["thread"]["tags"][0] != "검토" {
            return;
        }
        if self.stage == 68 && !app.detail["thread"]["snoozedUntil"].is_string() {
            return;
        }
        if (62..=66).contains(&self.stage) && !app.voice_smoke_ready(self.stage) {
            return;
        }
        if (22..=31).contains(&self.stage) && !app.forge_test_ready(self.stage) {
            return;
        }
        if self.stage == 32
            && !crate::app::rows(&app.detail, "turnItems")
                .iter()
                .any(|v| v["secretStatus"] == "pending")
        {
            return;
        }
        if self.stage == 33
            && (!crate::app::rows(&app.detail, "turnItems")
                .iter()
                .any(|v| v["secretStatus"] == "declined")
                || !crate::app::rows(&app.detail, "runs")
                    .iter()
                    .all(|v| v["completedAt"].is_string()))
        {
            return;
        }
        if (54..=59).contains(&self.stage) && !app.device_test_ready(self.stage) {
            if self.since.elapsed() > Duration::from_secs(14) {
                eprintln!(
                    "Device test timeout at {} {}",
                    self.stage,
                    app.device_test_message()
                );
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        if matches!(self.stage, 50 | 51) && !app.smoke_browser_ready() {
            if self.since.elapsed() > Duration::from_secs(12) {
                app.browser_report();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        if matches!(self.stage, 52 | 53) && !app.pages.ready(self.stage == 53) {
            if self.since.elapsed() > Duration::from_secs(18) {
                eprintln!("Inline page readiness timeout: {}", app.pages.report());
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        if self.stage == 60 && (app.jobs.busy(Job::RelayInfo) || app.jobs.busy(Job::RelayClient)) {
            return;
        }
        if self.stage == 40 && !app.login_input_ready() {
            return;
        }
        if (39..=40).contains(&self.stage)
            && (app.jobs.busy(Job::ProviderSignIn) || app.jobs.busy(Job::ProviderInstall))
        {
            return;
        }
        if self.stage == 20 && (app.jobs.busy(Job::Fork) || app.jobs.busy(Job::Side)) {
            return;
        }
        if self.stage == 8 && app.detail["runtimeRequests"][0]["status"] != "pending" {
            return;
        }
        if self.stage == 9 && app.detail["runs"][0]["status"] != "completed" {
            return;
        }
        self.frames += 1;
        if self.frames > 5 && self.since.elapsed() > Duration::from_millis(260) && !self.issued {
            self.issued = true;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
        }
    }
}
