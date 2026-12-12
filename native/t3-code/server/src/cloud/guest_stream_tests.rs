//! Exercise the owner RPC and public guest routes together, without a real
//! relay, user profile, provider process, or listening socket.
use crate::{Options, Workspace, auth, db::Projection, guest, id, required, server};
use anyhow::{Context, Result};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    middleware,
    response::Response,
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;
use tower::ServiceExt;

const HOST: &str = "session.invalid";

struct Fixture {
    ui: Workspace,
    routes: Router,
    thread: String,
    share: String,
    cookie: String,
    _root: tempfile::TempDir,
}

impl Fixture {
    async fn open() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        std::fs::create_dir(&project)?;
        let host = server::open_control(
            Options::new(project, root.path().join("profile")),
            "http://127.0.0.1:10001".into(),
            &auth::secret(),
            10001,
            Default::default(),
        )?;
        host.connect
            .facts
            .send_replace(json!({"readyConnections":1, "hostname":HOST}));
        let routes = guest::routes()
            .layer(middleware::from_fn_with_state(
                host.clone(),
                server::local_only,
            ))
            .with_state(host.clone());
        let thread = required(&host.database.initial, "bootstrapThreadId")?.to_owned();
        let ui = Workspace(host);
        ui.call(
            "server.updateSettings",
            json!({"patch":{"guestSharingEnabled":true}}),
        )
        .await?;
        let invite = ui
            .call("guestShare.create", json!({"threadId":thread}))
            .await?;
        let share = required(&invite["share"], "id")?.to_owned();
        let (_, credential) = required(&invite, "url")?
            .split_once('#')
            .context("invite")?;
        let req = Request::post("/api/guest/redeem")
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"credential":credential,"name":"Sam"}).to_string(),
            ))?;
        let joined = routes.clone().oneshot(req).await?;
        assert_eq!(joined.status(), StatusCode::NO_CONTENT);
        let cookie = joined.headers()[header::SET_COOKIE]
            .to_str()?
            .split_once(';')
            .context("guest cookie")?
            .0
            .to_owned();
        Ok(Self {
            ui,
            routes,
            thread,
            share,
            cookie,
            _root: root,
        })
    }

    async fn get(&self, path: &str) -> Result<Response> {
        self.get_with(path, "").await
    }

    async fn get_with(&self, path: &str, extra: &str) -> Result<Response> {
        let req = Request::get(format!("/api/guest/{path}?share={}{extra}", self.share))
            .header(header::HOST, HOST)
            .header(header::COOKIE, &self.cookie)
            .body(Body::empty())?;
        Ok(self.routes.clone().oneshot(req).await?)
    }

    fn command(&self, op: &str) -> Result<()> {
        self.ui.0.command(
            "orchestration.dispatchCommand",
            &json!({"threadId":self.thread,"type":op,"title":"Updated","commandId":id()}),
        )?;
        Ok(())
    }

    async fn wait_for_producer(&self, subscriptions: usize) -> Result<()> {
        // No workers or other clients run in this profile. The feed subscribes
        // once when running and once more while stalled on a full buffer.
        timeout(Duration::from_secs(5), async {
            while self.ui.0.database.config_changes.receiver_count() < subscriptions {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        Ok(())
    }

    async fn unread_snapshots(&self) -> Result<Response> {
        let response = self.get("stream").await?;
        assert_eq!(response.status(), StatusCode::OK);
        // The current-thread runtime has not polled the producer yet. Queue a
        // second view + snapshot before letting it run, and keep the body unread.
        self.command("thread.metadata.update")?;
        self.wait_for_producer(1).await?;
        Ok(response)
    }

    fn edit(&self, work: impl FnOnce(&mut Value)) -> Result<()> {
        self.ui.0.database.transaction(|db, _| {
            let mut p = Projection::load(db, &self.thread)?;
            work(&mut p.0);
            p.save(db)
        })
    }

    async fn events(&self, response: Response) -> Result<Vec<Value>> {
        assert_eq!(response.status(), StatusCode::OK);
        // The sender must terminate without waiting for the client to read.
        timeout(Duration::from_secs(5), self.ui.0.database.changes.closed()).await?;
        let bytes = timeout(
            Duration::from_secs(5),
            to_bytes(response.into_body(), 1 << 20),
        )
        .await??;
        std::str::from_utf8(&bytes)?
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(|data| Ok(serde_json::from_str(data)?))
            .collect()
    }
}

#[tokio::test]
async fn replaced_share_delivers_one_end_even_when_the_snapshot_queue_is_full() -> Result<()> {
    let fixture = Fixture::open().await?;
    let response = fixture.unread_snapshots().await?;
    let next = fixture
        .ui
        .call("guestShare.create", json!({"threadId":fixture.thread}))
        .await?;
    assert_ne!(next["share"]["id"], fixture.share);
    assert_eq!(
        fixture.get("session").await?.status(),
        StatusCode::FORBIDDEN
    );
    let events = fixture.events(response).await?;
    let kinds: Vec<_> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["view", "thread", "view", "thread", "ended"]);
    assert_eq!(events[2]["view"]["title"], "Updated");
    assert_eq!(events[4], json!({"type":"ended"}));
    for e in &events[..4] {
        let share_id = if e["type"] == "thread" {
            &e["item"]["projection"]["thread"]["guestShare"]["id"]
        } else {
            &e["view"]["shareId"]
        };
        assert_eq!(share_id, &fixture.share);
    }
    Ok(())
}

#[tokio::test]
async fn owner_close_archive_delete_and_expiry_end_the_share() -> Result<()> {
    for op in [
        "thread.guest-share.close",
        "thread.archive",
        "thread.delete",
        "expire",
    ] {
        let fixture = Fixture::open().await?;
        let response = fixture.get("stream").await?;
        fixture.wait_for_producer(1).await?;
        if op == "expire" {
            fixture
                .edit(|p| p["thread"]["guestShare"]["expiresAt"] = json!("2000-01-01T00:00:00Z"))?;
        } else {
            fixture.command(op)?;
        }
        let events = fixture.events(response).await?;
        assert_eq!(events[0]["type"], "view");
        assert_eq!(events[1]["type"], "thread");
        assert_eq!(&events[2..], &[json!({"type":"ended"})], "{op}");
        assert_eq!(
            fixture.get("session").await?.status(),
            StatusCode::FORBIDDEN
        );
    }
    Ok(())
}

#[tokio::test]
async fn disconnect_or_disabling_is_quiet_and_allows_reconnect() -> Result<()> {
    for disconnect in [true, false] {
        let fixture = Fixture::open().await?;
        let response = fixture.get("stream").await?;
        fixture.wait_for_producer(1).await?;
        let host = &fixture.ui.0;
        let facts = host.connect.current();
        if disconnect {
            host.connect.facts.send_replace(Value::Null);
        } else {
            fixture
                .ui
                .call(
                    "server.updateSettings",
                    json!({"patch":{"guestSharingEnabled":false}}),
                )
                .await?;
        }
        let events = fixture.events(response).await?;
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["type"], "view");
        assert_eq!(events[1]["type"], "thread");
        assert_eq!(
            fixture.get("session").await?.status(),
            StatusCode::FORBIDDEN
        );
        if disconnect {
            host.connect.facts.send_replace(facts);
        } else {
            fixture
                .ui
                .call(
                    "server.updateSettings",
                    json!({"patch":{"guestSharingEnabled":true}}),
                )
                .await?;
        }
        assert_eq!(
            fixture.get("session").await?.status(),
            StatusCode::NO_CONTENT
        );
    }
    Ok(())
}

#[tokio::test]
async fn stalled_writer_observes_revocation_or_shutdown_without_extra_data() -> Result<()> {
    for shutdown in [false, true] {
        let fixture = Fixture::open().await?;
        let response = fixture.unread_snapshots().await?;
        fixture.edit(|p| p["thread"]["title"] = json!("Do not deliver after close"))?;
        fixture.wait_for_producer(2).await?;
        if shutdown {
            fixture.ui.0.shutdown.cancel();
        } else {
            fixture.command("thread.guest-share.close")?;
        }
        let events = fixture.events(response).await?;
        assert_eq!(
            events[3]["item"]["projection"]["thread"]["title"],
            "Updated"
        );
        if shutdown {
            assert_eq!(events.len(), 4);
        } else {
            assert_eq!(&events[4..], &[json!({"type":"ended"})]);
        }
    }
    Ok(())
}

#[tokio::test]
async fn closing_share_does_not_mix_main_events_into_command_output() -> Result<()> {
    let fixture = Fixture::open().await?;
    fixture.edit(|p| {
        p["turnItems"] = json!([{"id":"cmd","threadId":fixture.thread,
        "type":"command_execution","output":"fixture","completedAt":null}])
    })?;
    let response = fixture.get_with("command-output", "&item=cmd").await?;
    fixture.wait_for_producer(1).await?;
    fixture.command("thread.guest-share.close")?;
    let events = fixture.events(response).await?;
    assert_eq!(
        events,
        [json!({"kind":"replace","text":"fixture","truncated":false,"running":true})]
    );
    assert_eq!(
        fixture
            .get_with("command-output", "&item=cmd")
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    Ok(())
}
