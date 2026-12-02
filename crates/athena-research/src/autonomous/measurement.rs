//! Fixed ideal-RC response sweep, using the same bounded native launcher as
//! engineering tools. Only validated numeric component values reach the process.
use super::*;
use athena_runtime::engineering::{policy::ResourceLimits, process};
use athena_storage::{publication::Publication, DesktopStore};
use serde_json::json;
use std::path::Path;

const SWEEP: &str = r#"BEGIN {
    tau = (2 * atan2(0, -1)) * (r * c)
    print "frequency_hz,power_gain"
    for (i = -8; i <= 8; i++) {
        frequency = (1/tau) * 2^i
        x = tau * frequency
        printf "%.17g,%.17g\n", frequency, 1/(1 + x*x)
    }
}"#;

pub(super) struct RcSweep<'a> {
    pub store: &'a DesktopStore,
    pub scope: MissionScope,
}

fn half_power(trace: &str) -> Result<f64> {
    let bad = || invalid("Invalid ideal-RC response trace.");
    let mut lines = trace.lines();
    if lines.next() != Some("frequency_hz,power_gain") {
        return Err(bad());
    }
    let mut crossing = None;
    let (mut last_hz, mut last_gain) = (0.0, 1.0);
    let mut count = 0;
    for line in lines {
        let (hz, gain) = line.split_once(',').ok_or_else(bad)?;
        let hz: f64 = hz.parse().map_err(|_| bad())?;
        let gain: f64 = gain.parse().map_err(|_| bad())?;
        if !(hz.is_finite() && hz > last_hz && gain > 0.0 && gain < last_gain) {
            return Err(bad());
        }
        if (gain - 0.5).abs() < 1e-12 && crossing.replace(hz).is_some() {
            return Err(bad());
        }
        (last_hz, last_gain) = (hz, gain);
        count += 1;
    }
    crossing.filter(|_| count == 17).ok_or_else(bad)
}

#[async_trait::async_trait]
impl RcCutoffTool for RcSweep<'_> {
    async fn measure_hz(
        &self,
        parameters: RcParameters,
        candidate: &str,
        cancel: &CancellationToken,
    ) -> Result<f64> {
        let work =
            tempfile::tempdir().map_err(|_| invalid("Cannot open the RC tool workspace."))?;
        let resistance = format!("r={:.17e}", parameters.resistance_ohm);
        let capacitance = format!("c={:.17e}", parameters.capacitance_f);
        let output = process::execute(
            "ideal-rc-response",
            Path::new("/usr/bin/awk"),
            &["-v", &resistance, "-v", &capacitance, SWEEP],
            work.path(),
            ResourceLimits {
                timeout: Duration::from_secs(5),
                max_stream_bytes: 4096,
            },
            cancel,
        )
        .await?;
        if cancel.is_cancelled() || output.receipt.cancelled {
            return Err(cancelled());
        }
        if output.receipt.exit_code != Some(0)
            || !output.receipt.streams_complete
            || output.receipt.timed_out
        {
            return Err(invalid("The native RC measurement did not complete."));
        }
        let trace =
            std::str::from_utf8(&output.stdout).map_err(|_| invalid("Invalid tool output."))?;
        let cutoff = half_power(trace)?;
        let bytes = serde_json::to_vec(&json!({
            "method": "Ideal RC half-power frequency sweep", "parameters": parameters,
            "candidate_sha256": candidate, "cutoff_hz": cutoff, "trace_csv": trace,
            "execution": output.receipt,
        }))
        .map_err(|_| invalid("Cannot encode RC receipt."))?;
        let name = self.scope.measurement_name(candidate);
        if !self.store.publish_initial_unless(
            &self.scope.project,
            Publication {
                name: &name,
                media_type: "application/json",
                bytes: &bytes,
            },
            &name,
        )? {
            return Err(invalid("A measurement already exists for this proposal."));
        }
        Ok(cutoff)
    }
}
