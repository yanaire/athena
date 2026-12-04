//! Author and reopen parametric parts with the local FreeCAD API.
use crate::{analysis::bounded_stream, cancelled, digest, io_error, timeout};
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Stdio, time::Duration};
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

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub stock: Vec<Stock>,
    pub holes: Vec<ThroughHole>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Stock {
    pub origin_mm: [f64; 3],
    pub size_mm: [f64; 3],
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThroughHole {
    pub center_mm: [f64; 2],
    pub diameter_mm: f64,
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

pub(crate) fn installation() -> Option<(PathBuf, PathBuf)> {
    // Only the host can select an installation. The renderer and model supply geometry only.
    #[cfg(target_os = "macos")]
    {
        let configured = std::env::var("ATHENA_FREECAD_APP").ok().map(PathBuf::from);
        let system = PathBuf::from("/Applications/FreeCAD.app");
        if let Some(runtime) = configured
            .into_iter()
            .chain([system])
            .filter(|app| app.is_absolute())
            .find_map(|app| {
                let root = app.join("Contents/Resources");
                ["bin/python", "bin/python3"]
                    .into_iter()
                    .find_map(|executable| installed(root.join(executable), root.join("lib")))
            })
        {
            return Some(runtime);
        }
    }
    [
        ("/usr/bin/python3", "/usr/lib/freecad-python3/lib"),
        (
            r"C:\Program Files\FreeCAD 1.0\bin\python.exe",
            r"C:\Program Files\FreeCAD 1.0\bin",
        ),
    ]
    .into_iter()
    .find_map(|(python, modules)| installed(python.into(), modules.into()))
}

fn installed(python: PathBuf, modules: PathBuf) -> Option<(PathBuf, PathBuf)> {
    (python.is_absolute()
        && modules.is_absolute()
        && python.is_file()
        && ["FreeCAD.so", "FreeCAD.pyd", "FreeCAD.dylib"]
            .iter()
            .any(|file| modules.join(file).is_file()))
    .then_some((python, modules))
}

fn unavailable() -> EngineError {
    EngineError::new(
        "freecad_unavailable",
        "A supported local FreeCAD Python installation is required.",
    )
}

pub fn require_installation() -> Result<(), EngineError> {
    installation().map(|_| ()).ok_or_else(unavailable)
}

pub async fn create_block(
    block: Block,
    approved: bool,
    cancel: CancellationToken,
) -> Result<VerifiedPart, EngineError> {
    require_approval(approved)?;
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
    create_part(
        "AthenaBlock",
        "athena-freecad-block-v1",
        json!(block),
        cancel,
    )
    .await
}

pub fn validate_model(model: &Model) -> Result<(), EngineError> {
    let invalid = |message| EngineError::new("invalid_cad_model", message);
    let bounded_dimension = |value: f64| (0.1..=1000.0).contains(&value);
    let bounded_position = |value: f64| (-1000.0..=1000.0).contains(&value);
    if !(1..=8).contains(&model.stock.len()) || model.holes.len() > 12 {
        return Err(invalid(
            "Use 1 to 8 stock boxes and at most 12 through-holes.",
        ));
    }
    for stock in &model.stock {
        if !stock.size_mm.into_iter().all(bounded_dimension)
            || !stock.origin_mm.into_iter().all(bounded_position)
        {
            return Err(invalid(
                "Use stock sizes from 0.1 to 1000 mm and origins within ±1000 mm.",
            ));
        }
    }
    for (index, hole) in model.holes.iter().enumerate() {
        if !bounded_dimension(hole.diameter_mm) || !hole.center_mm.into_iter().all(bounded_position)
        {
            return Err(invalid(
                "Use hole diameters from 0.1 to 1000 mm and centers within ±1000 mm.",
            ));
        }
        let [x, y] = hole.center_mm;
        if model.holes[..index].iter().any(|other| {
            let [ox, oy] = other.center_mm;
            (x - ox).hypot(y - oy) <= (hole.diameter_mm + other.diameter_mm) / 2.0 + 0.001
        }) {
            return Err(invalid(
                "Separate the circular hole profiles by more than 0.001 mm.",
            ));
        }
    }
    Ok(())
}

pub async fn create_model(
    model: Model,
    approved: bool,
    cancel: CancellationToken,
) -> Result<VerifiedPart, EngineError> {
    require_approval(approved)?;
    validate_model(&model)?;
    create_part(
        "AthenaModel",
        "athena-freecad-model-v1",
        json!(model),
        cancel,
    )
    .await
}

fn require_approval(approved: bool) -> Result<(), EngineError> {
    if approved {
        Ok(())
    } else {
        Err(EngineError::new(
            "process_approval_required",
            "Approve the local FreeCAD operation.",
        ))
    }
}

async fn create_part(
    name: &str,
    format: &str,
    mut spec: Value,
    cancel: CancellationToken,
) -> Result<VerifiedPart, EngineError> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let (python, modules) = installation().ok_or_else(unavailable)?;
    let dir = tempfile::Builder::new()
        .prefix("athena-freecad-")
        .tempdir()
        .map_err(io_error)?;
    let work = dir.path();
    let script = work.join("freecad_api.py");
    let request = work.join("request.json");
    fs::write(&script, include_bytes!("freecad_api.py")).map_err(io_error)?;
    let parameters = spec.clone();
    spec["name"] = json!(name);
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
        let mut command = Command::new(&python);
        command
            .env_clear()
            .env("HOME", work)
            .env("USERPROFILE", work)
            .env("XDG_CONFIG_HOME", work)
            .env("XDG_CACHE_HOME", work)
            .env("FREECAD_USER_HOME", work)
            .env("FREECAD_USER_DATA", work)
            .env("FREECAD_USER_TEMP", work)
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
        if rows.next().is_some() {
            return Err(failure());
        }
        if verified["status"] != "ok" {
            if verified["status"] == "unsupported" {
                return Err(unavailable());
            }
            if verified["status"] == "invalid_model" {
                return Err(EngineError::new(
                    "invalid_cad_model",
                    verified["message"]
                        .as_str()
                        .unwrap_or("Invalid FreeCAD geometry."),
                ));
            }
            return Err(failure());
        }
    }
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let load = |name: &str| {
        let path = work.join(name);
        let meta = fs::symlink_metadata(&path).map_err(io_error)?;
        if !meta.is_file() || !(1..=4 * 1024 * 1024).contains(&meta.len()) {
            return Err(failure());
        }
        fs::read(path).map_err(io_error)
    };
    let document = load(&format!("{name}.FCStd"))?;
    let step = load(&format!("{name}.step"))?;
    let mut report = json!({"format":format,"verification":verified,
        "documentSha256":digest(&document),"stepSha256":digest(&step),"operation":"author_and_reopen",
        "processPolicy":process_policy(std::env::consts::OS)});
    let parameters_key = if name == "AthenaBlock" {
        "dimensionsMm"
    } else {
        "parametersMm"
    };
    report[parameters_key] = parameters;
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

    fn bracket() -> Model {
        serde_json::from_value(json!({
            "stock": [
                {"originMm":[0,0,0],"sizeMm":[40,20,3]},
                {"originMm":[0,17,3],"sizeMm":[40,3,13]}
            ],
            "holes": [
                {"centerMm":[10,10],"diameterMm":4},
                {"centerMm":[30,10],"diameterMm":4}
            ]
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn model_checks_approval_validation_and_cancellation_before_running_freecad() {
        assert_eq!(
            create_model(bracket(), false, CancellationToken::new())
                .await
                .err()
                .unwrap()
                .code,
            "process_approval_required"
        );
        let mut invalid = bracket();
        invalid.holes[1].center_mm = [11.0, 10.0];
        assert_eq!(
            validate_model(&invalid).unwrap_err().code,
            "invalid_cad_model"
        );
        invalid = bracket();
        invalid.stock[0].size_mm[2] = f64::NAN;
        assert_eq!(
            validate_model(&invalid).unwrap_err().code,
            "invalid_cad_model"
        );
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            create_model(bracket(), true, cancelled)
                .await
                .err()
                .unwrap()
                .code,
            "cancelled"
        );
    }

    #[tokio::test]
    #[ignore = "requires a local FreeCAD installation"]
    async fn real_reopened_parametric_bracket() {
        let result = create_model(bracket(), true, CancellationToken::new())
            .await
            .unwrap();
        assert!(result.document.starts_with(b"PK"));
        assert!(result.step.starts_with(b"ISO-10303-21;"));
        for name in ["AthenaModel.FCStd", "AthenaModel.step"] {
            let measured = &result.report["verification"]["files"][name];
            assert_eq!(measured["dimensionsMm"], json!([40.0, 20.0, 16.0]));
            assert_eq!(measured["throughHoleCount"], 2);
            assert_eq!(measured["throughHoles"][0]["centerMm"], json!([10.0, 10.0]));
            assert_eq!(measured["throughHoles"][1]["centerMm"], json!([30.0, 10.0]));
            for hole in measured["throughHoles"].as_array().unwrap() {
                assert_eq!(hole["diameterMm"], 4.0);
                assert_eq!(hole["depthMm"], 3.0);
            }
            assert!((measured["stockVolumeMm3"].as_f64().unwrap() - 3960.0).abs() < 1e-6);
        }
        println!("{}", result.report);
        if let Some(path) = std::env::var_os("ATHENA_FREECAD_EVIDENCE_DIR") {
            let path = PathBuf::from(path);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("AthenaModel.FCStd"), &result.document).unwrap();
            fs::write(path.join("AthenaModel.step"), &result.step).unwrap();
            fs::write(
                path.join("AthenaModel-verification.json"),
                serde_json::to_vec_pretty(&result.report).unwrap(),
            )
            .unwrap();
        }

        let mut disjoint = bracket();
        disjoint.stock[1].origin_mm[2] = 4.0;
        assert_eq!(
            create_model(disjoint, true, CancellationToken::new())
                .await
                .err()
                .unwrap()
                .code,
            "invalid_cad_model"
        );
        let mut edge = bracket();
        edge.holes[0].center_mm = [1.0, 10.0];
        assert_eq!(
            create_model(edge, true, CancellationToken::new())
                .await
                .err()
                .unwrap()
                .code,
            "invalid_cad_model"
        );

        let mut translated = bracket();
        for stock in &mut translated.stock {
            stock.origin_mm[0] -= 15.0;
            stock.origin_mm[2] += 5.0;
        }
        translated.holes.truncate(1);
        translated.holes[0].center_mm[0] -= 15.0;
        translated.holes[0].diameter_mm = 6.0;
        let variant = create_model(translated, true, CancellationToken::new())
            .await
            .unwrap();
        let measured = &variant.report["verification"]["files"]["AthenaModel.step"];
        assert_eq!(
            measured["boundsMm"],
            json!([-15.0, 0.0, 5.0, 25.0, 20.0, 21.0])
        );
        assert_eq!(measured["throughHoleCount"], 1);
        assert_eq!(measured["throughHoles"][0]["diameterMm"], 6.0);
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
