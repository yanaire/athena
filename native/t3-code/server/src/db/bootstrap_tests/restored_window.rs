//! Startup-only fixtures: no listener, worker, Git checkout, or user directory.
use super::*;
use crate::{NativeHost, server::Startup};

#[derive(Clone, Copy)]
enum Window {
    Saved,
    Missing,
    Other { archived: bool },
    Empty,
    Disabled,
}

fn snapshot(db: &Database) -> Result<Value> {
    let contents = db.read(|conn| {
        let mut statement = conn.prepare("SELECT data FROM threads ORDER BY id")?;
        let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
        assert_eq!(
            conn.query_row("SELECT count(*) FROM outbox", [], |r| r.get::<_, i64>(0))?,
            0
        );
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    Ok(json!([
        db.shell(false)?,
        db.shell(true)?,
        contents,
        db.record("desktop", "window")?,
        db.read(Database::raw_settings)?
    ]))
}

async fn reopen_case(
    root: &Path,
    archived: bool,
    window: Window,
    restoring: bool,
) -> Result<Workspace> {
    let profile = root.join("profile");
    let folder = root.join("project");
    std::fs::create_dir_all(&profile)?;
    std::fs::create_dir_all(&folder)?;
    let roots = Roots::new(&folder, &[], &profile)?;
    let (key, before) = {
        // No discovery selection while seeding. A real default must not
        // manufacture a thread inside the archived project on reopen.
        let db = Database::open(&profile, &roots, &Value::Null, None, false)?;
        let key = required(&db.initial, "bootstrapProjectId")?.to_owned();
        let mut saved =
            json!({"cwd":roots.project,"drafts":{"saved":{"text":"초안 📝","attachments":[]}}});
        db.put(
            "desktop.roots",
            roots.project.to_str().unwrap(),
            &json!(roots.project),
        )?;
        db.transaction(|tx,_|{
            let mark = |project:&str| -> Result<()> {
                tx.execute("UPDATE projects SET data=json_set(data,'$.archivedAt','2026-01-01T00:00:00Z') WHERE id=?", [project])?;
                Ok(())
            };
            let add = |name:&str, project:&str, date:&str| -> Result<()> {
                let mut row=Projection::new(name,project,&json!({"title":"Local","runtimeMode":"approval-required",
                    "interactionMode":"default","modelSelection":{"instanceId":"codex","model":"fixture"}}))?;
                row.0["thread"]["updatedAt"]=json!(date);
                row.0["updatedAt"]=json!(date);
                row.insert(tx)
            };
            if archived { mark(&key)?; }
            if let Window::Disabled=window {
                put_meta(tx,"settings",&json!({"defaultModelSelection":{"instanceId":"off","model":"same"},
                    "providerInstances":{"off":{"driver":"codex","enabled":false},"live":{"driver":"codex","enabled":true}}}).to_string())?;
            } else if !matches!(window, Window::Empty) {
                add("recent",&key,"2026-01-02T00:00:00Z")?;
                if !matches!(window,Window::Missing) {
                    let owner=if let Window::Other{archived}=window{
                        insert_project(tx,"other",&root.join("other"),None)?;
                        if archived {mark("other")?;}
                        "other"
                    } else {&key};
                    add("saved",owner,"2026-01-01T00:00:00Z")?;
                    saved["thread"]=json!("saved");
                }
            }
            Ok(())
        })?;
        db.put("desktop", "window", &saved)?;
        (key, snapshot(&db)?)
    };
    let ui = crate::test_support::reopen_workspace(Default::default(), || {
        let project = NativeHost::default_project(&profile)?;
        assert_eq!(project, roots.project);
        let opts = Options::new(project, profile.clone());
        let start = if restoring {
            Startup::RestoreWindow(opts)
        } else {
            opts.into()
        };
        Ok(Workspace(server::open_control(
            start,
            String::new(),
            &auth::secret(),
            0,
            Default::default(),
        )?))
    })
    .await?;
    assert_eq!(snapshot(&ui.0.database)?, before);
    assert_eq!(ui.initial()["bootstrapProjectId"], key);
    Ok(ui)
}

#[tokio::test]
async fn archive_blocks_both_automatic_routes_but_not_explicit_start() -> Result<()> {
    for archived in [true, false] {
        for window in [
            Window::Saved,
            Window::Missing,
            Window::Other { archived: true },
            Window::Other { archived: false },
        ] {
            for restoring in [true, false] {
                let root = tempfile::tempdir()?;
                let ui = reopen_case(root.path(), archived, window, restoring).await?;
                let held = archived && restoring;
                let initial = ui.initial();
                let welcome = &ui.0.lifecycle()[0]["payload"];
                assert_eq!(
                    welcome["bootstrapThreadId"].as_str(),
                    (!held).then_some("recent")
                );
                let selected = if matches!(window, Window::Saved) {
                    "saved"
                } else {
                    "recent"
                };
                assert_eq!(
                    initial["bootstrapThreadId"].as_str(),
                    (!held).then_some(selected)
                );
                let project = required(&initial, "bootstrapProjectId")?;
                assert_eq!(
                    ui.retain_deferred_selection(project, &ui.window_state()?),
                    held && matches!(window, Window::Saved)
                );
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_empty_archive_or_disabled_default_never_substitutes_a_conversation() -> Result<()> {
    for (archived, window) in [
        (true, Window::Empty),
        (true, Window::Disabled),
        (false, Window::Disabled),
    ] {
        let root = tempfile::tempdir()?;
        let ui = reopen_case(root.path(), archived, window, true).await?;
        for info in [ui.initial(), ui.0.lifecycle()[0]["payload"].clone()] {
            assert!(info.get("bootstrapThreadId").is_none());
            assert!(info.get("bootstrapThreadCreated").is_none());
        }
    }
    Ok(())
}

#[tokio::test]
async fn preserving_a_deferred_selection_stops_when_membership_changes() -> Result<()> {
    for change in ["archive", "delete", "unarchive", "archive_again"] {
        let root = tempfile::tempdir()?;
        let ui = reopen_case(root.path(), true, Window::Saved, true).await?;
        let initial = ui.initial();
        let project = required(&initial, "bootstrapProjectId")?;
        let saved = ui.window_state()?;
        assert!(ui.retain_deferred_selection(project, &saved));
        assert!(!ui.retain_deferred_selection("other", &saved));
        let mut stale = saved.clone();
        stale["cwd"] = json!("other");
        assert!(!ui.retain_deferred_selection(project, &stale));
        stale = saved.clone();
        stale["thread"] = json!("missing");
        assert!(!ui.retain_deferred_selection(project, &stale));
        match change {
            "archive" | "delete" => {
                ui.call(
                    "orchestration.dispatchCommand",
                    json!({"commandId":id(),"type":format!("thread.{change}"),"threadId":"saved"}),
                )
                .await?;
            }
            _ => {
                for archive in [false, true] {
                    ui.call("projects.mutate",json!({"commandId":id(),"type":"project.update","projectId":project,"archived":archive})).await?;
                    if change == "unarchive" {
                        break;
                    }
                }
            }
        }
        assert!(!ui.retain_deferred_selection(project, &saved));
    }
    Ok(())
}
