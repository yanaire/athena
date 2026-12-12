//! Agent-authored HTML is an attachment on the originating turn. Render
//! in a disposable offline browser, separate from every preview profile.
use super::*;
use crate::worker::Turn;
mod embedded;
mod frame;
mod source;

fn theme(host: &Host, thread: &str, input: &Value) -> Value {
    let active = lock(&host.preview.themes)
        .get(thread)
        .map(|(_, theme)| theme.clone())
        .unwrap_or_default();
    let appearance = input["appearance"]
        .as_str()
        .or(active["appearance"].as_str())
        .unwrap_or("dark");
    if active["appearance"] == appearance {
        active
    } else {
        json!({"appearance":appearance})
    }
}

pub(crate) async fn invoke(turn: &Turn, name: &str, input: &Value, full: bool) -> Result<Value> {
    let (cwd, profile, args) = (turn.cwd.clone(), turn.host.state.clone(), input.clone());
    let doc =
        tokio::task::spawn_blocking(move || source::prepare(&cwd, &profile, &args, full)).await??;
    let theme = theme(&turn.host, &turn.thread, input);
    let _limit = turn.host.preview.renders.acquire().await?;
    if name == "html_preview" {
        let width = input["width"].as_u64().unwrap_or(728).clamp(240, 1600);
        let mut out = tokio::time::timeout(
            Duration::from_secs(22),
            frame::preview(&doc.html, &theme, width),
        )
        .await
        .context("The page did not finish rendering")??;
        if !doc.missing.is_empty() {
            out["missingImages"] = json!(doc.missing);
        }
        return Ok(out);
    }
    let key = id();
    let height = input["height"]
        .as_u64()
        .context("A page height is required")?
        .clamp(80, 2000);
    let title = short(required(input, "title")?.trim(), 200);
    let mut reference = json!({"attachmentId":key,"height":height,"title":title});
    if executable().is_some()
        && let Ok(Ok(heights)) =
            tokio::time::timeout(Duration::from_secs(6), frame::heights(&doc.html, &theme)).await
    {
        reference["heights"] = heights;
    }
    let mut result = json!({"htmlRender":reference,"message":"Shown in this thread."});
    if !doc.missing.is_empty() {
        result["missingImages"] = json!(doc.missing);
    }
    let content = frame::document(&doc.html, &theme);
    let record = json!({"type":"file","name":"render.html","mimeType":"text/html","id":key,"sizeBytes":content.len(),"rendered":true});
    let host = turn.host.clone();
    tokio::task::spawn_blocking(move || host.save_attachment(&record, content.as_bytes()))
        .await??;
    let fields = json!({"type":"dynamic_tool","toolName":"mcp__t3-code__html_render","input":{"title":title,"height":height},
        "output":{"structuredContent":result,"content":[]},"title":title});
    if let Err(err) = turn.item(&format!("html-{key}"), "completed", fields).await {
        let _ = turn
            .host
            .assets("attachments.delete", &json!({"attachmentId":key}));
        return Err(err);
    }
    Ok(result)
}
