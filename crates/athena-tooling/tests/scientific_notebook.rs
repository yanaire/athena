#![forbid(unsafe_code)]
use athena_core::{
    surface::VerificationLevel,
    v040::{ArtifactRef, KernelRuntimeKind},
};
use athena_tooling::notebook::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
use std::path::Path;
use std::{sync::OnceLock, thread, time::Duration};
use tokio_util::sync::CancellationToken;
const TIME: Duration = Duration::from_secs(20);
const SEED: u32 = 1729;
struct Live {
    session: PythonKernelSession,
    root: tempfile::TempDir,
}
fn live(packages: &[&str]) -> Option<Live> {
    // This is the package-aware probe underlying discover_python_kernels().
    static PROBE: OnceLock<Vec<PythonEnvironment>> = OnceLock::new();
    let environments = PROBE.get_or_init(discover_python_environments);
    let Some(env) = environments.iter().find(|env| {
        packages
            .iter()
            .all(|p| env.environment.package_versions.contains_key(*p))
    }) else {
        let reason = format!("no local Unix Python kernel with required packages {packages:?}");
        assert!(
            std::env::var("ATHENA_REQUIRE_LIVE_SCIENCE").is_err(),
            "{reason}"
        );
        eprintln!("SKIPPED (minimal runner lacks notebook kernel): {reason}");
        return None;
    };
    assert_eq!(env.kernel.runtime_kind, KernelRuntimeKind::LocalPython);
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let session = PythonKernelSession::start(&env.kernel, "emg", root.path(), SEED).unwrap();
    Some(Live { session, root })
}
fn execute(k: &mut PythonKernelSession, code: &str) -> CellExecution {
    let run = k
        .execute_cell(code, TIME, CancellationToken::new())
        .unwrap();
    for output in &run.outputs {
        if let CellOutput::Error {
            name,
            message,
            traceback,
            ..
        } = output
        {
            panic!("{name} {message} {traceback:?}");
        }
        assert_eq!(
            output.sha256(),
            format!("{:x}", Sha256::digest(output.artifact_bytes().unwrap()))
        );
    }
    run
}
fn result(run: &CellExecution) -> &str {
    run.outputs
        .iter()
        .find_map(|o| match o {
            CellOutput::Text {
                stream: Stream::Result,
                text,
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn numpy_numerical_analysis() {
    let Some(mut f) = live(&["numpy"]) else {
        return;
    };
    let r=execute(&mut f.session,"import numpy as np\na=np.array([[3.,1.],[1.,3.]])\n[np.linalg.eigvalsh(a).tolist(),np.linalg.solve(a,[5,7]).tolist()]");
    let values: Vec<Vec<f64>> = serde_json::from_str(result(&r)).unwrap();
    for (row, expected) in values.iter().zip([[2., 4.], [1., 2.]]) {
        for (x, y) in row.iter().zip(expected) {
            assert!((x - y).abs() < 1e-12);
        }
    }
    assert_eq!(values.len(), 2);
    println!("NumPy eigenvalues and solve {values:?}");
}

#[test]
fn scipy_signal_filtering() {
    let Some(mut f) = live(&["numpy", "scipy"]) else {
        return;
    };
    let r = execute(
        &mut f.session,
        r#"import numpy as np
from scipy.signal import butter, filtfilt
t=np.arange(2000)/1000
clean=np.sin(2*np.pi*15*t)
noisy=clean+0.7*np.sin(2*np.pi*180*t)+np.random.normal(0,0.1,t.size)
b,a=butter(4,45,fs=1000)
filtered=filtfilt(b,a,noisy)
def snr(x):
    return 10*np.log10(np.mean(clean**2)/np.mean((x-clean)**2))
[float(snr(noisy)),float(snr(filtered))]"#,
    );
    let [before, after]: [f64; 2] = serde_json::from_str(result(&r)).unwrap();
    assert!(after > before + 15.0);
    println!("SciPy SNR {before:.6} -> {after:.6} dB");
}

#[test]
fn matplotlib_png() {
    let Some(mut f) = live(&["matplotlib", "numpy"]) else {
        return;
    };
    let r=execute(&mut f.session,"import matplotlib.pyplot as plt\nplt.plot([0,1,2],[1,3,2])\nplt.title('Measured signal'); plt.show()");
    let png = r
        .outputs
        .iter()
        .find(|o| matches!(o, CellOutput::ImagePngBase64 { .. }))
        .expect("Agg PNG");
    let bytes = png.artifact_bytes().unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    println!(
        "Matplotlib {}x{} PNG {} bytes SHA-256 {}",
        info.width,
        info.height,
        bytes.len(),
        png.sha256()
    );
    assert!(info.width > 0 && info.height > 0);
    let mut doc = NotebookDocument::new(
        "emg",
        "plot",
        vec![NotebookCell::new("figure", CellKind::Code, "plt.show()")],
    );
    doc.record_execution("figure", r).unwrap();
    assert_eq!(
        NotebookDocument::from_ipynb(&doc.to_ipynb().unwrap(), "emg", "plot").unwrap(),
        doc
    );
}

#[test]
fn pandas_table() {
    let Some(mut f) = live(&["pandas"]) else {
        return;
    };
    let r=execute(&mut f.session,"import pandas as pd\ndf=pd.DataFrame({'group':['A','B','A'],'value':[2,7,4]})\ndf.groupby('group').agg({'value':['mean','sum']})");
    let CellOutput::TableJson { table, .. } = &r.outputs[0] else {
        panic!("Expected DataFrame")
    };
    assert_eq!(table.index, json!(["A", "B"]).as_array().unwrap().clone());
    assert_eq!(
        json!(table.columns),
        json!([["value", "mean"], ["value", "sum"]])
    );
    assert_eq!(json!(table.data), json!([[3.0, 6], [7.0, 7]]));
    println!(
        "Pandas split table {}",
        serde_json::to_string(table).unwrap()
    );
}

#[test]
fn restart_clears_namespace_and_count() {
    let Some(mut f) = live(&[]) else { return };
    let r=execute(&mut f.session,"import os\nx=41\nprint(os.getcwd())\nassert os.environ['MPLBACKEND']=='Agg'\nassert 'CODEX_HOME' not in os.environ\nx+1");
    assert_eq!(result(&r), "42");
    assert!(r.outputs.iter().any(
        |o| matches!(o,CellOutput::Text{text,..} if text.trim()==f.root.path().to_str().unwrap())
    ));
    assert_eq!(execute(&mut f.session, "x").execution_count, 2);
    let old = f.session.process_id().unwrap();
    f.session.restart().unwrap();
    assert_ne!(f.session.process_id(), Some(old));
    #[cfg(target_os = "linux")]
    assert!(!Path::new(&format!("/proc/{old}")).exists());
    let r = execute(&mut f.session, "'x' in globals()");
    assert_eq!((r.execution_count, result(&r)), (1, "False"));
    println!("Restart cleared x and reset execution count to 1");
}

#[test]
fn cancellation_deadline_and_reap() {
    let Some(mut f) = live(&[]) else { return };
    #[cfg(target_os = "linux")]
    let old = f.session.process_id().unwrap();
    let handle = f.session.interrupt_handle();
    let err=f.session.execute_streaming("import time,signal,os\nsignal.signal(signal.SIGINT,signal.SIG_IGN)\nos.write(2,b'running')\ntime.sleep(60)",TIME,CancellationToken::new(),|stream,text|{
        if stream==Stream::Stderr && text=="running"{handle.interrupt();}
    }).unwrap_err();
    assert_eq!(err.code, "cancelled");
    #[cfg(target_os = "linux")]
    assert!(!Path::new(&format!("/proc/{old}")).exists());
    assert_eq!(execute(&mut f.session, "2+3").execution_count, 1);
    let token = CancellationToken::new();
    let trigger = token.clone();
    let cancel = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        trigger.cancel();
    });
    assert_eq!(
        f.session
            .execute_cell("import time;time.sleep(60)", TIME, token)
            .unwrap_err()
            .code,
        "cancelled"
    );
    cancel.join().unwrap();
    f.session.restart().unwrap();
    let err = f
        .session
        .execute_cell(
            "import time;time.sleep(60)",
            Duration::from_millis(100),
            CancellationToken::new(),
        )
        .unwrap_err();
    assert_eq!(err.code, "tool_timeout");
    assert_eq!(
        f.session
            .execute_cell("print('x'*3000000)", TIME, CancellationToken::new())
            .unwrap_err()
            .code,
        "tool_output_limit"
    );
    #[cfg(target_os = "linux")]
    {
        let r = f
            .session
            .execute_cell("x=bytearray(2**31)", TIME, CancellationToken::new())
            .unwrap();
        assert!(matches!(&r.outputs[0],CellOutput::Error{name,..} if name=="MemoryError"));
    }
    #[cfg(target_os = "linux")]
    let pid = f.session.process_id().unwrap();
    drop(f);
    #[cfg(target_os = "linux")]
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
}

#[test]
fn reproducible_ipynb_and_live_variables() {
    let Some(mut f) = live(&["numpy", "scipy"]) else {
        return;
    };
    let source="import numpy as np\nfrom scipy import fft\nx=np.random.randn(16)\nfft.rfft(x).tobytes().hex()";
    let mut doc = NotebookDocument::new(
        "emg",
        "replicate",
        vec![
            NotebookCell::new("intro", CellKind::Markdown, "# Spectrum"),
            NotebookCell::new("fft", CellKind::Code, source),
        ],
    );
    let data = b"trial\nA\n";
    std::fs::write(f.root.path().join("trial.csv"), data).unwrap();
    let hash = format!("{:x}", Sha256::digest(data));
    doc.current.dataset_refs.push(ArtifactRef {
        project_id: "emg".into(),
        artifact_id: "trial".into(),
        version: 1,
        sha256: hash.clone(),
        media_type: "text/csv".into(),
        size_bytes: data.len() as u64,
        verification_level: VerificationLevel::IntegrityVerified,
    });
    f.session
        .execute_document_cell(&mut doc, "fft", TIME, CancellationToken::new())
        .unwrap();
    let outputs = doc.current.cells[1].outputs.clone();
    assert!(
        matches!(&outputs[..],[CellOutput::Text{stream:Stream::Result,text,..}] if text.len()==290)
    );
    let vars = f.session.inspect_variables().unwrap();
    let array = vars.iter().find(|v| v.name == "x").unwrap();
    assert_eq!(array.type_name, "ndarray");
    assert_eq!(array.shape.as_deref(), Some([16].as_slice()));
    f.session.restart().unwrap();
    f.session
        .execute_document_cell(&mut doc, "fft", TIME, CancellationToken::new())
        .unwrap();
    assert_eq!(outputs, doc.current.cells[1].outputs);
    let repro = &doc.current.reproducibility;
    assert_eq!(repro.seed, SEED);
    assert_eq!(repro.dataset_digest, hash);
    assert_eq!(
        repro.package_versions,
        f.session.environment().package_versions
    );
    assert_eq!(repro.python_version, f.session.environment().python_version);
    assert_eq!(repro.cell_execution_order[0].cell_id, "fft");
    assert_eq!(repro.output_artifact_digests, [outputs[0].sha256()]);
    assert_eq!(
        doc.current.cells[1].artifact_refs[0].sha256,
        outputs[0].sha256()
    );
    let nb = doc.to_ipynb().unwrap();
    assert_eq!(nb["nbformat"], 4);
    assert_eq!(
        doc,
        NotebookDocument::from_ipynb(&nb, "emg", "replicate").unwrap()
    );
    assert!(NotebookDocument::from_ipynb(&nb, "foreign", "replicate").is_err());
    assert_eq!(doc.history.len(), 2);
    println!(
        "Seed {SEED} FFT bit-identical SHA-256 {}; x ndarray [16]; ipynb v4 retained {} snapshots",
        outputs[0].sha256(),
        doc.history.len()
    );
}

#[test]
fn ipynb_model_and_reproducibility_round_trip_without_kernel() {
    let plain: Value = json!({"nbformat":4,"nbformat_minor":2,"metadata":{},"cells":[{"cell_type":"code","metadata":{},"source":["a=1\n","a"],"execution_count":1,"outputs":[{"output_type":"execute_result","execution_count":1,"metadata":{},"data":{"text/plain":["1"]}}]}]});
    let imported = NotebookDocument::from_ipynb(&plain, "emg", "plain").unwrap();
    assert_eq!(imported.current.cells[0].source, "a=1\na");
    let mut doc = imported;
    let outputs = doc.current.cells[0].outputs.clone();
    let digest = outputs[0].sha256().to_owned();
    doc.record_execution(
        "cell-0",
        CellExecution {
            execution_count: 1,
            seed: SEED,
            environment: Environment {
                python_version: "3.12".into(),
                package_versions: Default::default(),
            },
            outputs,
        },
    )
    .unwrap();
    let nb = doc.to_ipynb().unwrap();
    assert_eq!(nb["nbformat"], 4);
    assert_eq!(doc.history.len(), 1);
    assert_eq!(doc.current.reproducibility.seed, SEED);
    assert_eq!(
        doc.current.reproducibility.output_artifact_digests,
        [digest]
    );
    assert_eq!(
        doc,
        NotebookDocument::from_ipynb(&nb, "emg", "plain").unwrap()
    );
    assert!(NotebookDocument::from_ipynb(&nb, "foreign", "plain").is_err());
}
