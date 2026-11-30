//! Reproducibility reports built only from pinned editions and completed tool calls.
use crate::{
    discovery::{bibliography, tex_text, Search},
    trial,
};
use athena_core::EngineError;
use athena_storage::DesktopStore;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, EngineError>;
fn io(_: std::io::Error) -> EngineError {
    EngineError::new(
        "manuscript_io",
        "Could not stage the manuscript in the selected directory.",
    )
}
fn invalid() -> EngineError {
    EngineError::new(
        "invalid_evidence",
        "The referenced source is unavailable for this report.",
    )
}
#[derive(Serialize)]
pub struct Rendered {
    pub directory: PathBuf,
    pub compiled: bool,
    pub provenance_sha256: String,
}
fn put(dir: &Path, files: &mut BTreeMap<String, Value>, name: &str, bytes: &[u8]) -> Result<()> {
    fs::write(dir.join(name), bytes).map_err(io)?;
    files.insert(
        name.to_owned(),
        json!({"sha256":format!("{:x}",Sha256::digest(bytes)),"bytes":bytes.len()}),
    );
    Ok(())
}
fn compile_tex(dir: &Path) -> Result<Vec<u8>> {
    let mut child = Command::new("tectonic")
        .args([
            "-X",
            "compile",
            "--only-cached",
            "--untrusted",
            "manuscript.tex",
        ])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| {
            EngineError::new(
                "compiler_unavailable",
                "Install Tectonic and its cached text bundle to compile this report.",
            )
        })?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => {
                return Err(EngineError::new(
                    "compile_failed",
                    "Tectonic failed. Check the cached TeX bundle.",
                ))
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(EngineError::new(
                    "compile_timeout",
                    "The compiler did not finish within its deadline.",
                ));
            }
        }
    }
    let path = dir.join("manuscript.pdf");
    let m = fs::symlink_metadata(&path).map_err(io)?;
    if !m.is_file() || m.len() > 8 * 1024 * 1024 {
        return Err(invalid());
    }
    let bytes = fs::read(path).map_err(io)?;
    if !bytes.starts_with(b"%PDF-") {
        return Err(invalid());
    }
    Ok(bytes)
}

pub fn render(
    store: &DesktopStore,
    project: &str,
    plan_version: u64,
    sources: &[(&str, u64)],
    parent: &Path,
    compile: bool,
) -> Result<Rendered> {
    if sources.len() > 16 {
        return Err(invalid());
    }
    let (plan, review) = trial::assess(store, project, plan_version)?;
    if !review.reproduced {
        return Err(EngineError::new(
            "reproduction_failed",
            "A manuscript requires matching completed measurements.",
        ));
    }
    let mut refs = Vec::new();
    let mut batches = Vec::new();
    for (name, version) in sources {
        if !name.starts_with("discovery-") {
            return Err(invalid());
        }
        let (r, data) = store.publication(project, name, *version)?;
        let parsed: Search = serde_json::from_slice(&data).map_err(|_| invalid())?;
        refs.push(r);
        batches.push(parsed);
    }
    let bib = bibliography(&batches);
    let out = tempfile::Builder::new()
        .prefix("athena-manuscript-")
        .tempdir_in(parent)
        .map_err(io)?;
    let dir = out.path();
    fs::create_dir(dir.join("figures")).map_err(io)?;
    fs::create_dir(dir.join("experimental_results")).map_err(io)?;
    let mut files = BTreeMap::new();
    let enc = |v: &Value| serde_json::to_vec_pretty(v).map_err(|_| invalid());
    let metadata: Vec<_> = batches.iter().map(|batch| {
        let papers: Vec<_> = batch.papers.iter().map(|p|json!({"id":p.id,"doi":p.doi,"title":p.title,"year":p.year,"authors":p.authors,"oa_url":p.oa_url})).collect();
        json!({"provider":batch.provider,"query":batch.query,"retrieved_unix":batch.retrieved_unix,"papers":papers})
    }).collect();
    put(dir, &mut files, "literature.json", &enc(&json!(metadata))?)?;
    let samples = &plan.input.values;
    let data = std::iter::once("index,value".to_string())
        .chain(
            samples
                .iter()
                .enumerate()
                .map(|(i, v)| format!("{},{v}", i + 1)),
        )
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    put(
        dir,
        &mut files,
        "experimental_results/samples.csv",
        data.as_bytes(),
    )?;
    put(
        dir,
        &mut files,
        "experimental_results/plan.json",
        &enc(&json!(plan))?,
    )?;
    put(
        dir,
        &mut files,
        "experimental_results/receipts.json",
        &enc(&json!(review))?,
    )?;
    put(dir, &mut files, "references.bib", bib.as_bytes())?;
    let (low, high) = (
        review.worker.result["min"].as_f64().ok_or_else(invalid)?,
        review.worker.result["max"].as_f64().ok_or_else(invalid)?,
    );
    let scale = low.abs().max(high.abs()).max(1.0);
    let bounds = (low / scale, high / scale);
    let mut figure=String::from("\\setlength{\\unitlength}{1pt}\n\\begin{picture}(240,90)\n\\put(8,8){\\line(1,0){224}}\n\\put(8,8){\\line(0,1){76}}\n");
    for (i, v) in samples.iter().enumerate() {
        let x = 12.0 + (i as f64 / (samples.len() - 1).max(1) as f64) * 216.0;
        let pos = if bounds.0 == bounds.1 {
            0.5
        } else {
            (v / scale - bounds.0) / (bounds.1 - bounds.0)
        };
        figure.push_str(&format!(
            "\\put({x:.2},{:.2}){{\\circle*{{3}}}}\n",
            12.0 + pos * 66.0
        ));
    }
    figure.push_str("\\end{picture}\n");
    put(
        dir,
        &mut files,
        "figures/observations.tex",
        figure.as_bytes(),
    )?;
    let kind = if plan.input.synthetic {
        "Synthetic test data"
    } else {
        "Operator-supplied observations"
    };
    let decision = if review.hypothesis_supported {
        "within"
    } else {
        "outside"
    };
    let units = tex_text(&plan.input.units);
    let mean = review.worker.result["mean"].as_f64().ok_or_else(invalid)?;
    let sources_section = if bib.is_empty() {
        String::new()
    } else {
        "\\section{Retrieved literature}\nThe bibliography lists metadata retrieved by the selected searches. These records were not used to establish the numerical result.\n\\nocite{*}\\bibliographystyle{plain}\\bibliography{references}\n".to_string()
    };
    let tex = format!(
        r#"\documentclass{{article}}
\title{{Reproduction of a registered numerical experiment}}
\author{{Athena research workspace}}
\date{{}}
\begin{{document}}
\maketitle
\section{{Question and inputs}}
{goal}

{kind}. The registered target mean was {expected} {units}, with an absolute tolerance of {tolerance} {units}.
\section{{Method}}
Two distinct research bots received the same {n} observations in separate fresh sessions. Each selected the Rust descriptive statistics tool. The verifier compared its pinned inputs and output with the worker's execution record.
\section{{Results}}
Both executions returned a mean of {mean} {units} (range {low} to {high} {units}). This value fell {decision} the registered tolerance.
\begin{{figure}}[ht]\centering\input{{figures/observations.tex}}\caption{{Observations in input order. The vertical axis spans {low} to {high} {units}.}}\end{{figure}}
\section{{Scope}}
This reproduces execution of the same numerical method on identical inputs. It does not test an independent numerical implementation or the origin of the observations.
{sources_section}
\end{{document}}
"#,
        goal = tex_text(&plan.input.goal),
        expected = plan.input.expected_mean,
        tolerance = plan.input.tolerance,
        n = samples.len()
    );
    put(dir, &mut files, "manuscript.tex", tex.as_bytes())?;
    let report=format!("# Reproduction record\n\n{kind}.\n\nWorker {} (run {}) and reviewer {} (run {}) independently requested descriptive_stats on the registered {} samples. Each observed mean {mean} {}. The result was {decision} the registered tolerance.\n\nInput SHA-256: {}. This check covers exact input and tool result agreement. Retrieved literature is metadata only.\n",review.worker.bot,review.worker.run,review.reviewer.bot,review.reviewer.run,samples.len(),plan.input.units,review.input.sha256);
    put(dir, &mut files, "verification_report.md", report.as_bytes())?;
    if compile {
        let pdf = compile_tex(dir)?;
        files.insert(
            "manuscript.pdf".into(),
            json!({"sha256":format!("{:x}",Sha256::digest(&pdf)),"bytes":pdf.len()}),
        );
    }
    let manifest = enc(
        &json!({"version":1,"project":project,"plan":review.input,"worker":review.worker,"reviewer":review.reviewer,"sources":refs,"synthetic":plan.input.synthetic,"compiled":compile,"files":files,"generator":"athena-research numeric reproduction report"}),
    )?;
    fs::write(dir.join("provenance.json"), &manifest).map_err(io)?;
    Ok(Rendered {
        directory: out.keep(),
        compiled: compile,
        provenance_sha256: format!("{:x}", Sha256::digest(manifest)),
    })
}
