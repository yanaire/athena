/// Desktop code is the only caller. No provider arguments select the data home.
pub async fn connect_research(workspace: Workspace, thread: &str) -> Result<ThreadResearch> {
    anyhow::ensure!(
        workspace.0.origin.is_empty(),
        "Athena requires the native workspace."
    );
    let home = workspace.0.state.clone();
    // Web T3 initializes userdata itself. A new NativeHost profile only
    // contains the T3 state root. Athena creates its private per-thread DB.
    let mut parent = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        parent.mode(0o700);
    }
    parent.recursive(true).create(home.join("userdata"))?;
    bind(workspace, &home, thread).await
}

/// The local window requests its project shelf, not an arbitrary path.
pub fn bookshelf(workspace: &Workspace, project: &str) -> anyhow::Result<views::Shelf> {
    anyhow::ensure!(
        workspace.0.origin.is_empty(),
        "Athena requires the native workspace."
    );
    views::Shelf::new(&workspace.0.state, project)
}
