//! Bounded readers shared by the local MCP bridge and linked environments.
use anyhow::{Result, bail, ensure};
use reqwest::Response;
use serde_json::Value;

pub(crate) async fn json(mut response: Response, limit: usize) -> Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= limit,
            "Response exceeded size limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Default)]
struct Decoder {
    line: Vec<u8>,
    event: Vec<u8>,
    after_cr: bool,
}

impl Decoder {
    fn feed(&mut self, bytes: &[u8], limit: usize) -> Result<(usize, Option<Value>)> {
        for (i, &ch) in bytes.iter().enumerate() {
            let skip = self.after_cr && ch == b'\n';
            self.after_cr = ch == b'\r';
            if skip {
                continue;
            }
            if ch != b'\n' && ch != b'\r' {
                ensure!(
                    self.line.len() + self.event.len() < limit,
                    "Event exceeded size limit"
                );
                self.line.push(ch);
                continue;
            }
            if self.line.is_empty() {
                if !self.event.is_empty() {
                    let value = serde_json::from_slice(&self.event)?;
                    self.event.clear();
                    return Ok((i + 1, Some(value)));
                }
            } else if let Some(payload) = self.line.strip_prefix(b"data:") {
                let text = payload.strip_prefix(b" ").unwrap_or(payload);
                if !self.event.is_empty() {
                    self.event.push(b'\n');
                }
                self.event.extend_from_slice(text);
            }
            self.line.clear();
        }
        Ok((bytes.len(), None))
    }
}

pub(crate) struct Events {
    response: Response,
    buffer: Vec<u8>,
    start: usize,
    decoder: Decoder,
    limit: usize,
}

impl Events {
    pub(crate) fn new(response: Response, limit: usize) -> Self {
        Self {
            response,
            buffer: Vec::new(),
            start: 0,
            decoder: Decoder::default(),
            limit,
        }
    }
    pub(crate) async fn next(&mut self) -> Result<Value> {
        loop {
            if self.start == self.buffer.len() {
                let Some(bytes) = self.response.chunk().await? else {
                    bail!("Event stream closed");
                };
                self.buffer.clear();
                self.buffer.extend_from_slice(&bytes);
                self.start = 0;
            }
            let (n, event) = self.decoder.feed(&self.buffer[self.start..], self.limit)?;
            self.start += n;
            if let Some(value) = event {
                return Ok(value);
            }
        }
    }
}

pub(crate) async fn rpc(response: Response, id: &Value, limit: usize) -> Result<Value> {
    let value = if response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.starts_with("text/event-stream"))
    {
        let mut stream = Events::new(response, limit);
        loop {
            let event = stream.next().await?;
            if event["id"] == *id && !event["method"].is_string() {
                break event;
            }
        }
    } else {
        json(response, limit).await?
    };
    ensure!(
        value["jsonrpc"] == "2.0" && value["id"] == *id,
        "Invalid tool response"
    );
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_unicode_heartbeat_and_adjacent_events() {
        let input = ": ping\r\n\r\nevent: message\r\ndata: {\r\ndata: \"label\":\"연결\"}\r\n\r\ndata: 12\n\n";
        let mut parser = Decoder::default();
        let values = input
            .as_bytes()
            .iter()
            .filter_map(|byte| parser.feed(&[*byte], 100).unwrap().1)
            .collect::<Vec<_>>();
        assert_eq!(
            values,
            vec![serde_json::json!({"label":"연결"}), Value::from(12)]
        );
        assert!(parser.feed(b"data: abcdefgh", 8).is_err());
    }
}
