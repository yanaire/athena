//! Shared guest and owner conversation rows. Markdown is converted to DOM
//! nodes. Raw HTML and URLs outside the explicit schemes remain plain text.
use super::*;
use pulldown_cmark::{Event as Token, Options, Parser, Tag};
use std::collections::VecDeque;

fn image_path(source: &str) -> Option<String> {
    if source.starts_with("//") || !(source.starts_with('/') || source.starts_with("file:///")) {
        return None;
    }
    let url = url::Url::parse("file:///").ok()?.join(source).ok()?;
    if url.host().is_some() {
        return None;
    }
    Some(
        percent_encoding::percent_decode_str(url.path())
            .decode_utf8()
            .ok()?
            .into_owned(),
    )
}
fn markup(tokens: &mut VecDeque<Token<'_>>, key: &str, depth: usize) -> Html {
    let mut out = Vec::<Html>::new();
    if depth >= 48 {
        let mut n = 1;
        while let Some(t) = tokens.pop_front() {
            if matches!(t, Token::Start(_)) {
                n += 1;
            }
            if matches!(t, Token::End(_)) {
                n -= 1;
            }
            if n == 0 {
                break;
            }
        }
        return html! {"…"};
    }
    while let Some(token) = tokens.pop_front() {
        let node = match token {
            Token::End(_) => break,
            Token::Text(t)
            | Token::Html(t)
            | Token::InlineHtml(t)
            | Token::InlineMath(t)
            | Token::DisplayMath(t) => html! {t.to_string()},
            Token::Code(code) => html! {<code>{code.to_string()}</code>},
            Token::TaskListMarker(checked) => {
                html! {<input type="checkbox" {checked} disabled=true/>}
            }
            Token::HardBreak => html! {<br/>},
            Token::SoftBreak => html! {" "},
            Token::Rule => html! {<hr/>},
            Token::Start(tag) => {
                let content = markup(tokens, key, depth + 1);
                match tag {
                    Tag::Paragraph => html! {<p>{content}</p>},
                    Tag::Strong => html! {<strong>{content}</strong>},
                    Tag::Emphasis => html! {<em>{content}</em>},
                    Tag::Strikethrough => html! {<del>{content}</del>},
                    Tag::Heading { level, .. } => {
                        html! {<div class={classes!("heading",level.to_string())}>{content}</div>}
                    }
                    Tag::CodeBlock(_) => html! {<pre><code>{content}</code></pre>},
                    Tag::BlockQuote(_) => html! {<blockquote>{content}</blockquote>},
                    Tag::List(Some(start)) => html! {<ol start={start.to_string()}>{content}</ol>},
                    Tag::List(None) => html! {<ul>{content}</ul>},
                    Tag::Item => html! {<li>{content}</li>},
                    Tag::Table(_) => html! {<div class="table"><table>{content}</table></div>},
                    Tag::TableHead => html! {<thead><tr>{content}</tr></thead>},
                    Tag::TableRow => html! {<tr>{content}</tr>},
                    Tag::TableCell => html! {<td>{content}</td>},
                    Tag::Link { dest_url, .. } => {
                        if let Ok(u) = url::Url::parse(&dest_url)
                            && matches!(u.scheme(), "http" | "https")
                        {
                            html! {<a href={u.to_string()} target="_blank" rel="noopener noreferrer">{content}</a>}
                        } else {
                            content
                        }
                    }
                    Tag::Image {
                        dest_url, title, ..
                    } => {
                        if let Some(path) = image_path(&dest_url) {
                            if key.is_empty() {
                                html! {<asset::File {path}/>}
                            } else {
                                let src = share_path("media", key, Some(("path", &path)));
                                html! {<img loading="lazy" {src} alt={title.to_string()}/>}
                            }
                        } else {
                            content
                        }
                    }
                    _ => content,
                }
            }
            _ => continue,
        };
        out.push(node);
    }
    html! {for out}
}
fn markdown(text: &str, key: &str) -> Html {
    let mut tokens = Parser::new_ext(
        text,
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    )
    .take(120_000)
    .collect();
    html! {<div class="markdown">{markup(&mut tokens,key,0)}</div>}
}
pub(super) fn attachment(data: &Value, key: &str) -> Html {
    let id = s(data, "id");
    let label = s(data, "name");
    let size = data["sizeBytes"]
        .as_u64()
        .unwrap_or_default()
        .div_ceil(1024);
    if key.is_empty() {
        return html! {<asset::File file={data.clone()}/>};
    }
    let href = share_path("attachment", key, Some(("id", id)));
    if data["type"] == "image" {
        html! {<a href={href.clone()} target="_blank" rel="noopener noreferrer"><img class="thumb" loading="lazy" src={href} alt={label.to_owned()}/></a>}
    } else {
        html! {<a class="file" {href} download={label.to_owned()}>{format!("{label}   ·   {size} KB")}</a>}
    }
}
#[derive(PartialEq, Properties)]
pub(super) struct Props {
    pub data: Value,
    #[prop_or_default]
    pub share: String,
    #[prop_or_default]
    pub speak: bool,
    #[prop_or_default]
    pub status: String,
}
#[function_component(Row)]
pub(super) fn row(props: &Props) -> Html {
    let key = props.share.as_str();
    let item = &props.data;
    let kind = s(item, "type");
    match kind {
        "user_message" => {
            let from = &item["context"]["guest"];
            let label = if from.is_object() {
                format!("{} · 게스트", s(from, "name"))
            } else if item["createdBy"] == "agent" {
                "에이전트".to_string()
            } else if key.is_empty() {
                "나".to_string()
            } else {
                "소유자".to_string()
            };
            let text = from["text"].as_str().unwrap_or_else(|| s(item, "text"));
            // Other participants retain their visible identity, including a
            // guest whose message was approved by the workspace owner.
            let own = key.is_empty() && !from.is_object() && item["createdBy"] == "user";
            html! {<article class={classes!("user","message",own.then_some("own"))}>
                <div class="byline"><strong>{label}</strong>
                    if props.status=="cancelled"{<small>{"취소됨"}</small>}
                    else if item["inputIntent"]=="queued_turn"&&props.status=="queued"{<small>{"대기"}</small>}
                    <time>{time(s(item,"createdAt"))}</time></div>
                <div class="prompt">{text}</div>
                <div class="attachments">{for rows(item,"attachments").iter().map(|a|attachment(a,key))}</div>
            </article>}
        }
        "assistant_message" => {
            let text = s(item, "text").to_owned();
            let copy = text.clone();
            html! {<article class="assistant message">
                <div class="byline"><span class="logo">{"</>"}</span><strong>{"Assistant"}</strong>
                    if item["streaming"]==true{ {busy()} }else if props.speak{<voice::Read text={text.clone()}/>}
                    <button class="subtle" onclick={Callback::from(move|_|{let _=window().navigator().clipboard().write_text(&copy);})}>{"복사"}</button>
                </div>
                {markdown(&text,key)}
            </article>}
        }
        "dynamic_tool"
            if item["output"]["structuredContent"]["htmlRender"]["attachmentId"].is_string() =>
        {
            let info = &item["output"]["structuredContent"]["htmlRender"];
            if key.is_empty() {
                return html! {<asset::File file={info.clone()} render=true/>};
            }
            let url = share_path("render", key, Some(("item", s(item, "id"))));
            html! {<iframe class="render" sandbox="allow-scripts" src={url} title={s(info,"title").to_owned()}
            height={info["height"].as_u64().unwrap_or(350).clamp(100,1200).to_string()}/>}
        }
        "proposed_plan" => {
            html! {<article class="plan message"><strong>{"계획"}</strong>{markdown(s(item,"text"),key)}</article>}
        }
        _ => html! {<Tool data={item.clone()} share={key.to_owned()}/>},
    }
}
#[function_component(Tool)]
fn tool(props: &Props) -> Html {
    let open = use_state(|| false);
    let body = use_state(|| None::<String>);
    let item = &props.data;
    let key = &props.share;
    let cmd = item["type"] == "command_execution";
    let tag = s(item, "type");
    let title = match tag {
        "command_execution" => s(item, "command"),
        "file_change" => s(item, "fileName"),
        "reasoning" => "추론",
        "todo_list" => "진행 상황",
        "secret_request" => "비공개 입력",
        "dynamic_tool" | "mcp_tool_call" => s(item, "toolName"),
        _ => s(item, "title"),
    };
    let title = if title.is_empty() { tag } else { title };
    let on_click = {
        let open = open.clone();
        Callback::from(move |_| open.set(!*open))
    };
    let output = body.clone();
    let args = (*open, cmd, key.clone(), s(item, "id").to_owned());
    use_effect_with(args, move |(expanded, cmd, key, id)| {
        let mut stream = None;
        if *expanded && !key.is_empty() {
            let addr = |op: &str| share_path(op, key, Some(("item", id)));
            if *cmd {
                stream = Stream::new(
                    &addr("command-output"),
                    Callback::from(move |v: Value| {
                        if let Some(text) = v["text"].as_str() {
                            output.set(Some(text.to_owned()));
                        }
                    }),
                    Callback::noop(),
                )
                .ok();
            } else {
                let url = addr("item");
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(v) = get(&url).await {
                        output.set(Some(tool_text(&v["item"])));
                    }
                });
            }
        }
        move || drop(stream)
    });
    html! {<div class="tool">
        <button class="disclosure" aria-expanded={open.to_string()} onclick={on_click}>
            <span>{if *open{"⌄"}else{"›"}}</span><span class="cut">{title}</span>
            if item["status"]=="running"{ {busy()} } else if item["status"]=="failed"{<span class="failed">{"실패"}</span>}
        </button>
        if *open{<pre>{(*body).clone().unwrap_or_else(||tool_text(item))}</pre>}
    </div>}
}
fn tool_text(item: &Value) -> String {
    if item["type"] == "secret_request" {
        return "비공개 입력 내용은 표시되지 않습니다.".into();
    }
    for field in [
        "output",
        "text",
        "summary",
        "description",
        "detail",
        "error",
        "diffStr",
    ] {
        if let Some(value) = item[field].as_str().filter(|s| !s.is_empty()) {
            return value.to_owned();
        }
    }
    for field in ["output", "items", "plan", "input"] {
        if item[field].is_object() || item[field].is_array() {
            return serde_json::to_string_pretty(&item[field]).unwrap_or_default();
        }
    }
    "표시할 세부 정보가 없습니다.".into()
}
