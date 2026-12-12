//! Projection of provider tool output, progress and plans onto T3 turn items.
use super::protocol::excerpt;
use super::*;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

struct Partial {
    value: String,
    last: Instant,
}

#[derive(Default)]
pub(super) struct Activity {
    parts: HashMap<String, Partial>,
}

impl Activity {
    pub async fn delta(&mut self, turn: &Turn, key: &str, kind: &str, chunk: &str) -> Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        ensure!(self.parts.len() < 512, "Too many concurrent streams");
        let part = self.parts.entry(key.into()).or_insert_with(|| Partial {
            value: String::new(),
            last: Instant::now(),
        });
        let initial = part.value.is_empty();
        if part.value.len() >= 512 * 1024 {
            return Ok(());
        }
        part.value.push_str(
            &chunk[..chunk.floor_char_boundary((512 * 1024 - part.value.len()).min(chunk.len()))],
        );
        if initial || part.last.elapsed() >= Duration::from_millis(80) {
            part.last = Instant::now();
            turn.progress(key, kind, &part.value, true).await?;
        }
        Ok(())
    }

    pub async fn end(
        &mut self,
        turn: &Turn,
        key: &str,
        kind: &str,
        text: Option<&str>,
    ) -> Result<()> {
        let part = self.parts.remove(key);
        if let Some(body) = text
            .filter(|s| !s.is_empty())
            .or_else(|| part.as_ref().map(|p| p.value.as_str()))
        {
            turn.progress(key, kind, body, false).await?;
        }
        Ok(())
    }

    pub fn take(&mut self, key: &str) -> Option<String> {
        self.parts.remove(key).map(|p| p.value)
    }
}

impl Turn {
    pub(super) async fn progress(
        &self,
        key: &str,
        kind: &str,
        body: &str,
        streaming: bool,
    ) -> Result<()> {
        let fields = match kind {
            "proposed_plan" => {
                json!({"type":kind,"planId":key,"markdown":body,"streaming":streaming})
            }
            "reasoning" => json!({"type":kind,"text":body,"streaming":streaming}),
            "command_execution" => json!({"type":kind,"output":body}),
            _ => bail!("Invalid progress type"),
        };
        self.item(key, if streaming { "running" } else { "completed" }, fields)
            .await
    }

    pub(super) async fn todos(&self, entries: &Value, note: Option<&str>) -> Result<()> {
        let key = format!("{}:plan", self.run);
        let steps = entries
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .take(512)
            .filter_map(|(i, entry)| {
                let text = entry["step"]
                    .as_str()
                    .or(entry["content"].as_str())
                    .or(entry["text"].as_str())?
                    .trim();
                if text.is_empty() {
                    return None;
                }
                let status = match entry["status"].as_str() {
                    Some("in_progress" | "inProgress" | "running") => "running",
                    Some("completed") => "completed",
                    _ => "pending",
                };
                Some(json!({"id":format!("{key}:{i}"),"text":excerpt(text),"status":status}))
            })
            .collect::<Vec<_>>();
        let mut item = json!({"type":"todo_list","planId":key,"steps":steps});
        if let Some(note) = note {
            item["explanation"] = json!(excerpt(note));
        }
        self.item(&key, "completed", item).await
    }

    pub(super) fn remember_models(&self, models: Vec<Value>) -> Result<()> {
        if models.is_empty() {
            return Ok(());
        }
        let list = Value::Array(models.into_iter().take(512).collect());
        if self
            .host
            .database
            .record("model-catalog", &self.provider)?
            .as_ref()
            != Some(&list)
        {
            self.host
                .database
                .put("model-catalog", &self.provider, &list)?;
            self.host.database.config_changes.send_modify(|n| *n += 1);
        }
        Ok(())
    }
}
