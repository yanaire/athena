//! Operator navigation from the native research panel to public references.
use super::research_api::workflow::{confirm, finish, require_selection, start};
use super::{host, publications::verified_edition, unavailable, Result, WINDOW};
use athena_core::EngineError;
use athena_research::{
    discovery::{Paper, Search},
    literature_pdf,
};
use athena_storage::DesktopStore;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use url::Url;

pub(super) const AVAILABLE: bool = cfg!(any(target_os = "macos", windows));

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Target {
    Typed {
        address: String,
    },
    Saved {
        name: String,
        version: u64,
        sha256: String,
        index: usize,
    },
}

#[derive(Serialize)]
pub(crate) struct Reference {
    index: usize,
    title: String,
    year: Option<u16>,
    doi: Option<String>,
    authors: Vec<String>,
    address: Option<String>,
    pdf_available: bool,
}

fn invalid_reference() -> EngineError {
    EngineError::new("invalid_public_reference", "Enter a public DOI, PubMed, PMC or arXiv reference without credentials or query parameters.")
}

pub(super) fn selected_project(store: &DesktopStore, project: &str) -> Result<()> {
    if store.selection()?.selected_project_id.as_deref() != Some(project) {
        return Err(EngineError::new(
            "browser_project_changed",
            "Select this reference’s project before continuing.",
        ));
    }
    Ok(())
}

fn digits(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len()) && value.bytes().all(|ch| ch.is_ascii_digit())
}

fn doi(value: &str) -> Option<String> {
    let (prefix, rest) = value.split_once('/')?;
    let registrant = prefix.strip_prefix("10.")?;
    if value.len() > 300
        || !digits(registrant, 4, 9)
        || rest.is_empty()
        || rest.split('/').any(|segment| matches!(segment, "." | ".."))
        || !rest
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"-._;()/:".contains(&ch))
    {
        return None;
    }
    Some(format!("https://doi.org/{value}"))
}

fn canonical_address(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.len() > 500
        || raw
            .bytes()
            .any(|ch| !ch.is_ascii_graphic() || b"\\%?#@".contains(&ch))
        || raw.split('/').any(|segment| matches!(segment, "." | ".."))
    {
        return None;
    }
    if raw.starts_with("10.") {
        return doi(raw);
    }
    let (scheme, authority) = raw.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || authority.starts_with('/')
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "https" | "http")
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = url.path().strip_prefix('/')?;
    match url.host_str()? {
        "doi.org" | "dx.doi.org" => doi(path),
        "pubmed.ncbi.nlm.nih.gov" if digits(path.trim_end_matches('/'), 1, 12) => Some(format!(
            "https://pubmed.ncbi.nlm.nih.gov/{}/",
            path.trim_end_matches('/')
        )),
        "pmc.ncbi.nlm.nih.gov" => {
            let pmc = path.strip_prefix("articles/PMC")?.trim_end_matches('/');
            digits(pmc, 1, 12).then(|| format!("https://pmc.ncbi.nlm.nih.gov/articles/PMC{pmc}/"))
        }
        "arxiv.org" | "www.arxiv.org"
            if literature_pdf::arxiv_identifier(path.strip_prefix("abs/")?) =>
        {
            Some(format!("https://arxiv.org/{path}"))
        }
        _ => None,
    }
}

fn saved_address(provider: &str, paper: &Paper) -> Option<String> {
    if let Some(address) = paper.doi.as_deref().and_then(doi) {
        return Some(address);
    }
    let candidate = match provider {
        "pubmed" => format!("https://pubmed.ncbi.nlm.nih.gov/{}/", paper.id),
        "europe-pmc" if paper.id.starts_with("MED:") => format!(
            "https://pubmed.ncbi.nlm.nih.gov/{}/",
            paper.id.strip_prefix("MED:")?
        ),
        "europe-pmc" if paper.id.starts_with("PMC:") => format!(
            "https://pmc.ncbi.nlm.nih.gov/articles/{}/",
            paper.id.strip_prefix("PMC:")?
        ),
        "arxiv" => paper.id.clone(),
        _ => return None,
    };
    canonical_address(&candidate)
}

fn load_references(
    store: &DesktopStore,
    project: &str,
    name: &str,
    version: u64,
    sha256: &str,
) -> Result<Search> {
    let id = name
        .strip_prefix("discovery-")
        .and_then(|name| name.strip_suffix(".json"));
    let invalid = || {
        EngineError::new(
            "invalid_reference_edition",
            "The selected edition is not a supported literature search.",
        )
    };
    if !matches!(
        id,
        Some(
            "arxiv"
                | "crossref"
                | "europe-pmc"
                | "openalex"
                | "pubmed"
                | "semantic-scholar"
                | "unpaywall"
        )
    ) {
        return Err(invalid());
    }
    let (receipt, bytes) = verified_edition(store, project, name, version, sha256)?;
    if receipt.media_type != "application/json" {
        return Err(invalid());
    }
    let search: Search = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if Some(search.provider.as_str()) != id || search.papers.len() > 20 {
        return Err(invalid());
    }
    Ok(search)
}

fn resolve(store: &DesktopStore, project: &str, target: Target) -> Result<String> {
    selected_project(store, project)?;
    let address = match target {
        Target::Typed { address } => canonical_address(&address),
        Target::Saved {
            name,
            version,
            sha256,
            index,
        } => {
            let search = load_references(store, project, &name, version, &sha256)?;
            search
                .papers
                .get(index)
                .and_then(|paper| saved_address(&search.provider, paper))
        }
    };
    address.ok_or_else(invalid_reference)
}

#[tauri::command]
pub(crate) async fn native_browser_acquire_pdf(
    app: AppHandle,
    project_id: String,
    session_id: String,
    name: String,
    version: u64,
    sha256: String,
    index: usize,
) -> Result<literature_pdf::Saved> {
    let owner = host(&app)?;
    require_selection(&owner.store, &project_id, &session_id)?;
    let records = load_references(&owner.store, &project_id, &name, version, &sha256)?;
    let candidate = records
        .papers
        .get(index)
        .and_then(|paper| literature_pdf::candidate(&records.provider, paper))
        .ok_or_else(invalid_reference)?;
    confirm(
        &app,
        format!(
            "Retrieve this public PDF and save it with its source to this project?\n\n{}",
            candidate.address()
        ),
    )
    .await?;
    let task = start(
        &app,
        &owner,
        &project_id,
        &session_id,
        "Retrieve the selected public literature PDF",
    )?;
    let result=async {
        let (source,_)=verified_edition(&owner.store,&project_id,&name,version,&sha256)?;
        let bytes=tokio::select! {
            result=candidate.fetch()=>result?,
            ()=task.cancel.cancelled()=>return Err(EngineError::new("cancelled","PDF acquisition was cancelled.")),
        };
        require_selection(&owner.store,&project_id,&session_id)?;
        literature_pdf::publish(&owner.store,&project_id,&source,index,&candidate,&bytes)
    }.await;
    finish(
        &app,
        &project_id,
        &task,
        "Public literature PDF and source published",
        result,
    )
}

#[tauri::command]
pub(crate) async fn native_browser_references(
    app: AppHandle,
    project_id: String,
    name: String,
    version: u64,
    sha256: String,
) -> Result<Vec<Reference>> {
    let host = host(&app)?;
    selected_project(&host.store, &project_id)?;
    let search = load_references(&host.store, &project_id, &name, version, &sha256)?;
    Ok(search
        .papers
        .into_iter()
        .enumerate()
        .map(|(index, paper)| Reference {
            index,
            address: saved_address(&search.provider, &paper),
            pdf_available: literature_pdf::candidate(&search.provider, &paper).is_some(),
            title: paper.title.chars().take(1000).collect(),
            year: paper.year,
            doi: paper
                .doi
                .as_deref()
                .and_then(athena_research::discovery::doi),
            authors: paper
                .authors
                .into_iter()
                .take(8)
                .map(|name| name.chars().take(200).collect())
                .collect(),
        })
        .collect())
}

fn approved_dispatch(
    approved: bool,
    address: &str,
    dispatch: impl FnOnce(&str) -> Result<()>,
) -> Result<bool> {
    if !approved {
        return Ok(false);
    }
    dispatch(address)?;
    Ok(true)
}

#[tauri::command]
pub(crate) async fn native_browser_open(
    app: AppHandle,
    project_id: String,
    target: Target,
) -> Result<bool> {
    if !AVAILABLE {
        return Err(unavailable());
    }
    let host = host(&app)?;
    let address = resolve(&host.store, &project_id, target)?;
    let window = app.get_webview_window(WINDOW).ok_or_else(unavailable)?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .message(format!(
            "Open this public reference in your system browser?\n\n{address}"
        ))
        .title("Open research reference")
        .parent(&window)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Open in browser".into(),
            "Cancel".into(),
        ))
        .show(move |approved| {
            let _ = sender.send(approved);
        });
    let approved = receiver.await.map_err(|_| unavailable())?;
    tauri::async_runtime::spawn_blocking(move || {
        approved_dispatch(approved, &address, |address| {
            selected_project(&host.store, &project_id)?;
            system_open(address)
        })
    })
    .await
    .map_err(|_| open_failed())?
}

fn open_failed() -> EngineError {
    EngineError::new(
        "browser_open_failed",
        "The system browser could not be opened.",
    )
}

#[cfg(target_os = "macos")]
fn system_open(address: &str) -> Result<()> {
    use std::process::{Command, Stdio};
    let status = Command::new("/usr/bin/open")
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| open_failed())?;
    if status.success() {
        Ok(())
    } else {
        Err(open_failed())
    }
}

#[cfg(windows)]
fn system_open(address: &str) -> Result<()> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let address: Vec<u16> = address.encode_utf16().chain(Some(0)).collect();
    let operation = [b'o' as u16, b'p' as u16, b'e' as u16, b'n' as u16, 0];
    // The canonical HTTPS address uses ASCII. Both UTF-16 strings are NUL-terminated.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            operation.as_ptr(),
            address.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err(open_failed())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn system_open(_address: &str) -> Result<()> {
    Err(unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_public_identifiers_and_rejects_other_addresses() {
        for (raw, canonical) in [
            ("10.1234/study-1", "https://doi.org/10.1234/study-1"),
            (
                "http://dx.doi.org/10.2217/ABC",
                "https://doi.org/10.2217/ABC",
            ),
            (
                "https://pubmed.ncbi.nlm.nih.gov/123456",
                "https://pubmed.ncbi.nlm.nih.gov/123456/",
            ),
            (
                "https://pmc.ncbi.nlm.nih.gov/articles/PMC100/",
                "https://pmc.ncbi.nlm.nih.gov/articles/PMC100/",
            ),
            (
                "https://arxiv.org/abs/2310.12345v2",
                "https://arxiv.org/abs/2310.12345v2",
            ),
            (
                "https://arxiv.org/abs/hep-th/9901001",
                "https://arxiv.org/abs/hep-th/9901001",
            ),
        ] {
            assert_eq!(canonical_address(raw).as_deref(), Some(canonical), "{raw}");
        }
        for raw in [
            "file:///tmp/abstract",
            "https://localhost/10.1234/xyz",
            "https://doi.org.example/10.1234/xyz",
            "https://doi.org@127.0.0.1/10.1234/xyz",
            "https://user:secret@doi.org/10.1234/xyz",
            "https://doi.org/10.1234/xyz?token=x",
            "https://doi.org/10.1234/xyz#private",
            "https://doi.org/10.1234/xyz%3ftoken=x",
            "https://doi.org:8000/10.1234/xyz",
            "https:/doi.org/10.1234/xyz",
            "https:///doi.org/10.1234/xyz",
            "javascript:alert(1)",
            "https://doi.org/10.1234/../private",
            "https://pubmed.ncbi.nlm.nih.gov/help/",
            "https://arxiv.org/pdf/2310.12345",
            "https://pmc.ncbi.nlm.nih.gov/articles/123/",
        ] {
            assert!(canonical_address(raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn selected_project_verified_edition_and_confirmation_gate_dispatch() {
        let tmp = tempfile::tempdir().unwrap();
        let store = crate::native::open_test_store(tmp.path());
        store.create_project("project-a", "Project A").unwrap();
        let name = "discovery-pubmed.json";
        let receipt = store.publish("project-a", name, "application/json", None, &serde_json::to_vec(&json!({
            "provider": "pubmed", "query": "sample", "retrieved_unix": 0,
            "papers": [{ "id": "123456", "doi": null, "title": "Public source", "year": 2024,
                "authors": [], "oa_url": "https://example.org/private?secret=x", "raw": {} }]
        })).unwrap()).unwrap();
        let target = |sha256: String, index| Target::Saved {
            name: name.into(),
            version: receipt.version,
            sha256,
            index,
        };
        let address = resolve(&store, "project-a", target(receipt.sha256.clone(), 0)).unwrap();
        assert_eq!(address, "https://pubmed.ncbi.nlm.nih.gov/123456/");
        assert!(resolve(&store, "project-a", target("0".repeat(64), 0)).is_err());
        assert!(resolve(&store, "project-a", target(receipt.sha256.clone(), 1)).is_err());
        assert!(!approved_dispatch(false, &address, |_| panic!(
            "Cancelled navigation dispatched"
        ))
        .unwrap());
        assert!(approved_dispatch(true, &address, |dispatched| {
            assert_eq!(dispatched, address);
            Ok(())
        })
        .unwrap());
        store.create_project("project-b", "Project B").unwrap();
        assert_eq!(
            resolve(&store, "project-a", target(receipt.sha256.clone(), 0))
                .unwrap_err()
                .code,
            "browser_project_changed"
        );
        assert!(resolve(&store, "project-b", target(receipt.sha256, 0)).is_err());
    }
}
