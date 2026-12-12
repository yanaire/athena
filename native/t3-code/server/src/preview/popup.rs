use super::*;
use agent::actions::element;

fn watch(host: &Shared, tab: &Arc<Tab>, page: &Page) {
    tokio::spawn(navigation::observe(
        Arc::downgrade(host),
        Arc::downgrade(tab),
        page.browser.events.subscribe(),
        tab.closed.clone(),
        page.browser.dead.clone(),
    ));
}
pub(super) async fn adopt(host: &Shared, opener: &Tab, target: &str) -> Result<()> {
    let browser = &opener.page()?.browser;
    let too_many = {
        let index = lock(&host.preview.index);
        index.tabs.len() >= 48
            || index
                .tabs
                .iter()
                .filter(|t| t.thread == opener.thread)
                .count()
                >= 16
    };
    if too_many {
        let _ = browser
            .call("Target.closeTarget", json!({"targetId":target}), None)
            .await;
        bail!("Too many tabs")
    }
    let page = browser.attach(target).await?;
    let key = format!("{}_{}", id(), host.preview.epoch);
    let (fill, mut snapshot, owner) = {
        let state = lock(&opener.data);
        (state.fill, state.snapshot.clone(), state.owner.clone())
    };
    snapshot["tabId"] = json!(key);
    snapshot["openerTabId"] = json!(opener.key);
    snapshot["navStatus"] = json!({"_tag":"Idle"});
    snapshot["canGoBack"] = json!(false);
    snapshot["canGoForward"] = json!(false);
    snapshot["updatedAt"] = json!(now());
    let agent = owner.as_deref().is_some_and(|v| v.starts_with("agent:"));
    snapshot["reveal"] = json!(!agent || flag(&snapshot, "reveal"));
    navigation::apply(&page, &snapshot, fill).await?;
    let tree = page.call("Page.getFrameTree", json!({})).await?;
    let frame_id = s(&tree["frameTree"]["frame"], "id").to_owned();
    let tab = Arc::new(Tab {
        key: key.clone(),
        thread: opener.thread.clone(),
        profile: opener.profile.clone(),
        page: Some(page),
        closed: CancellationToken::new(),
        frames: Default::default(),
        data: Mutex::new(State {
            snapshot,
            fill,
            frame_id,
            ..Default::default()
        }),
        mutate: AsyncMutex::new(()),
        notifications: broadcast::channel(64).0,
    });
    {
        let mut index = lock(&host.preview.index);
        ensure!(
            !opener.closed.is_cancelled()
                && index.tabs.len() < 48
                && index
                    .tabs
                    .iter()
                    .filter(|t| t.thread == opener.thread)
                    .count()
                    < 16,
            "Popup closed"
        );
        if agent
            && let Some(who) = owner
            && opener.owns(&who)
        {
            tab.claim(&who, false)?;
        }
        index.tabs.push(tab.clone());
        host.preview.publish(&mut index, &tab, "opened", None);
    }
    watch(host, &tab, tab.page()?);
    opener.signal(json!({"type":"popup","tabId":key}));
    navigation::refresh(host, &tab).await
}

pub(super) fn close(tab: &Tab) {
    let menu = std::mem::take(&mut lock(&tab.data).menu);
    if let Some(id) = menu.get("id") {
        tab.signal(json!({"type":"selectMenuClosed","id":id}));
    }
}
pub(super) async fn menu(tab: &Tab, msg: &Value) -> Result<Option<Value>> {
    let page = tab.page()?;
    let (Some(x), Some(y)) = (msg["x"].as_f64(), msg["y"].as_f64()) else {
        return Ok(None);
    };
    let Ok(location) = page
        .call(
            "DOM.getNodeForLocation",
            json!({"x":x.round() as i64,"y":y.round() as i64}),
        )
        .await
    else {
        return Ok(None);
    };
    let Some(node) = location["backendNodeId"].as_u64() else {
        return Ok(None);
    };
    let Ok(tag) = page
        .call("DOM.describeNode", json!({"backendNodeId":node,"depth":0}))
        .await
    else {
        return Ok(None);
    };
    if tag["node"]["nodeName"] != "SELECT" {
        return Ok(None);
    }
    let mut menu=element(page,node,r#"function(){
        if(this.multiple||this.size>1||this.disabled||this.options.length>1000)return null;
        this.focus();
        const r=this.getBoundingClientRect();
        return {x:r.x,y:r.y,width:r.width,height:r.height,selectedIndex:this.selectedIndex,
          options:Array.from(this.options,o=>({label:o.label.slice(0,512),disabled:!!(o.disabled||o.parentElement.disabled)}))};
    }"#,Value::Null).await?;
    if !menu.is_object() {
        return Ok(None);
    }
    menu["type"] = json!("selectMenu");
    menu["id"] = json!(id());
    lock(&tab.data).menu = json!({"id":menu["id"],"node":node});
    Ok(Some(menu))
}
pub(super) async fn choose(tab: &Tab, msg: &Value) -> Result<()> {
    let menu = lock(&tab.data).menu.clone();
    let node = menu["node"].as_u64().context("No active selection")?;
    ensure!(msg["id"] == menu["id"], "The menu has changed");
    let index = msg["index"].as_i64().context("Invalid selection")?;
    close(tab);
    if index >= 0 {
        element(tab.page()?,node,r#"function(index){
            const o=this.options[index];
            if(!o||o.disabled||o.parentElement.disabled||this.disabled||!this.isConnected)throw Error('Option unavailable');
            if(index!==this.selectedIndex){
                this.selectedIndex=index;
                for(const type of ['input','change'])this.dispatchEvent(new Event(type,{bubbles:true}));
            }
        }"#,json!(index)).await?;
    }
    Ok(())
}
