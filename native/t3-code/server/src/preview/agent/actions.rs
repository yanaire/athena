use super::*;
use std::path::{Path, PathBuf};

type Point = (f64, f64);
fn locator(input: &Value) -> Result<Option<&str>> {
    ensure!(
        input["locator"].is_null() || input["selector"].is_null(),
        "Choose a locator or selector"
    );
    Ok(input["locator"].as_str().or(input["selector"].as_str()))
}
async fn find(tab: &Tab, selector: &str) -> Result<Option<u64>> {
    if let Some(reference) = selector.strip_prefix("aria-ref=") {
        return Ok(Some(
            *lock(&tab.data)
                .references
                .get(reference)
                .context("Stale locator. Take a new snapshot.")?,
        ));
    }
    let page = tab.page()?;
    let selector = selector.strip_prefix("css=").unwrap_or(selector);
    ensure!(
        !selector.is_empty() && selector.len() <= 4096,
        "Invalid selector"
    );
    let doc = page.call("DOM.getDocument", json!({"depth":0})).await?;
    let found = page
        .call(
            "DOM.querySelector",
            json!({"nodeId":doc["root"]["nodeId"],"selector":selector}),
        )
        .await?;
    if found["nodeId"] == 0 {
        return Ok(None);
    }
    let node = page
        .call(
            "DOM.describeNode",
            json!({"nodeId":found["nodeId"],"depth":0}),
        )
        .await?;
    Ok(node["node"]["backendNodeId"].as_u64())
}
async fn resolve(tab: &Tab, selector: &str) -> Result<u64> {
    loop {
        if let Some(node) = find(tab, selector).await? {
            return Ok(node);
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
}
pub(in crate::preview) async fn element(
    page: &Page,
    node: u64,
    function: &str,
    argument: Value,
) -> Result<Value> {
    let group = id();
    let obj = page
        .call(
            "DOM.resolveNode",
            json!({"backendNodeId":node,"objectGroup":group}),
        )
        .await?;
    let result=page.call("Runtime.callFunctionOn",json!({"functionDeclaration":function,
        "objectId":obj["object"]["objectId"],"arguments":[{"value":argument}],"returnByValue":true,"userGesture":true})).await;
    let _ = page
        .call("Runtime.releaseObjectGroup", json!({"objectGroup":group}))
        .await;
    let mut result = result?;
    if let Some(err) = result.get("exceptionDetails") {
        bail!("{}", short(s(&err["exception"], "description"), 450));
    }
    Ok(result["result"]["value"].take())
}
async fn point(page: &Page, node: u64) -> Result<Point> {
    page.call("DOM.scrollIntoViewIfNeeded", json!({"backendNodeId":node}))
        .await?;
    let quad = page
        .call("DOM.getBoxModel", json!({"backendNodeId":node}))
        .await?;
    let positions = rows(&quad["model"], "border");
    ensure!(positions.len() == 8, "Element has no visible bounds");
    Ok((
        (positions[0].as_f64().unwrap_or_default() + positions[4].as_f64().unwrap_or_default())
            / 2.,
        (positions[1].as_f64().unwrap_or_default() + positions[5].as_f64().unwrap_or_default())
            / 2.,
    ))
}
async fn pointer(tab: &Tab, input: &Value) -> Result<Point> {
    let (x, y) = (input["x"].as_f64(), input["y"].as_f64());
    match (locator(input)?, x, y) {
        (None, Some(a), Some(b)) => Ok((a, b)),
        (Some(css), None, None) => point(tab.page()?, resolve(tab, css).await?).await,
        _ => bail!("Use one locator or a pair of coordinates"),
    }
}
async fn mouse(page: &Page, action: &str, at: Point, button: &str, count: u64) -> Result<()> {
    let buttons = if action == "up" {
        0
    } else {
        match button {
            "left" => 1,
            "right" => 2,
            "middle" => 4,
            _ => 0,
        }
    };
    input::dispatch(page,&json!({"type":"mouse","action":action,"x":at.0,"y":at.1,"button":button,"buttons":buttons,"clickCount":count})).await?;
    Ok(())
}
async fn press(page: &Page, key: &str, mods: u32) -> Result<()> {
    let text = if mods & 7 == 0 && key.chars().count() == 1 {
        key
    } else {
        ""
    };
    for action in ["down", "up"] {
        input::dispatch(
            page,
            &json!({"type":"key","key":key,"text":text,"action":action,"modifiers":mods}),
        )
        .await?;
    }
    Ok(())
}
pub(super) async fn act(turn: &Turn, tab: &Tab, input: &Value, full: bool) -> Result<Value> {
    let page = tab.page()?;
    let action = s(input, "action");
    ensure!(
        action == "press" || input["modifiers"].is_null(),
        "Only press takes modifiers"
    );
    match action {
        "click" | "hover" => {
            let at = pointer(tab, input).await?;
            mouse(page, "move", at, "none", 0).await?;
            if action == "click" {
                let button = input["button"].as_str().unwrap_or("left");
                let n = input["clickCount"].as_u64().unwrap_or(1);
                ensure!((1..=3).contains(&n), "Invalid click count");
                for count in 1..=n {
                    mouse(page, "down", at, button, count).await?;
                    mouse(page, "up", at, button, count).await?;
                }
            }
        }
        "type" => {
            if let Some(css) = locator(input)? {
                let node = resolve(tab, css).await?;
                page.call("DOM.focus", json!({"backendNodeId":node}))
                    .await?;
            }
            let text = input["text"].as_str().context("Missing input text")?;
            ensure!(text.len() <= 128 * 1024, "Input too large");
            if flag(input, "clear") {
                press(page, "a", 2).await?;
                press(page, "Backspace", 0).await?;
            }
            if !text.is_empty() {
                page.call("Input.insertText", json!({"text":text})).await?;
            }
        }
        "select" => {
            let node = resolve(tab, locator(input)?.context("Select needs a locator")?).await?;
            let values = input["values"]
                .as_array()
                .context("Missing option values")?;
            ensure!(
                values.len() <= 100 && values.iter().all(Value::is_string),
                "Invalid option choices"
            );
            let selected=element(page,node,r#"function(values) {
                if (this.tagName!=='SELECT' || this.disabled || (!this.multiple && values.length>1)) throw Error('Expected an enabled select element');
                const list=Array.from(this.options);
                const selected=values.map(t=>list.find(o=>o.value===t)||list.find(o=>o.label===t));
                if(selected.some(o=>!o||o.disabled)) throw Error('Option unavailable');
                this.selectedIndex=-1;
                for(const o of selected) o.selected=true;
                for(const type of ['input','change']) this.dispatchEvent(new Event(type,{bubbles:true}));
                return Array.from(this.selectedOptions,o=>o.value);
            }"#,input["values"].clone()).await?;
            return Ok(json!({"selected":selected}));
        }
        "drag" => {
            let a = resolve(tab, required(input, "source")?).await?;
            let b = resolve(tab, required(input, "target")?).await?;
            let from = point(page, a).await?;
            let to = point(page, b).await?;
            mouse(page, "move", from, "none", 0).await?;
            mouse(page, "down", from, "left", 1).await?;
            for i in 1..=12 {
                let p = f64::from(i) / 12.;
                mouse(
                    page,
                    "move",
                    (from.0 + (to.0 - from.0) * p, from.1 + (to.1 - from.1) * p),
                    "left",
                    0,
                )
                .await?;
            }
            mouse(page, "up", to, "left", 1).await?;
        }
        "press" => {
            let mut mods = 0;
            for key in rows(input, "modifiers") {
                mods |= match key.as_str() {
                    Some("Alt") => 1,
                    Some("Control") => 2,
                    Some("Meta") => 4,
                    Some("Shift") => 8,
                    _ => bail!("Unknown key modifier"),
                };
            }
            let key = input["key"]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() < 65)
                .context("Missing key")?;
            press(page, key, mods).await?;
        }
        "scroll" => {
            ensure!(
                input["deltaX"].is_number() || input["deltaY"].is_number(),
                "Provide a scroll distance"
            );
            let (x, y) = if let Some(css) = locator(input)? {
                point(page, resolve(tab, css).await?).await?
            } else {
                let row = lock(&tab.data);
                let (w, h) = navigation::size(&row.snapshot["viewport"], row.fill);
                let zoom = row.snapshot["zoomFactor"].as_f64().unwrap_or(1.);
                (w as f64 / 2. / zoom, h as f64 / 2. / zoom)
            };
            input::dispatch(page,&json!({"type":"wheel","x":x,"y":y,"deltaX":input["deltaX"],"deltaY":input["deltaY"]})).await?;
        }
        "upload" => return upload(turn, tab, input, full).await,
        _ => bail!("Unknown action"),
    }
    Ok(json!({"ok":true}))
}
pub(super) async fn wait(tab: &Tab, input: &Value) -> Result<Value> {
    let selector = locator(input)?;
    let text = input["text"].as_str();
    let url = input["urlIncludes"].as_str();
    ensure!(
        selector.is_some() || text.is_some() || url.is_some(),
        "Provide a condition"
    );
    let check = format!(
        "(document.body?.innerText||'').includes({})&&location.href.includes({})",
        json!(text.unwrap_or("")),
        json!(url.unwrap_or(""))
    );
    loop {
        if tab
            .page()?
            .evaluate(&check, false)
            .await
            .is_ok_and(|v| v == true)
            && (selector.is_none() || find(tab, selector.unwrap()).await?.is_some())
        {
            return Ok(json!({"ok":true}));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// Copy exactly the checked file. Chromium can read the file after the
// request returns, so passing a workspace symlink here would be unsafe.
fn stage(cwd: &Path, profile: &Path, paths: &[Value]) -> Result<(tempfile::TempDir, Vec<PathBuf>)> {
    let root = cwd.canonicalize()?;
    let dir = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
    let tmp = tempfile::tempdir()?;
    let mut selected = Vec::new();
    let mut remaining = 50 * 1024 * 1024u64;
    for value in paths {
        let path = Path::new(value.as_str().context("Invalid upload")?);
        ensure!(path.is_absolute(), "Use absolute upload paths");
        let path = path.canonicalize()?;
        ensure!(!path.starts_with(profile), "The profile is private");
        let source = dir.open(
            path.strip_prefix(&root)
                .context("Select files from the working directory")?,
        )?;
        let meta = source.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= remaining,
            "Choose regular files totalling at most 50 MiB"
        );
        let folder = tmp.path().join(id());
        std::fs::create_dir(&folder)?;
        let dest = folder.join(path.file_name().context("Missing file name")?);
        let mut file = std::fs::File::create_new(&dest)?;
        let len = std::io::copy(&mut std::io::Read::take(source, remaining + 1), &mut file)?;
        ensure!(len <= remaining, "Files too large");
        remaining -= len;
        selected.push(dest);
    }
    Ok((tmp, selected))
}
async fn upload(turn: &Turn, tab: &Tab, input: &Value, full: bool) -> Result<Value> {
    let paths = input["paths"].as_array().context("Provide paths")?;
    ensure!(paths.len() <= 20, "At most 20 files may be selected");
    ensure!(
        full || paths.is_empty(),
        "Supplying files requires full access"
    );
    let picker = lock(&tab.data).chooser.clone();
    let node = if let Some(css) = locator(input)? {
        resolve(tab, css).await?
    } else {
        ensure!(
            picker["multiple"] == true || paths.len() <= 1,
            "This input accepts one file"
        );
        picker["node"].as_u64().context("No file chooser is open")?
    };
    ensure!(
        lock(&tab.data).uploads.len() < 20,
        "Too many uploads on this page"
    );
    let cwd = turn.cwd.clone();
    let root = turn.host.state.clone();
    let paths = paths.clone();
    let (tmp, files) = tokio::task::spawn_blocking(move || stage(&cwd, &root, &paths)).await??;
    tab.page()?
        .call(
            "DOM.setFileInputFiles",
            json!({"backendNodeId":node,"files":files}),
        )
        .await?;
    let mut row = lock(&tab.data);
    row.uploads.push(tmp);
    if row.chooser["node"] == node {
        row.chooser = Value::Null;
        tab.signal(json!({"type":"fileChooserClosed","id":picker["id"]}));
    }
    Ok(json!({"ok":true,"count":files.len()}))
}
