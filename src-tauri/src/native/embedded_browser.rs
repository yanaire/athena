#![forbid(unsafe_code)]

use super::{EngineError, Result, WINDOW};
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex as SyncMutex,
};
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent, PermissionResponse, WebviewBuilder},
    AppHandle, Emitter, EventTarget, LogicalPosition, LogicalSize, Manager, Rect, Url, Webview,
    WebviewUrl,
};
use tokio::sync::Mutex;

const CHILD: &str = "athena-embedded-browser";
const LOCATION: &str = "athena-embedded-browser-location";
const MAX_URL_BYTES: usize = 8192;

static BROWSER: Mutex<Option<Arc<Browser>>> = Mutex::const_new(None);

struct Browser {
    policy: Policy,
    visible: AtomicBool,
    navigation_id: SyncMutex<Option<u64>>,
    sequence: AtomicU64,
    #[cfg(windows)]
    data_directory: tempfile::TempDir,
}

#[derive(PartialEq, Eq)]
struct Policy {
    scope_id: Option<String>,
    allowed_hosts: Option<Vec<String>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Location<'a> {
    url: &'a str,
    scope_id: Option<&'a str>,
    navigation_id: Option<u64>,
    sequence: u64,
}

impl Policy {
    fn allows(&self, url: &Url) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        !matches!(
            host.trim_end_matches('.'),
            "tauri.localhost" | "ipc.localhost" | "asset.localhost"
        ) && url.username().is_empty()
            && url.password().is_none()
            && url.port() != Some(0)
            && url.as_str().len() <= MAX_URL_BYTES
            && (url.scheme() == "https"
                || (url.scheme() == "http" && matches!(host, "localhost" | "127.0.0.1")))
            && self
                .allowed_hosts
                .as_ref()
                .is_none_or(|hosts| hosts.iter().any(|allowed| allowed == host))
    }

    fn address(&self, raw: &str) -> Result<Url> {
        let blocked = || failure("Use an allowed HTTPS address or HTTP on localhost or 127.0.0.1.");
        if raw.len() > MAX_URL_BYTES
            || raw.chars().any(|c| c.is_control() || c.is_whitespace())
            || raw.contains('\\')
        {
            return Err(blocked());
        }
        let (scheme, rest) = raw.split_once("://").ok_or_else(blocked)?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.is_empty() || authority.contains('@') {
            return Err(blocked());
        }
        if scheme.eq_ignore_ascii_case("http") {
            // URL parsing canonicalizes IPv4 shorthand and escaped hostnames.
            let (host, port) = authority
                .split_once(':')
                .map_or((authority, None), |(host, port)| (host, Some(port)));
            if !(host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1")
                || port.is_some_and(|port| {
                    port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit())
                })
            {
                return Err(blocked());
            }
        }
        Url::parse(raw)
            .ok()
            .filter(|url| self.allows(url))
            .ok_or_else(blocked)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Bounds {
    fn rect(self) -> Result<Rect> {
        let max = f64::from(i32::MAX);
        if !(self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.x >= 0.0
            && self.y >= 0.0
            && self.width > 0.0
            && self.height > 0.0
            && self.x + self.width <= max
            && self.y + self.height <= max)
        {
            return Err(failure("The embedded browser has invalid bounds."));
        }
        Ok(Rect {
            position: LogicalPosition::new(self.x, self.y).into(),
            size: LogicalSize::new(self.width, self.height).into(),
        })
    }
}

fn failure(message: &str) -> EngineError {
    EngineError::new("embedded_browser", message)
}

fn ui_error(error: tauri::Error) -> EngineError {
    EngineError::new(
        "embedded_browser",
        format!("The embedded browser could not update: {error}"),
    )
}

fn require_workspace(view: &Webview) -> Result<()> {
    if view.label() == WINDOW {
        let url = view.url().map_err(ui_error)?;
        if crate::is_local_app_asset(&url) && url.path() == "/native.html" {
            return Ok(());
        }
    }
    Err(failure(
        "Embedded browser controls require the local Athena workspace.",
    ))
}

#[tauri::command]
pub(crate) async fn embedded_browser_open(
    app: AppHandle,
    webview: Webview,
    url: String,
    bounds: Bounds,
    allowed_hosts: Option<Vec<String>>,
    scope_id: Option<String>,
    navigation_id: Option<u64>,
) -> Result<()> {
    require_workspace(&webview)?;
    let rect = bounds.rect()?;
    let policy = Policy {
        scope_id,
        allowed_hosts: allowed_hosts.map(|mut hosts| {
            for host in &mut hosts {
                host.make_ascii_lowercase();
            }
            hosts.sort_unstable();
            hosts.dedup();
            hosts
        }),
    };
    let url = policy.address(&url)?;
    let mut browser = BROWSER.lock().await;
    if let Some(view) = app.get_webview(CHILD) {
        if let Some(current) = browser.as_ref() {
            if current.policy == policy {
                view.set_bounds(rect).map_err(ui_error)?;
                let changed = view.url().map_err(ui_error)? != url;
                *current.navigation_id.lock().unwrap() = navigation_id;
                current.visible.store(true, Ordering::Relaxed);
                if changed {
                    view.navigate(url).map_err(ui_error)?;
                }
                view.show().map_err(ui_error)?;
                return Ok(());
            }
            current.visible.store(false, Ordering::Relaxed);
        }
        view.close().map_err(ui_error)?;
        *browser = None;
    }

    let window = app
        .get_window(WINDOW)
        .ok_or_else(|| failure("The Athena workspace is closed."))?;
    let child = Arc::new(Browser {
        policy,
        visible: AtomicBool::new(true),
        navigation_id: SyncMutex::new(navigation_id),
        sequence: AtomicU64::new(0),
        // WebView2 otherwise shares its default InPrivate profile with the workspace.
        #[cfg(windows)]
        data_directory: tempfile::tempdir()
            .map_err(|_| failure("Could not create a private embedded browser profile."))?,
    });
    let navigation = Arc::clone(&child);
    let location = Arc::clone(&child);
    let builder = WebviewBuilder::new(CHILD, WebviewUrl::External(url))
        .incognito(true)
        .focused(false)
        .devtools(false)
        .disable_drag_drop_handler()
        .on_navigation(move |url| navigation.policy.allows(url))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_permission_request(|_, _| PermissionResponse::Deny)
        .on_download(|_, _| false)
        .on_page_load(move |view, page| {
            // Wry reports Started when the desktop webview commits the document.
            if page.event() == PageLoadEvent::Started
                && location.visible.load(Ordering::Relaxed)
                && location.policy.allows(page.url())
            {
                let navigation_id = *location.navigation_id.lock().unwrap();
                let _ = view.emit_to(
                    EventTarget::webview(WINDOW),
                    LOCATION,
                    Location {
                        url: page.url().as_str(),
                        scope_id: location.policy.scope_id.as_deref(),
                        navigation_id,
                        sequence: location.sequence.fetch_add(1, Ordering::Relaxed) + 1,
                    },
                );
            }
        });
    #[cfg(target_os = "macos")]
    let builder = builder.allow_link_preview(false);
    #[cfg(windows)]
    let builder = builder.data_directory(child.data_directory.path().to_owned());
    window
        .add_child(builder, rect.position, rect.size)
        .map_err(ui_error)?;
    *browser = Some(child);
    Ok(())
}

#[tauri::command]
pub(crate) async fn embedded_browser_navigate(
    app: AppHandle,
    webview: Webview,
    url: String,
    navigation_id: Option<u64>,
) -> Result<()> {
    require_workspace(&webview)?;
    let browser = BROWSER.lock().await;
    let child = browser
        .as_ref()
        .ok_or_else(|| failure("Open the embedded browser first."))?;
    let url = child.policy.address(&url)?;
    *child.navigation_id.lock().unwrap() = navigation_id;
    app.get_webview(CHILD)
        .ok_or_else(|| failure("Open the embedded browser first."))?
        .navigate(url)
        .map_err(ui_error)
}

#[tauri::command]
pub(crate) async fn embedded_browser_resize(
    app: AppHandle,
    webview: Webview,
    bounds: Bounds,
) -> Result<()> {
    require_workspace(&webview)?;
    let rect = bounds.rect()?;
    let _browser = BROWSER.lock().await;
    if let Some(view) = app.get_webview(CHILD) {
        view.set_bounds(rect).map_err(ui_error)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn embedded_browser_hide(app: AppHandle, webview: Webview) -> Result<()> {
    require_workspace(&webview)?;
    let browser = BROWSER.lock().await;
    if let Some(browser) = browser.as_ref() {
        browser.visible.store(false, Ordering::Relaxed);
    }
    if let Some(view) = app.get_webview(CHILD) {
        view.hide().map_err(ui_error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(allowed_hosts: Option<Vec<String>>) -> Policy {
        Policy {
            scope_id: None,
            allowed_hosts,
        }
    }

    #[test]
    fn explicit_addresses_require_https_or_exact_http_loopback() {
        let browser = policy(None);
        for allowed in [
            "https://example.com/paper",
            "https://[::1]:8000/paper",
            "http://LOCALHOST:8000/paper",
            "http://127.0.0.1/paper",
        ] {
            assert!(browser.address(allowed).is_ok(), "{allowed}");
        }
        for blocked in [
            "example.com",
            "https:/example.com",
            "https:////example.com",
            "http://example.com/",
            "http://localhost.example.com/",
            "http://localhost./",
            "http://localhost:/",
            "http://127.1/",
            "http://2130706433/",
            "http://%6cocalhost/",
            "http://[::1]/",
            "https://tauri.localhost./native.html",
            "https://ipc.localhost/",
            "https://asset.localhost/",
            "https://user@example.com/",
            "https://@example.com/",
            "https://example.com/a b",
            "https://example.com/a\\b",
            "javascript:alert(1)",
            "file:///tmp/paper.html",
            "tauri://localhost/native.html",
        ] {
            assert!(browser.address(blocked).is_err(), "{blocked}");
        }
    }

    #[test]
    fn links_and_redirects_are_subject_to_the_same_host_policy() {
        let browser = policy(Some(vec!["example.com".into()]));
        assert!(browser.allows(&Url::parse("https://example.com/paper").unwrap()));
        for blocked in [
            "https://example.org/paper",
            "https://sub.example.com/paper",
            "http://example.com/paper",
            "http://localhost:8000",
            "about:blank",
        ] {
            assert!(!browser.allows(&Url::parse(blocked).unwrap()), "{blocked}");
        }
    }

    #[test]
    fn bounds_require_a_finite_nonnegative_origin_and_positive_size() {
        let rect = |x, y, width, height| {
            Bounds {
                x,
                y,
                width,
                height,
            }
            .rect()
        };
        assert!(rect(0.0, 200.5, 500.0, 320.0).is_ok());
        for (x, y, width, height) in [
            (-1.0, 0.0, 10.0, 10.0),
            (0.0, -1.0, 10.0, 10.0),
            (0.0, 0.0, 0.0, 10.0),
            (0.0, 0.0, 10.0, -1.0),
            (f64::NAN, 0.0, 10.0, 10.0),
            (0.0, f64::INFINITY, 10.0, 10.0),
            (0.0, 0.0, f64::INFINITY, 10.0),
            (0.0, 0.0, 10.0, f64::NAN),
            (0.0, 0.0, 10.0, f64::MAX),
        ] {
            assert!(rect(x, y, width, height).is_err());
        }
    }
}
