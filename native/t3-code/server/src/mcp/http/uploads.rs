//! Upload URLs are granted to a single turn, with one POST per grant.
//! Handled on this listener so an embedded desktop needs no public web port.
use super::*;
use axum::{body::Body, extract::Path as Param};
use std::time::Duration;
pub(crate) const NAMES: &[&str] = &[
    "t3_attachment_prepare_upload",
    "t3_attachment_discard",
    "t3_thread_send_attachments",
];

pub(super) fn invoke(state: &Context, name: &str, input: Value) -> Result<Value> {
    let turn = &state.turn;
    actions::check_caller(turn)?;
    let host = &turn.host;
    let mut pending = state
        .uploads
        .lock()
        .map_err(|_| anyhow!("Attachment service unavailable"))?;
    match name {
        "t3_attachment_prepare_upload" => {
            ensure!(pending.len() < 32, "Too many outstanding uploads");
            let mut issued = host.assets("attachments.createUploadUrl", &input["upload"])?;
            let path = required(&issued, "relativeUrl")?.to_owned();
            let id = required(&issued, "attachmentId")?.to_owned();
            pending.insert(id, path.clone());
            issued["uploadUrl"] = json!(format!("http://{}{path}", state.authority));
            Ok(issued)
        }
        "t3_attachment_discard" => {
            let id = required(&input, "attachmentId")?;
            ensure!(
                pending.remove(id).is_some(),
                "No pending upload in this turn"
            );
            host.assets("attachments.delete", &input)?;
            Ok(json!({}))
        }
        "t3_thread_send_attachments" => {
            let mut ids = BTreeSet::new();
            for entry in rows(&input, "attachments") {
                let id = required(entry, "id")?;
                ensure!(
                    pending.contains_key(id) && ids.insert(id),
                    "Expected a distinct attachment uploaded in this turn"
                );
            }
            let result = actions::send_files(turn, &input)?;
            for id in ids {
                pending.remove(id);
            }
            Ok(result)
        }
        _ => bail!("Unknown attachment tool"),
    }
}
pub(super) async fn upload(
    State(state): State<Arc<Context>>,
    Param(token): Param<String>,
    headers: HeaderMap,
    body: Body,
) -> StatusCode {
    if !same_host(&state, &headers) {
        return StatusCode::FORBIDDEN;
    }
    let Ok(_slot) = state.transfers.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS;
    };
    let path = format!("/api/attachments/upload/{token}");
    let id = state.uploads.lock().ok().and_then(|mut all| {
        all.iter_mut().find_map(|(id, value)| {
            if *value != path {
                return None;
            }
            value.clear();
            Some(id.clone())
        })
    });
    let Some(id) = id else {
        return StatusCode::NOT_FOUND;
    };
    let task = crate::assets::upload(State(state.turn.host.clone()), Param(token), body);
    let result = tokio::time::timeout(Duration::from_secs(120), task)
        .await
        .unwrap_or(StatusCode::REQUEST_TIMEOUT);
    if state.cancel.is_cancelled() || !state.uploads.lock().is_ok_and(|all| all.contains_key(&id)) {
        let _ = state
            .turn
            .host
            .assets("attachments.delete", &json!({"attachmentId":id}));
        return StatusCode::GONE;
    }
    result
}
impl Drop for Context {
    fn drop(&mut self) {
        if let Ok(pending) = self.uploads.get_mut() {
            for id in pending.keys() {
                let _ = self
                    .turn
                    .host
                    .assets("attachments.delete", &json!({"attachmentId":id}));
            }
        }
    }
}
