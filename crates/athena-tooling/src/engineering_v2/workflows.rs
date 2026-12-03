//! Fixed solver recipes. All command arguments originate in validated schemas.
use super::pipeline::*;
use athena_core::{v040::PermissionGrant, EngineError};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircuitInput {
    pub resistance: PhysicalQuantity,
    pub capacitance: PhysicalQuantity,
    pub inductance: Option<PhysicalQuantity>,
    pub start_frequency: PhysicalQuantity,
    pub stop_frequency: PhysicalQuantity,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalInput {
    pub sampling_rate: PhysicalQuantity,
    pub duration: PhysicalQuantity,
    pub amplitude: PhysicalQuantity,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CadInput {
    pub dimensions: [PhysicalQuantity; 3],
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MlInput {
    pub seed: u32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub enum Workflow {
    Circuit(CircuitInput),
    Biomedical(SignalInput),
    Cad(CadInput),
    MachineLearning(MlInput),
}

impl Workflow {
    pub fn id(&self) -> &'static str {
        match self {
            Self::Circuit(_) => "engineering_v2.circuit",
            Self::Biomedical(_) => "engineering_v2.biomedical",
            Self::Cad(_) => "engineering_v2.cad",
            Self::MachineLearning(_) => "engineering_v2.ml",
        }
    }

    /// System interpreter, packages and solver binaries required by this workflow.
    pub fn required_tools(&self) -> &'static [&'static str] {
        match self {
            Self::Circuit(_) => &["ngspice", "python3", "numpy", "matplotlib"],
            Self::Biomedical(_) => &["python3", "numpy", "scipy", "matplotlib"],
            Self::Cad(_) => &["python3", "numpy"],
            Self::MachineLearning(_) => &["python3", "numpy", "sklearn"],
        }
    }

    pub(super) fn validate(&self) -> Result<(), EngineError> {
        match self {
            Self::Circuit(input) => {
                input.parameters()?;
            }
            Self::Biomedical(input) => {
                input.parameters()?;
            }
            Self::Cad(input) => {
                input.millimeters()?;
            }
            Self::MachineLearning(_) => {}
        }
        Ok(())
    }
}

pub(super) struct Circuit {
    pub r: f64,
    pub c: f64,
    pub l: f64,
    pub start: f64,
    pub stop: f64,
    pub end_time: f64,
    pub step: f64,
}

impl CircuitInput {
    pub(super) fn parameters(&self) -> Result<Circuit, EngineError> {
        let r = self.resistance.positive_si(SiUnit::Ohm)?;
        let c = self.capacitance.positive_si(SiUnit::Farad)?;
        let l = self
            .inductance
            .map(|q| q.positive_si(SiUnit::Henry))
            .transpose()?
            .unwrap_or(0.);
        let start = self.start_frequency.positive_si(SiUnit::Hertz)?;
        let stop = self.stop_frequency.positive_si(SiUnit::Hertz)?;
        let decades = (stop / start).log10();
        // Bound coefficient magnitudes, solver precision and the number of transient samples.
        if !(0.1..=12.).contains(&decades)
            || [r, c, start, stop]
                .into_iter()
                .chain(self.inductance.map(|_| l))
                .any(|n| !(1e-15..=1e15).contains(&n))
        {
            return Err(invalid(
                "Sweep or component outside the supported numerical range.",
            ));
        }
        let tau = r * c;
        let (decay, resolution) = if l == 0. {
            (tau, tau)
        } else {
            let natural_time = (l * c).sqrt();
            let damping = tau / (2. * natural_time);
            if damping > 1. {
                let factor = damping + (damping * damping - 1.).sqrt();
                (natural_time * factor, natural_time / factor)
            } else {
                (natural_time / damping, natural_time)
            }
        };
        let end_time = 8. * decay;
        let step = resolution / 100.;
        if end_time / step > 50_000. {
            return Err(invalid("Transient would exceed the sample budget."));
        }
        Ok(Circuit {
            r,
            c,
            l,
            start,
            stop,
            end_time,
            step,
        })
    }
}

impl SignalInput {
    pub(super) fn parameters(&self) -> Result<(f64, usize, f64), EngineError> {
        let fs = self.sampling_rate.positive_si(SiUnit::Hertz)?;
        let duration = self.duration.positive_si(SiUnit::Second)?;
        let amplitude = self.amplitude.positive_si(SiUnit::Volt)?;
        if !(512.0..=4096.).contains(&fs)
            || fs.fract() != 0.
            || !(2.0..=12.).contains(&duration)
            || (fs * duration).fract() != 0.
            || !(1e-9..=1.).contains(&amplitude)
        {
            return Err(invalid(
                "Expected 512–4096 Hz, 2–12 seconds, whole samples and 1 nV–1 V.",
            ));
        }
        Ok((fs, (fs * duration) as usize, amplitude))
    }
}

impl CadInput {
    pub(super) fn millimeters(&self) -> Result<[f64; 3], EngineError> {
        let mut mm = [0.; 3];
        for (out, dim) in mm.iter_mut().zip(self.dimensions) {
            *out = dim.positive_si(SiUnit::Millimeter)? * 1000.;
            if !(1e-6..=1e9).contains(out) {
                return Err(invalid(
                    "Box dimensions exceed binary STL precision limits.",
                ));
            }
        }
        Ok(mm)
    }
}

pub async fn run_rc_rlc_circuit(
    runner: &EngineeringV2Runner,
    input: CircuitInput,
    grant: Option<&PermissionGrant>,
    cancel: &CancellationToken,
) -> Result<WorkflowResult, EngineError> {
    runner.run(Workflow::Circuit(input), grant, cancel).await
}
pub async fn run_biomedical_signal_pipeline(
    runner: &EngineeringV2Runner,
    input: SignalInput,
    grant: Option<&PermissionGrant>,
    cancel: &CancellationToken,
) -> Result<WorkflowResult, EngineError> {
    runner.run(Workflow::Biomedical(input), grant, cancel).await
}
pub async fn run_parametric_cad_verification(
    runner: &EngineeringV2Runner,
    input: CadInput,
    grant: Option<&PermissionGrant>,
    cancel: &CancellationToken,
) -> Result<WorkflowResult, EngineError> {
    runner.run(Workflow::Cad(input), grant, cancel).await
}
pub async fn run_reproducible_ml_pipeline(
    runner: &EngineeringV2Runner,
    input: MlInput,
    grant: Option<&PermissionGrant>,
    cancel: &CancellationToken,
) -> Result<WorkflowResult, EngineError> {
    runner
        .run(Workflow::MachineLearning(input), grant, cancel)
        .await
}

const BODE: &str = r#"
import numpy as np
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
hz, magnitude, phase = np.loadtxt('ac.dat').T
fig, (a, b) = plt.subplots(2, 1, sharex=True, layout='constrained')
a.semilogx(hz, 20*np.log10(magnitude))
b.semilogx(hz, np.degrees(phase))
a.set(ylabel='Gain (dB)', title='Capacitor voltage response')
b.set(xlabel='Frequency (Hz)', ylabel='Phase (degrees)')
fig.savefig('bode.png')
"#;

async fn circuit(
    job: &mut Job<'_>,
    work: &Path,
    input: CircuitInput,
) -> Result<Evidence, EngineError> {
    let p = input.parameters()?;
    let resistor_node = if p.l > 0. { "mid" } else { "out" };
    let inductor = if p.l > 0. {
        format!("L1 mid out {:.17e}\n", p.l)
    } else {
        String::new()
    };
    let deck = format!("Athena series low-pass\nVin in 0 DC 0 AC 1 PULSE(0 1 0 {rise:.17e} {rise:.17e} {hold:.17e} {period:.17e})\nR1 in {resistor_node} {r:.17e}\n{inductor}C1 out 0 {c:.17e}\n.control\nset numdgt=15\nset wr_singlescale\nac dec 80 {start:.17e} {stop:.17e}\nwrdata ac.dat mag(v(out)) ph(v(out))\ntran {step:.17e} {end:.17e}\nwrdata transient.dat v(out)\nquit\n.endc\n.end\n", r=p.r,c=p.c,start=p.start,stop=p.stop,step=p.step,end=p.end_time,rise=p.step*1e-4,hold=p.end_time*2.,period=p.end_time*4.);
    fs::write(work.join("circuit.cir"), deck).map_err(crate::io_error)?;
    // Batch file arguments use libc tmpfile() in /tmp, which is read-only here.
    // Both HOME and cwd are the fresh job directory; source only our fixed deck.
    fs::write(work.join(".spiceinit"), "source circuit.cir\n").map_err(crate::io_error)?;
    job.execute("ngspice", &["-b"], work).await?;
    job.execute("python3", &["-I", "-c", BODE], work).await?;
    Evidence::read(
        work,
        &["circuit.cir", "ac.dat", "transient.dat", "bode.png"],
    )
}

const SIGNAL: &str = r#"
import sys, json
import numpy as np
from scipy.signal import butter, filtfilt, welch, find_peaks
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
fs, n, amp = map(float, sys.argv[1:])
t = np.arange(int(n)) / fs
angle = 2*np.pi*t
clean = amp*((1+0.25*np.sin(2*angle))*np.sin(40*angle)+0.3*np.sin(60*angle))
raw = clean + amp*(1.2*np.sin(180*angle)+0.6*np.sin(220*angle))
b, a = butter(4, 85, fs=fs)
filtered = filtfilt(b, a, raw)
hz, power = welch(filtered, fs=fs, nperseg=int(fs))
snr = lambda y: float(10*np.log10(np.sum(clean**2)/np.sum((y-clean)**2)))
metrics = dict(rms_v=float(np.sqrt(np.mean(filtered**2))), snr_before_db=snr(raw),
               snr_after_db=snr(filtered), dominant_hz=float(hz[np.argmax(power)]),
               peak_count=len(find_peaks(filtered, height=amp*0.4)[0]))
with open('features.json', 'w') as f:
    json.dump(metrics, f, allow_nan=False, sort_keys=True)
np.savetxt('signal.csv', np.column_stack((t,raw,filtered)), delimiter=',',
           header='time_s,raw_v,filtered_v', comments='')
fig, (a,b) = plt.subplots(2,1,layout='constrained')
a.plot(t[:int(fs/4)], raw[:int(fs/4)]*1000, label='Noisy', alpha=0.5)
a.plot(t[:int(fs/4)], filtered[:int(fs/4)]*1000, label='Filtered')
a.set(xlabel='Time (s)', ylabel='Voltage (mV)', title='Synthetic EMG surrogate')
a.legend()
b.semilogy(hz, power)
b.set(xlabel='Frequency (Hz)', ylabel='Welch PSD (V²/Hz)')
fig.savefig('signal.png')
"#;

const BOX: &str = r#"
import struct, sys
import numpy as np
dims = np.array(sys.argv[1:], dtype=float)
vertices = dims*np.array([[0,0,0],[1,0,0],[1,1,0],[0,1,0],[0,0,1],[1,0,1],[1,1,1],[0,1,1]])
faces = [(0,3,2,1),(4,5,6,7),(0,1,5,4),(1,2,6,5),(2,3,7,6),(3,0,4,7)]
with open('box.stl', 'wb') as f:
    f.write(struct.pack('<80sI', b'Athena parametric box (mm)',12))
    for a,b,c,d in faces:
        for indices in ([a,b,c],[a,c,d]):
            p,q,r = vertices[indices]
            normal = np.cross(q-p, r-p)
            f.write(struct.pack('<12fH', *(normal/np.linalg.norm(normal)), *p, *q, *r, 0))
"#;

const IRIS: &str = include_str!("../plugins/python/iris.py");
const ML: &str = r#"
import json, runpy, sys
import numpy as np
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import accuracy_score, confusion_matrix, f1_score
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler
seed = int(sys.argv[1])
x,y,names,digest,train,val,test = runpy.run_path('iris.py')['dataset_split'](seed)
model = make_pipeline(StandardScaler(), LogisticRegression(random_state=seed,max_iter=1000))
model.fit(x[train], y[train])
scaler, classifier = model.steps[0][1], model.steps[1][1]
pred = model.predict(x[test])
def write(name, obj):
    with open(name, 'w') as f:
        json.dump(obj, f, sort_keys=True, allow_nan=False, separators=(',', ':'))
write('metrics.json', dict(seed=seed, accuracy=accuracy_score(y[test],pred),
      macro_f1=f1_score(y[test],pred,average='macro'), validation_accuracy=model.score(x[val], y[val])))
write('confusion.json', confusion_matrix(y[test], pred, labels=[0,1,2]).tolist())
write('evidence.json', dict(x=x.tolist(),y=y.tolist(), train=train.tolist(), validation=val.tolist(),
      test=test.tolist(), mean=scaler.mean_.tolist(), variance=scaler.var_.tolist(),
      fitted_samples=int(scaler.n_samples_seen_), predictions=pred.tolist(), dataset_sha256=digest,
      coefficients=classifier.coef_.tolist(), intercept=classifier.intercept_.tolist()))
"#;

pub(super) async fn solve(
    job: &mut Job<'_>,
    work: &Path,
    workflow: Workflow,
) -> Result<Evidence, EngineError> {
    match workflow {
        Workflow::Circuit(input) => circuit(job, work, input).await,
        Workflow::Biomedical(input) => {
            let (fs, n, a) = input.parameters()?;
            job.execute(
                "python3",
                &[
                    "-I",
                    "-c",
                    SIGNAL,
                    &fs.to_string(),
                    &n.to_string(),
                    &a.to_string(),
                ],
                work,
            )
            .await?;
            Evidence::read(work, &["features.json", "signal.csv", "signal.png"])
        }
        Workflow::Cad(input) => {
            let [x, y, z] = input.millimeters()?.map(|v| v.to_string());
            job.execute("python3", &["-I", "-c", BOX, &x, &y, &z], work)
                .await?;
            Evidence::read(work, &["box.stl"])
        }
        Workflow::MachineLearning(input) => {
            let mut first = None;
            for name in ["first", "repeat"] {
                let dir = work.join(name);
                fs::create_dir(&dir).map_err(crate::io_error)?;
                fs::write(dir.join("iris.py"), IRIS).map_err(crate::io_error)?;
                job.execute("python3", &["-I", "-c", ML, &input.seed.to_string()], &dir)
                    .await?;
                let evidence =
                    Evidence::read(&dir, &["metrics.json", "confusion.json", "evidence.json"])?;
                if first.as_ref().is_some_and(|prior| prior != &evidence) {
                    return Err(rejected("Seeded runs produced different output bytes."));
                }
                first = Some(evidence);
            }
            first.ok_or_else(|| rejected("Missing seeded run."))
        }
    }
}
