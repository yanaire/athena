use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{Cursor, Write};

fn tree(tab: &Tab, values: &[Value]) -> Value {
    let mut state = lock(&tab.data);
    state.references.clear();
    let mut nodes = Vec::new();
    let mut bytes = 0;
    for raw in values {
        let role = s(&raw["role"], "value");
        let name = s(&raw["name"], "value");
        if raw["ignored"] == true
            || matches!(role, "InlineTextBox" | "none")
            || name.is_empty() && matches!(role, "generic" | "StaticText")
        {
            continue;
        }
        let mut node = json!({"role":short(role,80),"name":short(name,320)});
        if let Some(id) = raw["backendDOMNodeId"].as_u64() {
            state.reference_counter += 1;
            let reference = format!("e{}", state.reference_counter);
            state.references.insert(reference.clone(), id);
            node["ref"] = json!(reference);
        }
        for p in rows(raw, "properties") {
            let key = s(p, "name");
            if matches!(
                key,
                "checked"
                    | "selected"
                    | "level"
                    | "disabled"
                    | "expanded"
                    | "pressed"
                    | "required"
                    | "focused"
                    | "readonly"
            ) {
                node[key] = p["value"]["value"].clone();
            }
        }
        bytes += node.to_string().len();
        nodes.push(node);
        if nodes.len() >= 360 || bytes > 20000 {
            break;
        }
    }
    Value::Array(nodes)
}
fn encoded(bytes: &[u8], limit: u32) -> Result<Value> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)?;
    let (mut width, mut height) = (img.width(), img.height());
    let data = if width.max(height) > limit || bytes.len() > 3 * 1024 * 1024 {
        let thumb = img.thumbnail(limit, limit);
        width = thumb.width();
        height = thumb.height();
        let mut out = Cursor::new(Vec::new());
        thumb.write_to(&mut out, image::ImageFormat::Png)?;
        STANDARD.encode(out.into_inner())
    } else {
        STANDARD.encode(bytes)
    };
    Ok(json!({"mimeType":"image/png","data":data,"width":width,"height":height}))
}
fn png(data: &str, save: Option<PathBuf>, include: bool) -> Result<Value> {
    let bytes = STANDARD.decode(data)?;
    ensure!(bytes.len() <= 32 * 1024 * 1024, "Screenshot too large");
    let mut record = if include {
        encoded(&bytes, 1600)?
    } else {
        let (w, h) = image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Png)
            .into_dimensions()?;
        json!({"width":w,"height":h})
    };
    if let Some(path) = save {
        let mut file = std::fs::File::create_new(&path)?;
        file.write_all(&bytes)?;
        record["path"] = json!(path);
    }
    Ok(record)
}
pub(super) async fn capture(turn: &Turn, tab: &Tab, input: &Value) -> Result<Value> {
    let page = tab.page()?;
    let (text, ax) = tokio::try_join!(
        page.evaluate("(document.body?.innerText||'').slice(0,20000)", false),
        page.call("Accessibility.getFullAXTree", json!({}))
    )?;
    let nodes = tree(tab, rows(&ax, "nodes"));
    let mut out = {
        let row = lock(&tab.data);
        let nav = &row.snapshot["navStatus"];
        let (w, h) = navigation::size(&row.snapshot["viewport"], row.fill);
        let mut v = json!({"url":nav["url"].as_str().unwrap_or("about:blank"),"title":s(nav,"title"),"loading":nav["_tag"]=="Loading",
            "visibleText":text,"accessibilityTree":nodes,"consoleEntries":row.console,"networkEntries":row.network,
            "actionTimeline":row.actions,"screenshot":{"width":w,"height":h}});
        if nav["_tag"] == "LoadFailed" {
            v["loadError"] = nav.clone();
        }
        v
    };
    let include = flag(input, "includeImage");
    let save = flag(input, "save");
    if include || save {
        let encoded = page.capture("png", json!({})).await?;
        let path = if save {
            Some(artifacts(&turn.host)?.join(format!("preview-{}.png", id())))
        } else {
            None
        };
        let mut img = tokio::task::spawn_blocking(move || png(&encoded, path, include)).await??;
        if let Some(path) = img.as_object_mut().and_then(|v| v.remove("path")) {
            out["screenshotPath"] = path;
        }
        out["screenshot"] = img;
    }
    Ok(out)
}
