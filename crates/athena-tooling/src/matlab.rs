use crate::RcInput;
use athena_core::EngineError;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatlabRcMeasurement {
    input: RcInput,
    program: &'static str,
    release: &'static str,
    points: usize,
    measured_frequency_hz: f64,
    gain_volts_per_volt: f64,
    phase_degrees: f64,
    launcher_sha256: String,
    script_sha256: String,
    stdout_sha256: String,
    stderr_sha256: String,
    pub curve_sha256: String,
    pub figure_sha256: String,
    figure_width: u32,
    figure_height: u32,
}

pub struct MatlabRcRun {
    pub measurement: MatlabRcMeasurement,
    pub curve: Vec<u8>,
    pub figure: Vec<u8>,
}

#[cfg(any(target_os = "macos", test))]
const POINTS: usize = 41;

fn invalid_input() -> EngineError {
    EngineError::new(
        "invalid_rc_parameters",
        "Set R to [1e-3, 1e12] ohms, C to [1e-15, 1] farads, and frequency to [1e-6, 1e9] Hz.",
    )
}

fn unavailable() -> EngineError {
    EngineError::new(
        "matlab_unavailable",
        "The fixed MATLAB R2026a macOS installation or its local batch launcher is unavailable.",
    )
}

#[cfg(any(target_os = "macos", test))]
fn failed() -> EngineError {
    EngineError::new(
        "matlab_invalid_result",
        "MATLAB batch did not return a complete verified RC curve and PNG.",
    )
}

pub async fn measure_matlab_rc(
    input: RcInput,
    approved: bool,
    cancel: CancellationToken,
) -> Result<MatlabRcRun, EngineError> {
    if !approved {
        return Err(EngineError::new(
            "process_approval_required",
            "Approve this local MATLAB batch process before it can run.",
        ));
    }
    if !((1e-3..=1e12).contains(&input.resistance_ohms)
        && (1e-15..=1.0).contains(&input.capacitance_farads)
        && (1e-6..=1e9).contains(&input.frequency_hz))
    {
        return Err(invalid_input());
    }
    if cancel.is_cancelled() {
        return Err(crate::cancelled());
    }
    #[cfg(target_os = "macos")]
    return macos::execute(input, cancel).await;
    #[cfg(not(target_os = "macos"))]
    Err(unavailable())
}

#[cfg(any(target_os = "macos", test))]
fn validate_curve(bytes: &[u8], input: RcInput) -> Result<(f64, f64, f64), EngineError> {
    let text = std::str::from_utf8(bytes).map_err(|_| failed())?;
    let mut lines = text.lines();
    if lines.next() != Some("frequency_hz,gain_v_per_v,phase_degrees") {
        return Err(failed());
    }
    let mut selected = None;
    for index in 0..POINTS {
        let line = lines.next().ok_or_else(failed)?;
        let mut values = line.split(',').map(str::parse::<f64>);
        let f = values.next().and_then(Result::ok).ok_or_else(failed)?;
        let gain = values.next().and_then(Result::ok).ok_or_else(failed)?;
        let phase = values.next().and_then(Result::ok).ok_or_else(failed)?;
        let expected_f = input.frequency_hz * 10_f64.powf(index as f64 / 10.0 - 2.0);
        let omega_rc =
            std::f64::consts::TAU * expected_f * input.resistance_ohms * input.capacitance_farads;
        let expected_gain = 1.0_f64.hypot(omega_rc).recip();
        let expected_phase = -omega_rc.atan().to_degrees();
        if values.next().is_some()
            || ![f, gain, phase].into_iter().all(f64::is_finite)
            || (f / expected_f - 1.0).abs() > 1e-9
            || (gain / expected_gain - 1.0).abs() > 1e-9
            || (phase - expected_phase).abs() > 1e-8
        {
            return Err(failed());
        }
        if index == POINTS / 2 {
            selected = Some((f, gain, phase));
        }
    }
    if lines.next().is_some() {
        return Err(failed());
    }
    selected.ok_or_else(failed)
}

#[cfg(any(target_os = "macos", test))]
fn validate_png(bytes: &[u8]) -> Result<(u32, u32), EngineError> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits { bytes: 32 << 20 });
    let mut reader = decoder.read_info().map_err(|_| failed())?;
    let info = reader.info();
    let dims = (info.width, info.height);
    if !(1..=3000).contains(&dims.0)
        || !(1..=3000).contains(&dims.1)
        || info.animation_control.is_some()
    {
        return Err(failed());
    }
    let len = reader
        .output_buffer_size()
        .filter(|size| *size <= 32 << 20)
        .ok_or_else(failed)?;
    reader.next_frame(&mut vec![0; len]).map_err(|_| failed())?;
    reader.finish().map_err(|_| failed())?;
    Ok(dims)
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::{analysis::bounded_stream, cancelled, digest, io_error, timeout};
    use rustix::process::{kill_process_group, Pid, Signal};
    use std::{
        fs::{self, File},
        io::Read,
        path::Path,
        process::Stdio,
        time::Duration,
    };
    use tokio::process::Command;

    const LAUNCHER: &str = "/Applications/MATLAB_R2026a.app/bin/matlab";
    const SANDBOX: &str = "/usr/bin/sandbox-exec";
    // MATLAB's OpenMP runtime may need its PID-scoped registration file under /tmp.
    const POLICY: &str = r#"(version 1)
        (allow default)
        (deny network-outbound (remote ip))
        (deny file-write*)
        (allow file-write* (subpath (param "ATHENA_WORKSPACE")) (literal "/dev/null")
            (regex #"^(/private)?/tmp/__KMP_REGISTERED_LIB_[0-9]+$"))"#;
    const SCRIPT: &str = include_str!("matlab_rc.m");
    const STARTUP: &str = "% Fixed empty startup for an Athena job.\n";

    struct ProcessGroup(Option<Pid>);

    impl Drop for ProcessGroup {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                let _ = kill_process_group(pid, Signal::KILL);
            }
        }
    }

    fn read_output(path: &Path, limit: usize) -> Result<Vec<u8>, EngineError> {
        if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            return Err(failed());
        }
        let file = File::open(path).map_err(|_| failed())?;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| failed())?;
        if bytes.is_empty() || bytes.len() > limit {
            return Err(failed());
        }
        Ok(bytes)
    }

    pub(super) async fn execute(
        input: RcInput,
        cancel: CancellationToken,
    ) -> Result<MatlabRcRun, EngineError> {
        let launcher = read_output(Path::new(LAUNCHER), 1024 * 1024).map_err(|_| unavailable())?;
        let work = tempfile::Builder::new()
            .prefix("athena-matlab-")
            .tempdir_in("/private/tmp")
            .map_err(io_error)?;
        let root = work.path();
        let prefs = root.join("preferences");
        fs::create_dir(&prefs).map_err(io_error)?;
        fs::write(root.join("startup.m"), STARTUP).map_err(io_error)?;
        fs::write(root.join("athena_rc.m"), SCRIPT).map_err(io_error)?;
        fs::write(
            root.join("rc-input.csv"),
            format!(
                "{:.17e},{:.17e},{:.17e}\n",
                input.resistance_ohms, input.capacitance_farads, input.frequency_hz
            ),
        )
        .map_err(io_error)?;
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let mut child = Command::new(SANDBOX)
            .arg("-D")
            .arg(format!("ATHENA_WORKSPACE={}", root.display()))
            .arg("-p")
            .arg(POLICY)
            .arg(LAUNCHER)
            .args([
                "-noFigureWindows",
                "-singleCompThread",
                "-nouserjavapath",
                "-sd",
            ])
            .arg(root)
            .args(["-batch", "restoredefaultpath; athena_rc"])
            .current_dir(root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("LC_ALL", "C")
            .env("TMPDIR", root)
            .env("MATLAB_PREFDIR", prefs)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| unavailable())?;
        let mut group = ProcessGroup(Pid::from_raw(
            i32::try_from(child.id().ok_or_else(failed)?).map_err(|_| failed())?,
        ));
        let stdout = child.stdout.take().ok_or_else(failed)?;
        let stderr = child.stderr.take().ok_or_else(failed)?;
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(cancelled()),
            _ = tokio::time::sleep(Duration::from_secs(60)) => Err(timeout()),
            result = async {
                let (stdout, stderr) = tokio::try_join!(
                    bounded_stream(stdout, 64 << 10),
                    bounded_stream(stderr, 64 << 10),
                )?;
                let status = child.wait().await.map_err(io_error)?;
                Ok((status, stdout, stderr))
            } => result,
        };
        let (status, stdout, stderr) = match result {
            Ok(result) => {
                // The batch launcher and its output streams have finished.
                group.0 = None;
                result
            }
            Err(error) => {
                drop(group);
                let _ = child.kill().await;
                return Err(error);
            }
        };
        if !status.success() {
            return Err(EngineError::new(
                "matlab_batch_failed",
                "The installed MATLAB exited before completing the offline batch.",
            ));
        }
        if !stdout
            .split(|b| *b == b'\n')
            .any(|line| line == b"ATHENA_MATLAB_RELEASE=2026a")
        {
            return Err(failed());
        }
        let curve = read_output(&root.join("rc-curve.csv"), 16 << 10)?;
        let figure = read_output(&root.join("rc-response.png"), 4 << 20)?;
        let (frequency, gain, phase) = validate_curve(&curve, input)?;
        let (figure_width, figure_height) = validate_png(&figure)?;
        Ok(MatlabRcRun {
            measurement: MatlabRcMeasurement {
                input,
                program: "MATLAB",
                release: "2026a",
                points: POINTS,
                measured_frequency_hz: frequency,
                gain_volts_per_volt: gain,
                phase_degrees: phase,
                launcher_sha256: digest(&launcher),
                script_sha256: digest(SCRIPT.as_bytes()),
                stdout_sha256: digest(&stdout),
                stderr_sha256: digest(&stderr),
                curve_sha256: digest(&curve),
                figure_sha256: digest(&figure),
                figure_width,
                figure_height,
            },
            curve,
            figure,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn matlab_process_requires_approval_before_platform_lookup() {
        let input = RcInput {
            resistance_ohms: 1_000.0,
            capacitance_farads: 1e-6,
            frequency_hz: 160.0,
        };
        let result = measure_matlab_rc(input, false, CancellationToken::new()).await;
        assert_eq!(result.err().unwrap().code, "process_approval_required");
    }

    #[test]
    fn validates_all_curve_points_and_rejects_truncated_png() {
        let input = RcInput {
            resistance_ohms: 1000.0,
            capacitance_farads: 1e-6,
            frequency_hz: 159.15494309189535,
        };
        let mut curve = "frequency_hz,gain_v_per_v,phase_degrees\n".to_owned();
        for index in 0..POINTS {
            let frequency = input.frequency_hz * 10_f64.powf(index as f64 / 10.0 - 2.0);
            let omega_rc = std::f64::consts::TAU * frequency * 1e-3;
            curve.push_str(&format!(
                "{},{},{}\n",
                frequency,
                1.0_f64.hypot(omega_rc).recip(),
                -omega_rc.atan().to_degrees()
            ));
        }
        let (_, gain, phase) = validate_curve(curve.as_bytes(), input).unwrap();
        assert!((gain - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-15);
        assert!((phase + 45.0).abs() < 1e-12);
        assert!(validate_curve(
            curve
                .lines()
                .take(20)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
            input
        )
        .is_err());
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 2, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[0, 0, 0, 255, 255, 255])
                .unwrap();
        }
        assert_eq!(validate_png(&png_bytes).unwrap(), (2, 1));
        assert!(validate_png(&png_bytes[..png_bytes.len() - 12]).is_err());
    }
}
