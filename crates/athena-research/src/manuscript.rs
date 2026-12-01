//! Reproducibility reports built only from pinned editions and completed tool calls.
use crate::{
    discovery::{bibliography, tex_text, Search},
    trial,
    writing::{export::Draft, plot::View, Status},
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

fn draft_tex(text: &str) -> String {
    text.trim()
        .split("\n\n")
        .map(|mut paragraph| {
            let mut output = String::new();
            while let Some((before, opened)) = paragraph.split_once("**") {
                let Some((bold, after)) = opened.split_once("**") else {
                    break;
                };
                output.push_str(&tex_text(before));
                output.push_str(&format!(r"\textbf{{{}}}", tex_text(bold)));
                paragraph = after;
            }
            output.push_str(&tex_text(paragraph));
            output
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
fn put(dir: &Path, files: &mut BTreeMap<String, Value>, name: &str, bytes: &[u8]) -> Result<()> {
    fs::write(dir.join(name), bytes).map_err(io)?;
    files.insert(
        name.to_owned(),
        json!({"sha256":format!("{:x}",Sha256::digest(bytes)),"bytes":bytes.len()}),
    );
    Ok(())
}
/// Compiler selection belongs to the host process. Only fixed commands and
/// approved, generated TeX are admitted.
pub fn compiler_name() -> Result<&'static str> {
    match std::env::var("ATHENA_PDF_ENGINE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("tectonic") => Ok("tectonic"),
        Ok("pdflatex") => Ok("pdflatex"),
        _ => Err(EngineError::new(
            "invalid_compiler",
            "Select tectonic or pdflatex in the host configuration.",
        )),
    }
}

fn compile_tex(dir: &Path, engine: &str, check: &dyn Fn() -> Result<()>) -> Result<Vec<u8>> {
    check()?;
    let mut command = Command::new(engine);
    if engine == "tectonic" {
        command.args([
            "-X",
            "compile",
            "--only-cached",
            "--untrusted",
            "manuscript.tex",
        ]);
    } else {
        // TeX Live reads only its installed packages and the staged report.
        // Disable shell escapes and ignore user-controlled package search paths.
        command.env_clear();
        for key in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "LANG",
            "TMPDIR",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command
            .env("openin_any", "p")
            .env("openout_any", "p")
            .args([
                "-no-shell-escape",
                "-no-parse-first-line",
                "-interaction=nonstopmode",
                "-halt-on-error",
                "manuscript.tex",
            ]);
    }
    let mut child = command
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| {
            EngineError::new(
                "compiler_unavailable",
                "The configured local TeX compiler could not be started.",
            )
        })?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Err(error) = check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => {
                return Err(EngineError::new(
                    "compile_failed",
                    "The local compiler failed. Check its installed packages or cached bundle.",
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
    if engine == "pdflatex" {
        for aux in ["manuscript.aux", "manuscript.log", "manuscript.out"] {
            match fs::remove_file(dir.join(aux)) {
                Ok(()) => (),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                Err(err) => return Err(io(err)),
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
    render_with_draft(
        store,
        project,
        plan_version,
        sources,
        parent,
        RenderOptions {
            compile,
            check: &|| Ok(()),
        },
        None,
    )
}

pub(crate) struct RenderOptions<'a> {
    pub compile: bool,
    pub check: &'a dyn Fn() -> Result<()>,
}

pub(crate) fn render_with_draft(
    store: &DesktopStore,
    project: &str,
    plan_version: u64,
    sources: &[(&str, u64)],
    parent: &Path,
    options: RenderOptions<'_>,
    draft: Option<&Draft>,
) -> Result<Rendered> {
    (options.check)()?;
    let compile = options.compile;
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
    if let Some(origin) = &plan.emg_origin {
        let (dataset, raw) = crate::emg::Pin::from(&origin.dataset).open(store, project)?;
        let (metrics, metrics_json) =
            crate::emg::Pin::from(&origin.analysis).open(store, project)?;
        if dataset != origin.dataset || metrics != origin.analysis {
            return Err(invalid());
        }
        put(dir, &mut files, "experimental_results/emg-input.csv", &raw)?;
        put(
            dir,
            &mut files,
            "experimental_results/emg-metrics.json",
            &metrics_json,
        )?;
    }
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
    let ranked = draft
        .and_then(|d| d.figure.as_ref())
        .is_some_and(|(view, _, _)| matches!(view, View::AscendingRank));
    let mut plotted = samples.clone();
    if ranked {
        plotted.sort_by(f64::total_cmp);
    }
    for (i, v) in plotted.iter().enumerate() {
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
    let order = if ranked {
        "ascending rank"
    } else {
        "input order"
    };
    let mut title = "Reproduction of a registered numerical experiment".to_owned();
    let mut draft_section = String::new();
    let mut draft_header = String::new();
    let mut draft_provenance = Value::Null;
    if let Some(draft) = draft {
        title = tex_text(&draft.title);
        let disposition = match draft.status {
            Status::Rejected => "REJECTED",
            Status::HumanReviewRequired => "HUMAN REVIEW REQUIRED",
            Status::Incomplete => return Err(invalid()),
        };
        draft_header = format!(
            r"\makeatletter\def\ps@athenadraft{{\def\@oddhead{{Unverified model draft -- {disposition}\hfil\thepage}}\let\@evenhead\@oddhead\let\@oddfoot\@empty\let\@evenfoot\@empty}}\makeatother\pagestyle{{athenadraft}}"
        );
        draft_section = format!(
            r"\thispagestyle{{athenadraft}}\section*{{Unverified model draft -- {disposition}}}
Independent review disposition: {}. The text below is the model's saved draft. Its scientific claims remain unverified.

{}
\clearpage\section*{{Measured evidence appendix}}
",
            tex_text(&draft.decision),
            draft_tex(&draft.prose)
        );
        draft_section.push_str("\\subsection*{Evidence labels used by the draft}\n\\begin{description}\n\\item[E1] Registered observations and independently reproduced tool measurements.\n");
        for row in draft.labels.as_array().ok_or_else(invalid)? {
            let material = &row["material"];
            let title = material["title"]
                .as_str()
                .or_else(|| row["edition"]["name"].as_str())
                .ok_or_else(invalid)?;
            let doi = material["doi"]
                .as_str()
                .map(|v| format!(" DOI {}", tex_text(v)))
                .unwrap_or_default();
            draft_section.push_str(&format!(
                "\\item[{}] {}.{}\n",
                tex_text(row["label"].as_str().ok_or_else(invalid)?),
                tex_text(title),
                doi
            ));
        }
        draft_section.push_str("\\end{description}\n");
        put(dir, &mut files, "model-draft.txt", draft.prose.as_bytes())?;
        put(
            dir,
            &mut files,
            "independent-review.txt",
            draft.review_text.as_bytes(),
        )?;
        put(dir, &mut files, "citation-map.json", &enc(&draft.labels)?)?;
        if let Some((_, _, bytes)) = &draft.figure {
            put(dir, &mut files, "figures/model-selected.svg", bytes)?;
        }
        draft_provenance = json!({"receipt":draft.receipt,"draft":draft.draft,"review":draft.review,
            "evidence":draft.evidence,"decision":draft.decision,"status":draft.status,"claims_verified":false,
            "figure":draft.figure.as_ref().map(|(_,receipt,_)|receipt)});
    }
    let tex = format!(
        r#"\documentclass{{article}}
\title{{{title}}}
\author{{Athena research workspace}}
\date{{}}
{draft_header}
\begin{{document}}
\maketitle
{draft_section}
\section{{Question and inputs}}
{goal}

{kind}. The registered target mean was {expected} {units}, with an absolute tolerance of {tolerance} {units}.
\section{{Method}}
Two distinct research bots received the same {n} observations in separate fresh sessions. Each selected the Rust descriptive statistics tool. The verifier compared its pinned inputs and output with the worker's execution record.
\section{{Results}}
Both executions returned a mean of {mean} {units} (range {low} to {high} {units}). This value fell {decision} the registered tolerance.
\begin{{figure}}[ht]\centering\input{{figures/observations.tex}}\caption{{Observations in {order}. The vertical axis spans {low} to {high} {units}.}}\end{{figure}}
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
    let report = if let Some(draft) = draft {
        format!("{report}\nThe exact model draft and independent response are exported in model-draft.txt and independent-review.txt. The recorded decision was {}. Prose claims remain unverified. The evidence identifiers in the draft map to the frozen editions in citation-map.json.\n",draft.decision)
    } else {
        report
    };
    put(dir, &mut files, "verification_report.md", report.as_bytes())?;
    let compiler = compile.then(compiler_name).transpose()?;
    if let Some(engine) = compiler {
        let pdf = compile_tex(dir, engine, options.check)?;
        files.insert(
            "manuscript.pdf".into(),
            json!({"sha256":format!("{:x}",Sha256::digest(&pdf)),"bytes":pdf.len()}),
        );
    }
    let mut manifest = json!({"version":1,"project":project,"plan":review.input,"worker":review.worker,"reviewer":review.reviewer,"sources":refs,"synthetic":plan.input.synthetic,"compiled":compile,"compiler":compiler,"files":files,"generator":"athena-research numeric reproduction report"});
    if let Some(origin) = &plan.emg_origin {
        manifest["emg_origin"] = json!(origin);
    }
    if draft.is_some() {
        manifest["generator"] = "athena-research reviewed model draft export".into();
        manifest["writing"] = draft_provenance;
    }
    let manifest = enc(&manifest)?;
    fs::write(dir.join("provenance.json"), &manifest).map_err(io)?;
    (options.check)()?;
    Ok(Rendered {
        directory: out.keep(),
        compiled: compile,
        provenance_sha256: format!("{:x}", Sha256::digest(manifest)),
    })
}

#[cfg(test)]
mod tests {
    use super::draft_tex;

    #[cfg(unix)]
    #[test]
    fn cancelling_a_running_compiler_reaps_the_process() {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let compiler = dir.path().join("test-compiler");
        let pid_file = dir.path().join("started");
        fs::write(
            &compiler,
            b"#!/bin/sh\nprintf '%s' \"$$\" > started\nexec /bin/sleep 10\n",
        )
        .unwrap();
        fs::set_permissions(&compiler, fs::Permissions::from_mode(0o700)).unwrap();
        let error = compile_tex(dir.path(), compiler.to_str().unwrap(), &|| {
            if pid_file.exists() {
                return Err(EngineError::new("cancelled", "Stopped by operator."));
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.code, "cancelled");
        let pid = fs::read_to_string(pid_file).unwrap();
        assert!(!Command::new("kill")
            .args(["-0", &pid])
            .output()
            .unwrap()
            .status
            .success());
        assert!(!dir.path().join("manuscript.pdf").exists());
    }

    #[test]
    fn draft_markup_never_becomes_a_tex_instruction() {
        let tex = draft_tex("**Measured** 5% [E1].\n\n\\input{other} **open");
        assert_eq!(
            tex,
            r"\textbf{Measured} 5\% [E1].

\textbackslash{}input\{other\} **open"
        );
    }
}
