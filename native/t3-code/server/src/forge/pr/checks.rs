use super::*;

struct Job {
    name: String,
    url: Option<String>,
    log: String,
    rerun: String,
    failed: bool,
}

fn jobs(route: &Route, n: u64, head: &str) -> Result<Vec<Job>> {
    let api = &route.api;
    let mut selected = std::collections::BTreeMap::<String, Job>::new();
    if route.is("github") {
        let workflow = api.repo(&format!("actions/runs?head_sha={head}&per_page=100"))?;
        let mut seen = std::collections::HashSet::new();
        for run in list(&workflow, "workflow_runs")
            .iter()
            .filter(|r| r["head_sha"] == head)
        {
            let workflow = positive(&run["workflow_id"])?;
            if !seen.insert(workflow) {
                continue;
            }
            ensure!(seen.len() <= 32, "Too many workflows for this commit");
            let id = positive(&run["id"])?;
            let data = api.repo(&format!(
                "actions/runs/{id}/jobs?filter=latest&per_page=100"
            ))?;
            for job in list(&data, "jobs") {
                if job["run_id"] != id || job["head_sha"] != head {
                    continue;
                }
                let jid = positive(&job["id"])?;
                let name = required(job, "name")?.to_string();
                selected
                    .entry(format!("{workflow}/{name}"))
                    .or_insert_with(|| Job {
                        name,
                        url: first(job, &["html_url"]).map(String::from),
                        log: format!("actions/jobs/{jid}/logs"),
                        rerun: format!("actions/jobs/{jid}/rerun"),
                        failed: matches!(
                            s(job, "conclusion"),
                            "failure" | "startup_failure" | "timed_out" | "cancelled"
                        ),
                    });
            }
        }
    } else if route.is("gitlab") {
        let pipelines = api.repo(&format!("merge_requests/{n}/pipelines?per_page=100"))?;
        let Some(latest) = arr(&pipelines).iter().find(|v| v["sha"] == head) else {
            return Ok(vec![]);
        };
        let id = positive(&latest["id"])?;
        let data = api.repo(&format!("pipelines/{id}/jobs?per_page=100"))?;
        for job in arr(&data) {
            if job["pipeline"]["id"] != id || job["commit"]["id"] != head {
                continue;
            }
            let jid = positive(&job["id"])?;
            let name = required(job, "name")?.to_string();
            selected.entry(name.clone()).or_insert_with(|| Job {
                name,
                url: first(job, &["web_url"]).map(String::from),
                log: format!("jobs/{jid}/trace"),
                rerun: format!("jobs/{jid}/retry"),
                failed: matches!(s(job, "status"), "failed" | "canceled"),
            });
        }
    } else {
        bail!("CI inspection is available on GitHub Actions and GitLab CI");
    }
    Ok(selected.into_values().collect())
}
fn tail(bytes: &[u8], count: usize) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes);
    let start = text
        .trim_end_matches('\n')
        .rmatch_indices('\n')
        .nth(count.saturating_sub(1))
        .map_or(0, |(i, _)| i + 1)
        .max(text.ceil_char_boundary(text.len().saturating_sub(128 * 1024)));
    (
        text[start..]
            .chars()
            .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
            .collect(),
        start != 0,
    )
}
impl Host {
    pub(crate) fn pull_checks(&self, input: &Value, retry: bool) -> Result<Value> {
        let route = self.route(input)?;
        let n = positive(&input["number"])?;
        let api = &route.api;
        let head = guide::read_head(&route, n)?;
        let wanted = first(input, &["check"]);
        let all = jobs(&route, n, &head)?;
        let selected = all
            .iter()
            .filter(|j| wanted.map_or(j.failed, |name| name == j.name))
            .collect::<Vec<_>>();
        if wanted.is_some() {
            ensure!(
                selected.len() == 1,
                "No unique job with that name at the current head"
            );
        }
        ensure!(selected.len() <= 20, "Specify one check name");
        let mut results = Vec::new();
        let lines = input["tailLines"].as_u64().unwrap_or(200).clamp(1, 2000) as usize;
        if retry {
            ensure!(
                guide::read_head(&route, n)? == head,
                "The pull request changed before retry"
            );
        }
        for job in selected {
            if retry {
                let error = api.change("POST", &job.rerun, &json!({})).err();
                results.push(json!({"name":job.name,"rerun":error.is_none(),"detail":error.map(|e|e.to_string())}));
            } else {
                let mut row = json!({"name":job.name,"url":job.url,"detail":null,"log":null,"truncated":false});
                match api.log(&job.log) {
                    Ok(bytes) => {
                        let (text, cut) = tail(&bytes, lines);
                        row["log"] = json!(text);
                        row["truncated"] = json!(cut);
                    }
                    Err(e) => row["detail"] = json!(e.to_string()),
                }
                results.push(row);
            }
        }
        Ok(json!({"checks":results}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn log_tail_respects_unicode_boundaries() {
        assert_eq!(
            tail("a\nb\n한글\n".as_bytes(), 2),
            ("b\n한글\n".into(), true)
        );
        assert_eq!(tail("첫줄".as_bytes(), 1), ("첫줄".into(), false));
        let log = "줄".repeat(64000);
        let (output, truncated) = tail(log.as_bytes(), 10);
        assert!(truncated && output.len() <= 128 * 1024);
    }
}
