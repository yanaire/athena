//! Attachment and project file grants are short-lived. Get a fresh link
//! on explicit download, and only inline a locally authorized image or page.
use super::*;
use rpc::Bus;

#[derive(Properties, PartialEq)]
pub(super) struct Props {
    #[prop_or_default]
    pub file: Value,
    #[prop_or_default]
    pub path: String,
    #[prop_or_default]
    pub render: bool,
}
#[derive(PartialEq, Clone)]
pub(super) struct Thread(pub String);

async fn grant(bus: &Bus, resource: Value) -> Result<String, String> {
    let result = bus
        .request("assets.createUrl", json!({"resource":resource}))
        .await?;
    let path = s(&result, "relativeUrl");
    if path.starts_with("/api/assets/") {
        Ok(path.to_string())
    } else {
        Err("파일 주소를 확인하세요.".into())
    }
}
#[function_component(File)]
pub(super) fn file(props: &Props) -> Html {
    let api = use_context::<Bus>();
    let thread = use_context::<Thread>();
    let data = &props.file;
    let inline = props.render || !props.path.is_empty() || data["type"] == "image";
    let id = data.get("attachmentId").unwrap_or(&data["id"]);
    let label = s(data, "name").to_owned();
    let resource = if !props.path.is_empty() {
        json!({"_tag":"media-file","threadId":thread.map(|v|v.0),"path":props.path})
    } else {
        json!({"_tag":"attachment","attachmentId":id})
    };
    let preview = use_state(|| None::<String>);
    let failure = use_state(String::new);
    let target = preview.clone();
    let message = failure.clone();
    use_effect_with(
        (inline, resource.clone(), api.clone()),
        move |(enabled, resource, api)| {
            let (abort, registration) = futures_util::future::AbortHandle::new_pair();
            if *enabled && let Some(api) = api.clone() {
                let mut res = resource.clone();
                res["disposition"] = json!("inline");
                target.set(None);
                message.set(String::new());
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(result) =
                        futures_util::future::Abortable::new(grant(&api, res), registration).await
                    {
                        match result {
                            Ok(url) => target.set(Some(url)),
                            Err(e) => message.set(e),
                        }
                    }
                });
            }
            move || abort.abort()
        },
    );
    let Some(api) = api else { return html! {} };
    let name = label.clone();
    let problem = failure.clone();
    let download = Callback::from(move |_: MouseEvent| {
        let api = api.clone();
        let name = name.clone();
        let problem = problem.clone();
        let mut res = resource.clone();
        res["disposition"] = json!("attachment");
        wasm_bindgen_futures::spawn_local(async move {
            match grant(&api, res).await {
                Ok(path) => {
                    if let Ok(el) = document().create_element("a")
                        && let Ok(link) = el.dyn_into::<web_sys::HtmlAnchorElement>()
                    {
                        link.set_href(&path);
                        link.set_download(&name);
                        link.click();
                    }
                }
                Err(e) => problem.set(e),
            }
        });
    });
    let size = data["sizeBytes"]
        .as_u64()
        .unwrap_or_default()
        .div_ceil(1024);
    html! {<span class="authorized-asset">
        if let Some(url)=(*preview).clone(){
            if props.render{
                <iframe class="render" src={url} sandbox="allow-scripts" title={s(data,"title").to_owned()} height={data["height"].as_u64().unwrap_or(350).clamp(100,1200).to_string()}/>
            }else{
                <a href={url.clone()} target="_blank" rel="noopener noreferrer"><img class={classes!(props.path.is_empty().then_some("thumb"))} loading="lazy" src={url} alt={label.clone()}/></a>
            }
        }
        if !props.render&&props.path.is_empty(){
            <button type="button" class="file" title="파일 다운로드" onclick={download}>{format!("{label}  ·  {size} KB  ↓")}</button>
        }
        if !failure.is_empty(){<small role="alert">{(*failure).clone()}</small>}
    </span>}
}
