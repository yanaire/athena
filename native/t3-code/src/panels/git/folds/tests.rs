use super::*;

fn row(path: &str) -> Value {
    json!({"path":path,"previousPath":null,"changeType":"change","additions":1,"deletions":1})
}

fn patch(path: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1234567..abcdef0 100644\n--- a/{path}\n+++ b/{path}\n@@ -6,2 +6,2 @@\n context\n-old\n+new\n"
    )
}

#[test]
fn file_ranges_cover_the_exact_original_lines() {
    let text = patch("menu.rs") + &patch("src/한 글.rs");
    let lines = text.lines().collect::<Vec<_>>();
    let data = [row("menu.rs"), row("src/한 글.rs")];
    let files = sections(&data, &lines).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].lines, 0..8);
    assert_eq!(files[1].lines, 8..16);
    assert_eq!(files[1].path, "src/한 글.rs");
    let mut folds = Folds::default();
    let a = Id::new("a");
    let b = Id::new("b");
    folds.expanded(a, &files).insert(files[0].key);
    assert!(folds.expanded(b, &files).is_empty());
    assert_eq!(folds.expanded(a, &files), &HashSet::from([files[0].key]));
    assert!(folds.expanded(a, &files[1..]).is_empty());
    assert!(folds.expanded(a, &files).is_empty());
}

#[test]
fn new_deleted_and_repeated_hunks_are_not_counted_as_file_headers() {
    let new = "diff --git a/a b/a\nnew file mode 100644\n--- /dev/null\n+++ b/a\n@@ -0,0 +1 @@\n+diff --git a/b b/b\n\\ No newline at end of file\n";
    let old = "diff --git a/b b/b\ndeleted file mode 100644\n--- a/b\n+++ /dev/null\n@@ -1 +0,0 @@\n-delete\n";
    let change = patch("menu.rs") + "@@ -12 +12 @@ fn foo()\n---literal\n+++literal\n";
    let text = new.to_owned() + old + &change;
    let lines = text.lines().collect::<Vec<_>>();
    let mut data = [row("a"), row("b"), row("menu.rs")];
    data[0]["changeType"] = json!("new");
    data[0]["deletions"] = json!(0);
    data[1]["changeType"] = json!("deleted");
    data[1]["additions"] = json!(0);
    data[2]["additions"] = json!(2);
    data[2]["deletions"] = json!(2);
    assert_eq!(sections(&data, &lines).unwrap().len(), 3);
}

#[test]
fn any_unmatched_or_partial_section_keeps_the_entire_raw_view() {
    for path in [
        "x b/y",
        "../x",
        "/x",
        "a//b",
        "\"quoted\"",
        "abc\\def",
        "bad\tpath",
        "",
    ] {
        assert!(sections(&[row(path)], &patch(path).lines().collect::<Vec<_>>()).is_none());
    }
    let p = patch("a");
    for bad in [
        p.replace("a/a b/a", "a/b b/a"),
        p.replace("+++ b/a", "+++ b/b"),
        p.replace("-6,2", "-6,3"),
        p.replace("index 1234567..abcdef0 100644", "index bad"),
        p.replace("100644", "100848"),
        p.replace("+new\n", ""),
        p.replace("@@ -6,2", "@@ -bad"),
        p.clone() + "[truncated]\n",
        p.clone() + &patch("b"),
    ] {
        assert!(sections(&[row("a")], &bad.lines().collect::<Vec<_>>()).is_none());
    }
    let dup = p.clone() + &p;
    let two = dup.lines().collect::<Vec<_>>();
    assert!(sections(&[row("a"), row("a")], &two).is_none());
    let mut mismatch = row("a");
    mismatch["additions"] = json!(8);
    assert!(sections(&[mismatch], &p.lines().collect::<Vec<_>>()).is_none());
}
