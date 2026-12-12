use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
pub(super) struct Capture {
    pub key: String,
    pub server: String,
    pub tool: String,
    pub uri: String,
    pub result: Value,
    pub args: Value,
}
const HTML_LIMIT: usize = 5 * 1024 * 1024;
pub(super) fn uri(text: &str) -> bool {
    text.starts_with("ui://") && text.len() <= 4096
}
impl Capture {
    pub fn suitable(&self) -> bool {
        [&self.server, &self.tool]
            .iter()
            .all(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
            && !matches!(self.server.as_str(), "t3-code" | "t3-code-direct")
            && self.args.to_string().len() <= 128 * 1024
            && self.result.to_string().len() <= 512 * 1024
    }
    pub async fn save(self, turn: &Turn, reply: Value) -> Result<()> {
        let content = data(&reply, "contents")
            .iter()
            .find(|v| {
                v["uri"] == self.uri
                    && s(v, "mimeType")
                        .replace(' ', "")
                        .eq_ignore_ascii_case("text/html;profile=mcp-app")
            })
            .context("No MCP app resource")?;
        let html = if let Some(text) = content["text"].as_str() {
            text.as_bytes().to_owned()
        } else {
            STANDARD.decode(required(content, "blob")?)?
        };
        ensure!(
            !html.is_empty() && html.len() <= HTML_LIMIT && std::str::from_utf8(&html).is_ok(),
            "Invalid app HTML"
        );
        let key = id();
        let record = json!({"id":key,"type":"file","name":"mcp-app.html","mimeType":"text/html;profile=mcp-app","sizeBytes":html.len()});
        let mut metadata = json!({"attachmentId":key,"server":self.server,"tool":self.tool,"resourceUri":self.uri});
        let ui = &content["_meta"]["ui"];
        if ui["prefersBorder"].is_boolean() {
            metadata["prefersBorder"] = ui["prefersBorder"].clone();
        }
        let pattern = regex::Regex::new(
            r"(?i)^(?:https?|wss?)://(?:\*\.)?[a-z0-9-]+(?:\.[a-z0-9-]+)*(?::\d{1,5})?$",
        )?;
        for k in [
            "connectDomains",
            "resourceDomains",
            "frameDomains",
            "baseUriDomains",
        ] {
            let valid = data(&ui["csp"], k)
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| s.len() <= 256 && pattern.is_match(s))
                .take(32)
                .collect::<Vec<_>>();
            if !valid.is_empty() {
                metadata["csp"][k] = json!(valid);
            }
        }
        for name in ["camera", "microphone", "geolocation", "clipboardWrite"] {
            if ui["permissions"][name].is_object() {
                metadata["permissions"][name] = json!({});
            }
        }
        let host = turn.host.clone();
        tokio::task::spawn_blocking(move || host.save_attachment(&record, &html)).await??;
        let fields = json!({"type":"dynamic_tool","toolName":format!("{}.{}",self.server,self.tool),"input":self.args,
            "output":{"t3McpApp":metadata,"result":self.result},"title":self.tool});
        if let Err(error) = turn.item(&self.key, "completed", fields).await {
            let _ = turn
                .host
                .assets("attachments.delete", &json!({"attachmentId":key}));
            return Err(error);
        }
        Ok(())
    }
}
