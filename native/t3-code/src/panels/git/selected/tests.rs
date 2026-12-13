use super::*;
fn raw(path: &str, patch: &str, kind: &str, a: u64, d: u64) -> Value {
    json!({"files":[{"path":path,"previousPath":null,"changeType":kind,"additions":a,"deletions":d}],"diff":patch,"truncated":false,"patchesDeferred":false})
}
fn change(path: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\n--- a/{path}\t\n+++ b/{path}\t\n@@ -1 +1 @@\n---literal\n+++literal\n"
    )
}

#[test]
fn exact_section_even_when_a_directory_ends_in_space_b() {
    let a = "foo.rs";
    let b = "notes b/foo.rs";
    for (p, q) in [(a, b), (b, a)] {
        let mut all = raw(p, &(change(p) + &change(q)), "change", 1, 1);
        all["files"]
            .as_array_mut()
            .unwrap()
            .push(raw(q, "", "change", 1, 1)["files"][0].clone());
        for path in [p, q] {
            let (lines, added, removed) = section(&all, path).unwrap();
            assert_eq!((added, removed), (1, 1));
            assert_eq!(lines.join("\n") + "\n", change(path));
        }
    }
}

#[test]
fn literal_and_c_quoted_names_untracked_and_empty_content() {
    let p = "한 글.md";
    assert!(section(&raw(p, &change(p), "change", 1, 1), p).is_some());
    let file = "a\"b\tc\\d\n한글";
    let text = "diff --git \"a/a\\\"b\\tc\\\\d\\n한글\" \"b/a\\\"b\\tc\\\\d\\n한글\"\nnew file mode 100644\nindex 0000000..0fa1a90\n--- /dev/null\n+++ \"b/a\\\"b\\tc\\\\d\\n한글\"\n@@ -0,0 +1 @@\n+new\n\\ No newline at end of file\n";
    let (lines, _, _) = section(&raw(file, text, "new", 1, 0), file)
        .map(|(rows, a, d)| (rows.join("\n"), a, d))
        .unwrap();
    assert_eq!(lines + "\n", text);
    let empty = "diff --git a/new b/new\nnew file mode 100644\nindex 0000000..e69de29\n";
    assert!(section(&raw("new", empty, "new", 0, 0), "new").is_some());
    let mode = "diff --git a/a b/a\nold mode 100644\nnew mode 100755\n";
    assert!(section(&raw("a", mode, "change", 0, 0), "a").is_some());
    let binary =
        "diff --git a/a b/a\nindex 1234567..abcdef0 100644\nBinary files a/a and b/a differ\n";
    assert!(section(&raw("a", binary, "change", 0, 0), "a").is_some());
}
#[test]
fn ambiguous_metadata_incomplete_or_missing_section_cannot_be_copied() {
    let p = change("a");
    for bad in [
        p.clone() + &p,
        change("b b/a"),
        p.replace("--- a/a", "--- a/x"),
        p.replace("a/a b/a", "a/z b/a"),
        p.replace("@@ -1 +1", "@@ -1 +1,2"),
        p.replace("+++literal\n", ""),
        p.trim_end().into(),
        String::new(),
    ] {
        assert!(section(&raw("a", &bad, "change", 1, 1), "a").is_none());
    }
    let input = raw("a", &p, "change", 1, 1);
    for key in ["truncated", "patchesDeferred"] {
        let mut bad = input.clone();
        bad[key] = json!(true);
        assert!(section(&bad, "a").is_none());
    }
    for (key, val) in [
        ("previousPath", json!("b")),
        ("changeType", json!("new")),
        ("additions", json!(2)),
        ("deletions", Value::Null),
    ] {
        let mut bad = input.clone();
        bad["files"][0][key] = val;
        assert!(section(&bad, "a").is_none());
    }
    let mut bad = input.clone();
    bad["files"]
        .as_array_mut()
        .unwrap()
        .push(input["files"][0].clone());
    assert!(section(&bad, "a").is_none());
}
