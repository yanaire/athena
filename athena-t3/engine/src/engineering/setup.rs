//! Only the first-party SDK catalog can be installed. The renderer never
//! supplies a package, executable, network endpoint, command or approval.
use super::*;
use athena_core::engineering::{PluginInfo, RuntimeKind};
use athena_tooling::plugins::{self, InstallSource};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Install,
    Enable,
    Disable,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input {
    plugin_id: String,
    operation: Operation,
}
pub(crate) struct Change {
    info: PluginInfo,
    operation: Operation,
    source: Option<(PathBuf, String)>,
    revision: u64,
    pub(crate) message: String,
}

fn invalid() -> EngineError {
    EngineError::new("engineering_setup_unavailable","Choose an available setup action from the catalog. The host must have the required local program or CPython 3.12.")
}

fn host_python() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ATHENA_T3_PYTHON") {
        let path = PathBuf::from(path);
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    let local = std::env::home_dir().map(|p| p.join(".local/bin/python3.12"));
    local
        .into_iter()
        .chain(
            [
                "/opt/homebrew/bin/python3.12",
                "/usr/local/bin/python3.12",
                "/usr/bin/python3.12",
            ]
            .map(PathBuf::from),
        )
        .find(|p| p.is_file())
}

fn candidate(info: &PluginInfo) -> Option<PathBuf> {
    if info.state != PluginState::NotInstalled {
        return None;
    }
    let path = match info.manifest.runtime {
        RuntimeKind::ManagedPython => host_python()?,
        RuntimeKind::LocalProcess => plugins::pinned(&info.manifest.plugin)
            .ok()?
            .system_candidate()?,
        _ => return None,
    };
    let path = fs::canonicalize(path).ok()?;
    path.is_file().then_some(path)
}
fn hash(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(|_| invalid())?;
    let mut hash = Sha256::new();
    let mut buf = [0; 32768];
    loop {
        let n = file.read(&mut buf).map_err(|_| invalid())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn describe(info: &PluginInfo) -> Value {
    let operation = match info.state {
        PluginState::NotInstalled if candidate(info).is_some() => Some("install"),
        PluginState::Installed | PluginState::Disabled => Some("enable"),
        state if enabled(state) => Some("disable"),
        _ => None,
    };
    json!({"pluginId":info.manifest.plugin.id,"version":info.manifest.plugin.version,
      "state":info.state,"operation":operation,"runtime":info.manifest.runtime,
      "availableAfterSetup":info.manifest.tools.iter().filter(|t|matches!(t.input_media_type.as_deref(),None|Some("text/csv"|"model/step"))).map(|t|json!({"toolId":t.id,"sourceType":t.input_media_type})).collect::<Vec<_>>()})
}

pub(crate) fn prepare(store: &DesktopStore, project: &str, input: &Value) -> Result<Change> {
    let Input {
        plugin_id,
        operation,
    } = serde_json::from_value(input.clone()).map_err(|_| invalid())?;
    let info = sdk::inspect(store, project, &plugin_id)?;
    let revision = info.policy.as_ref().map_or(0, |p| p.revision);
    let mut source = None;
    let operation_text = match operation {
        Operation::Install => {
            let path = candidate(&info).ok_or_else(invalid)?;
            let sha = hash(&path)?;
            let text=match info.manifest.runtime{
                RuntimeKind::ManagedPython=>format!("이 대화 전용 환경을 만들고, 아테나가 버전과 해시를 고정한 Python 패키지 {}개를 다운로드하여 설치할까요? 아직 분석을 실행하지 않습니다.",info.manifest.dependencies.len()),
                RuntimeKind::LocalProcess=>"이 컴퓨터에 설치된 프로그램의 버전을 확인하고 이 대화에 등록할까요?".into(),
                _=>return Err(invalid())
            };
            let text = format!("{text}\n{} · SHA-256 {sha}", path.display());
            source = Some((path, sha));
            text
        }
        Operation::Enable
            if matches!(info.state, PluginState::Installed | PluginState::Disabled) =>
        {
            "이 대화에서 플러그인을 활성화할까요? 실행할 때마다 별도 승인이 필요합니다.".into()
        }
        Operation::Disable if enabled(info.state) => {
            "이 대화에서 플러그인을 비활성화할까요? 저장된 결과와 설치 파일은 유지됩니다.".into()
        }
        _ => return Err(invalid()),
    };
    let name = &info.manifest.name;
    let pin = &info.manifest.plugin;
    let env = info
        .environment
        .as_ref()
        .map(|e| {
            format!(
                "\n{} · SHA-256 {}",
                e.executable_version, e.executable_sha256
            )
        })
        .unwrap_or_default();
    let message = format!(
        "{name} · v{} · {plugin_id}\n{operation_text}{env}\n플러그인 {} · 설정 버전 {revision}",
        pin.version, pin.sha256
    );
    Ok(Change {
        operation,
        revision,
        source,
        info,
        message,
    })
}

impl Change {
    pub(crate) async fn apply(
        self,
        store: &DesktopStore,
        project: &str,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        let pin = &self.info.manifest.plugin;
        let info = if let Some((path, sha)) = self.source {
            if hash(&path)? != sha {
                return Err(invalid());
            }
            let source = match self.info.manifest.runtime {
                RuntimeKind::ManagedPython => InstallSource::Python(&path),
                RuntimeKind::LocalProcess => InstallSource::Executable(&path),
                _ => return Err(invalid()),
            };
            sdk::install(store, project, &pin.id, source, cancel).await?
        } else {
            sdk::configure(
                store,
                project,
                pin,
                self.revision,
                self.operation == Operation::Enable,
            )?;
            sdk::inspect(store, project, &pin.id)?
        };
        Ok(
            json!({"plugin":describe(&info),"next":"Check catalog again. Installation, activation and each execution are separate user decisions."}),
        )
    }
}
