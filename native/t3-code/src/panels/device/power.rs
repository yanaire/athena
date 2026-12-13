//! Transient UI intent only: never send a saved session or use a new
//! registration to interpret the warning shown for a previous device.
use super::*;
use egui::Id;

#[derive(Default)]
pub(super) struct Gesture {
    last: Option<(Id, u64)>,
    pub(super) first: u64,
    pressed: Option<Id>,
}

impl Gesture {
    pub(super) fn ready(&self) -> bool {
        self.last.is_some()
    }

    pub(super) fn clicked(&mut self, response: egui::Response) -> bool {
        let mixed = response.ctx.input(|i| {
            (i.pointer.primary_pressed()
                || i.pointer.primary_released()
                || i.pointer.primary_down())
                && (i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space))
        });
        if !self.ready() || mixed {
            self.pressed = None;
            response.surrender_focus();
            return false;
        }
        crate::settings::confirmation::clicked(response, &mut self.pressed)
    }
}

impl PanelState {
    pub(super) fn retire_power(&mut self) {
        self.confirm = None;
        self.gesture = Gesture::default();
    }

    pub(super) fn observe_power(&mut self, scope: Option<Id>, pass: u64) {
        if !self
            .gesture
            .last
            .is_some_and(|(old, last)| Some(old) == scope && pass.checked_sub(last) == Some(1))
        {
            self.retire_power();
            self.gesture.first = pass;
        }
        self.gesture.last = scope.map(|owner| (owner, pass));
    }

    pub(super) fn sync_tab(&mut self, sessions: &[Value]) {
        if sessions.iter().any(|v| key(v) == self.target) {
            return;
        }
        // Empty -> empty isn't a tab change. choose("") would also drop
        // the first remote-start confirmation on every single repaint.
        if sessions.is_empty() && self.target.is_empty() {
            self.controls = false;
            return;
        }
        let chooser = self.chooser;
        self.choose(sessions.last().map(key).unwrap_or_default());
        self.chooser = chooser;
    }
}

impl App {
    pub(super) fn power_scope(&self, ui: &Ui) -> Option<Id> {
        let page = &self.tools.device;
        let clock = self.jobs.provider_clock();
        if self.tools.panel != Panel::Device
            || self.composer_covered()
            || !ui.is_enabled()
            || self.thread != page.thread
            || self.config["settings"]["enableDeviceSupport"] != true
            || page.data["hostStatus"] == "disabled"
            || self.device_busy()
            || self.jobs.busy(Job::Device(State))
            || !self.jobs.provider_catalog_ready(clock)
            || !ui.input(|i| i.focused && !i.events.contains(&egui::Event::WindowFocused(false)))
        {
            return None;
        }
        let target = self.command_target()?;
        self.settings.ready_checkout(&target)?;
        let revision = page.data["revision"].as_u64()?;
        let changes = page.changes.as_ref()?;
        if !matches!(changes.has_changed(), Ok(false)) || *changes.borrow() != revision {
            return None;
        }
        Some(Id::new((
            target.env,
            target.generation,
            target.project,
            target.thread,
            clock,
            revision,
            &page.target,
            page.chooser,
        )))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Power {
    Start,
    PowerOff,
}

pub(super) struct Request {
    pub(super) action: Power,
    host: String,
    device: String,
}

fn only<'a>(mut rows: impl Iterator<Item = &'a Value>) -> Option<&'a Value> {
    let one = rows.next()?;
    rows.next().is_none().then_some(one)
}

impl Request {
    pub(super) fn new(action: Power, device: &Value) -> Self {
        Self {
            action,
            host: s(device, "hostId").into(),
            device: s(device, "id").into(),
        }
    }

    pub(super) fn current<'a>(&self, page: &'a PanelState) -> Option<(&'a Value, &'a Value)> {
        let data = &page.data;
        if self.host.trim().is_empty() || self.device.trim().is_empty() {
            return None;
        }
        let host = only(hosts(data).filter(|h| h["id"] == self.host))?;
        let device = only(
            rows(data, "devices")
                .iter()
                .filter(|d| d["hostId"] == self.host && d["id"] == self.device),
        )?;
        if !matches!(s(device, "platform"), "ios" | "android") {
            return None;
        }
        let sessions = data["sessions"].as_array()?;
        match self.action {
            Power::Start => {
                if !matches!(s(host, "kind"), "eas" | "simlock")
                    || device["booted"] != false
                    || data["hostStatuses"][&self.host]["status"] != "ready"
                    || (!page.chooser && !page.target.is_empty())
                {
                    return None;
                }
                Some((host, device))
            }
            Power::PowerOff => {
                let row = only(
                    sessions
                        .iter()
                        .filter(|r| r["threadId"] == page.thread && key(r) == page.target),
                )?;
                if page.chooser
                    || device["physical"] != false
                    || row["hostId"] != self.host
                    || row["deviceId"] != self.device
                    || row["platform"] != device["platform"]
                {
                    return None;
                }
                Some((host, row))
            }
        }
    }
}

#[cfg(test)]
mod tests;
