use super::*;

fn inline(row: &Value, viewer: &str) -> Option<Value> {
    if flag(row, "isMinimized") {
        return None;
    }
    let user = actor(&row["author"]);
    let can_edit = !viewer.is_empty() && user["login"] == viewer;
    Some(
        json!({"id":ref_id(row).ok()?,"author":user,"body":s(row,"body"),"createdAt":first(row,&["createdAt","submittedAt"])?,
        "editedAt":first(row,&["lastEditedAt"]),"url":first(row,&["url"]),"reviewUrl":first(&row["pullRequestReview"],&["url"]),
        "reactions":reactions(row),"canEdit":can_edit}),
    )
}
fn thread(v: &Value, viewer: &str, can_resolve: bool) -> Option<Value> {
    let connection = &v["comments"];
    let replies = nodes(connection)
        .iter()
        .filter_map(|node| inline(node, viewer))
        .collect::<Vec<_>>();
    let mut row = json!({"id":ref_id(v).ok()?,"path":first(v,&["path"])?,"line":v["line"],"side":if v["diffSide"]=="LEFT"{"left"}else{"right"},
        "isResolved":flag(v,"isResolved"),"isOutdated":flag(v,"isOutdated"),"comments":replies,"canResolve":can_resolve,
        "commentCount":connection["totalCount"].as_u64().unwrap_or(replies.len() as u64)});
    if let Some(cursor) = more(connection).as_str() {
        row["nextCommentsCursor"] = json!(cursor);
    }
    Some(row)
}
fn commits(v: &Value, stats: &Value) -> Value {
    let mut list = vec![];
    for item in nodes(&v["commits"]) {
        let commit = &item["commit"];
        if !commit["oid"].is_string() || !commit["committedDate"].is_string() {
            continue;
        }
        let authors=nodes(&commit["authors"]).iter().filter_map(|user|{
            let login=first(&user["user"],&["login"]).or_else(||first(user,&["name"]))?;
            Some(json!({"login":login,"name":first(user,&["name"]),"avatarUrl":first(user,&["avatarUrl"])}))
        }).collect::<Vec<_>>();
        let mut entry = json!({"oid":commit["oid"],"messageHeadline":s(commit,"messageHeadline"),"committedDate":commit["committedDate"],"authors":authors});
        if let Some(extra) = nodes(stats).iter().find(|s| s["oid"] == commit["oid"]) {
            for (key, src) in [
                ("changedFiles", "changedFilesIfAvailable"),
                ("deletions", "deletions"),
                ("additions", "additions"),
            ] {
                if extra[src].is_number() {
                    entry[key] = extra[src].clone();
                }
            }
        }
        list.push(entry)
    }
    Value::Array(list)
}
fn github(api: &Api, n: u64) -> Result<Value> {
    let data = api.document(
        "ReviewThreads",
        json!({"number":n,"requestedReviewers":100}),
    )?;
    let viewer = s(&data["viewer"], "login");
    let pr = &data["repository"]["pullRequest"];
    ensure!(pr.is_object(), "Unknown pull request");
    let resolve = flag(pr, "viewerCanUpdate") || flag(pr, "viewerDidAuthor");
    let mut inline_threads = vec![];
    let mut connection = pr["reviewThreads"].clone();
    for _ in 0..10 {
        inline_threads.extend(
            nodes(&connection)
                .iter()
                .filter_map(|v| thread(v, viewer, resolve)),
        );
        if more(&connection).is_null() || inline_threads.len() >= 1000 {
            break;
        }
        let page = api.document(
            "ReviewThreadPages",
            json!({"number":n,"after":more(&connection)}),
        )?;
        connection = page["repository"]["pullRequest"]["reviewThreads"].clone();
    }
    let mut flat = vec![];
    let mut comments_cursor = Value::Null;
    let mut reviews_cursor = Value::Null;
    let mut history = Value::Null;
    let mut count = 0;
    for i in 0..10 {
        let data=api.document("PullRequestActivity",json!({"number":n,"head":i==0,"withComments":i==0||comments_cursor.is_string(),
            "commentsAfter":comments_cursor,"withReviews":i==0||reviews_cursor.is_string(),"reviewsAfter":reviews_cursor}))?;
        let entry = &data["repository"]["pullRequest"];
        if i == 0 {
            history = entry.clone();
        }
        for (key, kind) in [("comments", "issue-comment"), ("reviews", "review")] {
            for item in nodes(&entry[key]) {
                let Some(mut row) = inline(item, viewer) else {
                    continue;
                };
                if let Some(extra) = nodes(&pr[key]).iter().find(|r| r["id"] == item["id"]) {
                    row["reactions"] = reactions(extra);
                }
                if kind == "review" {
                    row["canEdit"] = json!(false);
                }
                row["reviewState"] = json!(first(item, &["state"]).map(token));
                row["path"] = Value::Null;
                row["kind"] = json!(kind);
                flat.push(row);
                count += 1;
            }
        }
        comments_cursor = more(&entry["comments"]);
        reviews_cursor = more(&entry["reviews"]);
        if comments_cursor.is_null() && reviews_cursor.is_null() {
            break;
        }
    }
    let ids = nodes(&history["commits"])
        .iter()
        .filter_map(|c| first(&c["commit"], &["id"]))
        .collect::<Vec<_>>();
    let stats = if ids.is_empty() {
        Value::Null
    } else {
        api.document("PullRequestCommitStats", json!({"ids":ids}))
            .unwrap_or_default()
    };
    let commits = commits(
        if history["commits"].is_object() {
            &history
        } else {
            pr
        },
        &stats,
    );
    flat.sort_by(|a, b| s(a, "createdAt").cmp(s(b, "createdAt")));
    let mut reviewers = listing::reviewers(pr);
    for row in nodes(&pr["latestReviews"])
        .iter()
        .filter(|v| !flag(v, "isMinimized"))
    {
        let actor = actor(&row["author"]);
        if actor.is_object() && !reviewers.iter().any(|v| v["login"] == actor["login"]) {
            reviewers.push(actor);
        }
    }
    Ok(
        json!({"author":actor(&pr["author"]),"reviewers":reviewers,"comments":flat,
        "commentCount":count,"commentsTruncated":comments_cursor.is_string()||reviews_cursor.is_string(),
        "reviewThreadsTruncated":more(&connection).is_string(),"reviewThreads":inline_threads,"commits":commits,"reactions":reactions(pr)}),
    )
}

pub(super) fn thread_comments(route: &Route, n: u64, input: &Value) -> Result<Value> {
    ensure!(
        route.is("github"),
        "Thread paging unavailable for this host"
    );
    let data=route.api.document("ReviewThreadComments",json!({"number":n,"threadId":required(input,"threadId")?,"after":required(input,"cursor")?}))?;
    let parent = required(&data["repository"]["pullRequest"], "id")?;
    ensure!(
        data["node"]["pullRequest"]["id"] == parent,
        "Thread belongs to another pull request"
    );
    let connection = &data["node"]["comments"];
    let rows = nodes(connection)
        .iter()
        .filter_map(|v| inline(v, s(&data["viewer"], "login")))
        .collect::<Vec<_>>();
    Ok(
        json!({"comments":rows,"nextCursor":more(connection),"hiddenCount":nodes(connection).len()-rows.len()}),
    )
}

fn note(v: &Value) -> Option<Value> {
    if flag(v, "system") {
        return None;
    }
    let user = if v["user"].is_object() {
        &v["user"]
    } else {
        &v["author"]
    };
    Some(
        json!({"id":ref_id(v).ok()?,"author":actor(user),"body":first(v,&["body","note"]).or_else(||first(&v["content"],&["raw"])).unwrap_or(""),
        "createdAt":first(v,&["created_at","created_on"])?,"url":first(v,&["html_url","web_url"]).or_else(||first(&v["links"]["html"],&["href"])),
        "canEdit":false}),
    )
}
pub(super) fn load(route: &Route, n: u64) -> Result<Value> {
    if route.is("github") {
        return github(&route.api, n);
    }
    let path = route.path(n);
    let notes = if route.is("gitlab") {
        format!("{path}/discussions?per_page=100")
    } else if route.is("forgejo") {
        format!("issues/{n}/comments?limit=100")
    } else {
        format!("{path}/comments?pagelen=100")
    };
    let result = route.api.repo(&notes)?;
    let values = if result.is_array() {
        arr(&result)
    } else {
        list(&result, "values")
    };
    let mut comments = vec![];
    let mut threads = vec![];
    let mut overview = vec![];
    for r in values {
        if route.is("gitlab") && !flag(r, "individual_note") {
            let Some(first) = list(r, "notes").first() else {
                continue;
            };
            let pos = &first["position"];
            let mut thread = json!({"id":ref_id(r)?,"path":pos["new_path"],"line":pos["new_line"],"side":"right",
                "isResolved":flag(first,"resolved"),"canResolve":flag(first,"resolvable"),"isOutdated":false,
                "comments":list(r,"notes").iter().filter_map(note).collect::<Vec<_>>()});
            if pos["new_line"].is_null() && pos["old_line"].is_number() {
                thread["side"] = json!("left");
                thread["line"] = pos["old_line"].clone();
                thread["path"] = pos["old_path"].clone();
            }
            if thread["path"].is_string() {
                threads.push(thread);
            } else {
                overview.push(thread);
            }
        } else if let Some(mut row) = note(if route.is("gitlab") {
            &r["notes"][0]
        } else {
            r
        }) {
            row["kind"] = json!("issue-comment");
            row["path"] = Value::Null;
            row["reviewState"] = Value::Null;
            comments.push(row);
        }
    }
    let result = route
        .api
        .repo(&format!("{path}/commits?per_page=100"))
        .unwrap_or_default();
    let values_commits = if result.is_array() {
        arr(&result)
    } else {
        list(&result, "values")
    };
    let commits=values_commits.iter().filter_map(|v|{
        let message=first(v,&["title","message"]).or_else(||first(&v["commit"],&["message"])).unwrap_or("");
        let date=first(v,&["committed_date","date"]).or_else(||first(&v["commit"]["committer"],&["date"]))?;
        Some(json!({"oid":first(v,&["sha","id","hash"])?,"messageHeadline":message.lines().next().unwrap_or(""),"committedDate":date}))
    }).collect::<Vec<_>>();
    Ok(
        json!({"comments":comments,"commentCount":comments.len(),"commentsTruncated":values.len()==100,
        "reviewThreads":threads,"overviewThreads":overview,"commits":commits}),
    )
}
