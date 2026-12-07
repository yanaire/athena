//! Local project folder binding, automatic chat/artifact sync, and Trash-safe deletion.
#![forbid(unsafe_code)]

use super::{host, Result, Snapshot};
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

static REGISTRY_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, Serialize, Deserialize)]
struct FolderRegistry {
    projects: BTreeMap<String, String>,
    sessions: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ChatExportMessage {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub timestamp: Option<String>,
}

fn registry_path(app: &AppHandle) -> Result<PathBuf> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|_| EngineError::new("local_workspace", "App data directory is unavailable."))?;
    fs::create_dir_all(&dir).map_err(|_| {
        EngineError::new("local_workspace", "Could not prepare app data directory.")
    })?;
    Ok(dir.join("project_folders.json"))
}

fn load_registry(path: &Path) -> FolderRegistry {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_registry(path: &Path, reg: &FolderRegistry) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(reg)
        .map_err(|_| EngineError::new("local_workspace", "Could not encode folder registry."))?;
    fs::write(path, bytes)
        .map_err(|_| EngineError::new("local_workspace", "Could not save folder registry."))
}

pub(super) fn sanitize_folder_name(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let compact = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c| c == '.' || c == '-')
        .to_owned();
    let trimmed: String = compact.chars().take(72).collect();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed
    }
}

pub(super) fn default_projects_root(app: &AppHandle) -> PathBuf {
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        let docs = home.join("Documents");
        if docs.is_dir() {
            return docs.join("AthenaProjects");
        }
        return home.join("AthenaProjects");
    }
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| env::temp_dir())
        .join("AthenaProjects")
}

pub(super) fn ensure_project_dir(
    app: &AppHandle,
    project_id: &str,
    project_name: &str,
    custom_path: Option<&str>,
) -> Result<PathBuf> {
    let reg_path = registry_path(app)?;
    let _guard = REGISTRY_LOCK
        .lock()
        .map_err(|_| EngineError::new("local_workspace", "Folder registry lock poisoned."))?;
    let mut reg = load_registry(&reg_path);
    let target = if let Some(custom) = custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(custom);
        if !p.is_absolute() {
            return Err(EngineError::new(
                "invalid_folder_path",
                "Project folder path must be an absolute path.",
            ));
        }
        p
    } else if let Some(existing) = reg.projects.get(project_id) {
        PathBuf::from(existing)
    } else {
        let slug = sanitize_folder_name(project_name, "Research Project");
        let base = default_projects_root(app);
        let candidate = base.join(&slug);
        if candidate.exists()
            && reg
                .projects
                .iter()
                .any(|(pid, path)| pid != project_id && Path::new(path) == candidate)
        {
            base.join(format!("{slug}-{}", &project_id[..project_id.len().min(6)]))
        } else {
            candidate
        }
    };
    fs::create_dir_all(target.join("chats")).map_err(|_| {
        EngineError::new("local_workspace", "Could not create local project folder.")
    })?;
    reg.projects
        .insert(project_id.to_owned(), target.to_string_lossy().into_owned());
    save_registry(&reg_path, &reg)?;
    Ok(target)
}

fn ensure_session_dir(
    app: &AppHandle,
    project_id: &str,
    project_name: &str,
    session_id: &str,
    session_name: &str,
) -> Result<PathBuf> {
    let project_dir = ensure_project_dir(app, project_id, project_name, None)?;
    let reg_path = registry_path(app)?;
    let _guard = REGISTRY_LOCK
        .lock()
        .map_err(|_| EngineError::new("local_workspace", "Folder registry lock poisoned."))?;
    let mut reg = load_registry(&reg_path);
    let session_dir = if let Some(existing) = reg.sessions.get(session_id) {
        PathBuf::from(existing)
    } else {
        let slug = sanitize_folder_name(session_name, "Conversation");
        let short_id = &session_id[..session_id.len().min(6)];
        project_dir.join("chats").join(format!("{slug}-{short_id}"))
    };
    fs::create_dir_all(session_dir.join("artifacts")).map_err(|_| {
        EngineError::new(
            "local_workspace",
            "Could not create local conversation folder.",
        )
    })?;
    reg.sessions.insert(
        session_id.to_owned(),
        session_dir.to_string_lossy().into_owned(),
    );
    save_registry(&reg_path, &reg)?;
    Ok(session_dir)
}

fn clean_artifact_filename(name: &str) -> String {
    let stripped = name
        .strip_prefix("study-")
        .and_then(|rest| {
            let (hex, tail) = rest.split_once('-')?;
            (hex.len() >= 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(tail)
        })
        .unwrap_or(name);
    let stripped = stripped
        .strip_prefix("live-")
        .and_then(|rest| rest.split_once('-').map(|(_, t)| t))
        .unwrap_or(stripped);
    sanitize_folder_name(stripped, "artifact.dat")
}

pub(super) fn sync_chat_messages(
    app: &AppHandle,
    project_id: &str,
    project_name: &str,
    session_id: &str,
    session_name: &str,
    messages: &[ChatExportMessage],
) -> Result<PathBuf> {
    let dir = ensure_session_dir(app, project_id, project_name, session_id, session_name)?;
    let mut md = format!("# {session_name}\n\n- **Project:** {project_name}\n- **Session ID:** `{session_id}`\n\n---\n\n");
    for msg in messages {
        let speaker = match msg.role.as_str() {
            "user" => "You".to_owned(),
            "assistant" => match msg.model.as_deref() {
                Some(m) if !m.is_empty() => format!("Athena ({m})"),
                _ => "Athena".to_owned(),
            },
            other => other.to_owned(),
        };
        md.push_str(&format!("### {speaker}\n\n{}\n\n", msg.content.trim()));
    }
    fs::write(dir.join("chat.md"), md.as_bytes())
        .map_err(|_| EngineError::new("local_workspace", "Could not write chat.md."))?;
    let json_bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "projectId": project_id,
        "projectName": project_name,
        "sessionId": session_id,
        "sessionName": session_name,
        "messages": messages,
    }))
    .map_err(|_| EngineError::new("local_workspace", "Could not encode chat.json."))?;
    fs::write(dir.join("chat.json"), json_bytes)
        .map_err(|_| EngineError::new("local_workspace", "Could not write chat.json."))?;
    Ok(dir)
}

pub(super) fn sync_study_artifacts(
    app: &AppHandle,
    project_id: &str,
    project_name: &str,
    session_id: &str,
    session_name: &str,
    artifacts: &[(String, Vec<u8>)],
) -> Result<PathBuf> {
    let dir = ensure_session_dir(app, project_id, project_name, session_id, session_name)?;
    let artifacts_dir = dir.join("artifacts");
    for (name, bytes) in artifacts {
        let filename = clean_artifact_filename(name);
        let _ = fs::write(artifacts_dir.join(filename), bytes);
    }
    Ok(artifacts_dir)
}

pub(super) fn move_path_to_trash(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| EngineError::new("local_workspace", "HOME directory is unavailable."))?;
    let trash_dir = home.join(".Trash");
    fs::create_dir_all(&trash_dir)
        .map_err(|_| EngineError::new("local_workspace", "Could not access Trash folder."))?;
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("athena-item");
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut dest = trash_dir.join(base_name);
    if dest.exists() {
        dest = trash_dir.join(format!("{base_name}-{ts}"));
    }
    if fs::rename(path, &dest).is_ok() {
        return Ok(true);
    }
    // Fallback across mount points: use Finder/mv safely into ~/.Trash.
    let status = Command::new("/bin/mv")
        .arg(path)
        .arg(&dest)
        .status()
        .map_err(|_| EngineError::new("local_workspace", "Could not move folder to Trash."))?;
    if !status.success() {
        return Err(EngineError::new(
            "local_workspace",
            "Could not move local folder to Trash.",
        ));
    }
    Ok(true)
}

#[tauri::command]
pub(crate) async fn native_pick_project_folder(
    app: AppHandle,
    default_name: Option<String>,
) -> Result<Option<String>> {
    let base = default_projects_root(&app);
    let _ = fs::create_dir_all(&base);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let title = default_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|n| format!("Choose folder for {n}"))
        .unwrap_or_else(|| "Choose Athena project folder".to_owned());
    app.dialog()
        .file()
        .set_title(&title)
        .set_directory(&base)
        .pick_folder(move |picked| {
            let path = picked.and_then(|fp| fp.into_path().ok());
            let _ = tx.send(path.map(|p| p.to_string_lossy().into_owned()));
        });
    Ok(rx.await.unwrap_or(None))
}

#[tauri::command]
pub(crate) async fn native_get_project_folders(app: AppHandle) -> Result<BTreeMap<String, String>> {
    let owner = host(&app)?;
    let selection = owner.store.selection()?;
    let mut out = BTreeMap::new();
    for p in &selection.projects {
        if let Ok(dir) = ensure_project_dir(&app, &p.id, &p.name, None) {
            out.insert(p.id.clone(), dir.to_string_lossy().into_owned());
        }
    }
    Ok(out)
}

#[tauri::command]
pub(crate) async fn native_open_project_folder(
    app: AppHandle,
    project_id: String,
) -> Result<String> {
    let owner = host(&app)?;
    let selection = owner.store.selection()?;
    let project = selection
        .projects
        .iter()
        .find(|p| p.id == project_id)
        .ok_or_else(|| EngineError::new("missing_project", "Project not found."))?;
    let dir = ensure_project_dir(&app, &project.id, &project.name, None)?;
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/open").arg(&dir).spawn();
    }
    Ok(dir.to_string_lossy().into_owned())
}

#[tauri::command]
pub(crate) async fn native_sync_chat_history(
    app: AppHandle,
    project_id: String,
    session_id: String,
    messages: Vec<ChatExportMessage>,
) -> Result<String> {
    let owner = host(&app)?;
    let selection = owner.store.selection()?;
    let project_name = selection
        .projects
        .iter()
        .find(|p| p.id == project_id)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Research Project".to_owned());
    let session_name = selection
        .sessions
        .iter()
        .find(|s| s.id == session_id)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "Conversation".to_owned());
    let dir = sync_chat_messages(
        &app,
        &project_id,
        &project_name,
        &session_id,
        &session_name,
        &messages,
    )?;
    Ok(dir.to_string_lossy().into_owned())
}

#[tauri::command]
pub(crate) async fn native_list_all_project_sessions(
    app: AppHandle,
) -> Result<BTreeMap<String, Vec<athena_core::desktop::Session>>> {
    host(&app)?.store.all_visible_sessions()
}

pub(super) fn rename_session_dir(
    app: &AppHandle,
    project_id: &str,
    project_name: &str,
    session_id: &str,
    new_name: &str,
) -> Result<()> {
    let project_dir = ensure_project_dir(app, project_id, project_name, None)?;
    let reg_path = registry_path(app)?;
    let _guard = REGISTRY_LOCK
        .lock()
        .map_err(|_| EngineError::new("local_workspace", "Folder registry lock poisoned."))?;
    let mut reg = load_registry(&reg_path);
    let slug = sanitize_folder_name(new_name, "Conversation");
    let short_id = &session_id[..session_id.len().min(6)];
    let target = project_dir.join("chats").join(format!("{slug}-{short_id}"));
    if let Some(old_str) = reg.sessions.get(session_id) {
        let old = PathBuf::from(old_str);
        if old != target && old.exists() && !target.exists() {
            let _ = fs::rename(&old, &target);
        }
    }
    if target.exists() {
        reg.sessions
            .insert(session_id.to_owned(), target.to_string_lossy().into_owned());
        let _ = save_registry(&reg_path, &reg);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn native_delete_session(
    app: AppHandle,
    project_id: String,
    session_id: String,
) -> Result<Snapshot> {
    let reg_path = registry_path(&app)?;
    let session_dir = {
        let _guard = REGISTRY_LOCK
            .lock()
            .map_err(|_| EngineError::new("local_workspace", "Folder registry lock poisoned."))?;
        let mut reg = load_registry(&reg_path);
        let dir = reg.sessions.remove(&session_id).map(PathBuf::from);
        let _ = save_registry(&reg_path, &reg);
        dir
    };
    let snapshot =
        host(&app)?.change_selection(|store| store.delete_session(&project_id, &session_id))?;
    if let Some(dir) = session_dir {
        let _ = move_path_to_trash(&dir);
    }
    Ok(snapshot)
}

#[tauri::command]
pub(crate) async fn native_delete_project(app: AppHandle, project_id: String) -> Result<Snapshot> {
    let reg_path = registry_path(&app)?;
    let project_dir = {
        let _guard = REGISTRY_LOCK
            .lock()
            .map_err(|_| EngineError::new("local_workspace", "Folder registry lock poisoned."))?;
        let mut reg = load_registry(&reg_path);
        let dir = reg.projects.remove(&project_id).map(PathBuf::from);
        if let Some(ref pdir) = dir {
            reg.sessions
                .retain(|_, sp| !Path::new(sp).starts_with(pdir));
        }
        let _ = save_registry(&reg_path, &reg);
        dir
    };
    let snapshot = host(&app)?.change_selection(|store| store.delete_project(&project_id))?;
    if let Some(dir) = project_dir {
        let _ = move_path_to_trash(&dir);
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names_and_strips_study_hash_prefixes() {
        assert_eq!(
            sanitize_folder_name("EMG / Study: 01", "fallback"),
            "EMG - Study- 01"
        );
        assert_eq!(
            clean_artifact_filename("study-06f586eab587d342473145c11dd25df60517271ef366e4546e3fcf60987e09db-manuscript.md"),
            "manuscript.md"
        );
        assert_eq!(
            clean_artifact_filename("study-06f586eab587d342473145c11dd25df60517271ef366e4546e3fcf60987e09db-live-1-baseline.json"),
            "baseline.json"
        );
    }
}
