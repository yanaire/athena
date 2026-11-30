use crate::{analysis::bounded_stream, cancelled, digest, io_error, timeout};
use athena_core::EngineError;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const MAX_STREAM: usize = 64 << 10;
const MAX_PROGRAM_BYTES: u64 = 128 << 20;
const NETLIST_NAME: &str = "rc.cir";

#[derive(Debug, Copy, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RcInput {
    pub resistance_ohms: f64,
    pub capacitance_farads: f64,
    pub frequency_hz: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RcMeasurement {
    pub input: RcInput,
    pub measured_frequency_hz: f64,
    pub gain_volts_per_volt: f64,
    pub phase_degrees: f64,
    pub program_sha256: String,
    pub netlist: String,
    pub netlist_sha256: String,
    pub stdout_sha256: String,
    pub stderr_sha256: String,
}

/// Measure one fixed RC circuit using the installed ngspice process.
pub async fn measure_rc_low_pass(
    input: RcInput,
    approved: bool,
    cancel: CancellationToken,
) -> Result<RcMeasurement, EngineError> {
    if !approved {
        return Err(EngineError::new(
            "process_approval_required",
            "Approve the local ngspice process for this measurement.",
        ));
    }
    let netlist = netlist(input)?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let program = installed().ok_or_else(unavailable)?;
    simulate(&program, input, netlist, cancel).await
}

async fn simulate(
    program: &Path,
    input: RcInput,
    netlist: String,
    cancel: CancellationToken,
) -> Result<RcMeasurement, EngineError> {
    let program_sha256 = program_hash(program)?;
    let workspace = tempfile::Builder::new()
        .prefix("athena-ngspice-")
        .tempdir()
        .map_err(io_error)?;
    fs::write(workspace.path().join(NETLIST_NAME), &netlist).map_err(io_error)?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let mut child = Command::new(program)
        .args(["-n", "-b", NETLIST_NAME])
        .current_dir(workspace.path())
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| unavailable())?;
    let stdout = child.stdout.take().ok_or_else(failed)?;
    let stderr = child.stderr.take().ok_or_else(failed)?;
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        _ = tokio::time::sleep(Duration::from_secs(5)) => Err(timeout()),
        outcome = async {
            tokio::try_join!(
                async { child.wait().await.map_err(io_error) },
                bounded_stream(stdout, MAX_STREAM),
                bounded_stream(stderr, MAX_STREAM),
            )
        } => outcome,
    };
    let (status, stdout, stderr) = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(error);
        }
    };
    if !status.success() {
        return Err(failed());
    }
    let (measured_frequency_hz, gain_volts_per_volt, phase_degrees) =
        measurements(&stdout, input.frequency_hz)?;
    Ok(RcMeasurement {
        input,
        measured_frequency_hz,
        gain_volts_per_volt,
        phase_degrees,
        program_sha256,
        netlist_sha256: digest(netlist.as_bytes()),
        netlist,
        stdout_sha256: digest(&stdout),
        stderr_sha256: digest(&stderr),
    })
}

pub(crate) fn installed() -> Option<PathBuf> {
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &["/opt/homebrew/bin/ngspice", "/usr/local/bin/ngspice"]
    } else if cfg!(target_os = "linux") {
        &["/usr/bin/ngspice", "/usr/local/bin/ngspice"]
    } else {
        &[]
    };
    candidates.iter().find_map(|path| {
        let path = fs::canonicalize(path).ok()?;
        path.is_file().then_some(path)
    })
}

fn program_hash(path: &Path) -> Result<String, EngineError> {
    let mut file = File::open(path)
        .map_err(|_| unavailable())?
        .take(MAX_PROGRAM_BYTES + 1);
    let mut hash = Sha256::new();
    let bytes = io::copy(&mut file, &mut hash).map_err(|_| unavailable())?;
    if !(1..=MAX_PROGRAM_BYTES).contains(&bytes) {
        return Err(unavailable());
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn netlist(input: RcInput) -> Result<String, EngineError> {
    let RcInput {
        resistance_ohms: resistance,
        capacitance_farads: capacitance,
        frequency_hz: frequency,
    } = input;
    if ![resistance, capacitance, frequency]
        .into_iter()
        .all(|value| value.is_finite() && value > 0.0)
    {
        return Err(EngineError::new(
            "invalid_rc_parameters",
            "Resistance, capacitance, and frequency must be positive finite values.",
        ));
    }
    Ok(format!(
        "Athena fixed RC low-pass\n\
        Vin in 0 DC 0 AC 1\n\
        R1 in out {resistance:.17e}\n\
        C1 out 0 {capacitance:.17e}\n\
        .control\n\
        set numdgt=15\n\
        ac lin 1 {frequency:.17e} {frequency:.17e}\n\
        let athena_frequency = real(frequency)\n\
        let athena_gain = mag(v(out))\n\
        let athena_phase = 180.0 / pi * ph(v(out))\n\
        print athena_frequency athena_gain athena_phase\n\
        quit\n\
        .endc\n\
        .end\n"
    ))
}

fn measurements(stdout: &[u8], expected_frequency: f64) -> Result<(f64, f64, f64), EngineError> {
    let stdout = std::str::from_utf8(stdout).map_err(|_| failed())?;
    let measurement = |prefix| {
        let mut values = stdout
            .lines()
            .filter_map(|line| line.trim().strip_prefix(prefix));
        let value = values
            .next()
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .ok_or_else(failed)?;
        if values.next().is_some() {
            return Err(failed());
        }
        Ok(value)
    };
    let frequency = measurement("athena_frequency =")?;
    let gain = measurement("athena_gain =")?;
    let phase = measurement("athena_phase =")?;
    if (frequency / expected_frequency - 1.0).abs() > 1e-9
        || !(0.0..=1.00000001).contains(&gain)
        || !(-90.00000001..=0.00000001).contains(&phase)
    {
        return Err(failed());
    }
    Ok((frequency, gain, phase))
}

fn unavailable() -> EngineError {
    EngineError::new(
        "ngspice_unavailable",
        "An ngspice installation was not found in the supported system locations.",
    )
}

fn failed() -> EngineError {
    EngineError::new(
        "ngspice_invalid_result",
        "ngspice did not return one valid RC frequency measurement.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an installed ngspice or a verified test package binary"]
    async fn real_cutoff_frequency() {
        let program = std::env::var_os("ATHENA_TEST_NGSPICE")
            .map(PathBuf::from)
            .or_else(installed)
            .expect("ngspice test binary");
        let input = RcInput {
            resistance_ohms: 1000.0,
            capacitance_farads: 1e-6,
            frequency_hz: 1.0 / (2.0 * std::f64::consts::PI * 0.001),
        };
        let result = simulate(
            &program,
            input,
            netlist(input).unwrap(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!((result.gain_volts_per_volt - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-8);
        assert!((result.phase_degrees + 45.0).abs() < 1e-8);
        println!("{}", serde_json::to_string(&result).unwrap());
    }

    #[test]
    fn rejects_invalid_inputs_and_missing_or_duplicate_measurements() {
        assert_eq!(
            netlist(RcInput {
                resistance_ohms: f64::INFINITY,
                capacitance_farads: 1e-6,
                frequency_hz: 100.0,
            })
            .unwrap_err()
            .code,
            "invalid_rc_parameters"
        );
        let measurement = b"athena_frequency = 1e2\nathena_gain = 0.85\nathena_phase = -32\n";
        assert_eq!(
            measurements(measurement, 100.0).unwrap(),
            (100.0, 0.85, -32.0)
        );
        assert!(measurements(measurement, 50.0).is_err());
        assert!(measurements(&[measurement.as_slice(), measurement].concat(), 100.0).is_err());
        assert!(measurements(b"athena_frequency = 1e2", 100.0).is_err());
    }
}
