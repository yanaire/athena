use super::{host, Result};
use athena_core::EngineError;
use athena_storage::{DesktopStore, Selection};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use tauri::AppHandle;

const MAX_ITEMS: usize = 256;
const MAX_REFERENCE: usize = 8192;
const MAX_DRAFT: usize = 64 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceState {
    version: u8,
    project_id: String,
    layout: Layout,
    drafts: Vec<(String, String)>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Layout {
    workspace: Workspace,
    activity: String,
    tabs: Vec<Tab>,
    split: String,
    active_group: String,
    groups: Groups,
    docked_chat_id: Option<String>,
    panels: Panels,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Workspace {
    project_id: String,
    workspace_id: String,
    schema_version: u8,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Tab {
    tab_id: String,
    project_id: String,
    kind: String,
    resource_ref: String,
    pinned: bool,
    dirty: bool,
    closable: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Groups {
    primary: Group,
    secondary: Group,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Group {
    tab_ids: Vec<String>,
    active_tab_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Panels {
    explorer: Panel,
    inspector: Panel,
    execution: Panel,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Panel {
    panel_id: String,
    slot: String,
    collapsed: bool,
    size_ratio: f64,
    dock_group: Option<String>,
}

impl WorkspaceState {
    fn valid(&self, project: &str) -> bool {
        let layout = &self.layout;
        if self.version != 1
            || self.project_id != project
            || layout.workspace.project_id != project
            || layout.workspace.workspace_id != "main"
            || layout.workspace.schema_version != 1
            || !matches!(
                layout.activity.as_str(),
                "Conversations"
                    | "Missions"
                    | "Datasets"
                    | "Literature"
                    | "Manuscripts"
                    | "Engineering"
                    | "Flow"
                    | "Plugins"
            )
            || !matches!(layout.split.as_str(), "single" | "horizontal" | "vertical")
            || !matches!(layout.active_group.as_str(), "primary" | "secondary")
            || layout.split == "single"
                && (layout.active_group != "primary" || !layout.groups.secondary.tab_ids.is_empty())
            || layout.tabs.len() > MAX_ITEMS
            || self.drafts.len() > MAX_ITEMS
        {
            return false;
        }

        let mut tabs = HashSet::new();
        let mut resources = HashSet::new();
        for tab in &layout.tabs {
            if tab.project_id != project
                || !bounded_ref(&tab.tab_id)
                || !bounded_ref(&tab.resource_ref)
                || !matches!(
                    tab.kind.as_str(),
                    "conversation"
                        | "mission"
                        | "dataset"
                        | "large_csv"
                        | "biomedical_signal"
                        | "nifti"
                        | "literature"
                        | "pdf"
                        | "manuscript"
                        | "engineering_artifact"
                        | "experiment_result"
                        | "research_flow"
                        | "plugin_surface"
                )
                || !tabs.insert(tab.tab_id.as_str())
                || !resources.insert((&tab.kind, &tab.resource_ref))
            {
                return false;
            }
        }
        for group in [&layout.groups.primary, &layout.groups.secondary] {
            if group
                .active_tab_id
                .as_ref()
                .map_or(!group.tab_ids.is_empty(), |id| !group.tab_ids.contains(id))
                || !group.tab_ids.iter().all(|id| tabs.remove(id.as_str()))
            {
                return false;
            }
        }
        if let Some(docked) = &layout.docked_chat_id {
            if !tabs.remove(docked.as_str())
                || !layout
                    .tabs
                    .iter()
                    .any(|tab| tab.tab_id == *docked && tab.kind == "conversation")
            {
                return false;
            }
        }
        let mut drafts = HashSet::new();
        tabs.is_empty()
            && [
                (&layout.panels.explorer, "explorer", "project-explorer"),
                (&layout.panels.inspector, "inspector", "inspector"),
                (&layout.panels.execution, "execution", "execution-panel"),
            ]
            .into_iter()
            .all(|(panel, slot, id)| {
                let dock =
                    (slot == "inspector" && layout.docked_chat_id.is_some()).then_some("chat");
                panel.panel_id == id
                    && panel.slot == slot
                    && panel.dock_group.as_deref() == dock
                    && (0.1..=0.9).contains(&panel.size_ratio)
            })
            && self
                .drafts
                .iter()
                .all(|(id, text)| bounded_ref(id) && text.len() <= MAX_DRAFT && drafts.insert(id))
    }
}

fn bounded_ref(value: &str) -> bool {
    value.len() <= MAX_REFERENCE && !value.trim().is_empty()
}

fn selected(store: &DesktopStore, project: &str) -> Result<Selection> {
    let selection = store.selection()?;
    if selection.selected_project_id.as_deref() != Some(project) {
        return Err(EngineError::new(
            "project_mismatch",
            "Active project does not match the requested project scope.",
        ));
    }
    Ok(selection)
}

fn owns_session(selection: &Selection, project: &str, id: &str) -> bool {
    selection
        .sessions
        .iter()
        .any(|session| session.project_id == project && session.id == id)
}

fn load(store: &DesktopStore, project: &str) -> Result<Option<WorkspaceState>> {
    let selection = selected(store, project)?;
    Ok(store
        .load_workspace_state(project)?
        .and_then(|bytes| serde_json::from_slice::<WorkspaceState>(&bytes).ok())
        .filter(|state| state.valid(project))
        .map(|mut state| {
            state
                .drafts
                .retain(|(id, _)| owns_session(&selection, project, id));
            state
        }))
}

fn save(store: &DesktopStore, project: &str, state: &WorkspaceState) -> Result<()> {
    let selection = selected(store, project)?;
    if !state.valid(project)
        || !state
            .drafts
            .iter()
            .all(|(id, _)| owns_session(&selection, project, id))
        || !state
            .layout
            .tabs
            .iter()
            .filter(|tab| tab.kind == "conversation")
            .all(|tab| owns_session(&selection, project, &tab.resource_ref))
    {
        return Err(EngineError::new(
            "invalid_workspace_state",
            "Invalid Workspace layout or conversation draft.",
        ));
    }
    let bytes = serde_json::to_vec(state).map_err(|_| {
        EngineError::new(
            "invalid_workspace_state",
            "Could not encode Workspace recovery state.",
        )
    })?;
    store.save_workspace_state(project, &bytes)
}

#[tauri::command]
pub(crate) async fn native_workspace_state_load(
    app: AppHandle,
    project_id: String,
) -> Result<Option<WorkspaceState>> {
    load(&host(&app)?.store, &project_id)
}

#[tauri::command]
pub(crate) async fn native_workspace_state_save(
    app: AppHandle,
    project_id: String,
    state: WorkspaceState,
) -> Result<()> {
    save(&host(&app)?.store, &project_id, &state)
}

#[tauri::command]
pub(crate) fn native_workspace_state_flushed(
    app: AppHandle,
    request_id: String,
    saved: bool,
) -> bool {
    crate::complete_workspace_close(&app, &request_id, saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn opens_last_valid_save_after_restart_with_project_isolation() {
        let temp = tempfile::tempdir().unwrap();
        let store = super::super::open_test_store(temp.path());
        store.create_project("other", "Other").unwrap();
        store.create_session("other", "foreign", "Foreign").unwrap();
        store.create_project("project", "Project").unwrap();
        store.create_session("project", "owned", "Owned").unwrap();

        let panel = |slot, id, dock| json!({"slot": slot, "panelId": id, "collapsed": false, "sizeRatio": 0.25, "dockGroup": dock});
        let snapshot = json!({
            "version": 1, "projectId": "project", "drafts": [["owned", "Continue here"]],
            "layout": {
                "workspace": {"projectId": "project", "workspaceId": "main", "schemaVersion": 1},
                "activity": "Conversations", "split": "vertical", "activeGroup": "primary",
                "tabs": [{"tabId": "chat", "projectId": "project", "kind": "conversation",
                    "resourceRef": "owned", "pinned": true, "dirty": true, "closable": true}],
                "groups": {
                    "primary": {"tabIds": [], "activeTabId": null},
                    "secondary": {"tabIds": [], "activeTabId": null}
                },
                "dockedChatId": "chat",
                "panels": {
                    "explorer": panel("explorer", "project-explorer", None),
                    "inspector": panel("inspector", "inspector", Some("chat")),
                    "execution": panel("execution", "execution-panel", None)
                }
            }
        });
        let mut state: WorkspaceState = serde_json::from_value(snapshot.clone()).unwrap();
        save(&store, "project", &state).unwrap();
        state.drafts[0].0 = "foreign".into();
        assert!(save(&store, "project", &state).is_err());
        state.drafts[0].0 = "owned".into();
        state.drafts[0].1 = "a".repeat(MAX_DRAFT + 1);
        assert!(save(&store, "project", &state).is_err());
        assert!(load(&store, "other").is_err());
        drop(store);

        let reopened = super::super::open_test_store(temp.path());
        let restored = load(&reopened, "project").unwrap().unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), snapshot);
        reopened.select_project("other").unwrap();
        assert!(load(&reopened, "project").is_err());
        assert!(load(&reopened, "other").unwrap().is_none());
        reopened.select_project("project").unwrap();
        let mut invalid = snapshot;
        invalid["layout"]["tabs"][0]["payload"] = json!("Unrelated tool output");
        reopened
            .save_workspace_state("project", &serde_json::to_vec(&invalid).unwrap())
            .unwrap();
        assert!(load(&reopened, "project").unwrap().is_none());
    }
}
