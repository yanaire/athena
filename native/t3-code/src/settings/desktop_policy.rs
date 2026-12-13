//! Desktop-only rendering of managed-policy notices. The shared policy
//! determines every decision. Web strings and server enforcement are unchanged.
use super::managed_ui;
use crate::locale::is_ko;
use serde_json::Value;

#[derive(Clone, Copy)]
pub(crate) struct Policy<'a> {
    shared: managed_ui::Policy<'a>,
    ceiling_mode: Option<&'a str>,
}

impl<'a> Policy<'a> {
    pub(crate) fn from_config(config: &'a Value) -> Self {
        Self {
            shared: managed_ui::Policy::from_config(config),
            ceiling_mode: config["managedPolicy"]["limits"]["maxRuntimeMode"].as_str(),
        }
    }

    fn subject(self) -> &'a str {
        self.shared
            .organization()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Your organization")
    }

    pub(crate) fn reason(self) -> String {
        if is_ko() {
            self.shared.reason()
        } else {
            format!("{} has locked this setting.", self.subject())
        }
    }

    pub(crate) fn setting(self, path: &str) -> Option<String> {
        let original = self.shared.setting(path)?;
        if is_ko() {
            return Some(original);
        }
        if self.shared.locked(path) {
            return Some(self.reason());
        }
        // Describe the capability restriction without changing which paths it
        // applies to. No keys, provider IDs or user-supplied values are shown.
        let object = match path {
            "enablePreviewTunnel" => "local server previews",
            "requireConnectDeviceApproval" => "T3 Connect",
            "observability" => "diagnostic data sharing",
            _ if path.starts_with("observability.") => "diagnostic data sharing",
            _ => "this setting",
        };
        Some(self.restriction(object))
    }

    fn restriction(self, label: &str) -> String {
        format!("{} restricts {label}.", self.subject())
    }

    pub(crate) fn denial(self, feature: &str) -> Option<String> {
        let original = self.shared.denial(feature)?;
        if is_ko() {
            return Some(original);
        }
        Some(self.restriction(match feature {
            "connect" => "T3 Connect",
            "remote" => "access from other devices",
            "local-browser" => "local browser access",
            "textGenerators" => "external text generation APIs",
            "previewTunnel" => "local server previews",
            "telemetry" => "diagnostic data sharing",
            "worktreeLayoutCommands" => "worktree setup scripts",
            "webhookTasks" => "webhook tasks",
            "browserCookieImport" => "cookie imports",
            "updates" => "app updates",
            "nightly" => "nightly updates",
            _ => "this feature",
        }))
    }

    pub(crate) fn ceiling(self) -> Option<String> {
        let original = self.shared.ceiling()?;
        if is_ko() {
            return Some(original);
        }
        Some(
            match self.ceiling_mode.and_then(crate::chat::known_mode_label) {
                Some(name) => format!("{} limits permissions to {name} or lower.", self.subject()),
                None => self.restriction("permissions"),
            },
        )
    }
}

// Only display methods are specialized above. All boolean checks, including
// unknown modes, driver restrictions and nested lock paths, remain shared.
impl<'a> std::ops::Deref for Policy<'a> {
    type Target = managed_ui::Policy<'a>;
    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

#[cfg(test)]
mod tests;
