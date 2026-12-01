//! The Mistral Chat Completions wire requires nine alphanumeric tool IDs.
use athena_core::Message;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct ToolIds {
    by_id: HashMap<String, String>,
    used: HashSet<String>,
}

impl ToolIds {
    pub(crate) fn for_history(messages: &[Message]) -> Self {
        // Reserve service-issued IDs before mapping history received from another
        // provider, so a derived ID cannot take an existing service-issued ID.
        let mut ids = Self::default();
        for id in messages.iter().flat_map(|message| {
            message
                .tool_call_id
                .iter()
                .chain(message.tool_calls.iter().map(|call| &call.id))
        }) {
            if id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                ids.by_id.insert(id.clone(), id.clone());
                ids.used.insert(id.clone());
            }
        }
        ids
    }

    pub(crate) fn wire_id(&mut self, id: &str) -> String {
        if let Some(mapped) = self.by_id.get(id) {
            return mapped.clone();
        }
        let mut suffix = 0u64;
        loop {
            let mut hash = Sha256::new();
            hash.update(id.as_bytes());
            hash.update(suffix.to_be_bytes());
            let candidate = format!("{:x}", hash.finalize())[..9].to_owned();
            if self.used.insert(candidate.clone()) {
                self.by_id.insert(id.to_owned(), candidate.clone());
                return candidate;
            }
            suffix += 1;
        }
    }
}
pub(crate) fn image_input(model: &str) -> bool {
    // https://docs.mistral.ai/inference/conversations/vision
    matches!(
        model,
        "mistral-large-4"
            | "mistral-large-4-0"
            | "mistral-large"
            | "mistral-large-2512"
            | "mistral-medium-3-5"
            | "mistral-small-2603"
            | "mistral-small-4-0-26-03"
            | "mistral-small-latest"
            | "ministral-14b-2512"
            | "ministral-8b-2512"
            | "ministral-3b-2512"
    )
}
