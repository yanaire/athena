//! Separate each project and keep large, immutable books apart from progress.
//! Filenames come only from digests; an imported document never chooses a path.
use super::{Paper, digest, read_file};
use crate::Reading;
use anyhow::{Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct Shelf {
    root: PathBuf,
}

fn directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    ensure!(!path.is_symlink(), "서재 폴더를 열 수 없습니다.");
    if !path.exists() {
        builder.create(path)?;
    }
    ensure!(path.is_dir(), "서재 폴더를 열 수 없습니다.");
    Ok(())
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

impl Shelf {
    pub fn new(home: &Path, project: &str) -> Result<Self> {
        ensure!(!project.is_empty(), "프로젝트를 선택해 주세요.");
        let base = home.join("athena-books");
        let root = base.join(digest(project.as_bytes()));
        directory(&base)?;
        directory(&root)?;
        Ok(Self { root })
    }
    fn path(&self, sha: &str, suffix: &str) -> Result<PathBuf> {
        ensure!(
            sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "책 식별자를 읽을 수 없습니다."
        );
        Ok(self.root.join(format!("{sha}.{suffix}")))
    }
    fn progress(&self, sha: &str) -> Result<Reading> {
        let reading: Reading =
            serde_json::from_slice(&read_file(&self.path(sha, "json")?, 256 * 1024)?)?;
        ensure!(sha == reading.sha256, "독서 기록과 책이 다릅니다.");
        Ok(reading)
    }
    pub fn entries(&self) -> Result<Vec<Reading>> {
        let mut rows = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let item = entry?;
            let path = item.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && let Some(id) = path.file_stem().and_then(|s| s.to_str())
                && let Ok(reading) = self.progress(id)
            {
                rows.push(reading);
            }
        }
        rows.sort_by_key(|e| (std::cmp::Reverse(e.opened_at), e.name.clone()));
        Ok(rows)
    }
    /// Inspect all book frames before the first write. A damaged export cannot
    /// silently import just the valid prefix. File contents are never extracted by name.
    pub fn import_archive(&self, path: &Path) -> Result<usize> {
        use std::io::{Read, Seek};
        ensure!(
            path.is_file() && !path.is_symlink(),
            "서재 파일을 선택해 주세요."
        );
        let mut input = fs::File::open(path)?;
        ensure!(
            input.metadata()?.len() <= 4_u64 * 1024 * 1024 * 1024,
            "서재 파일이 너무 큽니다."
        );
        let mut header = [0; 12];
        input.read_exact(&mut header)?;
        ensure!(
            &header[..8] == b"ATHSHLF1",
            "지원하지 않는 서재 파일입니다."
        );
        let count = u32::from_le_bytes(header[8..].try_into()?) as usize;
        ensure!(
            (1..=4096).contains(&count),
            "서재 파일의 권수를 확인해 주세요."
        );
        let mut checksums = Vec::with_capacity(count);
        for write in [false, true] {
            input.seek(std::io::SeekFrom::Start(12))?;
            for i in 0..count {
                let mut size = [0; 4];
                let mut expected = [0; 64];
                input.read_exact(&mut size)?;
                input.read_exact(&mut expected)?;
                let size = u32::from_le_bytes(size) as usize;
                ensure!(
                    (13..=64 * 1024 * 1024 + 256 * 1024 + 12).contains(&size),
                    "책 파일 크기를 확인해 주세요."
                );
                let mut bytes = vec![0; size];
                input.read_exact(&mut bytes)?;
                ensure!(
                    digest(&bytes).as_bytes() == expected,
                    "서재 파일이 변경됐습니다."
                );
                let p = Paper::load("import.athenabook", bytes)?;
                if write {
                    ensure!(
                        checksums[i] == expected,
                        "가져오는 도중 파일이 변경됐습니다."
                    );
                    self.store(p)?;
                } else {
                    checksums.push(expected);
                }
            }
            ensure!(
                input.read(&mut [0])? == 0,
                "서재 파일에 추가 데이터가 있습니다."
            );
        }
        Ok(count)
    }
    pub fn open(&self, sha: &str) -> Result<Paper> {
        Paper::with_reading(
            self.progress(sha)?,
            read_file(&self.path(sha, "data")?, 64 * 1024 * 1024)?,
        )
    }
    /// Opening the same PDF twice must not reset an existing reading position.
    pub fn store(&self, paper: Paper) -> Result<Paper> {
        let sha = &paper.reading().sha256;
        if self.path(sha, "json")?.exists() {
            let mut stored = self.open(sha)?;
            stored.merge(paper.reading())?;
            self.update(&stored)?;
            return Ok(stored);
        }
        atomic_write(&self.path(sha, "data")?, paper.bytes())?;
        self.update(&paper)?;
        Ok(paper)
    }
    pub fn update(&self, paper: &Paper) -> Result<()> {
        let current = paper.reading();
        let doc = self.path(&current.sha256, "data")?;
        ensure!(
            doc.is_file() && !doc.is_symlink(),
            "원본이 서재에 없습니다."
        );
        current.validate_pages(paper.pages())?;
        atomic_write(
            &self.path(&current.sha256, "json")?,
            &serde_json::to_vec(current)?,
        )
    }
    pub fn remove(&self, sha: &str) -> Result<()> {
        fs::remove_file(self.path(sha, "data")?)?;
        fs::remove_file(self.path(sha, "json")?)?;
        Ok(())
    }
}

#[test]
fn shelf_is_project_local_and_progress_survives_reimport() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = Shelf::new(tmp.path(), "A")?;
    let b = Shelf::new(tmp.path(), "B")?;
    let doc = "연구".repeat(1100);
    let mut p = a.store(Paper::load("책.md", doc.as_bytes().to_vec())?)?;
    let sha = p.reading().sha256.clone();
    assert!(a.entries()?[0].opened_at.is_none());
    p.opened();
    p.jump(2);
    p.bookmark();
    a.update(&p)?;
    let copy = a.store(Paper::load("other.txt", doc.into_bytes())?)?;
    assert_eq!(copy.reading(), p.reading());
    assert!(b.entries()?.is_empty() && b.open(&sha).is_err());
    assert!(a.open("../bad").is_err());
    let backup = copy.export()?;
    a.remove(&sha)?;
    assert!(a.entries()?.is_empty());
    let copy = b.store(Paper::load("copy.athenabook", backup)?)?;
    assert_eq!(copy.reading(), p.reading());
    fs::write(b.path(&sha, "data")?, b"corrupt")?;
    assert!(b.open(&sha).is_err());
    Ok(())
}

#[test]
fn complete_shelf_checks_every_book_before_importing_and_merges_reading() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let shelf = Shelf::new(tmp.path(), "test")?;
    let path = tmp.path().join("books.athenashelf");
    let mut p = Paper::load("notes.txt", "최신 기록".repeat(460).into_bytes())?;
    let mut second = Paper::load("notes.txt", p.bytes().to_vec())?;
    p.bookmark();
    p.opened();
    second.jump(2);
    second.bookmark();
    let mut file = b"ATHSHLF1\x02\x00\x00\x00".to_vec();
    for book in [p.export()?, second.export()?] {
        file.extend_from_slice(&(book.len() as u32).to_le_bytes());
        file.extend_from_slice(digest(&book).as_bytes());
        file.extend_from_slice(&book);
    }
    fs::write(&path, &file[..file.len() - 1])?;
    assert!(shelf.import_archive(&path).is_err());
    assert!(shelf.entries()?.is_empty());
    fs::write(&path, &file)?;
    assert_eq!(shelf.import_archive(&path)?, 2);
    let books = shelf.entries()?;
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].page, 1);
    assert_eq!(books[0].bookmarks, [1, 2]);
    Ok(())
}
