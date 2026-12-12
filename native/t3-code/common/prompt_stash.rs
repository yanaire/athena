//! Local composer stash rules shared by egui and the Rust/WASM client.
use serde_json::Value;

pub const MAX_ENTRIES: usize = 100;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
const MAX_FILES: usize = 32;

// Match the queue's UTF-8 byte limit before taking ownership of a draft.
// Otherwise a successful stash can produce an entry that cannot be restored.
fn fits(text: &str, files: usize) -> bool {
    text.len() <= MAX_TEXT_BYTES && files <= MAX_FILES
}

pub const FULL: &str = "보관함에 메시지가 100개 있습니다. 먼저 일부를 복원하거나 삭제하세요.";

#[derive(Debug, PartialEq)]
pub enum Plan<'a> {
    Save(&'a str),
    RestoreOne,
    Toggle,
}

pub fn plan(text: &str, files: usize, count: usize) -> Result<Plan<'_>, &'static str> {
    let prompt = text.trim_end(); // Indentation on the first line can be code.
    if prompt.is_empty() && files == 0 {
        return Ok(if count == 1 {
            Plan::RestoreOne
        } else {
            Plan::Toggle
        });
    }
    if count >= MAX_ENTRIES {
        return Err(FULL);
    }
    if !fits(prompt, files) {
        return Err("메시지는 최대 1 MiB, 첨부는 최대 32개까지 보관할 수 있습니다.");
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
    if !fits(&text, combined.len()) {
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
            plan("    if ready:\n        code()  \n", 0, 0),
            Ok(Save("    if ready:\n        code()"))
        );
        assert_eq!(plan(" ", 1, 1), Ok(Save("")));
        assert_eq!(plan(" ", 0, 1), Ok(RestoreOne));
        assert_eq!(plan("", 0, 0), Ok(Toggle));
        assert_eq!(plan("", 0, MAX_ENTRIES), Ok(Toggle));
        assert_eq!(plan("keep me", 0, MAX_ENTRIES), Err(FULL));
    }

    #[test]
    fn stash_accepts_exactly_the_restore_limits_and_counts_utf8_bytes() {
        let mut text = "한".repeat(MAX_TEXT_BYTES / 3);
        text.push('a');
        assert_eq!(text.len(), MAX_TEXT_BYTES);
        assert_eq!(plan(&text, 32, 0), Ok(Save(&text)));
        assert!(plan("", 33, 0).is_err());
        text.push(' ');
        assert_eq!(plan(&text, 0, 0), Ok(Save(text.trim_end())));
        text.pop();
        text.push('b');
        assert!(plan(&text, 0, 0).is_err());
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
