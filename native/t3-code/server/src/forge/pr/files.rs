use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use std::sync::LazyLock;

pub(super) fn category(path: &str) -> &'static str {
    static GENERATED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(\.generated\.|\.gen\.|\.g\.dart$|\.pb\.go$|_pb2(_grpc)?\.py$|\.pb\.(cc|h)$|\.min\.(js|css)$|\.([cm]?js|jsx|d\.[cm]?ts|css)\.map$)").unwrap()
    });
    static MOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i:\.snap$|\.(mocks?|fixtures?|stubs?|fakes?)\.[^.]+$)|^([Mm]ocks?|[Ff]ixtures?|[Ss]tubs?|[Ff]akes?)([-_.A-Z]|$)").unwrap()
    });
    static TEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i:\.(test|spec|e2e|eval|stories)\.[^.]+$|\.(test|spec)-d\.[cm]?[jt]sx?$|\.cy\.[cm]?[jt]sx?$|_(tests?|spec)\.[^.]+$|^test_.+\.py$|^conftest\.py$|^(vitest|jest)\.setup\.[^.]+$)|(Tests?|Spec)\.(java|kt|kts|scala|groovy|cs|php|swift|m)$").unwrap()
    });
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or_default();
    let lower = file.to_lowercase();
    let in_dir = |names: &[&str]| {
        parts
            .clone()
            .any(|p| names.iter().any(|n| p.eq_ignore_ascii_case(n)))
    };
    if matches!(
        lower.as_str(),
        "bun.lock"
            | "bun.lockb"
            | "cargo.lock"
            | "composer.lock"
            | "deno.lock"
            | "flake.lock"
            | "gemfile.lock"
            | "go.sum"
            | "gradle.lockfile"
            | "mix.lock"
            | "npm-shrinkwrap.json"
            | "package-lock.json"
            | "packages.lock.json"
            | "pipfile.lock"
            | "pnpm-lock.yaml"
            | "podfile.lock"
            | "poetry.lock"
            | "pubspec.lock"
            | "uv.lock"
            | "yarn.lock"
    ) || GENERATED.is_match(file)
        || in_dir(&["__generated__", "_generated", "generated"])
    {
        return "generated";
    }
    if MOCK.is_match(file)
        || in_dir(&[
            "__fixtures__",
            "__mocks__",
            "__snapshots__",
            "fakes",
            "fixture",
            "fixtures",
            "mock",
            "mocks",
            "stubs",
            "testdata",
        ])
    {
        return "mocks";
    }
    if TEST.is_match(file)
        || in_dir(&[
            "__tests__",
            "__test__",
            "cypress",
            "e2e",
            "evals",
            "spec",
            "specs",
            "test",
            "tests",
        ])
    {
        return "tests";
    }
    match lower.rsplit('.').next() {
        Some("md" | "mdx" | "markdown" | "rst" | "adoc") if lower.contains('.') => "docs",
        Some("txt")
            if lower.ends_with(".txt")
                && !lower.starts_with("requirements")
                && !lower.starts_with("constraints")
                && !matches!(lower.as_str(), "cmakelists.txt" | "robots.txt" | "llms.txt") =>
        {
            "docs"
        }
        _ => "code",
    }
}

pub(super) fn changed_files(route: &Route, n: u64) -> Result<Vec<Value>> {
    let mut files = vec![];
    let api = &route.api;
    for page in 1..=30 {
        let url = if route.is("gitlab") {
            format!("merge_requests/{n}/diffs?per_page=100&page={page}")
        } else if route.is("bitbucket") {
            format!("pullrequests/{n}/diffstat?pagelen=100&page={page}")
        } else {
            format!("pulls/{n}/files?per_page=100&page={page}")
        };
        let result = api.repo(&url)?;
        let rows = if route.is("bitbucket") {
            list(&result, "values")
        } else {
            result.as_array().context("No changed files returned")?
        };
        files.extend(normalize(rows));
        if rows.len() < 100 {
            break;
        }
    }
    Ok(files)
}
pub(super) fn normalize(rows: &[Value]) -> Vec<Value> {
    let mut files = Vec::new();
    for row in rows {
        let Some(path) = first(row, &["filename", "new_path"])
            .or_else(|| first(&row["new"], &["path"]))
            .or_else(|| first(&row["old"], &["path"]))
        else {
            continue;
        };
        let previous = first(row, &["previous_filename", "old_path"])
            .or_else(|| first(&row["old"], &["path"]))
            .unwrap_or(path);
        let patch = first(row, &["patch", "diff"]).unwrap_or("");
        let additions = row["additions"]
            .as_u64()
            .or_else(|| row["lines_added"].as_u64())
            .unwrap_or_else(|| patch.lines().filter(|l| l.starts_with('+')).count() as u64);
        let deletions = row["deletions"]
            .as_u64()
            .or_else(|| row["lines_removed"].as_u64())
            .unwrap_or_else(|| patch.lines().filter(|l| l.starts_with('-')).count() as u64);
        let kind = if flag(row, "new_file") || row["status"] == "added" {
            "new"
        } else if flag(row, "deleted_file") || matches!(s(row, "status"), "removed" | "deleted") {
            "deleted"
        } else if previous != path && additions == 0 && deletions == 0 && patch.is_empty() {
            "rename-pure"
        } else if previous != path {
            "rename-changed"
        } else {
            "change"
        };
        files.push(json!({"path":path,"previousPath":previous,"changeType":kind,"additions":additions,"deletions":deletions,"patch":patch}));
    }
    files
}

fn pages(api: &Api, n: u64, operation: &str) -> Result<(Vec<Value>, bool)> {
    let mut rows = vec![];
    let mut cursor = Value::Null;
    for _ in 0..30 {
        let reply = api.document(operation, json!({"number":n,"after":cursor}))?;
        let files = &reply["repository"]["pullRequest"]["files"];
        ensure!(files.is_object(), "Could not read changed files");
        rows.extend_from_slice(nodes(files));
        cursor = more(files);
        if cursor.is_null() {
            break;
        }
    }
    Ok((rows, cursor.is_string()))
}
pub(super) fn breakdown(route: &Route, n: u64) -> Result<Value> {
    let files = if route.is("github") {
        pages(&route.api, n, "PullRequestFileStats")?.0
    } else {
        changed_files(route, n)?
    };
    let mut value = json!({});
    for kind in ["generated", "code", "docs", "tests", "mocks"] {
        value[kind] = json!({"additions":0,"deletions":0});
    }
    for file in files {
        let bucket = &mut value[category(s(&file, "path"))];
        for key in ["additions", "deletions"] {
            bucket[key] = json!(count(bucket, key).saturating_add(count(&file, key)));
        }
    }
    Ok(value)
}

pub(super) fn heads(route: &Route, n: u64) -> Result<(String, String)> {
    let api = &route.api;
    let row = api.repo(&route.path(n))?;
    let (base, head) = if route.is("gitlab") {
        (
            required(&row["diff_refs"], "base_sha")?,
            required(&row["diff_refs"], "head_sha")?,
        )
    } else if route.is("bitbucket") {
        (
            required(&row["destination"]["commit"], "hash")?,
            required(&row["source"]["commit"], "hash")?,
        )
    } else {
        (
            required(&row["base"], "sha")?,
            required(&row["head"], "sha")?,
        )
    };
    let (base, head) = (safe_sha(base)?, safe_sha(head)?);
    let base = if route.is("github") {
        let data = api.repo(&format!("compare/{base}...{head}?per_page=1"))?;
        safe_sha(required(&data["merge_base_commit"], "sha")?)?.to_owned()
    } else {
        base.to_owned()
    };
    Ok((base, head.into()))
}
pub(super) fn revisions(route: &Route, n: u64, commit: Option<&str>) -> Result<(String, String)> {
    let Some(sha) = commit else {
        return heads(route, n);
    };
    safe_sha(sha)?;
    for page in 1..=30 {
        let response = route.api.repo(&format!(
            "{}/commits?per_page=100&page={page}",
            route.path(n)
        ))?;
        let items = if response.is_array() {
            arr(&response)
        } else {
            list(&response, "values")
        };
        if let Some(owned) = items
            .iter()
            .find(|c| first(c, &["sha", "id", "hash"]) == Some(sha))
        {
            let parent = first(&owned["parents"][0], &["sha", "hash"])
                .or_else(|| owned["parent_ids"][0].as_str())
                .context("No parent commit")?;
            return Ok((safe_sha(parent)?.into(), sha.to_owned()));
        }
        if items.len() < 100 {
            break;
        }
    }
    bail!("Commit does not belong to this pull request")
}
fn content(route: &Route, sha: &str, path: &str) -> Result<String> {
    crate::files::relative(path)?;
    let api = &route.api;
    let encoded = path.split('/').map(escape).collect::<Vec<_>>().join("/");
    let bytes = if route.is("bitbucket") {
        api.raw(
            "GET",
            &api.remote.api(&format!("src/{sha}/{encoded}")),
            None,
        )?
    } else {
        let url = if route.is("gitlab") {
            format!("repository/files/{}?ref={sha}", escape(path))
        } else {
            format!("contents/{encoded}?ref={sha}")
        };
        let mut data = api.repo(&url)?;
        if route.is("github") && data["encoding"] == "none" {
            data = api.repo(&format!("git/blobs/{}", safe_sha(required(&data, "sha")?)?))?;
        }
        ensure!(
            data["encoding"] == "base64" && data["content"].is_string(),
            "Not a text file"
        );
        STANDARD.decode(s(&data, "content").replace(['\r', '\n'], ""))?
    };
    ensure!(
        bytes.len() <= 8 * 1024 * 1024 && !bytes.contains(&0),
        "Cannot display a binary file or file over 8 MiB"
    );
    Ok(String::from_utf8(bytes)?)
}
pub(super) fn contents(route: &Route, n: u64, input: &Value) -> Result<Value> {
    let (base, head) = revisions(route, n, input["commit"].as_str())?;
    let before = if input["changeType"] == "new" {
        String::new()
    } else {
        content(route, &base, required(input, "oldPath")?)?
    };
    let after = if input["changeType"] == "deleted" {
        String::new()
    } else {
        content(route, &head, required(input, "newPath")?)?
    };
    Ok(json!({"oldContents":before,"newContents":after}))
}

impl Host {
    pub(super) fn viewed(&self, route: &Route, n: u64) -> Result<Value> {
        let (files, truncated) = if route.is("github") {
            let (items, truncated) = pages(&route.api, n, "PullRequestFilesViewed")?;
            let files = items
                .iter()
                .filter_map(|v| {
                    let state = match s(v, "viewerViewedState") {
                        "VIEWED" => "viewed",
                        "DISMISSED" => "dismissed",
                        _ => "unviewed",
                    };
                    Some(json!({"path":first(v,&["path"])?,"state":state}))
                })
                .collect::<Vec<_>>();
            (files, truncated)
        } else {
            let key = ref_key(route, n);
            let saved = self
                .database
                .record("viewed-files", &key)?
                .unwrap_or_default();
            let current = summary(route, n)?;
            let files = changed_files(route, n)?
                .into_iter()
                .map(|v| {
                    let path = s(&v, "path");
                    let state = if !saved[path].is_string() {
                        "unviewed"
                    } else if saved[path] == current["headSha"] {
                        "viewed"
                    } else {
                        "dismissed"
                    };
                    json!({"path":path,"state":state})
                })
                .collect();
            (files, false)
        };
        Ok(json!({"files":files,"truncated":truncated}))
    }
    pub(super) fn set_viewed(&self, route: &Route, n: u64, input: &Value) -> Result<Value> {
        let files = list(input, "files");
        ensure!(
            !files.is_empty() && files.len() <= 3000,
            "Invalid file selection"
        );
        for f in files {
            crate::files::relative(required(f, "path")?)?;
            ensure!(f["viewed"].is_boolean(), "Missing viewed state");
        }
        if route.is("github") {
            let data = route
                .api
                .document("PullRequestNodeId", json!({"number":n}))?;
            let id = required(&data["repository"]["pullRequest"], "id")?;
            for file in files {
                route.api.document(
                    "SetFileViewed",
                    json!({"pullRequestId":id,"path":file["path"],"viewed":file["viewed"]}),
                )?;
            }
        } else {
            let key = ref_key(route, n);
            let current = summary(route, n)?;
            let head = required(&current, "headSha")?;
            self.database.edit_records(|db| {
                let mut map = records::read(db, "viewed-files", &key)?.unwrap_or_else(|| json!({}));
                for file in files {
                    let path = required(file, "path")?;
                    if flag(file, "viewed") {
                        map[path] = json!(first(file, &["revision"]).unwrap_or(head));
                    } else {
                        map.as_object_mut().unwrap().remove(path);
                    }
                }
                records::put(db, "viewed-files", &key, &map)
            })?;
        }
        Ok(Value::Null)
    }
    pub(crate) fn pr_diff_files(&self, input: &Value) -> Result<Value> {
        let route = self.route(input)?;
        let n = positive(&input["number"])?;
        Ok(Value::Array(changed_files(&route, n)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_match_review_categories() {
        for (path, kind) in [
            ("tests/generated/mock.ts", "generated"),
            ("src/HelloTest.kt", "tests"),
            ("Cargo.lock", "generated"),
            ("tests/__fixtures__/hello.md", "mocks"),
            ("README.ko.md", "docs"),
            ("requirements-dev.txt", "code"),
            ("tests/describe.md", "tests"),
            ("src/app.rs", "code"),
        ] {
            assert_eq!(category(path), kind, "{path}");
        }
    }
}
