use crate::{Host, WIRE, now};
use anyhow::Result;
use serde_json::{Value, json};
use std::{env, path::PathBuf, sync::LazyLock};

mod editors;
mod keybindings;

static KEYBINDINGS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../contracts/keybindings.json"))
        .expect("generated shortcuts")
});

pub fn executable(name: &str) -> Option<PathBuf> {
    let filename = format!("{name}{}", env::consts::EXE_SUFFIX);
    let paths = env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .collect();
    if let Some(home) = env::home_dir() {
        dirs.push(home.join(".local/bin"));
    }
    #[cfg(unix)]
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    dirs.into_iter()
        .map(|dir| dir.join(&filename))
        .find(|path| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                path.metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            path.is_file()
        })
}

pub(crate) mod providers;
pub use providers::selection;

impl Host {
    pub fn environment(&self) -> Value {
        let os = match env::consts::OS {
            "macos" => "darwin",
            "linux" => "linux",
            "windows" => "windows",
            _ => "unknown",
        };
        let arch = match env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            _ => "other",
        };
        let mut description = json!({"environmentId":self.database.environment,"label":"T3 Code","platform":{"os":os,"arch":arch},
            "serverVersion":WIRE["version"],"orchestrationProtocolVersion":WIRE["protocol"],"alwaysOn":self.always_on,
            "capabilities":{"repositoryIdentity":true,"connectionProbe":true,"vcsBranchStatus":true,
                "ignoredFileListing":true,"ignoredFileSearch":true,"threadSettlement":true,
                "threadPinning":true,"threadVisitedTracking":true,"threadStop":true,
                "peerLinks":true,"threadImport":true,"mcpModeLimitHeader":true,"linkFence":true,"linkThreadStream":true,"linkClientPairing":true,"linkPairingForLink":true,
                "mcpApprovalCodes":true,"peerLinkPairingCodes":true,"mcpHostedApproval":true,
                "secretRequestReferences":true,"previewTunnelSetting":true,"serverBrowser":crate::preview::executable().is_some(),"pullRequests":true,"issues":true,"wsAckWindow":1}});
        if crate::diagnostics::distribution::available() {
            description["capabilities"]["serverSelfUpdate"] = json!(if self.origin.is_empty() {
                "desktop-managed"
            } else {
                "respawn"
            });
            description["capabilities"]["serverSelfUpdateProgress"] = json!(true);
        }
        description
    }

    pub fn config(&self) -> Result<Value> {
        let (keybindings, issues) = self.bindings();
        let settings = self.database.settings()?;
        let mut config = json!({"environment":self.environment(),"auth":self.auth.descriptor(),
            "cwd":self.roots.project,"keybindingsConfigPath":self.state.join("keybindings.json"),
            "keybindings":keybindings,"issues":issues,"providers":self.providers()?,
            "availableEditors":editors::available(),"remoteOpenTargets":[],"directEndpoints":[],
            "observability":crate::diagnostics::telemetry::config(self,&settings),
            "settings":settings,"usageLimitSources":self.database.list("usage-sources")?,"scratchWorkspaceRoot":self.state.join("scratch"),
            "newProjectsRoot":self.state.join("projects"),"serverTime":now()});
        if let Some(policy) = crate::policy::active() {
            config["managedPolicy"] = policy.summary.clone();
        }
        Ok(config)
    }

    pub fn lifecycle(&self) -> Vec<Value> {
        let mut initial = self.database.initial.clone();
        initial["environment"] = self.environment();
        vec![
            json!({"version":1,"sequence":1,"type":"welcome","payload":initial}),
            json!({"version":1,"sequence":2,"type":"ready","payload":{"at":now(),"environment":self.environment()}}),
        ]
    }
}
