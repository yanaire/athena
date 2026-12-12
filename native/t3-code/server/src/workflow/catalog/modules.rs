//! Static TypeScript module graphs. Only the editor's top-level definitions
//! and their imports are inputs; never crawl unrelated directories. Persist
//! one compiled copy per file alongside the last valid definitions.
use super::*;
use cap_std::{ambient_authority, fs::Dir};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io::Read};

pub(super) const FILE_BYTES: usize = 512 * 1024;
pub(super) const TOTAL_BYTES: usize = 4 * 1024 * 1024;
pub(super) const FILES: usize = 128;

fn resolve(from: &str, specifier: &str) -> Result<String> {
    ensure!(
        (specifier.starts_with("./") || specifier.starts_with("../"))
            && specifier.ends_with(".ts")
            && specifier.len() <= 1024,
        "Use a relative TypeScript helper import in {from}"
    );
    let mut parts = from.split('/').collect::<Vec<_>>();
    parts.pop();
    for segment in specifier.split('/') {
        match segment {
            "." => {}
            ".." => {
                ensure!(
                    parts.pop().is_some(),
                    "Import outside the workflows folder in {from}"
                );
            }
            _ => {
                ensure!(
                    super::valid_segment(segment),
                    "Invalid helper name in {from}"
                );
                parts.push(segment);
            }
        }
    }
    ensure!(
        parts.len() <= 32 && parts.last().is_some_and(|name| name.ends_with(".ts")),
        "A workflow helper needs a relative .ts path in {from}"
    );
    Ok(parts.join("/"))
}

pub(super) fn read_module(root: &Path, name: &str, remaining: usize) -> Result<String> {
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    // Access is rooted in a directory handle, not an ambient Node loader.
    let mut relative = PathBuf::new();
    for part in name.split('/') {
        relative.push(part);
        let metadata = dir.symlink_metadata(&relative)?;
        ensure!(
            !metadata.is_symlink(),
            "Workflow helpers cannot be symbolic links"
        );
    }
    ensure!(
        dir.symlink_metadata(&relative)?.is_file(),
        "Not a regular workflow helper"
    );
    let limit = FILE_BYTES.min(remaining);
    let file = dir.open(&relative)?;
    ensure!(file.metadata()?.is_file(), "Not a regular workflow helper");
    let mut text = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut text)?;
    ensure!(
        text.len() <= limit,
        "Workflow definitions and helpers are too large"
    );
    Ok(text)
}

/// Failed reads are watched too: creating a missing helper must recover a
/// broken import without touching the entry file. Keep checks in load order
/// so aggregate limits are identical on both the scan and the next tick.
#[derive(Default)]
pub(super) struct Watch(Vec<(String, String)>);

impl Watch {
    fn stamp(source: &Result<String>) -> String {
        match source {
            Ok(text) => digest(text),
            Err(e) => format!("error:{e}"),
        }
    }

    pub fn unchanged(&self, root: &Path, mut bytes: usize) -> bool {
        self.0.iter().all(|(name, stamp)| {
            let source = read_module(root, name, TOTAL_BYTES.saturating_sub(bytes));
            if let Ok(text) = &source {
                bytes += text.len();
            }
            *stamp == Self::stamp(&source)
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Compiled {
    code: String,
    imports: BTreeSet<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Programs(BTreeMap<String, Compiled>);

impl Programs {
    pub fn runtime(&self, entry: &str) -> Result<runtime::Runtime> {
        let main = self.0.get(entry).context("Missing compiled workflow")?;
        let mut todo = main.imports.clone();
        let mut included = BTreeMap::new();
        while let Some(name) = todo.pop_first() {
            if name == entry || included.contains_key(&name) {
                continue;
            }
            let module = self.0.get(&name).context("Missing compiled helper")?;
            todo.extend(module.imports.iter().cloned());
            included.insert(name, module.code.as_str());
        }
        runtime::Runtime::load_modules(
            entry,
            &main.code,
            included.iter().map(|(name, code)| (name.as_str(), *code)),
        )
    }
}

pub(super) struct Builder<'a> {
    folder: &'a Path,
    roots: &'a BTreeMap<String, String>,
    helpers: BTreeMap<String, Result<String>>,
    bytes: usize,
    pub watch: Watch,
    pub programs: Programs,
}

impl<'a> Builder<'a> {
    pub fn new(folder: &'a Path, roots: &'a BTreeMap<String, String>, bytes: usize) -> Self {
        Self {
            folder,
            roots,
            bytes,
            helpers: BTreeMap::new(),
            watch: Watch::default(),
            programs: Programs::default(),
        }
    }

    fn source(&mut self, name: &str) -> Result<&str> {
        if let Some(source) = self.roots.get(name) {
            return Ok(source);
        }
        if !self.helpers.contains_key(name) {
            ensure!(
                self.roots.len() + self.helpers.len() < FILES,
                "Too many workflow modules"
            );
            let source = read_module(self.folder, name, TOTAL_BYTES.saturating_sub(self.bytes));
            if let Ok(text) = &source {
                self.bytes += text.len();
            }
            self.watch.0.push((name.to_owned(), Watch::stamp(&source)));
            self.helpers.insert(name.to_owned(), source);
        }
        self.helpers[name]
            .as_deref()
            .map_err(|e| anyhow!("Cannot read workflow helper {name}: {e}"))
    }

    pub fn load(&mut self, entry: &str) -> Result<runtime::Runtime> {
        let mut todo = BTreeSet::from([entry.to_owned()]);
        while let Some(name) = todo.pop_first() {
            if self.programs.0.contains_key(&name) {
                continue;
            }
            let source = self.source(&name)?;
            let (code, imports) =
                runtime::compile(&name, source).map_err(|e| anyhow!("{name}: {e}"))?;
            let imports = imports
                .iter()
                .map(|specifier| resolve(&name, specifier))
                .collect::<Result<BTreeSet<_>>>()?;
            ensure!(imports.len() <= FILES, "Too many imports in {name}");
            todo.extend(imports.iter().cloned());
            self.programs.0.insert(name, Compiled { code, imports });
        }
        self.programs.runtime(entry)
    }
}

#[test]
fn local_helper_scope_and_size() -> Result<()> {
    assert_eq!(
        resolve("lib/format.ts", "../data/value.ts")?,
        "data/value.ts"
    );
    for name in [
        "./.internal.ts",
        "../sibling.ts",
        "/data.ts",
        "package",
        "./data.json",
    ] {
        assert!(resolve("demo.ts", name).is_err(), "{name}");
    }
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("example.ts"), "export {};")?;
    assert!(read_module(dir.path(), "example.ts", 4).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("example.ts", dir.path().join("alias.ts"))?;
        assert!(read_module(dir.path(), "alias.ts", FILE_BYTES).is_err());
    }
    Ok(())
}
