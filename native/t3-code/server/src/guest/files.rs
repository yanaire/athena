//! Every download must be reachable from the current share's visible rows.
//! The guest is never given a general-purpose asset URL.
use super::*;
use crate::assets;
use axum::{body::Body, extract::Multipart, http::header, response::Response};
use cap_std::{ambient_authority, fs::Dir};
use pulldown_cmark::{Event, Parser, Tag};
use std::{
    io::Read,
    path::{Component, Path},
};
use tokio_util::io::ReaderStream;

fn safe_name(value: &str) -> String {
    let result: String = value
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | '"') || !name_allowed(&c.to_string()) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let short = &result[..result.floor_char_boundary(255)];
    if matches!(short, "" | "." | "..") {
        "file".into()
    } else {
        short.into()
    }
}
fn describe(name: &str, mime: &str, bytes: &[u8]) -> Result<Value> {
    ensure!(!bytes.is_empty(), "unsupported_file");
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mime = if mime.is_empty() || mime.len() > 100 {
        "application/octet-stream"
    } else {
        &mime
    };
    let image = mime.starts_with("image/");
    ensure!(
        !image || assets::image_type(bytes) == Some(mime),
        "unsupported_file"
    );
    assets::descriptor(
        &json!({"name":safe_name(name),"type":if image{"image"}else{"file"},
        "mimeType":mime,"sizeBytes":bytes.len()}),
    )
    .context("unsupported_file")
}
pub(super) async fn upload(host: &Host, guest: &Guest, mut body: Multipart) -> Result<()> {
    let mut entries = vec![];
    let mut size = 0usize;
    let mut text = None;
    let mut key = None;
    while let Some(mut field) = body.next_field().await.context("bad_request")? {
        match field.name() {
            Some("text") if text.is_none() => {
                text = Some(field.text().await.context("bad_request")?)
            }
            Some("shareId") if key.is_none() => {
                key = Some(field.text().await.context("bad_request")?)
            }
            Some("file") => {
                ensure!(entries.len() < 4, "too_many_files");
                let mut bytes = Vec::new();
                while let Some(chunk) = field.chunk().await.context("too_large")? {
                    size += chunk.len();
                    ensure!(size <= FILE_LIMIT, "too_large");
                    bytes.extend_from_slice(&chunk);
                }
                let item = describe(
                    field.file_name().unwrap_or("file"),
                    field.content_type().unwrap_or(""),
                    &bytes,
                )?;
                entries.push((item, bytes));
            }
            _ => bail!("bad_request"),
        }
    }
    ensure!(key.as_deref() == Some(&guest.share), "bad_request");
    let text = text.context("bad_request")?;
    ensure!(text.trim().encode_utf16().count() <= 4000, "too_large");
    let mut attachments = Vec::new();
    let result = (|| -> Result<()> {
        for (item, bytes) in entries {
            host.save_attachment(&item, &bytes)?;
            attachments.push(item);
        }
        guest.submit(host, &text, &attachments)
    })();
    if result.is_err() {
        for file in attachments {
            let _ = host.assets("attachments.delete", &json!({"attachmentId":file["id"]}));
        }
    }
    result
}
fn response(file: std::fs::File, mime: &str, name: Option<&str>, render: bool) -> Result<Response> {
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "unavailable");
    let disposition = if let Some(name) = name {
        let name = url::form_urlencoded::byte_serialize(name.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        format!("attachment; filename*=UTF-8''{name}")
    } else {
        "inline".to_owned()
    };
    let csp = if render {
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; font-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'self'"
    } else {
        "sandbox; default-src 'none'"
    };
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, meta.len())
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CONTENT_SECURITY_POLICY, csp)
        .header("cross-origin-resource-policy", "same-origin")
        .body(Body::from_stream(ReaderStream::new(
            tokio::fs::File::from_std(file),
        )))?)
}
fn original(host: &Host, key: &str) -> Result<(std::fs::File, Value)> {
    let (_, record) = host.attachment(key)?;
    let dir = Dir::open_ambient_dir(host.state.join("attachments"), ambient_authority())?;
    ensure!(dir.symlink_metadata(key)?.is_file(), "unavailable");
    let file = dir.open(key)?.into_std();
    ensure!(record["sizeBytes"] == file.metadata()?.len(), "unavailable");
    Ok((file, record))
}
fn allowed(p: &Projection, key: &str) -> bool {
    let share = &p.0["thread"]["guestShare"];
    let contains = |m: &Value| rows(m, "attachments").iter().any(|v| v["id"] == key);
    let visible = |m: &Value| {
        m["context"]["guest"].is_null() || m["context"]["guest"]["shareId"] == share["id"]
    };
    messages(share)
        .iter()
        .any(|m| m["status"] != "dismissed" && contains(m))
        || p.rows("messages")
            .iter()
            .any(|m| m["role"] == "user" && visible(m) && contains(m))
        || p.rows("visibleTurnItems")
            .iter()
            .map(|v| &v["item"])
            .any(|item| item["type"] == "user_message" && visible(item) && contains(item))
}
pub(super) fn attachment(host: &Host, p: &Projection, id: &str) -> Result<Response> {
    ensure!(allowed(p, id), "unavailable");
    let (file, record) = original(host, id)?;
    if record["type"] == "image" {
        return response(file, required(&record, "mimeType")?, None, false);
    }
    response(
        file,
        "application/octet-stream",
        Some(required(&record, "name")?),
        false,
    )
}
pub(super) fn render(host: &Host, p: &Projection, key: &str) -> Result<Response> {
    let item = view::item(p, key)?;
    ensure!(
        item["type"] == "dynamic_tool" && s(item, "toolName").ends_with("html_render"),
        "unavailable"
    );
    let id = required(
        &item["output"]["structuredContent"]["htmlRender"],
        "attachmentId",
    )?;
    let (file, record) = original(host, id)?;
    ensure!(
        record["mimeType"] == "text/html" && record["rendered"] == true,
        "unavailable"
    );
    response(file, "text/html; charset=utf-8", None, true)
}
fn embedded(reply: &str, path: &Path) -> bool {
    reply.contains("![")
        && Parser::new(reply).any(|event| {
            let Event::Start(Tag::Image { dest_url, .. }) = event else {
                return false;
            };
            if Path::new(dest_url.as_ref()) == path {
                return true;
            }
            let Ok(base) = url::Url::parse("file:///") else {
                return false;
            };
            base.join(&dest_url)
                .ok()
                .filter(|url| {
                    url.scheme() == "file"
                        && url.host().is_none()
                        && (dest_url.starts_with('/') || dest_url.starts_with("file:///"))
                })
                .and_then(|url| url.to_file_path().ok())
                .as_deref()
                == Some(path)
        })
}
pub(super) fn media(host: &Host, p: &Projection, requested: &str) -> Result<Response> {
    let path = Path::new(requested);
    ensure!(
        path.is_absolute()
            && !requested.starts_with("//")
            && !requested.starts_with("\\\\")
            && !path.components().any(|v| v == Component::ParentDir),
        "unavailable"
    );
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    ensure!(
        matches!(
            mime.essence_str(),
            "image/png" | "image/gif" | "image/jpeg" | "image/webp"
        ),
        "unavailable"
    );
    ensure!(
        p.rows("visibleTurnItems")
            .iter()
            .rev()
            .map(|row| &row["item"])
            .filter(|item| item["type"] == "assistant_message")
            .take(64)
            .any(|item| embedded(s(item, "text"), path)),
        "unavailable"
    );
    let root = host.database.read(|db| host.thread_cwd(db, p))?;
    let canonical = host.roots.resolve(path)?;
    ensure!(
        !canonical.starts_with(&host.state) && canonical.starts_with(&root),
        "unavailable"
    );
    let relative = canonical.strip_prefix(&root)?;
    ensure!(
        !relative.components().any(|v| v.as_os_str() == ".git"),
        "unavailable"
    );
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    ensure!(dir.symlink_metadata(relative)?.is_file(), "unavailable");
    let mut file = dir.open(relative)?.into_std();
    let size = file.metadata()?.len();
    ensure!((1..=50 * 1024 * 1024).contains(&size), "unavailable");
    let mut header = [0u8; 12];
    let n = file.read(&mut header)?;
    ensure!(
        assets::image_type(&header[..n]) == Some(mime.essence_str()),
        "unavailable"
    );
    std::io::Seek::rewind(&mut file)?;
    response(file, mime.essence_str(), None, false)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_mime_and_embeds_are_checked() {
        assert_eq!(safe_name("../abc\\d\u{202e}.png"), ".._abc_d_.png");
        assert!(describe("x.svg", "image/svg+xml", b"<svg>").is_err());
        assert!(describe("f.jpg", "image/jpeg", b"text").is_err());
        assert!(describe("f.txt", "text/plain; utf8", b"text").is_ok());
        #[cfg(windows)]
        let target = Path::new("C:/root/a b.png");
        #[cfg(not(windows))]
        let target = Path::new("/root/a b.png");
        let reference = url::Url::from_file_path(target).unwrap();
        assert!(embedded(&format!("![Hi]({reference})"), target));
        assert!(!embedded(&format!("[Hi]({reference})"), target));
        assert!(!embedded(&format!("`![Hi]({reference})`"), target));
        assert!(!embedded("![Hi](https://a.tld/root/a%20b.png)", target));
        #[cfg(not(windows))]
        assert!(embedded("![Hi](/root/a%20b.png)", target));
    }
}
