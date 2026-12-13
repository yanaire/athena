//! Explicit, desktop-only check. Discovery and model selection still use the
//! regular config; only the scoped refresh reply can set this ephemeral line.
use super::{Policy, Ui, Value, json, rows, s};
use crate::locale::tr;

pub(crate) type Clock = (i64, u64);

#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    pub config: &'a Value,
    pub generation: u64,
    pub clock: Clock,
    pub ready: bool,
}

fn permitted(config: &Value) -> bool {
    let Some(policy) = config.get("managedPolicy") else {
        return true;
    };
    let limits = &policy["limits"];
    let allows = |list: Option<&Value>, key: &str| {
        list.is_none_or(|v| {
            v.as_array()
                .is_some_and(|a| a.iter().all(Value::is_string) && a.iter().any(|s| s == key))
        })
    };
    !s(policy, "organization").trim().is_empty()
        && policy["lockedSettings"]
            .as_array()
            .is_some_and(|v| v.iter().all(Value::is_string))
        && policy.get("limits").is_none_or(Value::is_object)
        && limits.get("providers").is_none_or(Value::is_object)
        && allows(limits.get("clients"), "desktop")
        && allows(limits["providers"].get("allowedDrivers"), "codex")
        && !Policy::from_config(config).driver_denied("codex")
}

fn eligible(config: &Value, id: &str) -> bool {
    let settings = &config["settings"];
    let entry = &settings["providerInstances"][id];
    let base = &settings["providers"]["codex"];
    let mode = entry["config"]
        .get("setupMode")
        .or_else(|| base.get("setupMode"));
    let mut matching = rows(config, "providers")
        .iter()
        .filter(|v| v["instanceId"] == id);
    let Some(row) = matching.next() else {
        return false;
    };
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        && !s(&config["environment"], "environmentId").trim().is_empty()
        && matching.next().is_none()
        && row["driver"] == "codex"
        && row["installed"] == true
        && row["enabled"] == true
        && settings.is_object()
        && settings
            .get("providerInstances")
            .is_none_or(Value::is_object)
        && settings.get("providers").is_none_or(Value::is_object)
        && settings["providers"]
            .get("codex")
            .is_none_or(Value::is_object)
        && settings["providerInstances"]
            .get(id)
            .is_none_or(Value::is_object)
        && entry.get("driver").map_or(id == "codex", |v| v == "codex")
        && entry.get("config").is_none_or(Value::is_object)
        && [entry, base]
            .iter()
            .all(|v| v.get("enabled").is_none_or(|e| e == true))
        && mode.is_none_or(|m| m == "existing")
        && permitted(config)
}

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
enum Outcome {
    Ready,
    Launch,
    Initialize,
    Timeout,
    Unknown,
}

impl Outcome {
    fn from_reply(data: &Value, id: &str) -> Option<Self> {
        let [row] = rows(data, "providers") else {
            return None;
        };
        if row["instanceId"] != id || row["driver"] != "codex" || row["enabled"] != true {
            return None;
        }
        // R44 does not expose a positive handshake token. "ready" only
        // means the explicit request returned no classified failure.
        if row["installed"] == true && row["status"] == "ready" && row["message"].is_null() {
            return Some(Self::Ready);
        }
        if row["status"] != "error" || row["auth"]["status"] != "unknown" {
            return None;
        }
        match (row["installed"].as_bool()?, s(row, "message")) {
            (false, "Could not start Codex CLI. Check the executable and its permissions.") => {
                Some(Self::Launch)
            }
            (true, "Codex app-server did not complete initialization.") => Some(Self::Initialize),
            (true, "Timed out while checking Codex app-server provider status.") => {
                Some(Self::Timeout)
            }
            (true, "Could not complete the Codex provider status check.") => Some(Self::Unknown),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ready => tr(
                "The launch check reported no errors.",
                "실행 검사에서 오류가 보고되지 않았습니다.",
            ),
            Self::Launch => tr(
                "Could not start Codex. Check the executable and permissions.",
                "Codex를 시작하지 못했습니다. 실행 파일과 권한을 확인하세요.",
            ),
            Self::Initialize => tr(
                "Codex started but did not finish initializing.",
                "Codex가 시작됐지만 초기화를 마치지 못했습니다.",
            ),
            Self::Timeout => tr(
                "Timed out waiting for Codex to respond.",
                "Codex 응답을 기다리다 시간이 초과됐습니다.",
            ),
            Self::Unknown => tr(
                "Could not verify launch status.",
                "실행 상태를 확인하지 못했습니다.",
            ),
        }
    }
}

// No settings, paths, raw provider output or account details are retained.
struct Ticket {
    id: String,
    environment: String,
    generation: u64,
    clock: Clock,
    outcome: Option<Outcome>,
}
#[derive(Default)]
pub(crate) struct Check(Option<Ticket>);

impl Check {
    pub(crate) fn clear(&mut self) {
        self.0 = None;
    }

    // The regular config reader may finish before or after our reply.
    // Ignore volatile discovery timestamps, not actual profile replacements.
    pub(crate) fn config_changed(&mut self, old: &Value, next: &Value) {
        if let Some(t) = &self.0
            && (old["managedPolicy"] != next["managedPolicy"]
                || old["environment"]["environmentId"] != next["environment"]["environmentId"]
                || old["settings"]["providers"]["codex"] != next["settings"]["providers"]["codex"]
                || old["settings"]["providerInstances"][&t.id]
                    != next["settings"]["providerInstances"][&t.id]
                || !eligible(next, &t.id))
        {
            self.clear();
        }
    }

    pub(super) fn retain(&mut self, config: &Value, generation: u64, clock: Clock) {
        // Exactly one config notification is generated by our own refresh.
        // Even a switch back to an identical profile invalidates the ticket.
        if let Some(t) = &self.0
            && (generation != t.generation
                || config["environment"]["environmentId"] != t.environment
                || clock.1 != t.clock.1
                || !eligible(config, &t.id)
                || (clock.0 != t.clock.0.wrapping_add(1)
                    && (t.outcome.is_some() || clock.0 != t.clock.0)))
        {
            self.clear();
        }
    }

    pub(crate) fn finish(
        &mut self,
        config: &Value,
        generation: u64,
        clock: Clock,
        reply: Result<Value, String>,
    ) {
        self.retain(config, generation, clock);
        let Some(t) = &mut self.0 else { return };
        if t.outcome.is_some() {
            return;
        }
        if t.clock.0.wrapping_add(1) != clock.0 {
            self.clear();
            return;
        }
        t.outcome = Some(
            reply
                .as_ref()
                .ok()
                .and_then(|v| Outcome::from_reply(v, &t.id))
                .unwrap_or(Outcome::Unknown),
        );
    }

    pub(super) fn card(
        &mut self,
        ui: &mut Ui,
        view: View<'_>,
        id: &str,
        send: impl FnOnce(Value),
    ) -> Option<egui::Response> {
        if !eligible(view.config, id) {
            return None;
        }
        let env = s(&view.config["environment"], "environmentId");
        let pending = self.0.as_ref().is_some_and(|t| t.outcome.is_none());
        let enabled = view.ready && !pending;
        let key = ("codex-check", env, id, view.generation, view.clock);
        let hint = tr(
            "Run only this Codex instance to refresh its account status, usage limits, and model list. This does not sign in or send a message.",
            "이 Codex만 실행해 계정 상태, 사용 한도와 모델 목록을 새로 읽습니다. 로그인하거나 메시지를 보내지 않습니다.",
        );
        let response = ui
            .push_id(key, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let button = ui
                        .add_enabled(
                            enabled,
                            egui::Button::new(tr("Check launch status", "실행 상태 확인")),
                        )
                        .on_hover_text(hint);
                    if let Some(t) = &self.0
                        && t.id == id
                    {
                        match t.outcome {
                            Some(result) if view.ready => {
                                ui.label(result.label());
                            }
                            None => {
                                ui.spinner();
                                ui.label(tr("Checking launch status…", "실행 확인 중…"));
                            }
                            _ => {}
                        }
                    }
                    button
                })
                .inner
            })
            .inner;
        if enabled && response.clicked() {
            self.0 = Some(Ticket {
                id: id.into(),
                environment: env.into(),
                generation: view.generation,
                clock: view.clock,
                outcome: None,
            });
            send(json!({"instanceId":id,"fresh":true,"refreshModels":true}));
        }
        Some(response)
    }
}

#[cfg(test)]
mod tests;
