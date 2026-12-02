//! Author and reopen one parametric part with the FreeCAD API from PR #29.
use crate::{analysis::bounded_stream, cancelled, digest, io_error, timeout};
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Deserialize, Serialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub length: f64,
    pub width: f64,
    pub height: f64,
    pub diameter: f64,
}

pub struct VerifiedPart {
    pub document: Vec<u8>,
    pub step: Vec<u8>,
    pub report: Value,
}

pub fn process_policy(platform: &str) -> &'static str {
    if platform == "windows" {
        "Fixed script and restricted environment. OS process isolation is unsupported on Windows."
    } else {
        "Fixed script and restricted environment. This adapter runs without OS process isolation."
    }
}

fn failure() -> EngineError {
    EngineError::new(
        "freecad_invalid_result",
        "FreeCAD could not verify both the saved part and its STEP export.",
    )
}

pub(crate) fn installation() -> Option<(&'static str, &'static str)> {
    // Only a system installation is eligible. Neither the renderer nor a model
    // can select an interpreter, add a Python search path, or supply a script.
    let locations = [
        ("/usr/bin/python3", "/usr/lib/freecad-python3/lib"),
        (
            "/Applications/FreeCAD.app/Contents/Resources/bin/python3",
            "/Applications/FreeCAD.app/Contents/Resources/lib",
        ),
        (
            r"C:\Program Files\FreeCAD 1.0\bin\python.exe",
            r"C:\Program Files\FreeCAD 1.0\bin",
        ),
    ];
    locations.into_iter().find(|(python, modules)| {
        Path::new(python).is_file()
            && ["FreeCAD.so", "FreeCAD.pyd", "FreeCAD.dylib"]
                .iter()
                .any(|f| Path::new(modules).join(f).is_file())
    })
}

pub async fn create_block(
    block: Block,
    approved: bool,
    cancel: CancellationToken,
) -> Result<VerifiedPart, EngineError> {
    if !approved {
        return Err(EngineError::new(
            "process_approval_required",
            "Approve the local FreeCAD operation.",
        ));
    }
    if ![block.length, block.width, block.height, block.diameter]
        .into_iter()
        .all(|value| value.is_finite() && (0.1..=1000.0).contains(&value))
        || block.diameter >= block.width.min(block.length)
    {
        return Err(EngineError::new(
            "invalid_part_dimensions",
            "Use dimensions from 0.1 to 1000 mm and a hole smaller than both block sides.",
        ));
    }
    let (python, modules) = installation().ok_or_else(|| {
        EngineError::new(
            "freecad_unavailable",
            "A supported local FreeCAD Python installation is required.",
        )
    })?;
    let dir = tempfile::Builder::new()
        .prefix("athena-freecad-")
        .tempdir()
        .map_err(io_error)?;
    let work = dir.path();
    let script = work.join("freecad_api.py");
    let request = work.join("request.json");
    fs::write(&script, include_bytes!("freecad_api.py")).map_err(io_error)?;
    let mut spec = json!(block);
    spec["name"] = json!("AthenaBlock");
    let mut verified = Value::Null;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
    for mode in ["author", "verify"] {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        fs::write(
            &request,
            json!({"mode":mode,"spec":spec,"modules":modules,"workspace":work}).to_string(),
        )
        .map_err(io_error)?;
        let mut command = Command::new(python);
        command
            .env_clear()
            .env("HOME", work)
            .env("USERPROFILE", work)
            .env("XDG_CONFIG_HOME", work)
            .env("XDG_CACHE_HOME", work)
            .env("LC_ALL", "C")
            .env("ATHENA_FREECAD_REQUEST", &request)
            .current_dir(work)
            .arg("-I")
            .arg(&script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        let mut child = command.spawn().map_err(io_error)?;
        let stdout = child.stdout.take().ok_or_else(failure)?;
        let stderr = child.stderr.take().ok_or_else(failure)?;
        let (status, stdout, _) = tokio::select! {
            biased;
            _=cancel.cancelled()=>Err(cancelled()),
            _=tokio::time::sleep_until(deadline)=>Err(timeout()),
            outcome=async{tokio::try_join!(async{child.wait().await.map_err(io_error)},bounded_stream(stdout,64<<10), bounded_stream(stderr,64<<10))}=>outcome,
        }?;
        if !status.success() {
            return Err(failure());
        }
        let output = std::str::from_utf8(&stdout).map_err(|_| failure())?;
        let mut rows = output
            .lines()
            .filter_map(|l| l.strip_prefix("ATHENA_CAD_RESULT "));
        let row = rows.next().ok_or_else(failure)?;
        verified = serde_json::from_str(row).map_err(|_| failure())?;
        if rows.next().is_some() || verified["status"] != "ok" {
            return Err(failure());
        }
    }
    let load = |name: &str| {
        let path = work.join(name);
        let meta = fs::symlink_metadata(&path).map_err(io_error)?;
        if !meta.is_file() || !(1..=4 * 1024 * 1024).contains(&meta.len()) {
            return Err(failure());
        }
        fs::read(path).map_err(io_error)
    };
    let document = load("AthenaBlock.FCStd")?;
    let step = load("AthenaBlock.step")?;
    let report = json!({"format":"athena-freecad-block-v1","dimensionsMm":block,"verification":verified,
        "documentSha256":digest(&document),"stepSha256":digest(&step),"operation":"author_and_reopen",
        "processPolicy":process_policy(std::env::consts::OS)});
    Ok(VerifiedPart {
        document,
        step,
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_freecad_script_discloses_windows_process_isolation() {
        assert!(process_policy("windows").contains("isolation is unsupported on Windows"));
        for platform in ["macos", "linux"] {
            assert!(process_policy(platform).contains("without OS process isolation"));
        }
    }

    #[tokio::test]
    async fn approval_and_geometry_precede_process_access() {
        let block = Block {
            length: 1.0,
            width: 1.0,
            height: 1.0,
            diameter: 2.0,
        };
        assert_eq!(
            create_block(block, false, CancellationToken::new())
                .await
                .err()
                .unwrap()
                .code,
            "process_approval_required"
        );
        assert_eq!(
            create_block(block, true, CancellationToken::new())
                .await
                .err()
                .unwrap()
                .code,
            "invalid_part_dimensions"
        );
    }

    #[tokio::test]
    #[ignore = "requires a local FreeCAD installation"]
    async fn real_reopened_solid() {
        let result = create_block(
            Block {
                length: 40.0,
                width: 25.0,
                height: 10.0,
                diameter: 6.0,
            },
            true,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(result.document.starts_with(b"PK"));
        assert!(result.step.starts_with(b"ISO-10303-21;"));
        assert_eq!(
            result.report["verification"]["files"]["AthenaBlock.step"]["valid"],
            true
        );
        println!("{}", result.report);
    }
}
