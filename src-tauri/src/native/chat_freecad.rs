//! FreeCAD chat tool with the native approval dialog.
use super::chat_approval::DesktopApproval;
use athena_runtime::chat_tools::{freecad, Tool};
use std::sync::Arc;
use tauri::AppHandle;

pub(super) fn tool(app: AppHandle) -> Box<dyn Tool> {
    freecad::tool(Arc::new(DesktopApproval(app)))
}
