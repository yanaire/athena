//! The panel can only retrieve the immutable outputs of its thread.
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Read {
    Outputs {
        thread: String,
    },
    Output {
        thread: String,
        name: String,
        version: u64,
    },
}

pub(super) async fn handle(dir: PathBuf, input: String) -> Value {
    let (thread, item) = match serde_json::from_str::<Read>(&input) {
        Ok(Read::Outputs { thread }) => (thread, None),
        Ok(Read::Output {
            thread,
            name,
            version,
        }) => (thread, Some((name, version))),
        Err(_) => return json!({"error":"Invalid output request."}),
    };
    if thread.trim().is_empty() || thread.len() > 512 {
        return json!({"error":"Invalid T3 thread."});
    }
    match tokio::task::spawn_blocking(move || {
        super::chat::outputs(&dir, &thread, item.as_ref().map(|(n, v)| (n.as_str(), *v)))
    })
    .await
    {
        Ok(Ok(data)) => data,
        Ok(Err(e)) => json!({"error":e.message, "code":e.code}),
        Err(_) => json!({"error":"Output worker stopped."}),
    }
}

/// A separate, user-initiated endpoint accepts only bounded data, never a tool
/// request. Knowing an attachment ID confers no permission to run an analysis.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Upload {
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    media_type: crate::host::AttachmentType,
    thread: String,
    sha256: String,
    data: String,
}

pub(crate) async fn attach(dir: PathBuf, input: String) -> Value {
    use crate::host::ResearchSession;
    use base64::{engine::general_purpose::STANDARD, Engine};
    let bad = || json!({"error":"Choose a UTF-8 CSV up to 1 MiB or STEP up to 4 MiB.", "code":"invalid_selection"});
    if input.len() > 5_600_000 {
        return bad();
    }
    let Ok(Upload {
        draft,
        thread,
        media_type,
        sha256,
        data,
    }) = serde_json::from_str::<Upload>(&input)
    else {
        return bad();
    };
    let Ok(session) = ResearchSession::new(&dir, &thread) else {
        return bad();
    };
    let Ok(bytes) = STANDARD.decode(data) else {
        return bad();
    };
    if draft {
        let size = bytes.len();
        return match super::chat::stage(&dir, &thread, media_type, bytes, sha256) {
            Ok(reference) => json!({"reference":reference,"size":size,"draft":true}),
            Err(e) => json!({"error":e.message,"code":e.code}),
        };
    }
    match session.attach(media_type, bytes, sha256).await {
        Ok(r) => {
            json!({"reference":media_type.reference(&r.sha256).ok(),"source":{"mediaType":r.media_type,"version":r.version,"sha256":r.sha256},"size":r.size})
        }
        Err(e) => json!({"error":e.message,"code":e.code}),
    }
}
