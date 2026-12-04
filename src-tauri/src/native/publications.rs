use super::{host, Result};
#[cfg(not(target_os = "macos"))]
use super::{unavailable, WINDOW};
use athena_core::EngineError;
use athena_storage::{
    publication::{Publication, PublicationCursor, PublicationPage, Receipt},
    DesktopStore,
};
use serde::Serialize;
use std::{io::Write, path::Path};
use tauri::AppHandle;
#[cfg(not(target_os = "macos"))]
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;

const PREVIEW_BYTES: usize = 64 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    receipt: Receipt,
    text: Option<String>,
    truncated: bool,
}

impl Preview {
    fn verified(receipt: Receipt, bytes: &[u8]) -> Self {
        let text = match receipt.media_type.as_str() {
            "application/json"
            | "text/csv"
            | "text/plain"
            | "text/markdown"
            | "application/x-tex"
            | "application/x-bibtex" => std::str::from_utf8(bytes).ok(),
            _ => None,
        };
        let truncated = text.is_some_and(|text| text.len() > PREVIEW_BYTES);
        let text = text
            .map(|text| text[..text.floor_char_boundary(PREVIEW_BYTES.min(text.len()))].to_owned());
        Self {
            receipt,
            text,
            truncated,
        }
    }
}

fn export_error() -> EngineError {
    EngineError::new(
        "export_failed",
        "Choose a new filename in a writable folder.",
    )
}

fn export(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(export_error)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| export_error())?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| export_error())?;
    temp.persist_noclobber(path).map_err(|_| export_error())?;
    Ok(())
}

pub(super) fn verified_edition(
    store: &DesktopStore,
    project: &str,
    name: &str,
    version: u64,
    sha256: &str,
) -> Result<(Receipt, Vec<u8>)> {
    require_selected(store, project)?;
    let (receipt, bytes) = store.publication(project, name, version)?;
    if receipt.sha256 != sha256 {
        return Err(EngineError::new(
            "publication_digest_changed",
            "The selected edition no longer matches its receipt.",
        ));
    }
    Ok((receipt, bytes))
}

fn require_selected(store: &DesktopStore, project: &str) -> Result<()> {
    if store.selection()?.selected_project_id.as_deref() != Some(project) {
        return Err(EngineError::new(
            "publication_project_changed",
            "Open the publication’s project before continuing.",
        ));
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn native_publication_pdf(
    app: AppHandle,
    project_id: String,
    name: String,
    version: u64,
    sha256: String,
) -> Result<tauri::ipc::Response> {
    let (receipt, bytes) =
        verified_edition(&host(&app)?.store, &project_id, &name, version, &sha256)?;
    if receipt.media_type != "application/pdf"
        || !bytes.starts_with(b"%PDF-")
        || bytes.len() > 8 * 1024 * 1024
    {
        return Err(EngineError::new(
            "unsupported_pdf_preview",
            "The selected edition cannot be previewed as a PDF.",
        ));
    }
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub(crate) async fn native_publication_figure(
    app: AppHandle,
    project_id: String,
    name: String,
    version: u64,
    sha256: String,
) -> Result<tauri::ipc::Response> {
    let (receipt, bytes) =
        verified_edition(&host(&app)?.store, &project_id, &name, version, &sha256)?;
    let supported = match receipt.media_type.as_str() {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/svg+xml" => std::str::from_utf8(&bytes).is_ok(),
        _ => false,
    };
    if !supported || bytes.len() > 4 * 1024 * 1024 {
        return Err(EngineError::new(
            "unsupported_figure_preview",
            "Save this edition to open the original figure.",
        ));
    }
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub(crate) async fn native_publication_list(
    app: AppHandle,
    project_id: String,
    after: Option<PublicationCursor>,
) -> Result<PublicationPage> {
    let host = host(&app)?;
    require_selected(&host.store, &project_id)?;
    host.store.publications_page(&project_id, after.as_ref())
}

#[tauri::command]
pub(crate) async fn native_publication_read(
    app: AppHandle,
    project_id: String,
    name: String,
    version: u64,
    sha256: String,
) -> Result<Preview> {
    let (receipt, bytes) =
        verified_edition(&host(&app)?.store, &project_id, &name, version, &sha256)?;
    Ok(Preview::verified(receipt, &bytes))
}

#[tauri::command]
pub(crate) async fn native_publication_save(
    app: AppHandle,
    project_id: String,
    name: String,
    version: u64,
    sha256: String,
) -> Result<bool> {
    let (receipt, bytes) =
        verified_edition(&host(&app)?.store, &project_id, &name, version, &sha256)?;
    let (sender, receiver) = oneshot::channel();
    let dialog = app
        .dialog()
        .file()
        .set_title("Save published edition")
        .set_file_name(&receipt.name);
    // The macOS save sheet attached to the native webview leaves Save disabled.
    #[cfg(not(target_os = "macos"))]
    let dialog = dialog.set_parent(&app.get_webview_window(WINDOW).ok_or_else(unavailable)?);
    dialog.save_file(move |selection| {
        let _ = sender.send(selection);
    });
    let Some(destination) = receiver.await.map_err(|_| export_error())? else {
        return Ok(false);
    };
    require_selected(&host(&app)?.store, &project_id)?;
    let path = destination.into_path().map_err(|_| export_error())?;
    tauri::async_runtime::spawn_blocking(move || export(&path, &bytes))
        .await
        .map_err(|_| export_error())??;
    Ok(true)
}

const MAX_ATTACHMENT_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn import_text(
    store: &DesktopStore,
    project: &str,
    session: &str,
    path: &Path,
) -> Result<Receipt> {
    use std::io::Read;
    let invalid = || {
        EngineError::new(
            "invalid_attachment",
            "Select a regular UTF-8 CSV, Markdown or text file of at most 2 MiB.",
        )
    };
    let (suffix, media) = match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("csv") => ("csv", "text/csv"),
        Some("txt") => ("txt", "text/plain"),
        Some("md") => ("md", "text/markdown"),
        _ => return Err(invalid()),
    };
    if !std::fs::symlink_metadata(path)
        .map_err(|_| invalid())?
        .is_file()
    {
        return Err(invalid());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(|_| invalid())?;
    let meta = file.metadata().map_err(|_| invalid())?;
    if !meta.is_file() || meta.len() > MAX_ATTACHMENT_BYTES as u64 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_ATTACHMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > MAX_ATTACHMENT_BYTES
        || bytes.is_empty()
        || bytes.contains(&0)
        || std::str::from_utf8(&bytes).is_err()
    {
        return Err(invalid());
    }
    let stem: String = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment")
        .chars()
        .take(80)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    store.publish_chat_attachment(
        project,
        session,
        Publication {
            name: &format!("attachment-{stem}.{suffix}"),
            media_type: media,
            bytes: &bytes,
        },
    )
}

/// The trusted OS picker supplies the input path. Renderers and models can supply
/// only an existing project/session and later pass its immutable publication pin.
#[tauri::command]
pub(crate) async fn native_attachment_import(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<Option<Receipt>> {
    let host = host(&app)?;
    super::research_api::workflow::require_selection(&host.store, &project_id, &session_id)?;
    let (send, receive) = oneshot::channel();
    let dialog = app
        .dialog()
        .file()
        .set_title("Attach research data")
        .add_filter("Research text", &["csv", "txt", "md"]);
    #[cfg(not(target_os = "macos"))]
    let dialog = dialog.set_parent(&app.get_webview_window(WINDOW).ok_or_else(unavailable)?);
    dialog.pick_file(move |selection| {
        let _ = send.send(selection);
    });
    let Some(selection) = receive.await.map_err(|_| export_error())? else {
        return Ok(None);
    };
    super::research_api::workflow::require_selection(&host.store, &project_id, &session_id)?;
    let path = selection.into_path().map_err(|_| export_error())?;
    let receipt = tauri::async_runtime::spawn_blocking(move || {
        import_text(&host.store, &project_id, &session_id, &path)
    })
    .await
    .map_err(|_| export_error())??;
    Ok(Some(receipt))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_import_preserves_actual_bytes_and_rejects_unsupported_content() {
        let temp = tempfile::tempdir().unwrap();
        let store = super::super::open_test_store(temp.path());
        store.create_project("study", "Study").unwrap();
        store.create_project("other", "Other").unwrap();
        store
            .create_session("study", "session", "Conversation")
            .unwrap();
        let csv = temp.path().join("emg.csv");
        let bytes = b"condition,time_s,amplitude_mv\na,0,1\n";
        std::fs::write(&csv, bytes).unwrap();
        let receipt = import_text(&store, "study", "session", &csv).unwrap();
        assert_eq!(receipt.media_type, "text/csv");
        assert_eq!(
            verified_edition(
                &store,
                "study",
                &receipt.name,
                receipt.version,
                &receipt.sha256
            )
            .unwrap()
            .1,
            bytes
        );
        assert!(verified_edition(
            &store,
            "other",
            &receipt.name,
            receipt.version,
            &receipt.sha256
        )
        .is_err());
        store.select_project("other").unwrap();
        assert_eq!(
            verified_edition(
                &store,
                "study",
                &receipt.name,
                receipt.version,
                &receipt.sha256
            )
            .unwrap_err()
            .code,
            "publication_project_changed"
        );
        std::fs::write(&csv, [0, 1]).unwrap();
        assert!(import_text(&store, "study", "session", &csv).is_err());
        #[cfg(unix)]
        {
            let link = temp.path().join("link.csv");
            std::os::unix::fs::symlink(&csv, &link).unwrap();
            assert!(import_text(&store, "study", "session", &link).is_err());
        }
    }

    #[test]
    fn reads_bounded_utf8_and_saves_exact_bytes_without_overwrite() {
        let mut bytes = vec![b'a'; PREVIEW_BYTES - 1];
        bytes.extend_from_slice("한글\n".as_bytes());
        let receipt = Receipt {
            project: "p".into(),
            name: "notes.txt".into(),
            version: 2,
            media_type: "text/plain".into(),
            session: None,
            run: None,
            sha256: "verified by store".into(),
            size: bytes.len(),
        };
        let preview = Preview::verified(receipt, &bytes);
        assert!(preview.truncated);
        assert_eq!(preview.text.unwrap().len(), PREVIEW_BYTES - 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        export(&path, &bytes).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(export(&path, b"do not overwrite").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}
