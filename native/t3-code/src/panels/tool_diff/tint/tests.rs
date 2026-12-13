use super::*;
use serde_json::json;

#[test]
fn complete_bare_and_named_hunks_only() {
    let item = json!({"fileName":"src/한글.rs"});
    for (text, expected) in [
        ("@@ -1 +1 @@\n-old\n+new", " -+"),
        ("@@ -0,0 +1 @@\n+new\n", " +"),
        ("@@ -1 +0,0 @@\n-old\n", " -"),
        (
            "@@ -4,2 +4,2 @@ function\r\n context\r\n-전\r\n+후\r\n",
            "  -+",
        ),
        (
            "--- a/src/한글.rs\n+++ b/src/한글.rs\n@@ -1 +1,2 @@\n a\n+한\n@@ -4 +5 @@\n-1\n+2",
            "    + -+",
        ),
    ] {
        assert_eq!(classify(&item, text).as_deref(), Some(expected.as_bytes()));
    }
}

#[test]
fn malformed_metadata_or_later_hunk_preserves_the_whole_original() {
    let ok = "@@ -1 +1 @@\n-a\n+b\n";
    let item = json!({"fileName":"f"});
    for text in [
        "not a patch",
        "-a\n+b",
        "@@ -1 +1 @@\n-a",
        "@@ -1 +1 @@\n a",
        "@@ -1 +1 @@\n-a\n+b\n+c",
        "@@ -2 +2 @@\n-a\n+b\n@@ -1 +1 @@\n-a\n+b",
        "@@ -1 +1 @@\n-a\n+b\n@@ -8 +8 @@\n-only",
        "@@ -1 +1 @@\n--- f\n+++ f",
        "@@ -0 +0 @@\n-a\n+b",
        "@@ -1 +1 @@\n-a\n+b\n--- f\n+++ f\n@@ -1 +1 @@\n-c\n+d",
        "--- a/f\n+++ b/other\n@@ -1 +1 @@\n-a\n+b",
        "@@ -1 +1 @@\n-a\n+b\u{0}",
        "@@ -1 +1 @@\n-a\n+\u{202e}b",
        "@@ -9999999999999999999999999 +1 @@\n-a\n+b",
        &format!("{ok}{}", "x".repeat(MAX_BYTES)),
        &format!("@@ -0,0 +1,{MAX_LINES} @@\n{}", "+x\n".repeat(MAX_LINES)),
    ] {
        assert_eq!(classify(&item, text), None);
    }
    for other in [
        json!({"truncated":true}),
        json!({"changes":[{},{}]}),
        json!({"changes":[{"operation":"add"}]}),
        json!({"streaming":"no"}),
    ] {
        let mut row = item.clone();
        row.as_object_mut()
            .unwrap()
            .extend(other.as_object().unwrap().clone());
        assert_eq!(classify(&row, ok), None);
    }
}

#[test]
fn color_is_the_only_format_change_and_never_applies_to_a_pair() {
    let text = "@@ -1,2 +1,2 @@\r\n α\tβ\r\n-기존\r\n+변경\r\n";
    let item = json!({"fileName":"f"});
    egui::__run_test_ui(|ui| {
        let job = |enabled| {
            label(ui, &item, text, enabled).into_layout_job(
                ui.style(),
                FontSelection::Default,
                ui.text_valign(),
            )
        };
        let base = job(false);
        let styled = job(true);
        assert_eq!(base.sections.len(), 1);
        assert_eq!(styled.text, text);
        assert_eq!(styled.sections.len(), 4);
        for (i, (section, line)) in styled
            .sections
            .iter()
            .zip(text.split_inclusive('\n'))
            .enumerate()
        {
            assert_eq!(&styled.text[section.byte_range.clone()], line);
            let mut want = base.sections[0].format.clone();
            if i == 2 {
                want.color = error_color();
            }
            if i == 3 {
                want.color = success();
            }
            assert_eq!(section.format, want);
        }
    });
}
