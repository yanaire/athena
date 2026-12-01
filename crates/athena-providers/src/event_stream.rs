use athena_core::EngineError;

const MAX_FRAME: usize = 1 << 20;
const MAX_STREAM: usize = 8 << 20;

/// Bounded framing for JSON server-sent events. Handles arbitrary byte splits.
#[derive(Default)]
pub(crate) struct EventStream {
    row: Vec<u8>,
    data: Vec<u8>,
    received: usize,
    first_row_read: bool,
    after_cr: bool,
}

impl EventStream {
    pub(crate) fn at_event_boundary(&self) -> bool {
        self.row.is_empty() && self.data.is_empty()
    }

    /// Returns true when a complete terminal event has been received.
    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        mut event: impl FnMut(&[u8]) -> Result<bool, EngineError>,
    ) -> Result<bool, EngineError> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_STREAM {
            return Err(EngineError::new(
                "provider_limit",
                "Provider stream exceeded byte limit",
            ));
        }
        for piece in bytes.split_inclusive(|byte| matches!(*byte, b'\n' | b'\r')) {
            if self.after_cr && piece == b"\n" {
                self.after_cr = false;
                continue;
            }
            let end = piece.last().copied();
            self.after_cr = end == Some(b'\r');
            if self.row.len() + self.data.len() + piece.len() > MAX_FRAME {
                return Err(EngineError::new(
                    "provider_limit",
                    "Provider SSE frame exceeded byte limit",
                ));
            }
            self.row.extend_from_slice(piece);
            if matches!(end, Some(b'\n' | b'\r')) {
                let row = &self.row[..self.row.len() - 1];
                let row = if self.first_row_read {
                    row
                } else {
                    self.first_row_read = true;
                    row.strip_prefix(b"\xef\xbb\xbf").unwrap_or(row)
                };
                if row.is_empty() {
                    let data = std::mem::take(&mut self.data);
                    if !data.is_empty() && event(&data)? {
                        self.row.clear();
                        return Ok(true);
                    }
                } else if let Some(data) = row
                    .strip_prefix(b"data:")
                    .or_else(|| (row == b"data").then_some(&[][..]))
                {
                    let data = data.strip_prefix(b" ").unwrap_or(data);
                    self.data.extend_from_slice(data);
                    self.data.push(b'\n');
                }
                self.row.clear();
            }
        }
        Ok(false)
    }
}
