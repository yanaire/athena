//! Machine policy is immutable for the lifetime of the process. Open an
//! isolated test profile in a fresh process for each restart, with no local
//! owner socket, provider workers, real accounts or external listeners.
use super::*;
use crate::{NativeHost, Workspace, network};
use reqwest::Client;
use std::{env, net::Ipv4Addr, process::Command, time::Duration};

mod peer;

const CASE: &str = "T3_TEST_MANAGED_ACCESS_CASE";
const ORG: &str = "Access Test Lab";

fn denied<T>(value: Result<T>) {
    let message = value
        .err()
        .expect("expected an access restriction")
        .to_string();
    assert!(message.contains(ORG), "unexpected denial: {message}");
}

#[test]
fn managed_access_boundaries() -> Result<()> {
    if let Some(case) = env::var_os(CASE) {
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(run(case.to_str().unwrap()));
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("project"))?;
    fs::create_dir(root.join("bin"))?;
    for (case, limits) in [
        ("desktop", json!({"clients":["desktop"]})),
        ("seed", Value::Null),
        (
            "restrict",
            json!({"clients":["local-browser"],"connect":true,
            "webhookTasks":false,"telemetry":false,"previewTunnel":false,
            "maxRuntimeMode":"approval-required","providers":{"allowedDrivers":["codex"]}}),
        ),
        ("restore", Value::Null),
        ("unlink", json!({"connect":false})),
        (
            "peer",
            json!({"maxRuntimeMode":"approval-required","providers":{"allowedDrivers":["codex"]}}),
        ),
        #[cfg(unix)]
        ("forward", json!({"clients":["local-browser"]})),
    ] {
        let policy = root.join(format!("{case}.json"));
        if !limits.is_null() {
            fs::write(
                &policy,
                json!({"schemaVersion":1,"organization":ORG,"limits":limits}).to_string(),
            )?;
        }
        let output = Command::new(env::current_exe()?)
            .args([
                "--exact",
                "server::managed_tests::managed_access_boundaries",
                "--nocapture",
            ])
            .current_dir(root)
            .env(CASE, case)
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("PATH", root.join("bin"))
            .env("T3CODE_DEV_MANAGED_POLICY_PATH", policy)
            .env_remove("T3CODE_RELAY_URL")
            .env_remove("T3CODE_CLERK_PUBLISHABLE_KEY")
            .output()?;
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "missing case: {case}"
        );
    }
    Ok(())
}

async fn run(case: &str) -> Result<()> {
    let root = env::current_dir()?;
    let project = root.join("project");
    let fresh = root.join("must-not-exist");
    let mut opts = Options::new(project.clone(), fresh.clone());
    if case == "peer" {
        return peer::exercise(Options::new(project, root.join("peer-data"))).await;
    }
    #[cfg(unix)]
    if case == "forward" {
        use std::os::unix::fs::PermissionsExt;
        // The child's PATH contains only this temporary fake CLI. No route
        // should be written, nor any profile opened, while a forward exists.
        let cli = root.join("bin/tailscale");
        fs::write(
            &cli,
            r#"#!/bin/sh
printf '%s\n' "$*" >> calls
case "$*" in
  'serve status --json') ;;
  *) exit 2 ;;
esac
read -r line < response
case "$line" in
  offline) echo 'Tailscale is stopped' >&2; exit 1 ;;
  denied) echo 'permission denied' >&2; exit 1 ;;
  *) printf '%s\n' "$line" ;;
esac
"#,
        )?;
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
        let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        opts.port = port;
        let state = json!({"TCP":{"9000":{"TCPForward":format!("127.0.0.1:{port}")}}});
        for response in [
            state.to_string(),
            "denied".to_owned(),
            "malformed".to_owned(),
        ] {
            fs::write("response", format!("{response}\n"))?;
            denied(start(opts.clone()).await);
            assert!(!fresh.exists());
        }
        fs::write("response", "offline\n")?;
        let listener = network::loopback(port).await?;
        assert_eq!(listener.local_addr()?.port(), port);
        assert_eq!(
            fs::read_to_string("calls")?,
            "serve status --json\n".repeat(4)
        );
        return Ok(());
    }
    if case == "desktop" {
        denied(start(opts.clone()).await);
        opts.lan = Some(Ipv4Addr::new(203, 0, 113, 1));
        denied(start(opts).await);
        denied(crate::service::check_routes(&fresh, &json!({"lan":true})));
        assert!(!fresh.exists());
        let options = Options::new(project, root.join("desktop-data"));
        let host = open_control(options, String::new(), "", 0, CancellationToken::new())?;
        let ui = Workspace(host.clone());
        denied(ui.call("desktop.listener", json!({"enabled":true})).await);
        denied(ui.call("desktop.access.pairing-token", json!({})).await);
        assert!(host.connection_origin().is_none());
        assert!(
            host.database
                .record("desktop", "access-listener")?
                .is_none()
        );
        return Ok(());
    }
    if case == "restrict" {
        denied(NativeHost::default_project(&fresh));
        denied(NativeHost::start(opts.clone()).await);
        denied(network::check_listener(Some(Ipv4Addr::UNSPECIFIED)));
        denied(crate::service::check_routes(
            &fresh,
            &json!({"connect":true}),
        ));
        assert!(!fresh.exists());
    }
    // Only this numeric loopback address is ever opened. Use the production
    // routes and origin middleware without starting a background service.
    network::check_listener(None)?;
    let listener = network::loopback(0).await?;
    let addr = listener.local_addr()?;
    let origin = format!("http://{addr}");
    let code = auth::secret();
    opts.state = root.join("shared-profile");
    let host = open_control(
        opts,
        origin.clone(),
        &code,
        addr.port(),
        CancellationToken::new(),
    )?;
    let ui = Workspace(host.clone());
    let app = routes()
        .layer(middleware::from_fn_with_state(host.clone(), local_only))
        .with_state(host.clone());
    let shutdown = host.shutdown.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
    });
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    let browser = |credential: &str| {
        client
            .post(format!("{origin}/api/auth/browser-session"))
            .json(&json!({"credential":credential}))
    };
    let admin = browser(&code).send().await?.error_for_status()?;
    let cookie = admin.headers()["set-cookie"]
        .to_str()?
        .split(';')
        .next()
        .unwrap();
    let post = |path: &str| {
        client
            .post(format!("{origin}/api/{path}"))
            .header("cookie", cookie)
            .json(&json!({}))
    };
    let pair = || post("auth/pairing-token");
    if case == "seed" {
        let link: Value = pair().send().await?.error_for_status()?.json().await?;
        browser(link["credential"].as_str().unwrap())
            .send()
            .await?
            .error_for_status()?;
        pair().send().await?.error_for_status()?;
        host.database.edit_records(|db| {
            crate::vault::set(&host, db, "connect:relay", r#"{"cloudUserId":"fixture"}"#)?;
            for key in ["preferences", "desired", "host-request"] {
                crate::db::records::put(db, "connect", key, &json!({"status":"pending"}))?;
            }
            Ok(())
        })?;
    } else if case == "restrict" || case == "restore" {
        let snapshot = ui.call("desktop.access.list", json!({})).await?;
        let clients = snapshot["payload"]["clientSessions"].as_array().unwrap();
        assert_eq!(clients.len(), if case == "restrict" { 2 } else { 3 });
        assert!(clients.iter().all(|s| s["subject"] == "startup"));
        assert_eq!(snapshot["payload"]["pairingLinks"], json!([]));
        assert!(host.database.list("connect")?.is_empty());
        assert!(host.database.record("vault", "connect:relay")?.is_none());
    }
    if case == "restrict" {
        let hook = client
            .post(format!("{origin}/api/hooks/fixture/token"))
            .send()
            .await?;
        assert_eq!(hook.status(), StatusCode::NOT_FOUND);
        assert_eq!(hook.headers()["x-t3-hook-outcome"], "not_found");
        assert_eq!(hook.json::<Value>().await?, json!({"error":"not_found"}));
        assert_eq!(
            post("observability/v1/traces").send().await?.status(),
            StatusCode::FORBIDDEN
        );
        // Use our own reserved port, never an unrelated local service. The
        // policy rejection must precede the separate self-port refusal.
        let tunnel = client
            .get(format!("{origin}/api/preview/tunnel?port={}", addr.port()))
            .version(reqwest::Version::HTTP_11)
            .header("origin", &origin)
            .header("cookie", cookie)
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await?;
        assert_eq!(tunnel.status(), StatusCode::FORBIDDEN);
        assert_eq!(tunnel.headers()["x-t3-tunnel-disabled"], "1");
        let failed = pair().send().await?;
        assert_eq!(failed.status(), StatusCode::FORBIDDEN);
        assert!(failed.text().await?.contains(ORG));
        denied(network::pair(&host, &json!({"local":true})).await);
        denied(network::pair(&host, &json!({"tailscalePort":443})).await);
        denied(
            ui.call(
                "desktop.access.pairing-token",
                json!({"purpose":"peer-link","access":"read-only"}),
            )
            .await,
        );
        // Reject excessive or unavailable selections before peer discovery.
        for input in [
            json!({"runtimeMode":"full-access"}),
            json!({"modelSelection":{"instanceId":"pi"}}),
            json!({"target":{"driverKind":"pi"}}),
        ] {
            denied(
                crate::peer::tools::invoke(
                    &host,
                    "fixture",
                    "t3_thread_launch",
                    input,
                    "approval-required",
                    "default",
                    None,
                )
                .await,
            );
        }
    } else if case != "seed" {
        pair().send().await?.error_for_status()?;
    }
    if matches!(case, "restrict" | "unlink") {
        let state = ui.call("desktop.connect.overview", json!({})).await?;
        assert_eq!(state["linked"], false);
        assert_eq!(state["linkableHere"], false);
        let state: Value = client
            .get(format!("{origin}/api/connect/link-state"))
            .header("cookie", cookie)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(state["linked"], false);
        assert_eq!(state["linkableHere"], false);
        for path in [
            "connect/link-proof",
            "connect/relay-config",
            "t3-connect/health",
            "t3-connect/mint-credential",
            "auth/connect-devices/approve",
        ] {
            assert_eq!(
                post(path).send().await?.status(),
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        for name in [
            "desktop.connect.link",
            "desktop.connect.enroll",
            "desktop.connect.reachability",
            "desktop.connect.publish",
            "cloud.installRelayClient",
        ] {
            denied(ui.call(name, json!({})).await);
        }
        ui.call("desktop.connect.unlink", json!({})).await?;
    }
    host.shutdown.cancel();
    server.await??;
    Ok(())
}
