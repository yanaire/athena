//! Local Antigravity and Gemini configuration checks.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use athena_core::EngineError;
use serde::{Deserialize, Serialize};

use crate::{ConfiguredProvider, ProviderKind};

const GEMINI_API_KEY_ENV: &str = "GEMINI_API_KEY";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AntigravityRuntimeMode {
    /// The standalone `agy` CLI manages its own sign-in and model provider.
    CliAgy,
    /// The Python SDK requires a separately configured model backend.
    PythonSdk,
    /// Direct Gemini API configuration using `GEMINI_API_KEY`.
    GeminiApiKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    XHigh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AntigravityConfig {
    pub mode: AntigravityRuntimeMode,
    /// Requested effort. Support depends on the selected model and runtime.
    pub reasoning_effort: Option<ReasoningEffort>,
}

impl AntigravityConfig {
    /// Construct the direct Gemini adapter from the host key environment. Model
    /// selection, reasoning configuration and API requests are separate operations.
    pub fn gemini_provider(&self) -> Result<ConfiguredProvider, EngineError> {
        if self.mode != AntigravityRuntimeMode::GeminiApiKey {
            return Err(EngineError::new(
                "invalid_provider",
                "Select Gemini API key mode to construct the Gemini adapter.",
            ));
        }
        ConfiguredProvider::new(ProviderKind::Gemini, None, Some(GEMINI_API_KEY_ENV), None)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityEnvironment {
    pub agy_path: Option<PathBuf>,
    /// The SDK package directory under a recognized Python installation.
    pub python_sdk: Option<PathBuf>,
    pub gemini_api_key_configured: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityEnvironmentSummary {
    pub agy_installed: bool,
    pub python_sdk_installed: bool,
    pub gemini_api_key_configured: bool,
}

impl AntigravityEnvironment {
    pub fn summary(&self) -> AntigravityEnvironmentSummary {
        AntigravityEnvironmentSummary {
            agy_installed: self.agy_path.is_some(),
            python_sdk_installed: self.python_sdk.is_some(),
            gemini_api_key_configured: self.gemini_api_key_configured,
        }
    }
}

/// Inspect local installation files and key configuration without launching a runtime.
pub fn detect_antigravity_environment() -> AntigravityEnvironment {
    let path = env::var_os("PATH").unwrap_or_default();
    let path_dirs: Vec<_> = env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .collect();
    let home = env::home_dir();
    #[cfg(windows)]
    let agy_dir = env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("agy/bin"));
    #[cfg(not(windows))]
    let agy_dir = home.as_ref().map(|dir| dir.join(".local/bin"));

    let virtual_env = env::var_os("VIRTUAL_ENV")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from);
    AntigravityEnvironment {
        agy_path: find_agy(&path_dirs, agy_dir.as_deref()),
        python_sdk: find_python_sdk(&path_dirs, virtual_env.as_deref(), home.as_deref()),
        gemini_api_key_configured: usable_key_shape(env::var(GEMINI_API_KEY_ENV).ok().as_deref()),
    }
}

/// Check the selected mode's local prerequisite. Authentication, backend access and
/// model capabilities are established only by the corresponding runtime.
pub fn validate_antigravity_config(
    config: &AntigravityConfig,
    environment: &AntigravityEnvironment,
) -> Result<(), EngineError> {
    let (code, message) = match config.mode {
        AntigravityRuntimeMode::CliAgy if environment.agy_path.is_none() => (
            "antigravity_cli_missing",
            "Install the Google Antigravity CLI (agy).",
        ),
        AntigravityRuntimeMode::PythonSdk if environment.python_sdk.is_none() => (
            "antigravity_sdk_missing",
            "Install google-antigravity in a discoverable Python environment.",
        ),
        AntigravityRuntimeMode::GeminiApiKey if !environment.gemini_api_key_configured => (
            "invalid_credentials",
            "Set GEMINI_API_KEY for the Gemini API.",
        ),
        _ => return Ok(()),
    };
    Err(EngineError::new(code, message))
}

fn usable_key_shape(key: Option<&str>) -> bool {
    key.is_some_and(|key| {
        !key.is_empty() && key.len() <= 8192 && key.bytes().all(|byte| byte.is_ascii_graphic())
    })
}

fn executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        metadata.is_file()
    })
}

fn find_agy(path_dirs: &[PathBuf], install_dir: Option<&Path>) -> Option<PathBuf> {
    path_dirs
        .iter()
        .map(PathBuf::as_path)
        .chain(install_dir)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(format!("agy{}", env::consts::EXE_SUFFIX)))
        .find(|path| executable(path))
}

fn find_python_sdk(
    path_dirs: &[PathBuf],
    virtual_env: Option<&Path>,
    _home: Option<&Path>,
) -> Option<PathBuf> {
    // Without running Python, inspect only the active environment's own conventional wheel locations.
    if let Some(prefix) = virtual_env {
        return prefix
            .is_absolute()
            .then(|| sdk_in_prefix(prefix))
            .flatten();
    }

    let python_prefixes = path_dirs.iter().filter_map(|dir| {
        #[cfg(windows)]
        {
            if executable(&dir.join("python.exe")) {
                Some(
                    dir.parent()
                        .filter(|_| dir.ends_with("Scripts"))
                        .unwrap_or(dir),
                )
            } else {
                None
            }
        }
        #[cfg(not(windows))]
        {
            dir.parent()
                .filter(|_| executable(&dir.join("python3")) || executable(&dir.join("python")))
        }
    });

    // shortcut: scan conventional wheel locations, add explicit interpreter selection for custom Python layouts.
    let sdk = python_prefixes
        .filter(|prefix| prefix.is_absolute())
        .find_map(sdk_in_prefix);
    #[cfg(not(windows))]
    let sdk = sdk.or_else(|| {
        let home = _home.filter(|home| home.is_absolute())?;
        #[cfg(target_os = "macos")]
        if let Some(sdk) = sdk_in_version_dirs(&home.join("Library/Python"), "3.") {
            return Some(sdk);
        }
        sdk_in_version_dirs(&home.join(".local/lib"), "python3.")
    });
    sdk
}

#[cfg(windows)]
fn sdk_in_prefix(prefix: &Path) -> Option<PathBuf> {
    sdk_in_packages(&prefix.join("Lib/site-packages"))
}

#[cfg(not(windows))]
fn sdk_in_prefix(prefix: &Path) -> Option<PathBuf> {
    sdk_in_version_dirs(&prefix.join("lib"), "python3.")
        .or_else(|| sdk_in_version_dirs(&prefix.join("lib64"), "python3."))
}

#[cfg(not(windows))]
fn sdk_in_version_dirs(lib: &Path, version_prefix: &str) -> Option<PathBuf> {
    fs::read_dir(lib).ok()?.flatten().find_map(|entry| {
        let minor = entry
            .file_name()
            .to_str()?
            .strip_prefix(version_prefix)?
            .parse::<u16>()
            .ok()?;
        // The published wheel metadata requires Python >=3.10.
        if minor < 10 {
            return None;
        }
        let path = entry.path();
        sdk_in_packages(&path.join("site-packages"))
            .or_else(|| sdk_in_packages(&path.join("dist-packages")))
    })
}

fn sdk_in_packages(packages: &Path) -> Option<PathBuf> {
    let package = packages.join("google/antigravity");
    let harness = package.join(format!("bin/localharness{}", env::consts::EXE_SUFFIX));
    (package.join("__init__.py").is_file() && harness.is_file()).then_some(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_modes_validate_only_their_own_prerequisites() {
        use AntigravityRuntimeMode::*;

        let modes = [CliAgy, PythonSdk, GeminiApiKey];
        let available = [
            AntigravityEnvironment {
                agy_path: Some("agy".into()),
                ..Default::default()
            },
            AntigravityEnvironment {
                python_sdk: Some("google/antigravity".into()),
                ..Default::default()
            },
            AntigravityEnvironment {
                gemini_api_key_configured: true,
                ..Default::default()
            },
        ];

        for (index, mode) in modes.into_iter().enumerate() {
            let config = AntigravityConfig {
                mode,
                reasoning_effort: Some(ReasoningEffort::XHigh),
            };
            for (detected, environment) in available.iter().enumerate() {
                assert_eq!(
                    validate_antigravity_config(&config, environment).is_ok(),
                    index == detected
                );
            }
        }
    }

    #[test]
    fn antigravity_discovery_checks_installation_files_without_running_them() {
        let root = tempfile::tempdir().unwrap();
        let install_dir = root.path().join("install");
        fs::create_dir(&install_dir).unwrap();
        let agy = install_dir.join(format!("agy{}", env::consts::EXE_SUFFIX));
        fs::create_dir(&agy).unwrap();
        assert_eq!(find_agy(&[], Some(&install_dir)), None);
        fs::remove_dir(&agy).unwrap();
        fs::write(&agy, "fixture, not a program").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&agy, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(find_agy(&[], Some(&install_dir)), None);
            fs::set_permissions(&agy, fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(find_agy(&[], Some(&install_dir)), Some(agy));

        #[cfg(windows)]
        let packages = root.path().join("Lib/site-packages");
        #[cfg(not(windows))]
        let packages = root.path().join("lib/python3.12/site-packages");
        let sdk = packages.join("google/antigravity");
        fs::create_dir_all(sdk.join("bin")).unwrap();
        fs::write(sdk.join("__init__.py"), "raise RuntimeError()\n").unwrap();
        assert_eq!(find_python_sdk(&[], Some(root.path()), None), None);
        fs::write(
            sdk.join(format!("bin/localharness{}", env::consts::EXE_SUFFIX)),
            "fixture, not a program",
        )
        .unwrap();
        assert_eq!(
            find_python_sdk(&[], Some(root.path()), None),
            Some(sdk.clone())
        );

        #[cfg(windows)]
        let (bin, interpreter) = (root.path().to_path_buf(), "python.exe");
        #[cfg(not(windows))]
        let (bin, interpreter) = (root.path().join("bin"), "python3");
        fs::create_dir_all(&bin).unwrap();
        let interpreter = bin.join(interpreter);
        fs::write(&interpreter, "fixture, not a program").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&interpreter, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = [bin];
        assert_eq!(find_python_sdk(&path, None, None), Some(sdk));
        let active_venv = root.path().join("empty-venv");
        fs::create_dir(&active_venv).unwrap();
        assert_eq!(find_python_sdk(&path, Some(&active_venv), None), None);

        #[cfg(not(windows))]
        {
            fs::rename(
                root.path().join("lib/python3.12"),
                root.path().join("lib/python3.9"),
            )
            .unwrap();
            assert_eq!(find_python_sdk(&[], Some(root.path()), None), None);
        }
    }

    #[test]
    fn antigravity_gemini_config_constructs_direct_adapter() {
        const CHILD: &str = "ATHENA_TEST_ANTIGRAVITY_GEMINI_CHILD";
        if env::var_os(CHILD).is_some() {
            let mut config = AntigravityConfig {
                mode: AntigravityRuntimeMode::GeminiApiKey,
                reasoning_effort: Some(ReasoningEffort::High),
            };
            assert!(matches!(
                config.gemini_provider().unwrap(),
                ConfiguredProvider::Gemini(_)
            ));
            config.mode = AntigravityRuntimeMode::PythonSdk;
            assert_eq!(
                config.gemini_provider().err().unwrap().code,
                "invalid_provider"
            );
            return;
        }

        let output = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "antigravity::tests::antigravity_gemini_config_constructs_direct_adapter",
            ])
            .env_clear()
            .env(CHILD, "1")
            .env(GEMINI_API_KEY_ENV, "fixture-key")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn antigravity_wire_configuration_and_environment_summary() {
        let config: AntigravityConfig = serde_json::from_value(serde_json::json!({
            "mode": "geminiApiKey", "reasoningEffort": "xhigh"
        }))
        .unwrap();
        assert_eq!(config.mode, AntigravityRuntimeMode::GeminiApiKey);
        assert_eq!(config.reasoning_effort, Some(ReasoningEffort::XHigh));

        assert!(usable_key_shape(Some("fixture-key")));
        for key in [None, Some(""), Some("fixture\nkey"), Some(" ")] {
            assert!(!usable_key_shape(key));
        }
        let environment = AntigravityEnvironment {
            agy_path: Some("/fixture/private/agy".into()),
            python_sdk: Some("/fixture/private/sdk".into()),
            gemini_api_key_configured: true,
        };
        assert_eq!(
            serde_json::to_value(environment.summary()).unwrap(),
            serde_json::json!({
                "agyInstalled": true,
                "pythonSdkInstalled": true,
                "geminiApiKeyConfigured": true
            })
        );
    }
}
