//! Only a live controller can answer a file chooser. File bytes arrive
//! by authenticated HTTP or from an OS picker inside the desktop process.
//! No websocket command can name a local path to read or write.
use super::*;
use axum::{
    Extension, Router,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Query, State as HostState},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

const LIMIT: u64 = 100 * 1024 * 1024;
const DOWNLOAD_LIMIT: u64 = 512 * 1024 * 1024;

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/preview-stream/download", get(download))
        .route(
            "/api/preview-stream/upload",
            post(upload).layer(DefaultBodyLimit::max((LIMIT + 65536) as usize)),
        )
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Params {
    thread_id: String,
    tab_id: String,
    id: Option<String>,
    chooser: Option<String>,
    ws_ticket: Option<String>,
}
fn access(
    host: &Shared,
    args: &Params,
    session: Option<Extension<auth::Session>>,
    scope: &str,
) -> Result<(Arc<Tab>, auth::Session), StatusCode> {
    let session = host
        .auth
        .socket(session, args.ws_ticket.as_deref(), "media")
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !session.permits(scope) {
        return Err(StatusCode::FORBIDDEN);
    }
    let tab = host
        .preview
        .lookup(&args.thread_id, &args.tab_id)
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((tab, session))
}
fn safe_name(name: &str) -> String {
    let last = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('.');
    let mut out = String::new();
    for c in last.chars() {
        if out.len() + c.len_utf8() > 210 {
            break;
        }
        if c.is_control() || "<>:\"|?*".contains(c) {
            out.push('_')
        } else {
            out.push(c)
        }
    }
    if out.is_empty() { "file".into() } else { out }
}
fn quoted(name: &str) -> String {
    if name.is_ascii() {
        return format!("attachment; filename=\"{name}\"");
    }
    let encoded = url::form_urlencoded::byte_serialize(name.as_bytes())
        .collect::<String>()
        .replace('+', "%20");
    format!("attachment; filename=\"download\"; filename*=UTF-8''{encoded}")
}
pub(super) async fn accepted(page: &Page, params: &Value) -> String {
    let node = page
        .call(
            "DOM.describeNode",
            json!({"backendNodeId":params["backendNodeId"],"depth":0}),
        )
        .await
        .unwrap_or_default();
    rows(&node["node"], "attributes")
        .as_chunks::<2>()
        .0
        .iter()
        .find_map(|pair| {
            (pair[0] == "accept").then(|| short(pair[1].as_str().unwrap_or_default(), 512))
        })
        .unwrap_or_default()
}
pub(super) async fn download_event(tab: &Tab, method: &str, p: &Value) {
    let Ok(page) = tab.page() else { return };
    let key = s(p, "guid");
    if uuid::Uuid::parse_str(key).is_err() {
        return;
    }
    if method == "Browser.downloadWillBegin" {
        let cancel = {
            let mut row = lock(&tab.data);
            if row.frame_id.is_empty() || row.frame_id != s(p, "frameId") {
                return;
            }
            if row.pending_downloads.len() >= 6 || row.downloads.len() >= 32 || row.inline {
                true
            } else {
                let agent = row
                    .owner
                    .as_deref()
                    .is_some_and(|v| v.starts_with("agent:"));
                let file = safe_name(s(p, "suggestedFilename"));
                let url = short(s(p, "url"), 2048);
                row.pending_downloads.insert(
                    key.into(),
                    json!({"id":key,"url":url,"fileName":file,"agent":agent}),
                );
                false
            }
        };
        if cancel {
            let _ = page
                .browser
                .call("Browser.cancelDownload", json!({"guid":key}), None)
                .await;
        }
        return;
    }
    if method != "Browser.downloadProgress" || !lock(&tab.data).pending_downloads.contains_key(key)
    {
        return;
    }
    if p["state"] == "inProgress" {
        if p["receivedBytes"].as_f64().unwrap_or(0.) > DOWNLOAD_LIMIT as f64 {
            let _ = page
                .browser
                .call("Browser.cancelDownload", json!({"guid":key}), None)
                .await;
        }
        return;
    }
    let Some(mut download) = lock(&tab.data).pending_downloads.remove(key) else {
        return;
    };
    if p["state"] != "completed" {
        return;
    }
    let path = page.browser.downloads.path().join(key);
    let Ok(meta) = tokio::fs::symlink_metadata(&path).await else {
        return;
    };
    if !meta.is_file() || meta.len() > DOWNLOAD_LIMIT {
        let _ = tokio::fs::remove_file(path).await;
        return;
    }
    download["path"] = json!(path);
    download["sizeBytes"] = json!(meta.len());
    download["completedAt"] = json!(now());
    let message = notice(&download);
    lock(&tab.data).downloads.push_back(download);
    tab.signal(message);
}
pub(super) fn notice(download: &Value) -> Value {
    json!({"type":"download","id":download["id"],"fileName":download["fileName"],"sizeBytes":download["sizeBytes"]})
}
fn lookup(tab: &Tab, key: &str) -> Result<(PathBuf, String)> {
    let row = lock(&tab.data);
    let item = row
        .downloads
        .iter()
        .find(|v| v["id"] == key)
        .context("No such download")?;
    let path = tab.page()?.browser.downloads.path().join(key);
    ensure!(
        !path.is_symlink() && path.is_file(),
        "Download no longer available"
    );
    Ok((path, s(item, "fileName").to_owned()))
}
async fn download(
    HostState(host): HostState<Shared>,
    session: Option<Extension<auth::Session>>,
    Query(args): Query<Params>,
) -> Result<Response, StatusCode> {
    let (tab, _) = access(&host, &args, session, "orchestration:read")?;
    let (path, name) =
        lookup(&tab, args.id.as_deref().unwrap_or("")).map_err(|_| StatusCode::NOT_FOUND)?;
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let len = file
        .metadata()
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?
        .len();
    Response::builder()
        .header(header::CONTENT_DISPOSITION, quoted(&name))
        .header(header::CONTENT_LENGTH, len)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header("x-content-type-options", "nosniff")
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(file)))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn matches(tab: &Tab, session: Option<&str>, key: &str) -> Option<(String, u64)> {
    let row = lock(&tab.data);
    let owner = row.owner.as_ref()?;
    (row.chooser["id"] == key && !row.inline && row.viewers.get(owner)?.as_deref() == session)
        .then(|| (owner.clone(), row.generation))
}
async fn answer(
    tab: &Tab,
    owner: &str,
    generation: u64,
    key: &str,
    files: Vec<PathBuf>,
    tmp: Option<tempfile::TempDir>,
) -> Result<()> {
    let _guard = tab.mutate.lock().await;
    let (node, cancel) = {
        let row = lock(&tab.data);
        ensure!(
            row.owner.as_deref() == Some(owner)
                && row.generation == generation
                && row.chooser["id"] == key
                && !row.inline,
            "Picker expired"
        );
        ensure!(
            row.chooser["multiple"] == true || files.len() <= 1,
            "Only one file allowed"
        );
        ensure!(
            tmp.is_none() || row.uploads.len() < 20,
            "Too many pending uploads"
        );
        (
            row.chooser["node"].as_u64().context("No file input")?,
            row.control_lost.clone(),
        )
    };
    let params = json!({"backendNodeId":node,"files":files});
    tokio::select! {
        biased;
        _=tab.closed.cancelled()=>bail!("Tab closed"),
        _=cancel.cancelled()=>bail!("Control changed"),
        result=tab.page()?.call("DOM.setFileInputFiles",params)=>{result?;}
    }
    let mut row = lock(&tab.data);
    if row.chooser["id"] == key {
        row.chooser = Value::Null;
        if let Some(path) = tmp {
            row.uploads.push(path);
        }
        tab.signal(json!({"type":"fileChooserClosed","id":key}));
    }
    Ok(())
}
async fn receive(mut form: Multipart) -> Result<(tempfile::TempDir, Vec<PathBuf>)> {
    let temp = tempfile::tempdir()?;
    let mut files = Vec::new();
    let mut remaining = LIMIT;
    while let Some(mut part) = form.next_field().await? {
        ensure!(files.len() < 20, "Too many files");
        let name = safe_name(part.file_name().context("Expected file part")?);
        let folder = temp.path().join(id());
        tokio::fs::create_dir(&folder).await?;
        let path = folder.join(name);
        let mut output = tokio::fs::File::create_new(&path).await?;
        while let Some(chunk) = part.chunk().await? {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .context("Upload too large")?;
            output.write_all(&chunk).await?;
        }
        output.flush().await?;
        files.push(path);
    }
    Ok((temp, files))
}
async fn upload(
    HostState(host): HostState<Shared>,
    session: Option<Extension<auth::Session>>,
    Query(args): Query<Params>,
    form: Multipart,
) -> Result<Response, StatusCode> {
    let (tab, session) = access(&host, &args, session, "preview:operate")?;
    let key = args.chooser.as_deref().unwrap_or("");
    let (owner, generation) = matches(&tab, Some(&session.id), key).ok_or(StatusCode::CONFLICT)?;
    let (temp, paths) = tokio::select! {
        _=session.revoked.cancelled()=>return Err(StatusCode::UNAUTHORIZED),
        _=tab.closed.cancelled()=>return Err(StatusCode::GONE),
        res=tokio::time::timeout(Duration::from_secs(120),receive(form))=>res.map_err(|_|StatusCode::REQUEST_TIMEOUT)?.map_err(|_|StatusCode::BAD_REQUEST)?,
    };
    if session.revoked.is_cancelled() || session.expires <= time::OffsetDateTime::now_utc() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    answer(&tab, &owner, generation, key, paths, Some(temp))
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
pub(super) async fn native(tab: &Tab, owner: &str, msg: &Value) -> Result<Value> {
    let key = required(msg, "id")?;
    {
        let row = lock(&tab.data);
        ensure!(
            !row.inline
                && row.owner.as_deref() == Some(owner)
                && matches!(row.viewers.get(owner), Some(None)),
            "Native viewer required"
        );
    }
    if msg["type"] == "saveDownload" {
        let (source, _) = lookup(tab, key)?;
        let dest = PathBuf::from(required(msg, "path")?);
        ensure!(
            dest.is_absolute() && !dest.is_symlink(),
            "Invalid download location"
        );
        tokio::fs::copy(source, dest).await?;
        return Ok(json!({"type":"downloadSaved","id":key}));
    }
    let (_, generation) = matches(tab, None, key).context("Picker has expired")?;
    let paths = rows(msg, "paths")
        .iter()
        .map(|v| PathBuf::from(v.as_str().unwrap_or_default()))
        .collect::<Vec<_>>();
    ensure!(
        paths.len() <= 20
            && paths
                .iter()
                .all(|path| path.is_absolute() && path.is_file()),
        "Select files"
    );
    answer(tab, owner, generation, key, paths, None).await?;
    Ok(json!({"type":"fileChooserClosed","id":key}))
}
