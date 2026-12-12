use super::*;
fn number(v: &Value, key: &str) -> f64 {
    v[key].as_f64().unwrap_or_default().clamp(-100000., 100000.)
}

pub(super) fn keycode(key: &str) -> u64 {
    match key {
        "Enter" => 13,
        "Tab" => 9,
        " " => 32,
        "Escape" => 27,
        "Backspace" => 8,
        "Delete" => 46,
        "ArrowLeft" => 37,
        "ArrowRight" => 39,
        "ArrowUp" => 38,
        "ArrowDown" => 40,
        "End" => 35,
        "Home" => 36,
        "PageUp" => 33,
        "PageDown" => 34,
        "Shift" => 16,
        "Control" => 17,
        "Alt" => 18,
        "Meta" => 91,
        _ if key.len() == 1 => key.as_bytes()[0].to_ascii_uppercase() as u64,
        _ => 0,
    }
}
pub(super) async fn dispatch(page: &Page, msg: &Value) -> Result<Option<Value>> {
    let modifiers = msg["modifiers"]
        .as_u64()
        .filter(|v| *v < 16)
        .unwrap_or_default();
    match s(msg, "type") {
        "mouse" | "wheel" => {
            let wheel = msg["type"] == "wheel";
            let kind = if wheel {
                "mouseWheel"
            } else {
                match s(msg, "action") {
                    "up" => "mouseReleased",
                    "down" => "mousePressed",
                    _ => "mouseMoved",
                }
            };
            let btn = match s(msg, "button") {
                "left" => "left",
                "middle" => "middle",
                "right" => "right",
                _ => "none",
            };
            let mut params = json!({"type":kind,"x":number(msg,"x"),"y":number(msg,"y"),"modifiers":modifiers,
                "button":btn,"buttons":msg["buttons"].as_u64().unwrap_or_default().min(31),"clickCount":msg["clickCount"].as_u64().unwrap_or(
                    if kind=="mouseMoved"||wheel{0}else{1}).min(3)});
            if wheel {
                params["deltaX"] = json!(number(msg, "deltaX"));
                params["deltaY"] = json!(number(msg, "deltaY"));
            }
            page.call("Input.dispatchMouseEvent", params).await?;
        }
        "key" => {
            let key = short(s(msg, "key"), 64);
            let code = short(s(msg, "code"), 64);
            let up = msg["action"] == "up";
            let command = if !up && matches!(modifiers & 7, 2 | 4) {
                match key.to_ascii_lowercase().as_str() {
                    "a" => "selectAll",
                    "c" => "copy",
                    "x" => "cut",
                    "z" if modifiers & 8 != 0 => "redo",
                    "z" => "undo",
                    "y" => "redo",
                    _ => "",
                }
            } else {
                ""
            };
            let text = if up || !command.is_empty() {
                String::new()
            } else if key == "Enter" {
                "\r".into()
            } else {
                short(s(msg, "text"), 256)
            };
            let mut body = json!({"type":if up{"keyUp"}else if text.is_empty(){"rawKeyDown"}else{"keyDown"},
                "key":key,"code":code,"modifiers":modifiers,
                "windowsVirtualKeyCode":msg["keyCode"].as_u64().filter(|v|*v<256).unwrap_or_else(||keycode(&key))});
            if !text.is_empty() {
                body["text"] = json!(text);
            }
            let mut clipboard = None;
            if !command.is_empty() {
                if matches!(command, "copy" | "cut") {
                    let selection=page.evaluate("(()=>{const e=document.activeElement;return e?.type==='password'?'':typeof e?.selectionStart==='number'?e.value.slice(e.selectionStart,e.selectionEnd):String(window.getSelection())})()",false).await?;
                    if let Some(clip) = selection.as_str() {
                        clipboard = Some(json!({"type":"clipboard","text":short(clip,100_000)}));
                    }
                }
                body["commands"] = json!([command]);
            }
            page.call("Input.dispatchKeyEvent", body).await?;
            return Ok(clipboard);
        }
        "text" => {
            page.call(
                "Input.insertText",
                json!({"text":short(s(msg,"text"),10000)}),
            )
            .await?;
        }
        "probe" => {
            let x = number(msg, "x");
            let y = number(msg, "y");
            let value=page.evaluate(&format!("(()=>{{const e=document.elementFromPoint({x},{y});return !!e&&(e.isContentEditable||e.matches('input:not([disabled]):not([readonly]),textarea:not([disabled]):not([readonly])'));}})()"),false).await?;
            return Ok(Some(
                json!({"type":"probe","x":x,"y":y,"editable":value==true}),
            ));
        }
        _ => bail!("Unknown input event"),
    }
    Ok(None)
}

pub(super) async fn viewer(host: &Host, tab: &Tab, id: &str, msg: &Value) -> Result<Option<Value>> {
    let page = tab.page()?;
    let kind = s(msg, "type");
    if kind == "appDecision" && tab.owns(id) {
        let mut row = lock(&tab.data);
        if row.inline
            && row
                .consent
                .as_ref()
                .is_some_and(|(key, _)| key == s(msg, "key"))
            && let Some((_, reply)) = row.consent.take()
        {
            let _ = reply.send(flag(msg, "accept"));
        }
        return Ok(None);
    }
    if kind == "takeControl" {
        tab.claim(id, true)?;
        popup::close(tab);
        if lock(&tab.data).dialog.is_null() {
            page.call("Page.bringToFront", json!({})).await?;
        }
        if lock(&tab.data).chooser.is_object() {
            return Ok(Some(lock(&tab.data).chooser.clone()));
        }
        return Ok(None);
    }
    if kind == "releaseControl" {
        tab.release(id);
        return Ok(None);
    }
    if kind == "dialog" {
        let allowed = {
            let row = lock(&tab.data);
            row.owner.as_deref() == Some(id)
                && (msg["dialogId"].is_null() || row.dialog["dialogId"] == msg["dialogId"])
                && row.dialog.is_object()
        };
        ensure!(allowed, "The dialog has changed");
        page.call(
            "Page.handleJavaScriptDialog",
            json!({"accept":flag(msg,"accept"),"promptText":short(s(msg,"promptText"),10000)}),
        )
        .await?;
        return Ok(None);
    }
    if matches!(kind, "nativeFiles" | "saveDownload") {
        return files::native(tab, id, msg).await.map(Some);
    }
    let _guard = tab.mutate.lock().await;
    {
        let state = lock(&tab.data);
        ensure!(
            state.owner.as_deref() == Some(id)
                && msg["generation"]
                    .as_u64()
                    .is_none_or(|g| g == state.generation),
            "Take control first"
        );
    }
    match kind {
        "selectMenu" => popup::choose(tab, msg).await?,
        "mouse" if msg["action"] == "down" && msg["button"] == "left" => {
            popup::close(tab);
            if let Some(menu) = popup::menu(tab, msg).await? {
                return Ok(Some(menu));
            }
            return dispatch(page, msg).await;
        }
        "mouse" if msg["action"] == "up" && !lock(&tab.data).menu.is_null() => {}
        "find" => {
            let query = json!(short(s(msg, "text"), 1200));
            page.evaluate(
                &format!(
                    "window.find({query},false,{},true,false,true,false)",
                    flag(msg, "backwards")
                ),
                false,
            )
            .await?;
        }
        "navigate" => navigation::navigate(host, tab, required(msg, "url")?).await?,
        "history" => navigation::history(tab, number(msg, "delta") > 0.).await?,
        "stopLoading" => {
            page.call("Page.stopLoading", json!({})).await?;
            navigation::refresh(host, tab).await?;
        }
        "reload" => {
            page.call(
                "Page.reload",
                json!({"ignoreCache":flag(msg,"ignoreCache")}),
            )
            .await?;
        }
        "resize" => {
            let fill = (
                number(msg, "width").round().clamp(1., 3840.) as u64,
                number(msg, "height").round().clamp(1., 2160.) as u64,
            );
            let row = tab.snapshot();
            if row["viewport"]["_tag"] == "fill" && lock(&tab.data).fill != fill {
                navigation::apply(page, &row, fill).await?;
                lock(&tab.data).fill = fill;
                tab.signal(json!({"type":"viewport","width":fill.0,"height":fill.1}));
                let _ = viewer::refresh(tab).await;
            }
        }
        "viewport" => {
            navigation::adjust(host, tab, &json!({"viewport":msg["setting"]})).await?;
        }
        "adjust" => {
            navigation::adjust(host, tab, msg).await?;
        }
        _ => return dispatch(page, msg).await,
    }
    Ok(None)
}
