//! Local composer stash rules shared by egui and the Rust/WASM client.
use serde_json::Value;

pub const MAX_ENTRIES: usize = 100;
pub const FULL: &str = "보관함에 메시지가 100개 있습니다. 먼저 일부를 복원하거나 삭제하세요.";

#[derive(Debug, PartialEq)]
pub enum Plan<'a> {
    Save(&'a str),
    RestoreOne,
    Toggle,
}

pub fn plan(text: &str, has_files: bool, count: usize) -> Result<Plan<'_>, &'static str> {
    let prompt = text.trim_end(); // Indentation on the first line can be code.
    if prompt.is_empty() && !has_files {
        return Ok(if count == 1 {
            Plan::RestoreOne
        } else {
            Plan::Toggle
        });
    }
    if count >= MAX_ENTRIES {
        return Err(FULL);
    }
    Ok(Plan::Save(prompt))
}

// Restore from the drawer *appends* to a draft. Validate the combined message
// before taking the entry, so neither side is lost when it would be too large.
pub fn merged(
    text: &str,
    files: &[Value],
    saved: &str,
    uploads: &[Value],
) -> Result<(String, Vec<Value>), &'static str> {
    let text = match (text.trim_end(), saved) {
        (_, "") => text.to_owned(),
        ("", _) => saved.to_owned(),
        (draft, _) => format!("{draft}\n\n{saved}"),
    };
    let mut combined = files.to_vec();
    for file in uploads {
        if !combined.iter().any(|other| other["id"] == file["id"]) {
            combined.push(file.clone());
        }
    }
    if text.len() > 1024 * 1024 || combined.len() > 32 {
        return Err("메시지가 너무 길거나 첨부가 32개를 넘습니다. 초안을 비운 뒤 복원하세요.");
    }
    Ok((text, combined))
}

#[cfg(test)]
mod tests {
    use super::{Plan::*, *};
    use serde_json::json;

    #[test]
    fn stash_trims_only_the_end_and_never_evicts_unsent_work() {
        assert_eq!(
            plan("    if ready:\n        code()  \n", false, 0),
            Ok(Save("    if ready:\n        code()"))
        );
        assert_eq!(plan(" ", true, 1), Ok(Save("")));
        assert_eq!(plan(" ", false, 1), Ok(RestoreOne));
        assert_eq!(plan("", false, 0), Ok(Toggle));
        assert_eq!(plan("", false, MAX_ENTRIES), Ok(Toggle));
        assert_eq!(plan("keep me", false, MAX_ENTRIES), Err(FULL));
    }

    #[test]
    fn append_preserves_indent_and_never_replaces_or_silently_drops_a_file() {
        let files = [json!({"id":"keep"})];
        let item = [json!({"id":"keep"}), json!({"id":"another"})];
        let (text, uploads) = merged("draft   ", &files, "    code()", &item).unwrap();
        assert_eq!(text, "draft\n\n    code()");
        assert_eq!(uploads, item);
        assert_eq!(
            merged("  ", &[], "    code()", &[]).unwrap().0,
            "    code()"
        );
        assert_eq!(merged("draft  ", &[], "", &files).unwrap().0, "draft  ");
        let full: Vec<_> = (0..32).map(|n| json!({"id":n})).collect();
        assert!(merged("", &full, "", &files).is_err());
        assert!(merged("hello", &[], "a".repeat(1024 * 1024).as_str(), &[]).is_err());
    }
}
