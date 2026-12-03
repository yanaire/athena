//! Runs only Athena's typed RC circuit. Netlist directives and output paths are host-owned.
use super::{local, read_local_file, Artifact, Execution, ExecutionReceipt, Outcome};
use crate::io_error;
use athena_core::{engineering::Verification, EngineError};
use serde_json::json;
use std::{f64::consts::PI, fmt::Write as _, fs, path::Path};

fn invalid() -> EngineError {
    EngineError::new(
        "ngspice_invalid_result",
        "ngspice did not produce a complete, finite RC analysis.",
    )
}

pub(super) async fn execute(
    adapter: &local::Installed,
    request: Execution<'_>,
    receipt: &mut Option<ExecutionReceipt>,
) -> Result<Outcome, EngineError> {
    let params = request.parameters;
    let tool = request.tool;
    let resistance = params["resistanceOhms"].as_f64().ok_or_else(invalid)?;
    let capacitance = params["capacitanceFarads"].as_f64().ok_or_else(invalid)?;
    let tau = resistance * capacitance;
    let cutoff = 1.0 / (2.0 * PI * tau);
    let rise = tau * 1e-5;
    let deck = format!(
            "Athena RC low-pass\nVinput in 0 DC 0 AC 1 PULSE(0 1 0 {rise:.16e} {rise:.16e} {pulse:.16e} {period:.16e})\nR1 in out {resistance:.16e}\nC1 out 0 {capacitance:.16e}\n.control\nset wr_singlescale\nset wr_vecnames\nset numdgt=15\nac dec 32 {start:.16e} {stop:.16e}\nlet gain = mag(v(out))\nlet phase = 180 / pi * ph(v(out))\nwrdata ac.dat gain phase\ntran {step:.16e} {end:.16e}\nwrdata transient.dat v(out)\ndc Vinput 0 1 0.1\nwrdata dc.dat v(out)\nop\nprint v(out)\nquit\n.endc\n.end\n",
            pulse=16.0*tau,period=32.0*tau,start=cutoff/100.0,stop=cutoff*100.0,step=tau/100.0,end=8.0*tau,
        );
    let work = tempfile::Builder::new()
        .prefix("athena-ngspice-")
        .tempdir()
        .map_err(io_error)?;
    fs::write(work.path().join("rc.cir"), &deck).map_err(io_error)?;
    let output = adapter
        .run(work.path(), &["-n", "-b", "rc.cir"], &request, receipt)
        .await?;
    if output.code() != 0 {
        return Err(invalid());
    }
    let ac = rows::<3>(work.path(), "ac.dat")?;
    let transient = rows::<2>(work.path(), "transient.dat")?;
    let dc = rows::<2>(work.path(), "dc.dat")?;
    if !(128..=130).contains(&ac.len())
        || !(700..=2000).contains(&transient.len())
        || dc.len() != 11
        || (ac[0][0] / cutoff - 0.01).abs() > 1e-10
        || (ac.last().ok_or_else(invalid)?[0] / cutoff - 100.0).abs() > 1e-6
        || transient[0][0] != 0.0
        || (transient.last().ok_or_else(invalid)?[0] / tau - 8.0).abs() > 1e-8
    {
        return Err(invalid());
    }
    let gain_error = maximum(
        ac.iter()
            .map(|&[f, gain, _]| gain - 1.0 / (1.0 + (f / cutoff).powi(2)).sqrt()),
    );
    let phase_error = maximum(
        ac.iter()
            .map(|&[f, _, phase]| phase + (f / cutoff).atan().to_degrees()),
    );
    let transient_error = maximum(
        transient
            .iter()
            .map(|&[time, v]| v - (1.0 - (-time / tau).exp())),
    );
    let dc_error = maximum(dc.iter().map(|&[source, v]| v - source));
    let stdout = std::str::from_utf8(&output.stdout).map_err(|_| invalid())?;
    let op = stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("v(out) ="))
        .map(|s| s.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| invalid())?;
    let [operating_point] = op.as_slice() else {
        return Err(invalid());
    };
    if !operating_point.is_finite() {
        return Err(invalid());
    }
    let check = |metric: &str, actual: f64, limit: f64| Verification {
        metric: metric.into(),
        actual,
        expected: 0.0,
        absolute_tolerance: limit,
        passed: actual.abs() <= limit,
    };
    let verification = vec![
        check("AC gain maximum error", gain_error, 1e-8),
        check("AC phase maximum error (degrees)", phase_error, 1e-7),
        check("transient maximum error (V)", transient_error, 2e-4),
        check("DC sweep maximum error (V)", dc_error, 1e-8),
        check("DC operating point (V)", *operating_point, 1e-8),
    ];
    let mut bode = String::from("frequency_hz,gain_v_per_v,magnitude_db,phase_degrees\n");
    for [f, gain, phase] in &ac {
        if *gain <= 0.0 {
            return Err(invalid());
        }
        writeln!(
            bode,
            "{f:.15e},{gain:.15e},{:.15e},{phase:.15e}",
            20.0 * gain.log10()
        )
        .expect("write to String");
    }
    let files = [
        bode.into_bytes(),
        csv("time_s,output_v", &transient),
        csv("input_v,output_v", &dc),
        deck.into_bytes(),
    ];
    Ok(Outcome {
        data: json!({"cutoffHz":cutoff,"timeConstantSeconds":tau,"acPoints":ac.len(),"transientPoints":transient.len(),
                "dcPoints":dc.len(),"operatingPointVolts":operating_point}),
        verification,
        files: tool
            .outputs
            .iter()
            .cloned()
            .zip(files)
            .map(|(file, bytes)| Artifact { file, bytes })
            .collect(),
        log: output.log(),
        receipt: output.receipt,
    })
}

fn rows<const N: usize>(root: &Path, name: &str) -> Result<Vec<[f64; N]>, EngineError> {
    let bytes = read_local_file(root, name, 1 << 20)?;
    let data = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
    let mut previous = None;
    let mut rows = Vec::new();
    for line in data.lines().skip(1) {
        let values = line
            .split_whitespace()
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| invalid())?;
        let row: [f64; N] = values.try_into().map_err(|_| invalid())?;
        if row.iter().any(|n| !n.is_finite())
            || previous.is_some_and(|previous| row[0] <= previous)
            || rows.len() >= 2_000
        {
            return Err(invalid());
        }
        previous = Some(row[0]);
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(invalid());
    }
    Ok(rows)
}

fn maximum(values: impl Iterator<Item = f64>) -> f64 {
    values.map(f64::abs).fold(0.0, f64::max)
}

fn csv(header: &str, rows: &[[f64; 2]]) -> Vec<u8> {
    let mut text = format!("{header}\n");
    for [x, y] in rows {
        writeln!(text, "{x:.15e},{y:.15e}").expect("write to String");
    }
    text.into_bytes()
}
