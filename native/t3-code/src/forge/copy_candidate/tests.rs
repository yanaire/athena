use super::*;

fn sample() -> (Value, Value, Value) {
    let r = json!({"projectId":"p","repository":"owner/repo","host":"github.com","number":7,
        "expectedAccountId":"github:github.com:12"});
    let i = json!({"provider":"github","host":"github.com","workspaceRoot":"root",
        "viewer":"alice", "accountId":"github:github.com:12"});
    let v = json!({"provider":"github","workspaceRoot":"root","viewer":"Alice","projectId":"p",
        "repository":"owner/repo","host":"github.com","number":7,"url":"https://github.com/owner/repo/pull/7"});
    (r, v, i)
}

#[test]
fn require_one_canonical_url_for_this_repository_and_account() {
    let (r, v, i) = sample();
    assert_eq!(checked_url(&r, &v, &i, "root"), v["url"].as_str());
    for url in [
        "https://github.com/owner/repo/pull/07",
        "http://github.com/owner/repo/pull/7",
        "https://github.com/owner/repo/pull/7?query",
        "https://github.com/owner/repo/pull/7#files",
        "https://github.com/owner/repo/pull/7\n",
        "https://github.com/owner/repo/issues/7",
        "https://github.com@other.invalid/owner/repo/pull/7",
        "https://github.com:443/owner/repo/pull/7",
        "https://github.com/%6fwner/repo/pull/7",
        "https://github.com/owner/repo/pull/9",
    ] {
        let mut d = v.clone();
        d["url"] = json!(url);
        assert_eq!(checked_url(&r, &d, &i, "root"), None);
    }
    for repo in [
        "owner/repo/other",
        "owner/..",
        "./repo",
        "a%2fb/c",
        "owner/",
        "owner\\other/repo",
        "owner/한글",
    ] {
        let (mut r, mut d, i) = sample();
        r["repository"] = json!(repo);
        d["repository"] = json!(repo);
        d["url"] = json!(format!("https://github.com/{repo}/pull/7"));
        assert_eq!(checked_url(&r, &d, &i, "root"), None);
    }
    for key in [
        "host",
        "projectId",
        "number",
        "repository",
        "viewer",
        "provider",
        "workspaceRoot",
        "url",
    ] {
        let mut d = v.clone();
        d[key] = Value::Null;
        assert_eq!(checked_url(&r, &d, &i, "root"), None);
    }
    for key in ["host", "accountId", "viewer", "provider", "workspaceRoot"] {
        let mut account = i.clone();
        account[key] = json!("other");
        assert_eq!(checked_url(&r, &v, &account, "root"), None);
    }
}

#[test]
fn a_failed_half_never_revives_from_the_other_reply() {
    for (a, b) in [
        (Task::Identity, Task::Detail),
        (Task::Detail, Task::Identity),
    ] {
        for (first, second) in [(true, false), (false, true), (true, true)] {
            let mut slot = Some(Read {
                scope: Id::new("fixture"),
                serial: 1,
                pair: true,
                routed: false,
                loaded: false,
            });
            Read::observe(&mut slot, a, first);
            assert!(!slot.as_ref().is_some_and(|r| r.routed && r.loaded));
            Read::observe(&mut slot, Task::Activity, false);
            Read::observe(&mut slot, b, second);
            assert_eq!(slot.is_some_and(|r| r.routed && r.loaded), first && second);
        }
    }
}
