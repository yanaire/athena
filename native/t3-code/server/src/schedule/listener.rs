//! A user-enabled, loopback-only webhook listener for the desktop app.
//! It has no pairing, workspace, file or shell routes.
use super::*;
use axum::{Router, middleware, routing::any};
use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicU16, Ordering},
};
use tokio::{net::TcpListener, sync::Mutex, task::JoinHandle};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct Listener {
    port: AtomicU16,
    session: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
}
impl Listener {
    pub fn origin(&self) -> Option<String> {
        let port = self.port.load(Ordering::Acquire);
        (port != 0).then(|| format!("http://127.0.0.1:{port}"))
    }
    pub async fn stop(&self) {
        let mut current = self.session.lock().await;
        if let Some((stop, mut handle)) = current.take() {
            self.port.store(0, Ordering::Release);
            stop.cancel();
            if tokio::time::timeout(Duration::from_secs(2), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
    }
}

pub async fn configure(host: &Shared, settings: &Value) -> Result<Value> {
    ensure!(
        host.origin.is_empty(),
        "The server already has an HTTP listener"
    );
    if settings["enabled"] == false {
        host.database.delete("desktop", "webhook-listener")?;
        host.hooks.stop().await;
    } else if settings["enabled"] == true {
        let port = settings["port"].as_u64().unwrap_or(0);
        ensure!(
            port == 0 || (1024..=65535).contains(&port),
            "Choose a port between 1024 and 65535"
        );
        let port = port as u16;
        let mut session = host.hooks.session.lock().await;
        ensure!(
            session.is_none(),
            "Disable the listener before changing its port"
        );
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .context("Webhook port is unavailable")?;
        let port = listener.local_addr()?.port();
        host.database.put(
            "desktop",
            "webhook-listener",
            &json!({"enabled":true,"port":port}),
        )?;
        let app = Router::new()
            .route("/api/hooks/{hook_id}/{token}", any(webhook::receive))
            .layer(middleware::from_fn_with_state(
                host.clone(),
                crate::server::local_only,
            ))
            .with_state(host.clone());
        host.hooks.port.store(port, Ordering::Release);
        let stop = host.shutdown.child_token();
        let token = stop.clone();
        let handle = tokio::spawn(async move {
            if axum::serve(listener, app)
                .with_graceful_shutdown(token.cancelled_owned())
                .await
                .is_err()
            {
                eprintln!("Local webhook listener stopped unexpectedly");
            }
        });
        *session = Some((stop, handle));
    }
    Ok(
        json!({"origin":host.hooks.origin(),"saved":host.database.record("desktop","webhook-listener")?}),
    )
}
