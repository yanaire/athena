//! First-party engineering catalog and bounded execution adapters.
mod catalog;
pub mod discovery;
mod kicad;
mod local;
mod managed;
pub mod matrix;
mod ngspice;
pub mod policy;
pub mod process;
pub mod sdk;
pub use process::ExecutionReceipt;

use crate::{digest, http_mcp::schema, io_error};
use athena_core::{
    engineering::{Environment, Manifest, OutputFile, PluginPin, ProcessLog, Tool, Verification},
    EngineError,
};
use serde_json::Value;
use std::{fs::File, io::Read, path::Path, time::Duration};
use tokio_util::sync::CancellationToken;

const MAX_PARAMETERS: usize = 32 << 10;

pub struct Plugin {
    manifest: Manifest,
    adapter: Adapter,
}

#[derive(Clone, Copy)]
enum Adapter {
    Python(managed::Package),
    Local(local::Program),
}

pub struct Artifact {
    pub file: OutputFile,
    pub bytes: Vec<u8>,
}

/// An adapter's normalized output, before the host authorizes publication.
pub struct Outcome {
    pub data: Value,
    pub verification: Vec<Verification>,
    pub files: Vec<Artifact>,
    pub log: ProcessLog,
    pub receipt: ExecutionReceipt,
}

/// Adapter error and, when capture finished, the process evidence available
/// before interruption or result validation failed.
#[derive(Debug)]
pub struct ExecutionFailure {
    pub error: EngineError,
    pub receipt: Option<Box<ExecutionReceipt>>,
}

pub struct Execution<'a> {
    pub tool: &'a Tool,
    pub parameters: &'a Value,
    pub input: Option<&'a [u8]>,
    pub timeout: Duration,
    pub cancel: &'a CancellationToken,
}

/// An installed adapter carries a runtime lease and an observed environment.
pub trait ExecutionAdapter {
    fn environment(&self) -> Environment;
    fn execute(
        &self,
        execution: Execution<'_>,
    ) -> impl std::future::Future<Output = Result<Outcome, EngineError>> + Send;
}

pub struct InstalledAdapter {
    plugin: &'static Plugin,
    kind: InstalledKind,
}

enum InstalledKind {
    Python(managed::Package, managed::Installed),
    Local(local::Installed),
}

#[derive(Clone, Copy)]
pub enum InstallSource<'a> {
    Python(&'a Path),
    Executable(&'a Path),
    Discover,
}

pub fn list() -> impl Iterator<Item = &'static Plugin> {
    catalog::PLUGINS.iter()
}

pub fn by_id(id: &str) -> Result<&'static Plugin, EngineError> {
    list().find(|p| p.manifest.plugin.id == id).ok_or_else(|| {
        EngineError::new(
            "engineering_plugin_not_found",
            "The engineering plugin is unavailable.",
        )
    })
}

pub fn pinned(pin: &PluginPin) -> Result<&'static Plugin, EngineError> {
    let plugin = by_id(&pin.id)?;
    if &plugin.manifest.plugin != pin {
        return Err(EngineError::new(
            "engineering_plugin_changed",
            "The requested plugin pin differs from the installed Athena build.",
        ));
    }
    Ok(plugin)
}

impl Plugin {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn tool(&'static self, id: &str) -> Result<&'static Tool, EngineError> {
        self.manifest
            .tools
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| {
                EngineError::new(
                    "engineering_tool_not_found",
                    "The tool is unavailable in this plugin version.",
                )
            })
    }

    /// Let an interactive host bind its registration prompt to the exact local
    /// candidate. Managed runtimes must be selected separately by the host.
    pub fn system_candidate(&self) -> Option<std::path::PathBuf> {
        match self.adapter {
            Adapter::Local(program) => program.system_executable(),
            Adapter::Python(_) => None,
        }
    }

    pub fn supported(&self) -> bool {
        if !self
            .manifest
            .platforms
            .iter()
            .any(|os| os == std::env::consts::OS)
            || !self
                .manifest
                .architectures
                .iter()
                .any(|arch| arch == std::env::consts::ARCH)
        {
            return false;
        }
        match self.adapter {
            Adapter::Python(_) => managed::supported(),
            Adapter::Local(_) => local::supported(),
        }
    }

    pub fn installed(&'static self, root: &Path) -> Result<Option<InstalledAdapter>, EngineError> {
        if !self.supported() {
            return Ok(None);
        }
        let pin = &self.manifest.plugin.sha256;
        let kind = match self.adapter {
            Adapter::Python(package) => managed::locate(root, pin, package)?
                .map(|adapter| InstalledKind::Python(package, adapter)),
            Adapter::Local(program) => local::locate(root, pin, program)?.map(InstalledKind::Local),
        };
        Ok(kind.map(|kind| InstalledAdapter { plugin: self, kind }))
    }

    pub async fn install(
        &self,
        root: &Path,
        source: InstallSource<'_>,
        cancel: &CancellationToken,
    ) -> Result<Environment, EngineError> {
        if !self.supported() {
            return Err(EngineError::new(
                "engineering_platform",
                "This plugin's process policy or pinned package is unavailable on this platform.",
            ));
        }
        let pin = &self.manifest.plugin.sha256;
        match (self.adapter, source) {
            (Adapter::Python(package), InstallSource::Python(python)) => {
                managed::install(root, pin, package, python, cancel).await
            }
            (Adapter::Local(kind), InstallSource::Executable(program)) => {
                local::install(root, pin, kind, Some(program), cancel).await
            }
            (Adapter::Local(kind), InstallSource::Discover) => {
                local::install(root, pin, kind, None, cancel).await
            }
            _ => Err(EngineError::new(
                "engineering_install_source",
                "Select the installation source required by this plugin.",
            )),
        }
    }

    pub fn remove(&self, root: &Path) -> Result<bool, EngineError> {
        let pin = &self.manifest.plugin.sha256;
        match self.adapter {
            Adapter::Python(_) => managed::remove(root, pin),
            Adapter::Local(_) => local::remove(root, pin),
        }
    }
}

impl ExecutionAdapter for InstalledAdapter {
    fn environment(&self) -> Environment {
        match &self.kind {
            InstalledKind::Python(_, adapter) => adapter.environment(),
            InstalledKind::Local(adapter) => adapter.environment(),
        }
    }

    async fn execute(&self, execution: Execution<'_>) -> Result<Outcome, EngineError> {
        self.execute_recorded(execution)
            .await
            .map_err(|failure| failure.error)
    }
}

impl InstalledAdapter {
    pub async fn execute_recorded(
        &self,
        execution: Execution<'_>,
    ) -> Result<Outcome, ExecutionFailure> {
        let mut receipt = None;
        self.execute_inner(execution, &mut receipt)
            .await
            .map_err(|error| ExecutionFailure {
                error,
                receipt: receipt.map(Box::new),
            })
    }

    async fn execute_inner(
        &self,
        execution: Execution<'_>,
        receipt: &mut Option<ExecutionReceipt>,
    ) -> Result<Outcome, EngineError> {
        let tool = self.plugin.tool(&execution.tool.id)?;
        validate_parameters(tool, execution.parameters)?;
        if execution.timeout.is_zero()
            || execution.timeout > Duration::from_millis(tool.resources.timeout_ms)
            || tool.input_media_type.is_some() != execution.input.is_some()
        {
            return Err(EngineError::new(
                "engineering_invalid_request",
                "Tool input or timeout differs from the manifest.",
            ));
        }
        let execution = Execution { tool, ..execution };
        let outcome = match &self.kind {
            InstalledKind::Python(package, adapter) => {
                managed::execute(adapter, *package, execution, receipt).await?
            }
            InstalledKind::Local(adapter) => adapter.execute(execution, receipt).await?,
        };
        if !schema::matches(&tool.output_schema, &outcome.data)?
            || outcome.files.len() != tool.outputs.len()
            || outcome
                .files
                .iter()
                .zip(&tool.outputs)
                .any(|(file, descriptor)| &file.file != descriptor)
            || outcome.verification.is_empty()
        {
            return Err(EngineError::new(
                "engineering_invalid_result",
                "The result did not match the tool's output contract.",
            ));
        }
        Ok(outcome)
    }
}

pub fn validate_parameters(tool: &Tool, parameters: &Value) -> Result<(), EngineError> {
    if parameters.to_string().len() > MAX_PARAMETERS
        || !schema::matches(&tool.input_schema, parameters)?
    {
        return Err(EngineError::new(
            "engineering_invalid_parameters",
            "Parameters must match the bounded input schema for this tool.",
        ));
    }
    Ok(())
}

pub fn sha256(bytes: &[u8]) -> String {
    digest(bytes)
}

fn read_local_file(root: &Path, name: &str, max_bytes: usize) -> Result<Vec<u8>, EngineError> {
    let invalid = || {
        EngineError::new(
            "engineering_invalid_artifact",
            "The declared file is missing, exceeds its size limit, or is not a regular file.",
        )
    };
    let path = root.join(name);
    if !path.symlink_metadata().map_err(|_| invalid())?.is_file() {
        return Err(invalid());
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        File::from(
            open(
                &path,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| invalid())?,
        )
    };
    #[cfg(not(unix))]
    let file = File::open(path).map_err(|_| invalid())?;
    read_regular_file(file, max_bytes)
}

fn read_regular_file(file: File, max_bytes: usize) -> Result<Vec<u8>, EngineError> {
    let invalid = || {
        EngineError::new(
            "engineering_invalid_artifact",
            "Expected a bounded regular file with one link.",
        )
    };
    let metadata = file.metadata().map_err(io_error)?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > max_bytes as u64 {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(invalid());
        }
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() != metadata.len() as usize {
        return Err(invalid());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_rejects_unrecognized_artifact_and_process_parameters() {
        let plugin = by_id("scientific-python").unwrap();
        let tool = plugin.tool("signal_spectrum").unwrap();
        let mut valid = json!({"column":"voltage", "unit":"mV", "samplingHz":1000,
            "timeOriginSeconds":0,"startSample":0,"endSample":128});
        validate_parameters(tool, &valid).unwrap();
        valid["command"] = json!("user supplied command");
        assert_eq!(
            validate_parameters(tool, &valid).unwrap_err().code,
            "engineering_invalid_parameters"
        );
        let mut pin = plugin.manifest().plugin.clone();
        pin.sha256 = "0".repeat(64);
        assert_eq!(
            pinned(&pin).err().unwrap().code,
            "engineering_plugin_changed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_adapter_output_must_be_a_regular_unshared_bounded_file() {
        let root = tempfile::tempdir().unwrap();
        let expected = root.path().join("expected.csv");
        std::fs::write(&expected, b"quantity\n1\n").unwrap();
        assert!(read_local_file(root.path(), "expected.csv", 1).is_err());
        assert!(read_local_file(root.path(), "expected.csv", 64).is_ok());
        std::os::unix::fs::symlink(&expected, root.path().join("symlink.csv")).unwrap();
        assert!(read_local_file(root.path(), "symlink.csv", 64).is_err());
        std::fs::hard_link(&expected, root.path().join("hardlink.csv")).unwrap();
        assert!(read_local_file(root.path(), "expected.csv", 64).is_err());
    }
}
