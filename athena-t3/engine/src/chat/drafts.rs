//! An unsent composer has a thread ID, but no durable T3 thread. Keep files
//! bounded in memory until a live tool request in that same thread names them.
use super::*;
use crate::host::AttachmentType;
use std::time::Instant;

const TTL: Duration = Duration::from_secs(15 * 60);
const MAX_BYTES: usize = 16 * 1024 * 1024;
type Key = (PathBuf, String);
struct Staged {
    bytes: Vec<u8>,
    sha: String,
    kind: AttachmentType,
    expires: Instant,
}
static STAGED: LazyLock<Mutex<HashMap<Key, Staged>>> = LazyLock::new(Mutex::default);

pub(crate) fn stage(
    dir: &Path,
    thread: &str,
    kind: AttachmentType,
    bytes: Vec<u8>,
    sha: String,
) -> Result<String> {
    selection::validate(kind, &bytes, &sha)?;
    let reference = kind.reference(&sha)?;
    let database = path(dir, thread);
    if database.exists() {
        return Err(invalid(
            "This thread already exists. Reopen its outputs and try again.",
        ));
    }
    let key = (database, reference.clone());
    let mut staged = STAGED.lock().unwrap();
    let now = Instant::now();
    staged.retain(|_, v| v.expires > now);
    if let Some(old) = staged.get(&key) {
        if old.sha != sha {
            return Err(invalid("Conflicting file reference."));
        }
        return Ok(reference);
    }
    if staged.len() >= 32
        || staged.values().map(|v| v.bytes.len()).sum::<usize>() + bytes.len() > MAX_BYTES
    {
        return Err(invalid(
            "Draft storage full. Send an existing message first.",
        ));
    }
    let expires = now + TTL;
    staged.insert(
        key.clone(),
        Staged {
            bytes,
            sha,
            kind,
            expires,
        },
    );
    drop(staged);
    // A dropped composer must not leave a permanent file in an uncreated thread.
    tokio::spawn(async move {
        tokio::time::sleep(TTL).await;
        let mut staged = STAGED.lock().unwrap();
        if staged.get(&key).is_some_and(|v| v.expires == expires) {
            staged.remove(&key);
        }
    });
    Ok(reference)
}

pub(super) fn clear(dir: &Path) {
    STAGED
        .lock()
        .unwrap()
        .retain(|(db, _), _| db.parent().and_then(Path::parent) != Some(dir));
}

pub(super) fn resolve(db: &Path, store: &DesktopStore, reference: &str) -> Result<Selection> {
    if let Some(existing) = selection::alias(store, reference)? {
        return Ok(existing);
    }
    let staged = STAGED
        .lock()
        .unwrap()
        .remove(&(db.to_owned(), reference.to_owned()))
        .filter(|s| s.expires > Instant::now())
        .ok_or_else(|| {
            invalid(
                "No active attachment in this conversation. Ask the user to select the file again.",
            )
        })?;
    selection::save(store, staged.kind, &staged.bytes, &staged.sha)?;
    selection::alias(store, reference)?.ok_or_else(|| invalid("File reference unavailable."))
}

#[tokio::test]
async fn only_a_live_request_for_that_draft_can_promote_its_selection() {
    use crate::host::{Action, ResearchSession, Response, ToolCall};
    let tmp = tempfile::tempdir().unwrap();
    let data = b"time,score\n0,2\n1,4\n".to_vec();
    let sha = format!("{:x}", Sha256::digest(&data));
    let stage_csv = |thread| {
        stage(
            tmp.path(),
            thread,
            AttachmentType::Csv,
            data.clone(),
            sha.clone(),
        )
        .unwrap()
    };
    let id = stage_csv("fresh");
    assert!(!path(tmp.path(), "fresh").exists());
    let call = || ToolCall {
        action: Action::AnalyzeCsv,
        input: json!({"source":id,"column":"score"}),
    };
    let session = |thread: &str| ResearchSession::new(tmp.path(), thread).unwrap();
    assert!(session("elsewhere").request(call()).await.is_err());
    assert!(!path(tmp.path(), "fresh").exists());
    let Response::Approval(prompt) = session("fresh").request(call()).await.unwrap() else {
        panic!("approval")
    };
    assert!(prompt.message.contains(&sha));
    assert_eq!(
        prompt.accept().await.unwrap()["measurements"]["statistics"]["statistics"][0]["mean"],
        3.0
    );
    assert!(matches!(
        session("fresh").request(call()).await.unwrap(),
        Response::Approval(_)
    ));
    assert_eq!(stage_csv("abandoned"), id);
    clear(tmp.path());
    assert!(session("abandoned").request(call()).await.is_err());
    assert!(session("fresh")
        .open(&session("elsewhere").attach_csv(data, sha).await.unwrap())
        .await
        .is_err());
}
