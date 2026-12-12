//! Portable personal books. Identifiers, trusted trials and provider permissions
//! never cross this boundary. A host must parse the document before rendering it.
use athena_core::EngineError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MARKER: &[u8; 8] = b"ATHBOOK1";
const MAX_HEADER: usize = 256 * 1024;
const MAX_DOCUMENT: usize = 64 * 1024 * 1024;
const MAX_TITLE: usize = 512;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reading {
    pub name: String,
    pub sha256: String,
    pub page: u32,
    pub bookmarks: Vec<u32>,
    pub opened_at: Option<u64>,
}

pub struct Book<'a> {
    pub reading: Reading,
    pub bytes: &'a [u8],
}
type Result<T> = std::result::Result<T, EngineError>;
fn invalid() -> EngineError {
    EngineError::new("invalid_book", "Invalid or changed Athena book.")
}

impl Reading {
    /// Validate the actual page count after opening a PDF with the host reader.
    pub fn validate_pages(&self, pages: u32) -> Result<()> {
        if self.page == 0
            || self.page > pages
            || self.bookmarks.iter().any(|p| *p == 0 || *p > pages)
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn validate_document(&self, doc: &[u8]) -> Result<()> {
        let extension = self
            .name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .ok_or_else(invalid)?;
        if self.name.encode_utf16().count() > MAX_TITLE
            || self.name.contains(['\\', '/'])
            || self.name.chars().any(char::is_control)
            || doc.is_empty()
            || doc.len() > MAX_DOCUMENT
            || self
                .opened_at
                .is_some_and(|v| v == 0 || v > MAX_SAFE_INTEGER)
            || self
                .bookmarks
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != self.bookmarks.len()
            || format!("{:x}", Sha256::digest(doc)) != self.sha256
        {
            return Err(invalid());
        }
        self.validate_pages(u32::MAX)?;
        match extension.as_str() {
            "pdf" if doc[..doc.len().min(1024)].windows(5).any(|w| w == b"%PDF-") => Ok(()),
            "md" | "txt" | "markdown"
                if doc.len() <= 2 * 1024 * 1024
                    && std::str::from_utf8(doc).is_ok_and(|s| !s.trim().is_empty()) =>
            {
                Ok(())
            }
            _ => Err(invalid()),
        }
    }
}

impl<'a> Book<'a> {
    pub fn decode(data: &'a [u8]) -> Result<Self> {
        if !(13..=MAX_DOCUMENT + MAX_HEADER + 12).contains(&data.len()) || !data.starts_with(MARKER)
        {
            return Err(invalid());
        }
        let len = u32::from_le_bytes(data[8..12].try_into().map_err(|_| invalid())?) as usize;
        if len > MAX_HEADER || 12 + len >= data.len() {
            return Err(invalid());
        }
        let reading: Reading =
            serde_json::from_slice(&data[12..12 + len]).map_err(|_| invalid())?;
        let bytes = &data[12 + len..];
        reading.validate_document(bytes)?;
        Ok(Self { reading, bytes })
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.reading.validate_document(self.bytes)?;
        let meta = serde_json::to_vec(&self.reading).map_err(|_| invalid())?;
        if meta.len() > MAX_HEADER {
            return Err(invalid());
        }
        Ok([
            MARKER.as_slice(),
            &(meta.len() as u32).to_le_bytes(),
            meta.as_slice(),
            self.bytes,
        ]
        .concat())
    }
}

#[test]
fn book_is_portable_without_trust_or_path_metadata() {
    let content = "본문 자료".as_bytes();
    let mut book = Book {
        bytes: content,
        reading: Reading {
            name: "한국어 자료.md".into(),
            sha256: format!("{:x}", Sha256::digest(content)),
            page: 2,
            bookmarks: vec![1, 2],
            opened_at: Some(1700000000000),
        },
    };
    let mut bytes = book.encode().unwrap();
    let decoded = Book::decode(&bytes).unwrap();
    assert_eq!(decoded.reading, book.reading);
    assert_eq!(decoded.bytes, content);
    assert!(decoded.reading.validate_pages(1).is_err());
    assert!(decoded.reading.validate_pages(2).is_ok());
    *bytes.last_mut().unwrap() ^= 1;
    assert!(Book::decode(&bytes).is_err());
    book.reading.name = "../wrong.md".into();
    assert!(book.encode().is_err());
    assert!(Book::decode(&bytes[..10]).is_err());
}
