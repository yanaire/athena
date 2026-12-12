//! Short-lived, opaque asset grants. The URL never contains a local path.
//! Resolve the requested path relative to a directory capability at mint time
//! and again when serving it. A grant to a file does not grant its siblings.
use crate::{Host, Shared, auth, db::Projection, files, id, required};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    body::{Body, to_bytes},
    extract::{Path as Param, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use cap_std::{ambient_authority, fs::Dir};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

const TTL_MS: i64 = 10 * 60 * 1000;
const IMAGE_LIMIT: u64 = 10 * 1024 * 1024;
const FILE_LIMIT: u64 = 50 * 1024 * 1024;

fn millis() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[derive(Clone)]
struct Asset {
    root: PathBuf,
    path: PathBuf,
    name: String,
    download: bool,
    attachment: bool,
    rendered: bool,
}

#[derive(Clone)]
enum Grant {
    View(Asset),
    Upload(Value),
}

#[derive(Default)]
pub(crate) struct Grants(Mutex<HashMap<String, (i64, Grant)>>);

impl Grants {
    fn issue(&self, grant: Grant) -> Result<(String, i64)> {
        let mut all = self.0.lock().unwrap();
        let now = millis();
        all.retain(|_, (end, _)| *end > now);
        ensure!(all.len() < 4096, "Too many active asset URLs");
        let token = auth::secret();
        let expires = now + TTL_MS;
        all.insert(crate::digest(&token), (expires, grant));
        Ok((token, expires))
    }

    fn redeem(&self, token: &str, consume: bool) -> Option<Grant> {
        let mut all = self.0.lock().ok()?;
        let key = crate::digest(token);
        let (expires, grant) = if consume {
            all.remove(&key)?
        } else {
            all.get(&key)?.clone()
        };
        (expires > millis()).then_some(grant)
    }
}

impl Asset {
    fn open(&self, host: &Host) -> Result<std::fs::File> {
        let root = if self.attachment {
            host.state.join("attachments")
        } else {
            host.roots.resolve(&self.root)?
        };
        if !self.attachment {
            host.roots.resolve(&root.join(&self.path))?;
        }
        let dir = Dir::open_ambient_dir(root, ambient_authority())?;
        ensure!(dir.metadata(&self.path)?.is_file(), "Not a file");
        let file = dir.open(&self.path)?.into_std();
        ensure!(file.metadata()?.is_file(), "Not a file");
        Ok(file)
    }
}

pub(crate) fn descriptor(input: &Value) -> Result<Value> {
    let kind = input["type"].as_str().unwrap_or("image");
    let name = required(input, "name")?;
    let mime = required(input, "mimeType")?;
    let size = input["sizeBytes"]
        .as_u64()
        .context("Missing attachment size")?;
    ensure!(
        !name.contains(['/', '\\', '\n', '\r'])
            && name.len() <= 255
            && mime.len() <= 100
            && !mime.chars().any(char::is_control),
        "Invalid attachment name or media type"
    );
    match kind {
        "image" => ensure!(
            matches!(
                mime,
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            ) && (1..=IMAGE_LIMIT).contains(&size),
            "Unsupported image"
        ),
        "file" => ensure!((1..=FILE_LIMIT).contains(&size), "Attachment too large"),
        _ => bail!("Unknown attachment type"),
    }
    let mut item = json!({"id":id(),"name":name,"type":kind,"mimeType":mime,"sizeBytes":size});
    if let Some(source) = input.get("source").filter(|s| s.is_object()) {
        item["source"] = source.clone();
    }
    Ok(item)
}

pub(crate) fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

impl Host {
    pub(crate) fn attach_file(&self, path: &Path) -> Result<Value> {
        use std::io::Read;
        self.roots.check_project_path(&path.canonicalize()?)?;
        let mut file = std::fs::File::open(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= FILE_LIMIT,
            "Select a file up to 50 MiB"
        );
        let mut data = Vec::new();
        (&mut file).take(FILE_LIMIT + 1).read_to_end(&mut data)?;
        let image = image_type(&data);
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let item = descriptor(&json!({"type":if image.is_some(){"image"}else{"file"},
            "mimeType":image.unwrap_or(mime.essence_str()),"sizeBytes":meta.len(),
            "name":path.file_name().context("Missing file name")?.to_string_lossy()}))?;
        self.save_attachment(&item, &data)?;
        Ok(item)
    }

    pub(crate) fn save_attachment(&self, record: &Value, bytes: &[u8]) -> Result<()> {
        ensure!(
            record["sizeBytes"] == bytes.len(),
            "Attachment size mismatch"
        );
        if record["type"] == "image" {
            ensure!(
                image_type(bytes) == record["mimeType"].as_str(),
                "Invalid image content"
            );
        }
        let key = required(record, "id")?;
        let dir = self.state.join("attachments");
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(dir.join(key))?;
        self.database.read(|db| {
            db.execute(
                "INSERT INTO attachments(id,metadata,created) VALUES (?,?,?)",
                (key, record.to_string(), millis()),
            )?;
            Ok(())
        })
    }

    pub fn attachment(&self, key: &str) -> Result<(PathBuf, Value)> {
        ensure!(uuid::Uuid::parse_str(key).is_ok(), "Invalid attachment ID");
        let meta = self.database.read(|db| {
            let json: String =
                db.query_row("SELECT metadata FROM attachments WHERE id=?", [key], |r| {
                    r.get(0)
                })?;
            Ok(serde_json::from_str::<Value>(&json)?)
        })?;
        Ok((self.state.join("attachments").join(key), meta))
    }

    fn grant_asset(&self, res: &Value) -> Result<Value> {
        let kind = required(res, "_tag")?;
        let download = res["disposition"] == "attachment";
        let asset = if kind == "attachment" {
            let key = required(res, "attachmentId")?;
            let (_, meta) = self.attachment(key)?;
            Asset {
                root: self.state.join("attachments"),
                path: key.into(),
                name: required(&meta, "name")?.to_owned(),
                download,
                attachment: true,
                rendered: meta["rendered"] == true,
            }
        } else {
            let root = match kind {
                "workspace-file" | "media-file" => self.database.read(|db| {
                    let p = Projection::load(db, required(res, "threadId")?)?;
                    self.thread_cwd(db, &p)
                })?,
                "draft-workspace-file" | "project-favicon" => self.roots.cwd(res)?,
                _ => bail!("Unknown local asset"),
            };
            let raw = if kind == "project-favicon" && !res["path"].is_string() {
                [
                    "public/favicon.ico",
                    "public/favicon.png",
                    "favicon.ico",
                    "favicon.png",
                    "public/favicon.svg",
                    "favicon.svg",
                ]
                .into_iter()
                .find(|path| root.join(path).is_file())
                .context("No project favicon")?
            } else {
                required(res, "path")?
            };
            let requested = Path::new(raw);
            let rel = if requested.is_absolute() {
                self.roots
                    .resolve(requested)?
                    .strip_prefix(&root)?
                    .to_path_buf()
            } else {
                files::relative(raw)?.to_path_buf()
            };
            files::relative(rel.to_str().context("Non-UTF-8 asset name")?)?;
            let name = rel
                .file_name()
                .context("Invalid file name")?
                .to_string_lossy()
                .into_owned();
            Asset {
                root,
                path: rel,
                name,
                download,
                attachment: false,
                rendered: false,
            }
        };
        let file = asset.open(self)?;
        let meta = file.metadata()?;
        let revision = crate::digest(format!("{}:{:?}", meta.len(), meta.modified().ok()));
        let file_name = asset
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let (token, expires) = self.grants.issue(Grant::View(asset))?;
        Ok(
            json!({"relativeUrl":format!("/api/assets/{token}/{file_name}"),"expiresAt":expires,"fileRevision":revision}),
        )
    }

    pub fn assets(&self, method: &str, input: &Value) -> Result<Value> {
        match method {
            "assets.createUrl" => self.grant_asset(&input["resource"]),
            "attachments.createUploadUrl" => {
                let record = descriptor(input)?;
                let key = record["id"].clone();
                let (token, expires) = self.grants.issue(Grant::Upload(record))?;
                Ok(
                    json!({"relativeUrl":format!("/api/attachments/upload/{token}"),"attachmentId":key,"expiresAt":expires}),
                )
            }
            "attachments.delete" => {
                let key = required(input, "attachmentId")?;
                // A late cancellation must not unlink an attachment which has
                // already been committed to a conversation.
                if let Ok((path, _)) = self.attachment(key) {
                    self.database.read(|db|{
                        let n=db.execute("DELETE FROM attachments WHERE id=?1 AND NOT EXISTS(
                            SELECT 1 FROM threads,json_each(threads.data,'$.messages') AS m,
                            json_each(m.value,'$.attachments') AS a WHERE a.value->>'id'=?1) AND NOT EXISTS(
                            SELECT 1 FROM threads,json_each(threads.summary,'$.guestShare.messages') AS m,
                            json_each(m.value,'$.attachments') AS a WHERE m.value->>'status'='pending' AND a.value->>'id'=?1) AND NOT EXISTS(
                            SELECT 1 FROM threads,json_each(threads.data,'$.turnItems') AS t
                            WHERE t.value->>'$.output.t3McpApp.attachmentId'=?1
                            OR t.value->>'$.output.structuredContent.htmlRender.attachmentId'=?1)",[key])?;
                        if n>0{let _=std::fs::remove_file(path);}
                        Ok(())
                    })?;
                }
                Ok(Value::Null)
            }
            "assets.persistChatAttachments" => {
                use base64::{Engine, engine::general_purpose::STANDARD};
                let mut saved = Vec::new();
                for item in input["attachments"]
                    .as_array()
                    .context("Missing attachments")?
                {
                    let record = descriptor(item)?;
                    let (_, data) = required(item, "dataUrl")?
                        .split_once(";base64,")
                        .context("Expected base64 data")?;
                    self.save_attachment(&record, &STANDARD.decode(data)?)?;
                    saved.push(record);
                }
                Ok(json!({"attachments":saved}))
            }
            _ => bail!("Unknown asset operation"),
        }
    }
}

pub async fn upload(
    State(host): State<Shared>,
    Param(token): Param<String>,
    body: Body,
) -> StatusCode {
    let Some(Grant::Upload(record)) = host.grants.redeem(&token, true) else {
        return StatusCode::NOT_FOUND;
    };
    let size = record["sizeBytes"].as_u64().unwrap_or(0) as usize;
    let Ok(data) = to_bytes(body, size).await else {
        return StatusCode::PAYLOAD_TOO_LARGE;
    };
    match tokio::task::spawn_blocking(move || host.save_attachment(&record, &data)).await {
        Ok(Ok(())) => StatusCode::NO_CONTENT,
        _ => StatusCode::BAD_REQUEST,
    }
}

fn range(request: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = request.strip_prefix("bytes=")?.split_once('-')?;
    if size == 0 {
        return None;
    }
    if a.is_empty() {
        let tail = b.parse::<u64>().ok()?;
        return (tail > 0).then_some((size.saturating_sub(tail), size - 1));
    }
    let start = a.parse().ok()?;
    let end = if b.is_empty() {
        size - 1
    } else {
        b.parse::<u64>().ok()?.min(size - 1)
    };
    (start <= end).then_some((start, end))
}

pub async fn view(
    State(host): State<Shared>,
    Param((token, _)): Param<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let Some(Grant::View(asset)) = host.grants.redeem(&token, false) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(&asset.name).first_or_octet_stream();
    let csp = if asset.rendered {
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src blob: data:; media-src blob: data:; font-src data:; base-uri 'none'; form-action 'none'"
    } else {
        "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:"
    };
    let disposition = if asset.download {
        "attachment"
    } else {
        "inline"
    };
    let Ok(Ok((file, size))) = tokio::task::spawn_blocking(move || -> Result<_> {
        let file = asset.open(&host)?;
        let size = file.metadata()?.len();
        Ok((file, size))
    })
    .await
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut file = tokio::fs::File::from_std(file);
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, mime.essence_str())
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_SECURITY_POLICY, csp)
        .header("cross-origin-resource-policy", "same-origin");
    let mut count = size;
    if let Some(request) = headers.get(header::RANGE) {
        let Some((start, end)) = request.to_str().ok().and_then(|s| range(s, size)) else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response();
        };
        if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
            return StatusCode::NOT_FOUND.into_response();
        }
        count = end - start + 1;
        response = response
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    response
        .header(header::CONTENT_LENGTH, count)
        .body(Body::from_stream(ReaderStream::new(file.take(count))))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::range;
    #[test]
    fn byte_ranges() {
        assert_eq!(range("bytes=5-8", 8), Some((5, 7)));
        assert_eq!(range("bytes=4-", 8), Some((4, 7)));
        assert_eq!(range("bytes=-4", 8), Some((4, 7)));
        assert_eq!(range("bytes=8-", 8), None);
        assert_eq!(range("bytes=0-1,3-7", 8), None);
        assert_eq!(range("bytes=-0", 8), None);
    }
}
