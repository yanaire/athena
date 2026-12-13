//! One fictional thread and one existing Rust Host. No pending action, live
//! connection, user input field, editor, or file access in this fixture.
use egui::{Context, FullOutput, RawInput, Visuals};
use std::{collections::HashMap, time::Duration};
use t3_mobile_state::{
    Connection, Detail, Environment, Frame, MobileState, Readiness, Scene, Selection, Shell,
    Source, ThreadKey, ThreadView, home,
    timeline::{Body, Creator, Entry, Message, Reader, Scoped, Sender, Snapshot},
};
use t3_mobile_view::{
    Commands, Empty, Home, Labels,
    host::{Action, Host, Output, Page},
};

pub(super) const TITLE: &str = "Editor walkthrough";
const ENV: &str = "sim-local";
const LABEL: &str = "Simulator example";

pub(super) struct Screen {
    host: Host,
    env: Environment,
    thread: home::HomeThread,
}

impl Screen {
    pub(super) fn new() -> Option<Self> {
        let env = Environment {
            id: ENV.to_owned(),
            source: Source::Direct,
            enabled: true,
            cache_read: true,
        };
        let key = ThreadKey::new(ENV, "example")?;
        let mut app = MobileState::default();
        if !app.try_hide_splash(Duration::ZERO, true, Some(std::slice::from_ref(&env))) {
            return None;
        }
        let host = Host::at_home(app)?;
        host.context().set_visuals(Visuals::light());
        let thread = home::HomeThread {
            key,
            title: TITLE.to_owned(),
            project: "Sample".to_owned(),
            lineage: home::Lineage::Listed,
            archived: false,
            continues_as: None,
            activity: Default::default(),
            placement: Default::default(),
        };
        Some(Self { host, env, thread })
    }
    pub(super) fn context(&self) -> &Context {
        self.host.context()
    }
    pub(super) fn scene(&self) -> Option<u32> {
        match self.host.scene() {
            Scene::Home => Some(1),
            Scene::Thread(key, ThreadView::Chat) if key == &self.thread.key => Some(2),
            _ => None,
        }
    }
    fn list(&mut self, input: RawInput) -> Option<Output> {
        let filter = home::Filter::default();
        let observations = [home::Snapshot {
            environment: &self.env,
            connection: Connection::Connected,
            shell: Shell::Live,
            supports_settlement: true,
            supports_snooze: true,
            threads: std::slice::from_ref(&self.thread),
        }];
        let layout = home::project(&observations, filter, 0, str::cmp).ok()?;
        let labels = HashMap::from([(
            self.thread.key.clone(),
            Labels {
                environment: LABEL,
                time: "",
                provider: "",
            },
        )]);
        let home = Home {
            scope: 0,
            layout: &layout,
            filter,
            labels: &labels,
            commands: Commands::default(),
            empty: Empty::NoThreads,
            text_scale: 1.,
        };
        Some(
            self.host
                .run(&self.host.ticket(), input, Page::Home(&home), 1.),
        )
    }
    fn reader(&mut self, input: RawInput) -> Output {
        let key = &self.thread.key;
        let entries=[
            ("a", Sender::User{creator:Creator::Human,steer:false},"Where does my draft go when I switch threads?"),
            ("b",Sender::Assistant{streaming:false,cancelled:false},"A draft belongs to its thread and environment. Return to the list with the back arrow."),
            ("c",Sender::Assistant{streaming:false,cancelled:false},"This is a local example. No account, server or model is connected."),
        ].map(|(id,sender,text)|Scoped{key,value:Entry::Message(Message{id,sender,content:Body::Text(text),attachments:false})});
        let snapshot = Snapshot {
            key,
            entries: &entries,
            runs: &[],
            notices: None,
            suggestions: &[],
        };
        self.host.run(
            &self.host.ticket(),
            input,
            Page::Thread {
                title: TITLE,
                subtitle: LABEL,
                snapshot: &snapshot,
                local: None,
            },
            1.,
        )
    }
    pub(super) fn run(&mut self, input: RawInput) -> Option<(FullOutput, bool)> {
        let out = match self.scene()? {
            1 => self.list(input)?,
            2 => self.reader(input),
            _ => return None,
        };
        if !out.frame.platform_output.commands.is_empty() {
            return None;
        }
        let changed = match out.action.ok()? {
            Some(Action::Opened(key)) if key == self.thread.key => {
                let observation = Frame {
                    key: &key,
                    environment: Some(&self.env),
                    read: Readiness {
                        loading_connections: false,
                        registered: true,
                        cache_read: true,
                        connection: Connection::Connected,
                        shell: Shell::Live,
                        shell_error: false,
                        detail: Detail::Live,
                        detail_error: None,
                    },
                    selected: Some(Selection {
                        key: &key,
                        archived_or_deleted: false,
                    }),
                    listed: true,
                    removed_by_shell: false,
                    focused: true,
                    has_inspector: false,
                };
                let accepted = self.host.observe(
                    &self.host.ticket(),
                    Duration::ZERO,
                    &observation,
                    Reader::Observer,
                );
                if !accepted || self.scene() != Some(2) {
                    return None;
                }
                true
            }
            Some(Action::Returned) if self.scene() == Some(1) => true,
            None => false,
            _ => return None,
        };
        Some((out.frame, changed))
    }
}
