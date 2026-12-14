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
    folds.choices(a, &files).insert(files[0].key, true);
    assert!(Folds::expanded(folds.choices(b, &files), &files, true).is_empty());
    assert_eq!(
        Folds::expanded(folds.choices(a, &files), &files, true),
        HashSet::from([files[0].key])
    );
    assert!(folds.choices(a, &files[1..]).is_empty());
    assert!(folds.choices(a, &files).is_empty());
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

#[test]
fn manual_snapshot_wins_for_known_files_and_a_new_path_inherits_the_default() {
    let text = patch("a") + &patch("b") + &patch("c");
    let lines = text.lines().collect::<Vec<_>>();
    let data = [row("a"), row("b"), row("c")];
    let files = sections(&data, &lines).unwrap();
    let ids = |indexes: &[usize]| {
        indexes
            .iter()
            .map(|&n| files[n].key)
            .collect::<HashSet<_>>()
    };
    let mut f = Folds::default();
    let scope = Id::new("original");
    let choices = f.choices(scope, &files[..2]);
    assert!(Folds::expanded(choices, &files[..2], true).is_empty());
    assert_eq!(Folds::expanded(choices, &files[..2], false), ids(&[0, 1]));
    Folds::remember(choices, &files[..2], &ids(&[0]));
    assert_eq!(Folds::expanded(choices, &files, true), ids(&[0]));
    assert_eq!(Folds::expanded(choices, &files, false), ids(&[0, 2]));
    Folds::remember(choices, &files, &HashSet::new());
    assert!(Folds::expanded(choices, &files, false).is_empty());
    for i in 0..8 {
        f.choices(Id::new(("unrelated", i)), &files);
    }
    assert_eq!(f.0.len(), 8);
    assert_eq!(f.0.first().unwrap().0, Id::new(("unrelated", 0)));
    assert_eq!(f.0.last().unwrap().0, Id::new(("unrelated", 7)));
    f.choices(Id::new(("unrelated", 0)), &files);
    assert_eq!(
        Folds::expanded(f.choices(scope, &files), &files, false),
        ids(&[0, 1, 2])
    );
    assert!(!f.0.iter().any(|(id, _)| *id == Id::new(("unrelated", 1))));
    assert!(f.0.iter().any(|(id, _)| *id == Id::new(("unrelated", 0))));
}

#[test]
fn window_diff_default_is_collapsed_and_bad_values_preserve_other_preferences() {
    use crate::settings::Settings;
    assert!(
        Settings::new(&json!({"preferences":{"compact":true}}))
            .prefs
            .diff_files_collapsed
    );
    for (raw, collapsed) in [
        (json!(true), true),
        (json!(false), false),
        (json!(null), true),
        (json!("false"), true),
        (json!(1), true),
    ] {
        let pref=Settings::new(&json!({"preferences":{"diffFilesCollapsed":raw,"compact":true,"theme":"dark","stash":["메모"]}})).prefs;
        assert_eq!(pref.diff_files_collapsed, collapsed);
        let wire = json!({"preferences":pref});
        assert_eq!(wire["preferences"]["diffFilesCollapsed"], collapsed);
        let p = Settings::new(&wire).prefs;
        assert!(p.compact);
        assert_eq!(p.theme, "dark");
        assert_eq!(p.stash[0].text, "메모");
    }
}

#[test]
fn change_filter_agrees_with_test_mock_and_generated_file_names() {
    for path in [
        "test/fixtures/pr.json",
        "src/MockTransport.ts",
        "src/agent.eval.ts",
        "__mocks__/Button.stories.tsx",
        "Card.SPEC-d.mTsX",
        "schema_test.go",
        "a.cy.jsx",
        "package/__TEST__/entry",
        "conftest.py",
        "test_runner.py",
        "src/file.snap",
        "FooTests.swift",
        "FooSpec.java",
        "mocks-auth",
        "stubs",
        "group/fixtures/상담.json",
        "x.fixture.yml",
        "lib/jest.setup.ts",
    ] {
        assert!(test_file(path), "{path}");
    }
    for path in [
        "src/contest.py",
        "src/Mockup.ts",
        "Latest.java",
        "pnpm-lock.yaml",
        "convex/_generated/api.d.ts",
        "README.md",
        "tests/__generated__/x.spec.ts",
        "mocks/yarn.lock",
        "tests/Cargo.lock",
        "tests/x.gen.pb",
        "tests/mock.js.map",
        "test_.py",
        "a.cy.py",
        "module.test.",
        "specimen.md",
        r"tests\guide.txt",
    ] {
        assert!(!test_file(path), "{path}");
    }
}

#[test]
fn toggling_visible_files_does_not_discard_hidden_choices() {
    let original = patch("one.rs") + &patch("two.test.ts") + &patch("MockFile.ts");
    let lines = original.lines().collect::<Vec<_>>();
    let metadata = [row("one.rs"), row("two.test.ts"), row("MockFile.ts")];
    let mut files = sections(&metadata, &lines).unwrap();
    let scope = Id::new("test-view");
    let mut fold = Folds::default();
    let choices = fold.choices(scope, &files);
    let test = files[1].key;
    let source = files[0].key;
    Folds::remember(choices, &files, &HashSet::from([test]));
    files.retain(|f| !test_file(f.path));
    Folds::remember(choices, &files, &HashSet::from([source]));
    let all = sections(&metadata, &lines).unwrap();
    assert_eq!(
        Folds::expanded(choices, &all, true),
        HashSet::from([test, source])
    );
    Folds::remember(choices, &files, &HashSet::new());
    assert_eq!(Folds::expanded(choices, &all, false), HashSet::from([test]));
}

#[test]
fn malformed_diff_filter_cannot_hide_changes_or_reset_unrelated_settings() {
    use crate::settings::Settings;
    for value in [
        json!(true),
        json!(false),
        json!("true"),
        json!(1),
        Value::Null,
    ] {
        let state = json!({"preferences":{"compact":true,"diffHideTestFiles":value,"diffFilesCollapsed":false}});
        let prefs = Settings::new(&state).prefs;
        assert!(prefs.compact && !prefs.diff_files_collapsed);
        assert_eq!(prefs.diff_hide_test_files, value == true);
        let reloaded = Settings::new(&json!({"preferences":prefs}));
        assert_eq!(reloaded.prefs.diff_hide_test_files, value == true);
    }
}
