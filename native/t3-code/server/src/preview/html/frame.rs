use super::*;

const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; form-action 'none'; base-uri 'none'; object-src 'none'";
const COLORS: &[(&str, &str, &str)] = &[
    ("background", "#fcfcfd", "#18191d"),
    ("foreground", "#242934", "#e7e7e9"),
    ("muted", "#f2f3f6", "#282a2e"),
    ("muted-foreground", "#6c7587", "#a2a7b3"),
    ("card", "#ffffff", "#222428"),
    ("popover", "#ffffff", "#292b30"),
    ("secondary", "#eef0f4", "#30333a"),
    ("border", "#dcdee6", "#393e46"),
    ("ring", "#526fe6", "#8ca6ff"),
    ("primary", "#405dcc", "#90a9ff"),
    ("primary-foreground", "#ffffff", "#141829"),
    ("accent", "#e9edfb", "#283657"),
    ("accent-foreground", "#3850b5", "#ccdaff"),
    ("destructive", "#c73146", "#fc8891"),
    ("warning", "#a25b07", "#fac25a"),
    ("success", "#168263", "#65d9b5"),
    ("info", "#285de0", "#82afff"),
    ("code-background", "#f2f3f6", "#202226"),
    ("destructive-foreground", "#fff", "#210609"),
    ("warning-foreground", "#261900", "#1b1301"),
    ("success-foreground", "#fff", "#0c1d17"),
    ("info-foreground", "#fff", "#151b22"),
];
pub(super) fn variables(theme: &Value) -> String {
    let light = theme["appearance"] == "light";
    let mut css = String::from(
        "--radius:10px;--font-sans:system-ui,sans-serif;--font-mono:ui-monospace,monospace;",
    );
    for &(field, day, night) in COLORS {
        let key = format!("--{field}");
        let color = theme["colors"][&key]
            .as_str()
            .filter(|v| {
                v.len() <= 120
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || " -+.,()%#/".contains(c))
            })
            .unwrap_or(if light { day } else { night });
        css.push_str(&format!("{key}:{color};"));
    }
    css
}
// Height comes from content inside the sandbox, not from an outer 100%
// element. The parent accepts only finite sizes and targeted app messages.
const HEIGHT_SCRIPT: &str = r#"<script>(() => {
  for (const method of ['debug','log','info','warn','error']) {
    const log=console[method].bind(console);
    console[method]=(...args)=>{
      log(...args);
      try{
        const text=args.slice(0,8).map(v=>typeof v==='string'?v:JSON.stringify(v)).join(' ').slice(0,500);
        parent.postMessage({t3Log:{level:method,text}},'*');
      }catch{}
    };
  }
  addEventListener('error',e=>parent.postMessage({t3Log:{level:'error',text:String(e.message).slice(0,500)}},'*'));
  addEventListener('unhandledrejection',e=>parent.postMessage({t3Log:{level:'error',text:String(e.reason).slice(0,500)}},'*'));
  const measure = ({t3MeasureId,t3Width}) => {
    const body=document.body;
    // Ignore the frame before layout, and wait for resize to reach the
    // child renderer rather than measuring the previous viewport.
    if (!body || document.readyState==='loading' || innerWidth!==t3Width ||
        document.documentElement.getBoundingClientRect().width<=0) return;
    const r=body.getBoundingClientRect();
    const height=Math.ceil(Math.max(r.bottom,r.top+body.scrollHeight)+8);
    parent.postMessage({t3Height:height,t3MeasureId},"*");
  };
  addEventListener('message',e=>{
    if(e.source===parent && Number.isSafeInteger(e.data?.t3MeasureId)) {
      // A backgrounded child can stop receiving animation frames while
      // its parent still receives timer events. Only a retry may ask for
      // synchronous layout, with the same readiness and width checks.
      if(e.data.t3FlushLayout===true) measure(e.data);
      else requestAnimationFrame(()=>measure(e.data));
    }
  });
})();</script>"#;
pub(super) fn document(source: &str, theme: &Value) -> String {
    let css = variables(theme);
    let scheme = if theme["appearance"] == "light" {
        "light"
    } else {
        "dark"
    };
    let head = format!(
        r#"<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="{POLICY}"><meta name="referrer" content="no-referrer"><style>:root{{{css}color-scheme:{scheme};color:var(--foreground);font:14px/1.5 var(--font-sans)}}html{{padding:8px}}html,body{{margin:0;background:transparent!important}}body{{display:flow-root}}*,*::before,*::after{{box-sizing:border-box}}img,svg{{max-width:100%}}code,pre{{font-family:var(--font-mono)}}button,input,select,textarea{{font:inherit}}</style>{HEIGHT_SCRIPT}"#
    );
    // The first bytes always establish the document policy. Any author
    // markup, including a second doctype, follows it.
    format!("<!doctype html>{head}{source}")
}
pub(super) async fn page(width: u64, height: u64, theme: &Value) -> Result<Page> {
    let browser = Browser::launch(None, true).await?;
    browser
        .call(
            "Browser.setDownloadBehavior",
            json!({"behavior":"deny"}),
            None,
        )
        .await?;
    let page = browser.page().await?;
    page.call(
        "Network.setBlockedURLs",
        json!({"urls":["http://*","https://*","file://*","ftp://*","ws://*","wss://*"]}),
    )
    .await?;
    // Commit an opaque host document first. In Chromium the initial
    // about:blank target has no assigned SiteInstance for a sandbox frame.
    let mut events = browser.events.subscribe();
    page.call(
        "Page.navigate",
        json!({"url":"data:text/html,%3C!doctype%20html%3E%3Cbody%3E"}),
    )
    .await?;
    tokio::time::timeout(Duration::from_secs(4), async {
        while let Ok(event) = events.recv().await {
            if event["sessionId"] == page.session && event["method"] == "Page.loadEventFired" {
                return;
            }
        }
    })
    .await
    .context("Cannot initialize the HTML container")?;
    page.size(width, height, 1.).await?;
    page.appearance(if theme["appearance"] == "light" {
        "light"
    } else {
        "dark"
    })
    .await?;
    Ok(page)
}
pub(super) async fn load(page: &Page, markup: &str, world: Option<u64>) -> Result<()> {
    let bridge = world.is_some();
    let html = json!(markup);
    let setup = format!(
        r#"(() => {{
        const frame=document.createElement('iframe');
        frame.sandbox='allow-scripts';
        frame.style='display:block;width:100%;height:100vh;border:0';
        document.body.style='margin:0;overflow:hidden';
        window.t3Measurement=null;
        window.t3Console=[];
        window.t3Post=data=>frame.contentWindow.postMessage(data,'*');
        addEventListener('message',event=>{{
            if(event.source!==frame.contentWindow||!event.data)return;
            const log=event.data.t3Log;
            if (window.t3Console.length<20&&log&&typeof log.text==='string'&&typeof log.level==='string') {{
                window.t3Console.push({{level:log.level.slice(0,10),text:log.text.slice(0,500)}});
            }}
            const h=event.data.t3Height;
            const sample=window.t3Measurement;
            if(sample&&sample.id===event.data.t3MeasureId&&Number.isFinite(h)&&h>0){{
                sample.height=Math.min(20000,Math.ceil(h));
            }}
            if({bridge}&&event.data.jsonrpc==='2.0'&&typeof event.data.method==='string'){{
                const msg=JSON.stringify(event.data);
                if(msg.length<=131072)window.t3Bridge(msg);
            }}
        }});
        frame.srcdoc={html};
        return new Promise(resolve=>{{frame.onload=()=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve(true)));document.body.append(frame)}});
    }})()"#
    );
    if let Some(context) = world {
        let result = page
            .call(
                "Runtime.evaluate",
                json!({"expression":setup,"contextId":context,
            "awaitPromise":true,"returnByValue":true,"timeout":8000}),
            )
            .await?;
        ensure!(
            result["exceptionDetails"].is_null(),
            "Could not load inline document"
        );
    } else {
        page.evaluate(&setup, true).await?;
    }
    Ok(())
}
async fn height(page: &Page, width: u64) -> Result<u64> {
    // Ask for a fresh sample after each resize, rather than accepting a
    // ResizeObserver sample from the previous viewport or initial empty layout.
    let expression = r#"new Promise(resolve => {
              const sample={id:(window.t3Measurement?.id ?? 0)+1,height:0};
              window.t3Measurement=sample;
              const started=performance.now();
              const deadline=started+1800;
              const tick=()=>{
                if(sample.height || performance.now()>=deadline) return resolve(sample.height);
                window.t3Post({t3MeasureId:sample.id,t3Width:WIDTH,
                    t3FlushLayout:performance.now()-started>=120});
                setTimeout(tick,30);
              };
              tick();
            })"#
    .replace("WIDTH", &width.to_string());
    let height = page.evaluate(&expression, true).await?;
    Ok(height
        .as_u64()
        .filter(|h| *h > 0)
        .context("Cannot measure this page")?
        .min(20000))
}
pub(super) async fn heights(source: &str, theme: &Value) -> Result<Value> {
    let page = page(320, 240, theme).await?;
    load(&page, &document(source, theme), None).await?;
    let mut samples = Vec::new();
    for w in [320, 375, 430, 520, 640, 728, 860, 1000, 1144] {
        if w != 320 {
            page.size(w, 240, 1.).await?;
        }
        samples.push((w, height(&page, w).await?.clamp(80, 2000)));
    }
    Ok(json!(samples))
}
pub(super) async fn preview(source: &str, theme: &Value, width: u64) -> Result<Value> {
    let page = page(width, 360, theme).await?;
    load(&page, &document(source, theme), None).await?;
    let content = height(&page, width).await?;
    let captured = content.clamp(1, 4000);
    page.size(width, captured, 1.).await?;
    let _ = height(&page, width).await?;
    let data = page.capture("png", json!({})).await?;
    let logs = page.evaluate("({entries:window.t3Console})", false).await?;
    let messages = rows(&logs, "entries")
        .iter()
        .take(20)
        .map(|r| {
            let level = match s(r, "level") {
                "warning" | "warn" => "warning",
                "error" | "assert" => "error",
                "info" => "info",
                _ => "log",
            };
            json!({"level":level,"text":short(s(r,"text"),500)})
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"width":width,"contentHeight":content,"capturedHeight":captured,"consoleMessages":messages,
        "screenshot":{"mimeType":"image/png","width":width,"height":captured,"data":data}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inline_charts_report_layout_console_and_no_network() -> Result<()> {
        if executable().is_none() {
            return Ok(());
        }
        let _fixture = crate::preview::cdp::BROWSER_FIXTURE.lock().await;
        let source = r##"<style>h2{font-size:18px}#card{height:154px}</style><h2>테스트</h2><div id="card">Before</div><script>document.querySelector("#card").textContent="ready";console.log("inline-ok");</script>"##;
        let result = preview(source, &json!({"appearance":"light"}), 410).await?;
        assert_eq!(result["width"], 410);
        assert!(
            result["consoleMessages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["text"] == "inline-ok")
        );
        let height = result["contentHeight"].as_u64().unwrap();
        assert!(
            (154..350).contains(&height),
            "Unexpected preview height: {height}"
        );
        Ok(())
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn samples_the_current_sandbox_even_if_child_animation_frames_stall() -> Result<()> {
        if executable().is_none() {
            return Ok(());
        }
        let _fixture = crate::preview::cdp::BROWSER_FIXTURE.lock().await;
        let theme = json!({"appearance":"light"});
        // Only the child animation clock is paused. Its document, style
        // calculation, parent sampling and cross-frame messages are real.
        let source = r#"<style>article{height:90px}@media (max-width:450px){article{height:173px}}</style><article></article><script>window.requestAnimationFrame=()=>0;</script>"#;
        let page = page(410, 360, &theme).await?;
        load(&page, &document(source, &theme), None).await?;
        assert_eq!(height(&page, 410).await?, 189);
        page.size(520, 240, 1.).await?;
        assert_eq!(height(&page, 520).await?, 106);
        // A fresh request must never accept the previous width's result.
        assert_eq!(
            height(&page, 410).await.unwrap_err().to_string(),
            "Cannot measure this page"
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn responsive_layout_uses_the_requested_viewport_and_keeps_short_pages() -> Result<()> {
        if executable().is_none() {
            return Ok(());
        }
        let _fixture = crate::preview::cdp::BROWSER_FIXTURE.lock().await;
        let source = "<style>article{height:220px}@media (max-width:450px){article{height:420px}}</style><article></article>";
        let theme = json!({"appearance":"light"});
        let values = heights(source, &theme).await?;
        let rows = values
            .as_array()
            .context("Expected responsive measurements")?;
        assert_eq!(rows.len(), 9);
        for row in rows {
            let width = row[0].as_u64().unwrap();
            let actual = row[1].as_u64().unwrap();
            let expected = if width <= 450 { 436 } else { 236 };
            assert_eq!(
                actual, expected,
                "Measured wrong content height at {width}px"
            );
        }
        let blank = preview("", &theme, 410).await?;
        assert_eq!(blank["contentHeight"], 16);
        Ok(())
    }
}
