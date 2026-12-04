//! Trusted browser controls and isolated HTTP(S) documents live in separate webviews.
use super::{selected_project, EngineError, Result};
use crate::native::{host, research_api::workflow, unavailable};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent, PermissionResponse, WebviewBuilder},
    window::WindowBuilder,
    AppHandle, Emitter, EventTarget, LogicalPosition, LogicalSize, Manager, Url, WebviewUrl,
    Window, WindowEvent,
};

pub(crate) const CHROME: &str = "athena-browser-controls";
const WINDOW: &str = "athena-browser";
const HEIGHT: f64 = 84.0;

#[derive(Clone, Serialize)]
struct Tab {
    id: String,
    address: String,
    title: String,
}
#[derive(Clone, Default, Serialize)]
pub(crate) struct Tabs {
    #[serde(skip)]
    project: String,
    active: Option<String>,
    tabs: Vec<Tab>,
}

#[derive(Default)]
pub(crate) struct Browser {
    tabs: Mutex<Tabs>,
    commands: tokio::sync::Mutex<()>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Action {
    List,
    New,
    Navigate { address: String },
    Back,
    Reload,
    Select { id: String },
    Close { id: String },
    Conversation,
}

fn failure(msg: &str) -> EngineError {
    EngineError::new("browser_navigation", msg)
}

fn ui_error(error: tauri::Error) -> EngineError {
    failure(&format!(
        "Athena Browser could not update the window: {error}"
    ))
}

fn web_url(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    matches!(url.scheme(), "http" | "https")
        && !host.is_empty()
        && !matches!(
            host,
            "tauri.localhost" | "ipc.localhost" | "asset.localhost"
        )
        && url.username().is_empty()
        && url.password().is_none()
        && url.as_str().len() <= 8192
}

pub(crate) fn address(raw: &str) -> Result<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(char::is_control) || raw.contains('\\') {
        return Err(failure("Enter an HTTP or HTTPS web address."));
    }
    let parsed = if raw.contains("://") {
        Url::parse(raw)
    } else {
        let authority = raw.split(['/', '?', '#']).next().unwrap_or_default();
        if !authority.starts_with('[')
            && authority.split_once(':').is_some_and(|(_, port)| {
                port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return Err(failure("Use an HTTP or HTTPS address."));
        }
        Url::parse(&format!("https://{raw}"))
    };
    parsed
        .ok()
        .filter(web_url)
        .ok_or_else(|| failure("Enter an HTTP or HTTPS web address without embedded credentials."))
}

fn notify(app: &AppHandle) {
    let _ = app.emit_to(EventTarget::webview(CHROME), "athena-browser-changed", ());
}

fn update_page(view: &tauri::Webview, update: impl FnOnce(&mut Tab)) {
    let app = view.app_handle();
    if let Some(tab) = app
        .state::<Browser>()
        .tabs
        .lock()
        .unwrap()
        .tabs
        .iter_mut()
        .find(|t| t.id == view.label())
    {
        update(tab);
    }
    notify(app);
}

fn dimensions(window: &Window) -> Result<(f64, f64)> {
    let size: LogicalSize<f64> = window
        .inner_size()
        .map_err(ui_error)?
        .to_logical(window.scale_factor().map_err(ui_error)?);
    Ok((size.width.max(1.0), (size.height - HEIGHT).max(1.0)))
}

fn resize(window: &Window) {
    let Ok((width, height)) = dimensions(window) else {
        return;
    };
    for view in window.webviews() {
        let _ = view.set_size(LogicalSize::new(
            width,
            if view.label() == CHROME {
                HEIGHT
            } else {
                height
            },
        ));
    }
}

fn ensure_window(app: &AppHandle) -> Result<Window> {
    if let Some(window) = app.get_window(WINDOW) {
        return Ok(window);
    }
    let builder = WindowBuilder::new(app, WINDOW);
    // Wry's Visible style extends child webviews behind the macOS title bar.
    #[cfg(target_os = "macos")]
    let builder = builder.title_bar_style(tauri::TitleBarStyle::Transparent);
    let window = builder
        .title("Athena Browser")
        .inner_size(960., 700.)
        .min_inner_size(440., 300.)
        .build()
        .map_err(ui_error)?;
    let control = WebviewBuilder::new(CHROME, WebviewUrl::App("browser.html".into()))
        .on_navigation(|url| crate::is_local_app_asset(url) && url.path() == "/browser.html")
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .disable_drag_drop_handler()
        .devtools(false);
    if let Err(error) = window.add_child(
        control,
        LogicalPosition::new(0., 0.),
        LogicalSize::new(dimensions(&window)?.0, HEIGHT),
    ) {
        let _ = window.destroy();
        return Err(ui_error(error));
    }
    let destination = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => resize(&destination),
        WindowEvent::Destroyed => {
            *destination.state::<Browser>().tabs.lock().unwrap() = Tabs::default();
        }
        _ => (),
    });
    Ok(window)
}

fn select(app: &AppHandle, id: &str) -> Result<()> {
    let browser = app.state::<Browser>();
    let previous = {
        let tabs = browser.tabs.lock().unwrap();
        if !tabs.tabs.iter().any(|t| t.id == id) {
            return Err(failure("This tab has closed."));
        }
        tabs.active.clone()
    };
    let next = app.get_webview(id).ok_or_else(unavailable)?;
    next.show().map_err(ui_error)?;
    if let Some(previous) = previous
        .filter(|p| p != id)
        .and_then(|p| app.get_webview(&p))
    {
        previous.hide().map_err(ui_error)?;
    }
    browser.tabs.lock().unwrap().active = Some(id.into());
    Ok(())
}

fn new_tab(app: &AppHandle, window: &Window, url: Option<Url>) -> Result<()> {
    let browser = app.state::<Browser>();
    let id = format!("athena-page-{}", uuid::Uuid::new_v4());
    {
        let mut tabs = browser.tabs.lock().unwrap();
        if tabs.tabs.len() >= 24 {
            return Err(failure("Close a tab before opening another."));
        }
        tabs.tabs.push(Tab {
            id: id.clone(),
            address: url.as_ref().map(ToString::to_string).unwrap_or_default(),
            title: String::new(),
        });
    }
    let url = url.unwrap_or_else(|| Url::parse("about:blank").unwrap());
    let builder = WebviewBuilder::new(&id, WebviewUrl::External(url))
        .incognito(true)
        .devtools(false)
        .disable_drag_drop_handler()
        .on_navigation(|url| web_url(url) || url.as_str() == "about:blank")
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_permission_request(|_, _| PermissionResponse::Deny)
        .on_download(|_, _| false)
        .on_page_load(|view, page| {
            if web_url(page.url()) {
                update_page(&view, |tab| {
                    if page.event() == PageLoadEvent::Started {
                        tab.title.clear();
                    }
                    tab.address = page.url().to_string();
                });
            }
        })
        .on_document_title_changed(|view, title| {
            update_page(&view, |tab| {
                tab.title = title
                    .chars()
                    .filter(|c| {
                        !c.is_control()
                            && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    })
                    .take(256)
                    .collect::<String>()
                    .trim()
                    .into();
            })
        });
    let (width, height) = dimensions(window)?;
    if let Err(err) = window.add_child(
        builder,
        LogicalPosition::new(0., HEIGHT),
        LogicalSize::new(width, height),
    ) {
        browser.tabs.lock().unwrap().tabs.retain(|t| t.id != id);
        return Err(ui_error(err));
    }
    select(app, &id)
}

pub(crate) struct Selection<'a> {
    pub project: &'a str,
    pub session: &'a str,
    pub active: Option<&'a str>,
}

impl Selection<'_> {
    fn matches(&self, tabs: &Tabs) -> bool {
        let active = (self.project == tabs.project)
            .then_some(tabs.active.as_deref())
            .flatten();
        self.active == active
    }

    fn check(&self, app: &AppHandle, tabs: &Tabs) -> Result<()> {
        workflow::require_selection(&host(app)?.store, self.project, self.session)?;
        if !self.matches(tabs) {
            return Err(failure("The browser selection changed before dispatch."));
        }
        Ok(())
    }
}

pub(crate) async fn open(
    app: &AppHandle,
    project: &str,
    url: Url,
    expected: Option<Selection<'_>>,
) -> Result<()> {
    let browser = app.state::<Browser>();
    let _command = browser.commands.lock().await;
    selected_project(&host(app)?.store, project)?;
    if let Some(expected) = expected {
        expected.check(app, &browser.tabs.lock().unwrap())?;
    }
    let window = ensure_window(app)?;
    let previous = {
        let mut state = browser.tabs.lock().unwrap();
        if state.project != project {
            let old = std::mem::take(&mut *state);
            state.project = project.to_string();
            old.tabs
        } else {
            Vec::new()
        }
    };
    for tab in previous {
        if let Some(view) = app.get_webview(&tab.id) {
            view.close().map_err(ui_error)?;
        }
    }
    new_tab(app, &window, Some(url))?;
    window
        .show()
        .and_then(|()| window.set_focus())
        .map_err(ui_error)?;
    notify(app);
    Ok(())
}

pub(crate) fn summary(
    app: &AppHandle,
    project: &str,
) -> athena_runtime::chat_tools::browser::BrowserTabs {
    use athena_runtime::chat_tools::browser::{BrowserTab, BrowserTabs};
    let state = app.state::<Browser>();
    let tabs = state.tabs.lock().unwrap();
    if tabs.project != project {
        return BrowserTabs::default();
    }
    BrowserTabs {
        active: tabs.active.clone(),
        tabs: tabs
            .tabs
            .iter()
            .map(|tab| BrowserTab {
                id: tab.id.clone(),
                title: if tab.address.is_empty() {
                    String::new()
                } else {
                    tab.title.clone()
                },
            })
            .collect(),
    }
}

#[tauri::command]
pub(crate) async fn native_browser_control(
    app: AppHandle,
    webview: tauri::Webview,
    action: Action,
) -> Result<Tabs> {
    if webview.label() != CHROME || !crate::is_local_app_asset(&webview.url().map_err(ui_error)?) {
        return Err(failure(
            "Browser controls require the local Athena toolbar.",
        ));
    }
    control(&app, None, action).await
}

pub(crate) async fn control(
    app: &AppHandle,
    expected: Option<Selection<'_>>,
    action: Action,
) -> Result<Tabs> {
    let browser = app.state::<Browser>();
    let _command = browser.commands.lock().await;
    let before = browser.tabs.lock().unwrap().clone();
    if let Some(expected) = expected {
        expected.check(app, &before)?;
    }
    let window = app.get_window(WINDOW).ok_or_else(unavailable)?;
    if !matches!(action, Action::Conversation | Action::Close { .. }) && !before.project.is_empty()
    {
        selected_project(&host(app)?.store, &before.project)?;
    }
    let active = || {
        before
            .active
            .as_ref()
            .and_then(|id| app.get_webview(id))
            .ok_or_else(|| failure("Select a browser tab first."))
    };
    match action {
        Action::List => (),
        Action::Conversation => {
            crate::focus(app);
        }
        Action::New => {
            new_tab(app, &window, None)?;
        }
        Action::Select { id } => select(app, &id)?,
        Action::Navigate { address: raw } => {
            active()?.navigate(address(&raw)?).map_err(ui_error)?;
        }
        Action::Back => {
            active()?.eval("history.back()").map_err(ui_error)?;
        }
        Action::Reload => {
            active()?.reload().map_err(ui_error)?;
        }
        Action::Close { id } => {
            if !before.tabs.iter().any(|t| t.id == id) {
                return Err(failure("This tab has closed."));
            }
            if let Some(view) = app.get_webview(&id) {
                view.close().map_err(ui_error)?;
            }
            let next = {
                let mut tabs = browser.tabs.lock().unwrap();
                tabs.tabs.retain(|t| t.id != id);
                if tabs.active.as_ref() == Some(&id) {
                    tabs.active = None;
                    tabs.tabs.last().map(|t| t.id.clone())
                } else {
                    None
                }
            };
            if let Some(next) = next {
                select(app, &next)?;
            }
        }
    }
    let result = browser.tabs.lock().unwrap().clone();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_open_approval_expires_when_the_active_tab_changes() {
        let expected = Selection {
            project: "study",
            session: "work",
            active: None,
        };
        let mut tabs = Tabs {
            project: "older".into(),
            active: Some("other-tab".into()),
            ..Default::default()
        };
        assert!(expected.matches(&tabs));
        tabs.project = "study".into();
        assert!(!expected.matches(&tabs));
        let pinned = Selection {
            active: Some("other-tab"),
            ..expected
        };
        assert!(pinned.matches(&tabs));
        tabs.active = Some("new-tab".into());
        assert!(!pinned.matches(&tabs));
    }

    #[test]
    fn addresses_accept_normal_pages_and_exclude_native_origins() {
        assert_eq!(
            address("example.org/a?q=b#here").unwrap().host_str(),
            Some("example.org")
        );
        for url in [
            "file:///tmp/example",
            "file:/tmp/example",
            "data:text/plain,example",
            "javascript:alert(1)",
            "tauri://localhost/native.html",
            "https://ipc.localhost./",
            "http://tauri.localhost/native.html",
            "https://user:password@example.org",
        ] {
            assert!(address(url).is_err(), "{url}");
        }
        assert!(address("http://127.0.0.1:37621/title").is_ok());
    }
}
