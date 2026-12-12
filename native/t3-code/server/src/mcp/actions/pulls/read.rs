use super::*;

fn checks(values: &[Value]) -> Value {
    let mut counts = json!({"passed":0,"pending":0,"failed":0});
    for row in values {
        let field = match s(row, "status") {
            "success" | "neutral" | "skipped" => "passed",
            "failure" | "cancelled" | "action-required" => "failed",
            _ => "pending",
        };
        counts[field] = json!(counts[field].as_u64().unwrap_or(0) + 1);
        if row["incomplete"] == true {
            counts["incomplete"] = json!(true);
        }
    }
    counts
}
fn comment(v: &Value) -> Value {
    merged(
        pick(
            v,
            &["id", "kind", "body", "createdAt", "path", "reviewState"],
        ),
        json!({"author":v["author"]["login"]}),
    )
}

fn diff(scope: &Value, files: &[Value], offset: usize) -> Result<Value> {
    const PAGE: usize = 64 * 1024;
    let mut patch = String::new();
    for file in files {
        let path = s(file, "path");
        let old = file["previousPath"].as_str().unwrap_or(path);
        patch.push_str(&format!(
            "diff --git a/{old} b/{path}\n--- a/{old}\n+++ b/{path}\n{}\n",
            s(file, "patch")
        ));
    }
    ensure!(
        offset <= patch.len() && patch.is_char_boundary(offset),
        "Invalid diff cursor"
    );
    let until = patch.floor_char_boundary((offset + PAGE).min(patch.len()));
    let end = if until < patch.len() {
        patch[offset..until]
            .rfind('\n')
            .map_or(until, |n| offset + n + 1)
    } else {
        until
    };
    let next = token(
        scope,
        if end < patch.len() {
            json!({"diff":end})
        } else {
            Value::Null
        },
    );
    Ok(json!({"patch":&patch[offset..end],"truncated":end<patch.len(),"nextCursor":next}))
}

impl Call<'_> {
    pub(super) fn pr_list(&self) -> Result<Value> {
        let args = merged(
            json!({"projectId":self.project_id()?,"state":"open"}),
            pick(self.input, &["state", "involvement", "query", "limit"]),
        );
        let cursor = decode(self.input, &args)?;
        let response = self.pr("list", &args, json!({"cursors":cursor}))?;
        let entries = rows(&response, "entries")
            .iter()
            .map(|entry| {
                merged(
                    pick(
                        entry,
                        &[
                            "number",
                            "host",
                            "repository",
                            "title",
                            "url",
                            "headBranch",
                            "baseBranch",
                            "state",
                            "isDraft",
                            "reviewDecision",
                            "checksState",
                            "updatedAt",
                        ],
                    ),
                    json!({"author":entry["author"]["login"]}),
                )
            })
            .collect::<Vec<_>>();
        let next = response["nextCursors"]
            .as_object()
            .filter(|v| !v.is_empty())
            .map_or(Value::Null, |v| token(&args, json!(v)));
        Ok(
            json!({"pullRequests":entries,"truncated":response["truncated"],"nextCursor":next,"errors":response["errors"]}),
        )
    }

    fn conversation(
        &self,
        reference: &Value,
        activity: &Value,
        page: &Value,
        scope: &Value,
    ) -> Result<Value> {
        let resolved = page["resolved"]
            .as_bool()
            .unwrap_or_else(|| flag(self.input, "includeResolved"));
        let wants = |name: &str| {
            if page.is_object() {
                page[name].is_number()
            } else {
                rows(self.input, "include").iter().any(|v| v == name)
            }
        };
        let mut next = json!({"resolved":resolved});
        let mut out = json!({"truncated":false,"nextCursor":null});
        let mut more = false;
        if wants("threads") {
            let eligible = rows(activity, "reviewThreads")
                .iter()
                .filter(|v| resolved || !flag(v, "isResolved"))
                .collect::<Vec<_>>();
            let start = page["threads"].as_u64().unwrap_or(0) as usize;
            let mut all = Vec::new();
            for row in eligible.iter().skip(start).take(20) {
                let mut entry = pick(row, &["id", "path", "line", "isResolved", "isOutdated"]);
                let mut comments = rows(row, "comments")
                    .iter()
                    .map(comment)
                    .collect::<Vec<_>>();
                let mut after = row["nextCommentsCursor"].clone();
                for _ in 0..5 {
                    if !after.is_string() || comments.len() >= 100 {
                        break;
                    }
                    let rest = self.pr(
                        "threadComments",
                        reference,
                        json!({"threadId":row["id"],"cursor":after}),
                    )?;
                    comments.extend(rows(&rest, "comments").iter().map(comment));
                    if after == rest["nextCursor"] {
                        break;
                    }
                    after = rest["nextCursor"].clone();
                }
                entry["comments"] = Value::Array(comments);
                entry["moreComments"] = json!(after.is_string());
                all.push(entry);
            }
            let end = start.saturating_add(all.len());
            if end < eligible.len() {
                next["threads"] = json!(end);
                more = true;
            }
            out["reviewThreads"] = Value::Array(all);
            out["truncated"] = json!(flag(activity, "reviewThreadsTruncated"));
        }
        if wants("comments") {
            let start = page["comments"].as_u64().unwrap_or(0) as usize;
            let available = rows(activity, "comments");
            let entries = available
                .iter()
                .skip(start)
                .take(40)
                .map(comment)
                .collect::<Vec<_>>();
            let end = start.saturating_add(entries.len());
            if end < available.len() {
                next["comments"] = json!(end);
                more = true;
            }
            out["comments"] = Value::Array(entries);
            if flag(activity, "commentsTruncated") {
                out["truncated"] = json!(true);
            }
        }
        if more {
            out["nextCursor"] = token(scope, next);
        }
        Ok(out)
    }

    pub(super) fn pr_read(&self, reference: &Value) -> Result<Value> {
        let detail = self.pr("detail", reference, Value::Null)?;
        let scope = json!([
            reference["projectId"],
            reference["host"],
            reference["repository"],
            reference["number"],
            detail["headSha"]
        ]);
        let page = decode(self.input, &scope)?;
        let include = |key: &str| {
            if page.is_object() {
                page[key].is_number()
            } else {
                rows(self.input, "include").iter().any(|v| v == key)
            }
        };
        let activity = self.pr("activity", reference, Value::Null)?;
        let pending = rows(&activity, "reviewThreads")
            .iter()
            .filter(|v| !flag(v, "isResolved"))
            .count();
        let mut out = merged(
            compact(reference),
            pick(
                &detail,
                &[
                    "title",
                    "state",
                    "isDraft",
                    "visibility",
                    "headBranch",
                    "baseBranch",
                    "headSha",
                    "mergeability",
                    "behindBy",
                    "autoMergeEnabled",
                ],
            ),
        );
        out["author"] = detail["author"]["login"].clone();
        out["checks"] = checks(rows(&detail, "checks"));
        out["unresolvedThreads"] = json!(pending);
        if flag(&activity, "reviewThreadsTruncated") {
            out["unresolvedThreadsTruncated"] = json!(true);
        }
        if include("body") {
            out["body"] = detail["body"].clone();
        }
        if include("checks") {
            out["checkRuns"] = detail["checks"].clone();
        }
        if include("threads") || include("comments") {
            out["conversation"] = self.conversation(reference, &activity, &page, &scope)?;
        }
        if include("diff") {
            let files = self.host.pr_diff_files(reference)?;
            out["diff"] = diff(
                &scope,
                files.as_array().context("Missing diff")?,
                page["diff"].as_u64().unwrap_or(0) as usize,
            )?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_roundtrip_is_utf8_safe_and_pinned_to_head() {
        let files = vec![
            json!({"path":"src/파일.rs","patch":format!("첫 줄\n{}\n마지막", "테스트".repeat(24000))}),
        ];
        let scope = json!(["repo", 42, "head"]);
        let mut page = diff(&scope, &files, 0).unwrap();
        let mut full = String::new();
        loop {
            full.push_str(s(&page, "patch"));
            if page["nextCursor"].is_null() {
                break;
            }
            let req = json!({"cursor":page["nextCursor"]});
            assert!(decode(&req, &json!(["repo", 42, "new"])).is_err());
            let pos = decode(&req, &scope).unwrap();
            page = diff(&scope, &files, pos["diff"].as_u64().unwrap() as usize).unwrap();
        }
        assert_eq!(
            full.split_once("+++ b/src/파일.rs\n").unwrap().1,
            format!("{}\n", files[0]["patch"].as_str().unwrap())
        );
        assert!(diff(&scope, &files, usize::MAX).is_err());
    }
}
