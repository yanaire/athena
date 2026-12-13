//! Resolve only the visible Usage page's own shortcuts. Never dispatch an
//! arbitrary global binding, poll an account, or discard an in-progress form.
use super::*;
use egui::{Event, Key, Modifiers};

#[derive(PartialEq)]
pub(super) struct Visit {
    owner: Owner,
    revision: i64,
    layer: egui::LayerId,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Action {
    Metric(Metric),
    Limits,
    Period(Period),
    Close,
}

fn action(command: &str) -> Option<Action> {
    Some(match command {
        "usage.cost" => Action::Metric(Metric::Cost),
        "usage.tokens" => Action::Metric(Metric::Tokens),
        "usage.limits" => Action::Limits,
        "usage.period.day" => Action::Period(Period::PastDay),
        "usage.period.week" => Action::Period(Period::Week),
        "usage.period.month" => Action::Period(Period::Month),
        "usage.period.quarter" => Action::Period(Period::Quarter),
        "usage.open" => Action::Close,
        _ => return None,
    })
}

// One physical gesture may include its matching printable character, in
// either order. Ambiguous groups and composition events belong to the editor.
fn gesture(events: &[Event]) -> Option<(Key, Modifiers)> {
    let mut press = None;
    let mut typed = None;
    for event in events {
        match event {
            Event::Key {
                pressed: true,
                repeat: false,
                key,
                modifiers,
                ..
            } if press.is_none() => press = Some((*key, *modifiers)),
            Event::Text(t) if typed.is_none() => typed = Some(t.as_str()),
            Event::Key { pressed: false, .. } | Event::PointerMoved(_) | Event::MouseMoved(_) => {}
            _ => return None,
        }
    }
    let (key, modifiers) = press?;
    if let Some(t) = typed
        && (modifiers.command
            || modifiers.ctrl
            || modifiers.alt
            || modifiers.mac_cmd
            || t.len() != 1
            || !t.eq_ignore_ascii_case(key.symbol_or_name()))
    {
        return None;
    }
    press
}

impl App {
    fn usage_keys(&mut self, ui: &Ui) -> Option<Action> {
        let ctx = ui.ctx();
        let pass = ctx.cumulative_pass_nr();
        let previous = self.settings.metrics.usage.visit.take();
        let limits = self.settings.accounts.usage_tab()?;
        let clock = self.jobs.provider_clock();
        if self.moving.is_some()
            || self.rewind.is_some()
            || !self.settings.visible
            || self.settings.tab != 6
            || !ui.is_enabled()
            || ctx.memory(|m| m.top_modal_layer()) != Some(ui.layer_id())
            || egui::Popup::is_any_open(ctx)
            || !ctx.input(|i| i.focused && !i.pointer.any_down())
            || !self.jobs.provider_catalog_ready(clock)
        {
            return None;
        }
        let visit = Visit {
            owner: self.usage_owner(),
            revision: clock.0,
            layer: ui.layer_id(),
        };
        let continuous = previous
            .is_some_and(|(last, scope)| scope == visit && last.checked_add(1) == Some(pass));
        self.settings.metrics.usage.visit = Some((pass, visit));
        if !continuous || ctx.wants_keyboard_input() {
            return None;
        }
        let (key, modifiers) = ctx.input(|i| gesture(&i.events))?;
        let pick = action(self.usage_binding(key, modifiers)?)?;
        if !self.jobs.provider_catalog_ready(clock) {
            return None;
        }
        ctx.input_mut(|i| {
            i.events
                .retain(|e| !matches!(e, Event::Key { pressed: true, .. } | Event::Text(_)))
        });
        if limits && matches!(pick, Action::Period(_)) {
            return None;
        }
        Some(pick)
    }

    pub(crate) fn usage_toggle(&mut self, ui: &Ui) -> bool {
        match self.usage_keys(ui) {
            Some(Action::Close) => return true,
            Some(Action::Metric(metric)) => {
                self.settings.accounts.leave();
                self.settings.metrics.usage.metric = metric;
            }
            Some(Action::Limits) => self.settings.accounts.show_limits(),
            Some(Action::Period(period)) if self.settings.metrics.usage.period != period => {
                self.settings.metrics.usage.period = period;
                self.load_usage();
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        }
    }

    #[test]
    fn accept_one_unambiguous_press_and_its_own_character_only() {
        let k = key(Key::C, Modifiers::NONE);
        let c = Event::Text("c".into());
        for events in [
            vec![k.clone()],
            vec![k.clone(), c.clone()],
            vec![c.clone(), k.clone()],
        ] {
            assert_eq!(gesture(&events), Some((Key::C, Modifiers::NONE)));
        }
        let mut repeat = k.clone();
        if let Event::Key { repeat, .. } = &mut repeat {
            *repeat = true;
        }
        for event in [
            Event::Text("한".into()),
            Event::Ime(egui::ImeEvent::Disabled),
            Event::Paste("c".into()),
            Event::Copy,
            Event::WindowFocused(false),
            k.clone(),
            repeat.clone(),
        ] {
            assert_eq!(gesture(&[event, k.clone()]), None);
        }
        assert_eq!(gesture(&[repeat]), None);
        assert_eq!(gesture(&[c, key(Key::C, Modifiers::CTRL)]), None);
        assert_eq!(gesture(&[Event::Text("l".into())]), None);
    }

    #[test]
    fn only_usage_bindings_are_handled_here() {
        for command in [
            "composer.mode",
            "terminal.new",
            "settings.open",
            "usage.note",
        ] {
            assert!(action(command).is_none());
        }
        for (name, target) in [
            ("day", Period::PastDay),
            ("week", Period::Week),
            ("month", Period::Month),
            ("quarter", Period::Quarter),
        ] {
            assert!(action(&format!("usage.period.{name}")) == Some(Action::Period(target)));
        }
        assert!(action("usage.cost") == Some(Action::Metric(Metric::Cost)));
        assert!(action("usage.tokens") == Some(Action::Metric(Metric::Tokens)));
        assert!(action("usage.limits") == Some(Action::Limits));
        assert!(action("usage.open") == Some(Action::Close));
    }
}
