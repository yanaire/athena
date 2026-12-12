//! Athena research for native T3 and its optional Node-API adapter.
#![deny(unsafe_code)]

pub mod book;
mod chat;
mod engineering;
pub mod host;
mod literature;
mod manuscript;
mod paper_pdf;
mod rc;
mod research;
mod signal;
pub fn cancel_profile(dir: &std::path::Path) {
    chat::cancel_profile(dir);
}

pub async fn chat_tool(dir: String, input: String, approval: String) -> serde_json::Value {
    chat::handle(dir.into(), input, approval).await
}

#[cfg(feature = "node")]
#[napi_derive::napi(js_name = "chat")]
pub async fn chat_native(dir: String, input: String, approval: String) -> napi::Result<String> {
    Ok(chat_tool(dir, input, approval).await.to_string())
}

pub async fn execute(dir: String, input: String) -> serde_json::Value {
    research::handle(dir.into(), input).await
}

#[cfg(feature = "node")]
#[napi_derive::napi]
pub fn interrupt(dir: String, thread: String) {
    chat::interrupt(std::path::Path::new(&dir), &thread);
}

#[cfg(feature = "node")]
#[napi_derive::napi]
pub async fn research(dir: String, input: String) -> napi::Result<String> {
    Ok(execute(dir, input).await.to_string())
}

pub async fn attach_file(dir: String, input: String) -> serde_json::Value {
    research::attach(dir.into(), input).await
}

#[cfg(feature = "node")]
#[napi_derive::napi(js_name = "attachFile")]
pub async fn attach_file_native(dir: String, input: String) -> napi::Result<String> {
    Ok(attach_file(dir, input).await.to_string())
}
