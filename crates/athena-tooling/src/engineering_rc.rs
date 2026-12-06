//! Fixed, typed RC analyses run by the host-selected ngspice executable.
use crate::{
    analysis::bounded_stream, cancelled, digest, engineering::installed, io_error, timeout,
};
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    f64::consts::{FRAC_1_SQRT_2, TAU},
    fmt::Write as _,
    fs::{self, File},
    io::{self, Read},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

pub const RESISTANCE_OHMS_BOUNDS: RangeInclusive<f64> = 1.0..=1e9;
pub const CAPACITANCE_FARADS_BOUNDS: RangeInclusive<f64> = 1e-12..=1.0;
pub const STEP_VOLTAGE_V_BOUNDS: RangeInclusive<f64> = 1e-6..=1e3;
pub const AC_POINTS_PER_DECADE_BOUNDS: RangeInclusive<u32> = 10..=200;
pub const TRANSIENT_POINTS_BOUNDS: RangeInclusive<u32> = 100..=2000;
pub const DEFAULT_STEP_VOLTAGE_V: f64 = 1.0;
pub const DEFAULT_AC_POINTS_PER_DECADE: u32 = 100;
pub const DEFAULT_TRANSIENT_POINTS: u32 = 1000;

const NETLIST_FILE: &str = "rc.cir";
const MAX_STREAM_BYTES: usize = 64 << 10;
const MAX_DATA_BYTES: u64 = 256 << 10;
const MAX_PROGRAM_BYTES: u64 = 128 << 20;

const fn default_step_voltage_v() -> f64 {
    DEFAULT_STEP_VOLTAGE_V
}

const fn default_ac_points_per_decade() -> u32 {
    DEFAULT_AC_POINTS_PER_DECADE
}

const fn default_transient_points() -> u32 {
    DEFAULT_TRANSIENT_POINTS
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RcAnalysisInput {
    pub resistance_ohms: f64,
    pub capacitance_farads: f64,
    #[serde(default = "default_step_voltage_v")]
    pub step_voltage_v: f64,
    #[serde(default = "default_ac_points_per_decade")]
    pub ac_points_per_decade: u32,
    #[serde(default = "default_transient_points")]
    pub transient_points: u32,
}

impl Default for RcAnalysisInput {
    fn default() -> Self {
        Self {
            resistance_ohms: 1e3,
            capacitance_farads: 1e-6,
            step_voltage_v: DEFAULT_STEP_VOLTAGE_V,
            ac_points_per_decade: DEFAULT_AC_POINTS_PER_DECADE,
            transient_points: DEFAULT_TRANSIENT_POINTS,
        }
    }
}

impl RcAnalysisInput {
    pub fn validate(&self) -> Result<(), EngineError> {
        if RESISTANCE_OHMS_BOUNDS.contains(&self.resistance_ohms)
            && CAPACITANCE_FARADS_BOUNDS.contains(&self.capacitance_farads)
            && STEP_VOLTAGE_V_BOUNDS.contains(&self.step_voltage_v)
            && AC_POINTS_PER_DECADE_BOUNDS.contains(&self.ac_points_per_decade)
            && TRANSIENT_POINTS_BOUNDS.contains(&self.transient_points)
        {
            return Ok(());
        }
        Err(EngineError::new(
            "invalid_rc_parameters",
            "Use 1–1e9 Ω, 1e-12–1 F, 1e-6–1e3 V, 10–200 AC points per decade, and 100–2000 transient points.",
        ))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AcSample {
    pub frequency_hz: f64,
    pub gain_v_per_v: f64,
    pub phase_deg: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TransientSample {
    pub time_s: f64,
    pub v_out_v: f64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RcFilterSimulation {
    pub input: RcAnalysisInput,
    pub theoretical_cutoff_hz: f64,
    pub measured_cutoff_hz: f64,
    pub theoretical_tau_s: f64,
    pub measured_tau_s: f64,
    pub theoretical_rise_time_s: f64,
    pub measured_rise_time_s: f64,
    pub gain_at_theoretical_cutoff_v_per_v: f64,
    pub phase_at_theoretical_cutoff_deg: f64,
    pub ac_samples: Vec<AcSample>,
    pub transient_samples: Vec<TransientSample>,
    pub program_sha256: String,
    pub netlist: String,
    pub netlist_sha256: String,
    pub stdout_sha256: String,
    pub stderr_sha256: String,
}

pub fn ngspice_available() -> bool {
    installed_program().is_some()
}

fn installed_program() -> Option<PathBuf> {
    let program = installed()?;
    #[cfg(unix)]
    if !has_program_access(&program) {
        // Both supported systems also search /usr/local when the preferred install is unusable.
        let alternate = fs::canonicalize("/usr/local/bin/ngspice").ok()?;
        return (alternate.is_file() && has_program_access(&alternate)).then_some(alternate);
    }
    Some(program)
}

#[cfg(unix)]
fn has_program_access(path: &Path) -> bool {
    use rustix::fs::{accessat, Access, AtFlags, CWD};

    accessat(
        CWD,
        path,
        Access::READ_OK | Access::EXEC_OK,
        AtFlags::EACCESS,
    )
    .is_ok()
}

pub async fn simulate_rc_filter(
    input: RcAnalysisInput,
    approved: bool,
    cancel: CancellationToken,
) -> Result<RcFilterSimulation, EngineError> {
    if !approved {
        return Err(EngineError::new(
            "process_approval_required",
            "Approve the local ngspice process for this simulation.",
        ));
    }
    input.validate()?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let program = installed_program().ok_or_else(unavailable)?;
    let mut executable = File::open(&program)
        .map_err(|_| unavailable())?
        .take(MAX_PROGRAM_BYTES + 1);
    let mut program_hash = Sha256::new();
    let bytes = io::copy(&mut executable, &mut program_hash).map_err(|_| unavailable())?;
    if !(1..=MAX_PROGRAM_BYTES).contains(&bytes) {
        return Err(unavailable());
    }
    let tau = input.resistance_ohms * input.capacitance_farads;
    let cutoff = 1.0 / (TAU * tau);
    let end_time = 5.0 * tau;
    let netlist = netlist(input, cutoff, tau);
    let mut builder = tempfile::Builder::new();
    builder.prefix("athena-ngspice-rc-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let work = builder.tempdir().map_err(io_error)?;
    fs::write(work.path().join(NETLIST_FILE), &netlist).map_err(io_error)?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let mut child = Command::new(program)
        .args(["-n", "-b", NETLIST_FILE])
        .current_dir(work.path())
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| unavailable())?;
    let stdout = child.stdout.take().ok_or_else(invalid)?;
    let stderr = child.stderr.take().ok_or_else(invalid)?;
    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        _ = tokio::time::sleep(Duration::from_secs(5)) => Err(timeout()),
        outcome = async {
            tokio::try_join!(
                async { child.wait().await.map_err(io_error) },
                bounded_stream(stdout, MAX_STREAM_BYTES),
                bounded_stream(stderr, MAX_STREAM_BYTES),
            )
        } => outcome,
    };
    let (status, stdout, stderr) = match outcome {
        Ok(success) => success,
        Err(error) => {
            let _ = child.kill().await;
            return Err(error);
        }
    };
    if !status.success() {
        return Err(invalid());
    }

    let ac_expected = (4 * input.ac_points_per_decade) as usize;
    let transient_expected = input.transient_points as usize;
    // ngspice may return one extra point when it includes both sweep endpoints.
    let ac = data_rows(
        work.path(),
        "ac.dat",
        ["frequency", "gain", "phase"],
        ac_expected + 1,
    )?;
    let transient = data_rows(
        work.path(),
        "transient.dat",
        ["time", "v(out)"],
        transient_expected,
    )?;
    let relative_error = |actual: f64, expected: f64| (actual / expected - 1.0).abs();
    if ac.len() < ac_expected
        || transient.len() != transient_expected
        || relative_error(ac[0][0], cutoff / 100.0) > 1e-8
        || relative_error(ac[ac.len() - 1][0], cutoff * 100.0) > 1e-8
        || transient[0] != [0.0, 0.0]
        || relative_error(transient[transient.len() - 1][0], end_time) > 1e-8
        || ac.iter().any(|&[_, gain, phase]| {
            !(0.0 < gain && gain <= 1.000_001 && (-90.000_001..=0.000_001).contains(&phase))
        })
        || transient
            .iter()
            .any(|&[_, v]| !(-1e-6..=1.000_001).contains(&(v / input.step_voltage_v)))
    {
        return Err(invalid());
    }

    let db = |gain: f64| 20.0 * gain.log10();
    let measured_cutoff_hz = interpolate(
        ac.iter().map(|&[freq, gain, _]| (db(gain), freq.ln())),
        db(FRAC_1_SQRT_2),
    )?
    .exp();
    let gain_at_theoretical_cutoff_v_per_v = interpolate(
        ac.iter().map(|&[freq, gain, _]| (freq.ln(), gain)),
        cutoff.ln(),
    )?;
    let phase_at_theoretical_cutoff_deg = interpolate(
        ac.iter().map(|&[freq, _, phase]| (freq.ln(), phase)),
        cutoff.ln(),
    )?;
    let crossing = |fraction| {
        interpolate(
            transient.iter().map(|&[time, voltage]| (voltage, time)),
            input.step_voltage_v * fraction,
        )
    };
    let measured_tau_s = crossing(1.0 - (-1.0_f64).exp())?;
    let measured_rise_time_s = crossing(0.9)? - crossing(0.1)?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    Ok(RcFilterSimulation {
        input,
        theoretical_cutoff_hz: cutoff,
        measured_cutoff_hz,
        theoretical_tau_s: tau,
        measured_tau_s,
        theoretical_rise_time_s: 9.0_f64.ln() * tau,
        measured_rise_time_s,
        gain_at_theoretical_cutoff_v_per_v,
        phase_at_theoretical_cutoff_deg,
        ac_samples: ac
            .into_iter()
            .map(|[frequency_hz, gain_v_per_v, phase_deg]| AcSample {
                frequency_hz,
                gain_v_per_v,
                phase_deg,
            })
            .collect(),
        transient_samples: transient
            .into_iter()
            .map(|[time_s, v_out_v]| TransientSample { time_s, v_out_v })
            .collect(),
        program_sha256: format!("{:x}", program_hash.finalize()),
        netlist_sha256: digest(netlist.as_bytes()),
        netlist,
        stdout_sha256: digest(&stdout),
        stderr_sha256: digest(&stderr),
    })
}

fn netlist(input: RcAnalysisInput, cutoff: f64, tau: f64) -> String {
    let end = 5.0 * tau;
    format!(
        "Athena RC low-pass\n\
        Vin in 0 DC 0 AC 1 PULSE(0 {voltage:.17e} 0 {edge:.17e} {edge:.17e} {pulse:.17e} {period:.17e})\n\
        R1 in out {resistance:.17e}\n\
        C1 out 0 {capacitance:.17e}\n\
        .control\n\
        set wr_singlescale\n\
        set wr_vecnames\n\
        set numdgt=15\n\
        ac dec {density} {start:.17e} {stop:.17e}\n\
        let gain = mag(v(out))\n\
        let phase = 180 / pi * ph(v(out))\n\
        wrdata ac.dat gain phase\n\
        tran {step:.17e} {end:.17e} 0 {step:.17e}\n\
        linearize v(out)\n\
        wrdata transient.dat v(out)\n\
        quit\n\
        .endc\n\
        .end\n",
        voltage = input.step_voltage_v,
        edge = tau * 1e-5,
        pulse = 16.0 * tau,
        period = 32.0 * tau,
        resistance = input.resistance_ohms,
        capacitance = input.capacitance_farads,
        density = input.ac_points_per_decade,
        start = cutoff / 100.0,
        stop = cutoff * 100.0,
        step = end / f64::from(input.transient_points - 1),
    )
}

fn data_rows<const N: usize>(
    dir: &Path,
    file: &str,
    header: [&str; N],
    limit: usize,
) -> Result<Vec<[f64; N]>, EngineError> {
    let path = dir.join(file);
    if !path.symlink_metadata().map_err(|_| invalid())?.is_file() {
        return Err(invalid());
    }
    let mut data = String::new();
    let len = File::open(path)
        .map_err(|_| invalid())?
        .take(MAX_DATA_BYTES + 1)
        .read_to_string(&mut data)
        .map_err(|_| invalid())?;
    if len as u64 > MAX_DATA_BYTES {
        return Err(invalid());
    }
    let mut lines = data.lines();
    if !lines
        .next()
        .is_some_and(|line| line.split_whitespace().eq(header))
    {
        return Err(invalid());
    }
    let mut rows = Vec::<[f64; N]>::new();
    for line in lines {
        let mut fields = line.split_whitespace();
        let mut row = [0.0; N];
        for value in &mut row {
            *value = fields
                .next()
                .and_then(|field| field.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .ok_or_else(invalid)?;
        }
        if fields.next().is_some()
            || rows.len() == limit
            || rows.last().is_some_and(|prev| prev[0] >= row[0])
        {
            return Err(invalid());
        }
        rows.push(row);
    }
    Ok(rows)
}

fn interpolate(
    mut samples: impl Iterator<Item = (f64, f64)>,
    target: f64,
) -> Result<f64, EngineError> {
    let (mut previous_x, mut previous_y) = samples.next().ok_or_else(invalid)?;
    if previous_x == target {
        return Ok(previous_y);
    }
    for (x, y) in samples {
        if (previous_x < target && target <= x) || (x <= target && target < previous_x) {
            return Ok(previous_y + (y - previous_y) * (target - previous_x) / (x - previous_x));
        }
        (previous_x, previous_y) = (x, y);
    }
    Err(invalid())
}

fn unavailable() -> EngineError {
    EngineError::new(
        "ngspice_unavailable",
        "An ngspice installation was not found in the supported system locations.",
    )
}

fn invalid() -> EngineError {
    EngineError::new(
        "ngspice_invalid_result",
        "ngspice did not produce complete, finite RC analysis data.",
    )
}

pub fn render_rc_svg(result: &RcFilterSimulation) -> String {
    let cutoff = result.theoretical_cutoff_hz;
    let tau = result.theoretical_tau_s;
    let voltage = result.input.step_voltage_v;
    let mut svg = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 840 680" width="840" height="680" role="img" aria-labelledby="title description">
<title id="title">RC low-pass simulation</title>
<desc id="description">ngspice AC magnitude, AC phase, and transient output voltage. Dashed guides mark the measured cutoff frequency and time constant.</desc>
<rect width="840" height="680" fill="#fff"/>
<g font-family="system-ui,sans-serif" fill="#182438">
<text x="28" y="36" font-size="24" font-weight="700">RC low-pass simulation</text>
"##,
    );
    writeln!(
        svg,
        r#"<text x="28" y="63" font-size="14">Measured cutoff {:.5e} Hz · time constant {:.5e} s · 10–90% rise {:.5e} s</text>"#,
        result.measured_cutoff_hz, result.measured_tau_s, result.measured_rise_time_s
    ).expect("write to String");

    let frequency_x = |frequency: f64| 100.0 + 175.0 * ((frequency / cutoff).log10() + 2.0);
    let frequency_ticks = [cutoff / 100.0, cutoff, cutoff * 100.0];
    let draw = |svg: &mut String,
                top: f64,
                label: &str,
                units: &str,
                x_ticks: [f64; 3],
                y_ticks: [f64; 3],
                reference_x: f64,
                points: &str| {
        writeln!(
            svg,
            r#"<text x="100" y="{}" font-size="15" font-weight="600">{label}</text>"#,
            top - 10.0
        )
        .expect("write to String");
        for (index, tick) in y_ticks.into_iter().enumerate() {
            let y = top + 52.0 * index as f64;
            let tick = if tick != 0.0 && tick.abs() < 0.001 {
                format!("{tick:.3e}")
            } else {
                format!("{tick:.4}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            };
            writeln!(svg, r##"<path d="M100 {y}H800" stroke="#d7e0ec"/><text x="92" y="{}" text-anchor="end" font-size="12">{tick}</text>"##, y + 4.0).expect("write to String");
        }
        for (index, tick) in x_ticks.into_iter().enumerate() {
            let x = 100.0 + 350.0 * index as f64;
            let tick = if tick == 0.0 {
                "0".into()
            } else {
                format!("{tick:.3e}")
            };
            writeln!(svg, r##"<path d="M{x} {top}v104" stroke="#d7e0ec"/><text x="{x}" y="{}" text-anchor="middle" font-size="12">{tick}</text>"##, top + 122.0).expect("write to String");
        }
        writeln!(svg, r##"<path d="M{reference_x:.2} {top}v104" stroke="#6b7790" stroke-dasharray="4 4"/><polyline fill="none" stroke="#1459a6" stroke-width="2" points="{points}"/><text x="450" y="{}" text-anchor="middle" font-size="12">{units}</text>"##, top + 140.0).expect("write to String");
    };

    let mut magnitude = String::new();
    let mut phase = String::new();
    for sample in &result.ac_samples {
        let x = frequency_x(sample.frequency_hz);
        let db = 20.0 * sample.gain_v_per_v.log10();
        write!(magnitude, "{x:.2},{:.2} ", 108.0 - 2.6 * db).expect("write to String");
        write!(
            phase,
            "{x:.2},{:.2} ",
            290.0 - 104.0 * sample.phase_deg / 90.0
        )
        .expect("write to String");
    }
    let mut transient = String::new();
    for sample in &result.transient_samples {
        let x = 100.0 + 140.0 * (sample.time_s / tau);
        let y = 472.0 + 104.0 * (1.0 - sample.v_out_v / voltage);
        write!(transient, "{x:.2},{y:.2} ").expect("write to String");
    }
    draw(
        &mut svg,
        108.0,
        "AC magnitude (dB)",
        "Frequency (Hz, log scale)",
        frequency_ticks,
        [0.0, -20.0, -40.0],
        frequency_x(result.measured_cutoff_hz),
        &magnitude,
    );
    draw(
        &mut svg,
        290.0,
        "AC phase (°)",
        "Frequency (Hz, log scale)",
        frequency_ticks,
        [0.0, -45.0, -90.0],
        frequency_x(result.measured_cutoff_hz),
        &phase,
    );
    draw(
        &mut svg,
        472.0,
        "Step response (V)",
        "Time (s)",
        [0.0, 2.5 * tau, 5.0 * tau],
        [voltage, 0.5 * voltage, 0.0],
        100.0 + 140.0 * (result.measured_tau_s / tau),
        &transient,
    );
    svg.push_str("</g>\n</svg>\n");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_validation_and_interpolation() {
        let input: RcAnalysisInput =
            serde_json::from_value(json!({"resistance_ohms": 1000.0, "capacitance_farads": 1e-6}))
                .unwrap();
        assert_eq!(input.step_voltage_v, DEFAULT_STEP_VOLTAGE_V);
        assert_eq!(input.ac_points_per_decade, DEFAULT_AC_POINTS_PER_DECADE);
        assert_eq!(input.transient_points, DEFAULT_TRANSIENT_POINTS);
        assert!(input.validate().is_ok());
        for invalid in [
            RcAnalysisInput {
                resistance_ohms: f64::NAN,
                ..input
            },
            RcAnalysisInput {
                capacitance_farads: f64::INFINITY,
                ..input
            },
            RcAnalysisInput {
                step_voltage_v: 0.0,
                ..input
            },
            RcAnalysisInput {
                ac_points_per_decade: 9,
                ..input
            },
            RcAnalysisInput {
                transient_points: 2001,
                ..input
            },
        ] {
            assert_eq!(
                invalid.validate().unwrap_err().code,
                "invalid_rc_parameters"
            );
        }
        assert!(serde_json::from_value::<RcAnalysisInput>(json!({
            "resistance_ohms": 1000.0, "capacitance_farads": 1e-6, "netlist": ".end"
        }))
        .is_err());
        assert_eq!(
            interpolate([(3.0, 5.0), (2.0, 7.0)].into_iter(), 2.5).unwrap(),
            6.0
        );
        assert!(interpolate([(3.0, 5.0), (2.0, 7.0)].into_iter(), 1.0).is_err());
    }

    #[tokio::test]
    async fn approval_and_cancellation_gate_execution() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let input = RcAnalysisInput::default();
        assert_eq!(
            simulate_rc_filter(input, false, cancel.clone())
                .await
                .unwrap_err()
                .code,
            "process_approval_required"
        );
        assert_eq!(
            simulate_rc_filter(input, true, cancel)
                .await
                .unwrap_err()
                .code,
            "cancelled"
        );
    }

    #[test]
    fn rejects_malformed_sample_data() {
        let work = tempfile::tempdir().unwrap();
        for invalid in [
            "invalid header\n0 1\n",
            "time v(out)\n0 1 2\n",
            "time v(out)\n0 NaN\n",
            "time v(out)\n1 0\n1 1\n",
            "time v(out)\n1 0\n2 1\n3 2\n",
        ] {
            fs::write(work.path().join("transient.dat"), invalid).unwrap();
            assert!(data_rows(work.path(), "transient.dat", ["time", "v(out)"], 2).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn program_requires_read_and_execute_access() {
        use std::os::unix::fs::PermissionsExt;

        let work = tempfile::tempdir().unwrap();
        let program = work.path().join("ngspice");
        fs::write(&program, b"ngspice").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!has_program_access(&program));
        if !rustix::process::geteuid().is_root() {
            fs::set_permissions(&program, fs::Permissions::from_mode(0o100)).unwrap();
            assert!(!has_program_access(&program));
        }
        fs::set_permissions(&program, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(has_program_access(&program));
    }

    #[tokio::test]
    #[ignore = "requires ngspice installed at a supported system path"]
    async fn real_ngspice_matches_rc_theory() {
        assert!(ngspice_available());
        for input in [
            RcAnalysisInput::default(),
            RcAnalysisInput {
                resistance_ohms: 1.0,
                capacitance_farads: 1e-12,
                step_voltage_v: 1e-6,
                ac_points_per_decade: 10,
                transient_points: 100,
            },
            RcAnalysisInput {
                resistance_ohms: 1e9,
                capacitance_farads: 1.0,
                step_voltage_v: 1e3,
                ac_points_per_decade: 200,
                transient_points: 2000,
            },
        ] {
            let result = simulate_rc_filter(input, true, CancellationToken::new())
                .await
                .unwrap();
            for (actual, expected) in [
                (result.measured_cutoff_hz, result.theoretical_cutoff_hz),
                (result.measured_tau_s, result.theoretical_tau_s),
                (result.measured_rise_time_s, result.theoretical_rise_time_s),
                (result.gain_at_theoretical_cutoff_v_per_v, FRAC_1_SQRT_2),
                (result.phase_at_theoretical_cutoff_deg, -45.0),
            ] {
                assert!(
                    (actual / expected - 1.0).abs() < 0.002,
                    "{actual} vs {expected}"
                );
            }
            assert_eq!(
                result.transient_samples.len(),
                input.transient_points as usize
            );
            assert_eq!(result.netlist_sha256, digest(result.netlist.as_bytes()));
            assert!([
                &result.program_sha256,
                &result.stdout_sha256,
                &result.stderr_sha256
            ]
            .into_iter()
            .all(|hash| hash.len() == 64));
            let svg = render_rc_svg(&result);
            assert_eq!(svg.matches("<polyline").count(), 3);
            assert!(!svg.contains("NaN") && !svg.contains("inf"));
            if input.step_voltage_v == 1e-6 {
                assert!(svg.contains(">1.000e-6</text>"));
                assert!(svg.contains(">5.000e-7</text>"));
            }
            assert_eq!(svg, render_rc_svg(&result));
        }
    }
}
