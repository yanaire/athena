//! The stash is local to an authenticated session on one host. Never infer
//! attachment provenance from a thread id, origin, or the current selection.
use crate::prompt_stash::MAX_ENTRIES;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub text: String,
    pub files: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    session: String,
    environment: String,
    pub entries: Vec<Entry>,
}

impl Book {
    pub fn new(session: &str, environment: &str) -> Self {
        Self {
            session: session.to_owned(),
            environment: environment.to_owned(),
            entries: vec![],
        }
    }

    pub fn key(&self) -> Option<String> {
        if self.session.is_empty() || self.environment.is_empty() {
            return None;
        }
        Some(format!(
            "t3/stash/v1/{}",
            json!([self.session, self.environment])
        ))
    }

    pub fn decode(&self, value: &str) -> Option<Self> {
        let other: Self = serde_json::from_str(value).ok()?;
        let mut ids = HashSet::new();
        if self.key().is_none()
            || self.session != other.session
            || self.environment != other.environment
            || other.entries.len() > MAX_ENTRIES
            || other.entries.iter().any(|entry| {
                entry.id.is_empty()
                    || !ids.insert(&entry.id)
                    || (entry.text.trim().is_empty() && entry.files.is_empty())
                    || entry.files.len() > 32
                    || !entry.files.iter().all(valid_upload)
            })
        {
            return None;
        }
        Some(other)
    }
}

fn valid_upload(file: &Value) -> bool {
    // Only the descriptor produced by the local upload flow can be restored.
    file.as_object().is_some_and(|map| map.len() == 5)
        && file["id"].as_str().is_some_and(|id| !id.is_empty())
        && file["name"].is_string()
        && file["mimeType"].is_string()
        && matches!(file["type"].as_str(), Some("file" | "image"))
        && file["sizeBytes"].as_u64().is_some_and(|n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_unknown_owners_and_rekeyed_storage_even_with_the_same_attachment_id() {
        let mut a = Book::new("a", "server");
        let b = Book::new("a", "other");
        let c = Book::new("new-user", "server");
        assert_ne!(a.key(), b.key());
        assert_ne!(a.key(), c.key());
        assert_eq!(Book::new("a", "").key(), None);
        assert_eq!(Book::new("", "b").key(), None);
        a.entries.push(Entry { id: "1".into(), text: "".into(),
            files: vec![json!({"type":"file","id":"file-1","name":"notes.txt","mimeType":"text/plain","sizeBytes": 8})] });
        let blob = serde_json::to_string(&a).unwrap();
        assert_eq!(a.decode(&blob).as_ref(), Some(&a));
        assert!(b.decode(&blob).is_none());
        assert!(c.decode(&blob).is_none());
        a.entries[0].files[0]["environmentId"] = json!("foreign");
        assert!(a.decode(&serde_json::to_string(&a).unwrap()).is_none());
    }

    #[test]
    fn invalid_or_ambiguous_storage_is_not_treated_as_an_empty_stash() {
        let mut book = Book::new("user", "env");
        let same = Entry {
            id: "duplicate".into(),
            text: "draft".into(),
            files: vec![],
        };
        book.entries = vec![same.clone(), same];
        assert!(
            book.decode(&serde_json::to_string(&book).unwrap())
                .is_none()
        );
        assert!(book.decode("{").is_none());
    }
}
