//! Only UI follow-ups belong to a visit. An issued install/import may finish
//! after navigation. Never cancel, repeat or redirect it from a late reply.
use super::*;

#[derive(PartialEq, Eq)]
struct Owner {
    generation: u64,
    environment: String,
    access: u64,
    project: String,
    thread: String,
    archived: bool,
    selected_project: String,
    instance: String,
    agent: String,
    source: Source,
}

#[derive(PartialEq, Eq)]
enum Source {
    Offer {
        version: String,
        distribution: String,
    },
    Account {
        enabled: bool,
        installed: bool,
        root: Option<String>,
    },
}

#[derive(PartialEq, Eq)]
pub(super) struct Scope {
    owner: Owner,
    revision: i64,
    ready: bool,
}

struct Ticket {
    serial: u64,
    issued: Option<Scope>,
    refreshed: bool,
}

#[derive(Default)]
enum Review {
    #[default]
    New,
    Prepared(Box<Owner>),
    Stale,
}

#[derive(Default)]
pub(super) struct Visit {
    last: Option<(Scope, u64)>,
    pressed: Option<egui::Id>,
    pub(super) ready: bool,
    pending: Option<Ticket>,
    review: Review,
}

fn single<'a>(rows: &'a [Value], key: &str, id: &str) -> Option<&'a Value> {
    let mut found = rows.iter().filter(|p| p[key] == id);
    let entry = found.next()?;
    found.next().is_none().then_some(entry)
}

impl Scope {
    // No profile data, authentication result, headers or session text in tickets.
    pub(super) fn capture(app: &App) -> Option<Self> {
        let view = &app.settings.registry;
        let config = &app.config;
        let environment = s(&config["environment"], "environmentId");
        let instance = view.instance.trim();
        let policy = Policy::from_config(config);
        if !view.open
            || !app.settings.visible
            || app.settings.tab != 2
            || app.settings.provider_setup.is_some()
            || environment.trim().is_empty()
            || instance.is_empty()
            || policy.driver_denied("acpRegistry")
        {
            return None;
        }

        // On a fresh profile the instance map may be absent, not null.
        let registration = match config["settings"].as_object()?.get("providerInstances") {
            None => None,
            Some(entries) => entries.as_object()?.get(instance),
        };
        let (agent, source) = if view.selected.is_object() {
            let id = s(&view.selected, "id");
            let offered = single(rows(&view.results, "agents"), "id", id)?;
            let version = s(offered, "version");
            let distribution = s(offered, "distribution");
            if id.trim().is_empty()
                || version.trim().is_empty()
                || !matches!(distribution, "binary" | "npx" | "uvx")
                || offered != &view.selected
                || registration.is_some()
                || !config["providers"].is_array()
                || !View::unused_id(config, instance)
                || view.name.trim().is_empty()
                || policy.locked(&format!("providerInstances.{instance}"))
            {
                return None;
            }
            (
                id,
                Source::Offer {
                    version: version.into(),
                    distribution: distribution.into(),
                },
            )
        } else {
            let row = single(rows(config, "providers"), "instanceId", instance)?;
            let registration = registration?;
            let cfg = &registration["config"];
            if row["driver"] != "acpRegistry"
                || registration["driver"] != "acpRegistry"
                || row["displayName"] != view.name
                || if cfg["source"] == "local" {
                    !view.agent_id.is_empty()
                } else {
                    view.agent_id.is_empty() || cfg["agentId"] != view.agent_id
                }
            {
                return None;
            }
            let root = single(rows(&app.shell, "projects"), "id", &view.project)
                .and_then(|row| row["workspaceRoot"].as_str())
                .filter(|root| !root.is_empty())
                .map(str::to_owned);
            (
                view.agent_id.as_str(),
                Source::Account {
                    enabled: row["enabled"].as_bool()?,
                    installed: row["installed"].as_bool()?,
                    root,
                },
            )
        };
        let clock = app.jobs.provider_clock();
        Some(Self {
            owner: Owner {
                generation: app.generation,
                environment: environment.into(),
                access: clock.1,
                project: app.project.clone(),
                thread: app.thread.clone(),
                archived: app.archived,
                selected_project: view.project.clone(),
                instance: instance.into(),
                agent: agent.into(),
                source,
            },
            revision: clock.0,
            ready: app.jobs.provider_catalog_ready(clock),
        })
    }
}

impl Visit {
    pub(super) fn invalidate_press(&mut self) {
        self.pressed = None;
        self.ready = false;
    }

    fn reset_press(&mut self) {
        self.last = None;
        self.invalidate_press();
    }

    pub(super) fn observe(&mut self, ui: &Ui, now: Option<Scope>) {
        let pass = ui.ctx().cumulative_pass_nr();
        self.ready = now.as_ref().is_some_and(|scope| {
            scope.ready
                && self
                    .last
                    .as_ref()
                    .is_some_and(|(old, n)| old == scope && n.checked_add(1) == Some(pass))
        });
        if !self.ready && now.as_ref().is_some_and(|scope| scope.ready) {
            ui.ctx().request_repaint();
        }
        if !self.ready
            || ui.input(|i| {
                i.pointer.primary_pressed()
                    || !(i.pointer.primary_down() || i.pointer.primary_released())
            })
        {
            self.pressed = None;
        }
        let owner = now.as_ref().map(|s| &s.owner);
        if let Some(p) = &mut self.pending {
            if p.issued.as_ref().map(|s| &s.owner) != owner {
                p.issued = None;
            } else if p.issued != now {
                p.refreshed = true;
            }
        }
        if let Review::Prepared(ref expected) = self.review
            && Some(expected.as_ref()) != owner
        {
            self.review = Review::Stale;
        }
        self.last = now.map(|s| (s, pass));
    }

    pub(super) fn clicked(&mut self, response: egui::Response) -> bool {
        if !self.ready {
            response.surrender_focus();
            return false;
        }
        super::super::confirmation::clicked(response, &mut self.pressed)
    }

    pub(super) fn preparing(&self) -> bool {
        matches!(self.review, Review::New)
    }

    pub(super) fn reviewing(&self) -> bool {
        matches!(self.review, Review::Prepared(_))
    }

    pub(super) fn notice(&self, ui: &mut Ui) {
        match self.review {
            Review::New => {}
            Review::Prepared(_) => caption(
                ui,
                tr(
                    "Agent prepared. Review the version and provider ID before adding it. This won’t reinstall the agent.",
                    "에이전트 준비가 완료되었습니다. 버전과 제공자 ID를 확인한 뒤 추가하세요. 다시 설치하지 않습니다.",
                ),
            ),
            Review::Stale => caption(
                ui,
                tr(
                    "The request may have completed. Check your providers and review the agent again before continuing.",
                    "이미 요청이 처리됐을 수 있습니다. 제공자 목록과 에이전트를 다시 확인하세요.",
                ),
            ),
        }
    }

    pub(super) fn can_send(&self, op: Operation, now: &Scope) -> bool {
        if !self.ready || !now.ready || self.last.as_ref().map(|(s, _)| s) != Some(now) {
            return false;
        }
        match (&now.owner.source, op) {
            (Source::Offer { .. }, Prepare) => self.preparing(),
            (Source::Offer { .. }, Register) => {
                matches!(&self.review,Review::Prepared(o) if o.as_ref()==&now.owner)
            }
            (
                Source::Account {
                    enabled: true,
                    installed: true,
                    root: Some(_),
                },
                Import,
            ) => !now.owner.selected_project.is_empty(),
            (Source::Account { .. }, Prepare)
            | (
                Source::Account {
                    enabled: true,
                    installed: true,
                    ..
                },
                Uninstall,
            ) => !now.owner.agent.is_empty(),
            _ => false,
        }
    }

    pub(super) fn issued(&mut self, serial: u64, scope: Scope) {
        self.pending = Some(Ticket {
            serial,
            issued: Some(scope),
            refreshed: false,
        });
    }
}

impl View {
    pub(super) fn clear_install_confirm(&mut self) {
        if matches!(self.confirm.as_str(), "update" | "uninstall") {
            self.confirm.clear();
        }
    }

    pub(super) fn leave(&mut self) {
        self.visit.reset_press();
        self.clear_install_confirm();
        if let Some(request) = &mut self.visit.pending {
            request.issued = None;
        }
        if self.visit.reviewing() {
            self.visit.review = Review::Stale;
        }
    }
}

impl App {
    pub(crate) fn invalidate_registry_configuration(&mut self) {
        let view = &mut self.settings.registry;
        view.visit.reset_press();
        view.clear_install_confirm();
        if let Some(request) = &mut view.visit.pending {
            request.refreshed = true;
        }
    }

    pub(in crate::settings) fn leave_registry_visit(&mut self) {
        self.settings.registry.leave();
    }

    pub(super) fn registry_follow_up(
        &mut self,
        op: Operation,
        serial: u64,
        result: &Result<Value, String>,
    ) -> bool {
        let now = Scope::capture(self);
        let v = &mut self.settings.registry;
        let Some(ticket) = v.visit.pending.take_if(|t| t.serial == serial) else {
            return false;
        };
        let same =
            matches!((&ticket.issued, &now),(Some(old), Some(new)) if old.owner == new.owner);
        let fresh = same
            && !ticket.refreshed
            && now == ticket.issued
            && now.as_ref().is_some_and(|s| s.ready);
        let add = op == Prepare && v.selected.is_object();
        if add && let Ok(data) = result {
            // New installations advance config_changes before Prepare returns.
            // It is not proof of who changed the config, even for exactly +1.
            let receipt = data["prepared"] == true
                && data["agentId"] == v.selected["id"]
                && data["version"] == v.selected["version"]
                && data["distribution"] == v.selected["distribution"];
            if let Some(scope) = now.filter(|_| same && receipt) {
                v.visit.review = Review::Prepared(Box::new(scope.owner));
                if fresh {
                    return true;
                }
                v.visit.reset_press();
            } else {
                v.visit.review = Review::Stale;
            }
        } else if fresh {
            return true;
        } else if op == Register {
            v.visit.review = Review::Stale;
        }
        // Forget only the continuation. Do not imply that an issued request
        // was cancelled or retry it on returning to this page.
        v.busy = None;
        false
    }
}
