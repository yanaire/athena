//! Renderers used by the desktop UI. The portable host does not need them.
mod bookcase;
mod cad;
mod chart;
mod document;
mod paper;
mod pdf_text;
mod search;
mod shelf;

use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

pub use bookcase::{BookAction, Bookcase};
pub use cad::Model;
pub use chart::Chart;
pub use document::{Document, Viewer};
pub use paper::Paper;
pub use shelf::Shelf;

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        path.is_file() && !path.is_symlink(),
        "일반 파일만 열 수 있습니다."
    );
    let f = std::fs::File::open(path)?;
    ensure!(
        f.metadata()?.len() <= limit as u64,
        "파일이 허용된 크기를 넘습니다."
    );
    let mut bytes = Vec::new();
    f.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "파일이 허용된 크기를 넘습니다.");
    Ok(bytes)
}
