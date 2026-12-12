use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use std::{io::Read, path::Path, sync::LazyLock};

pub(super) const PAGE_LIMIT: usize = 25 * 1024 * 1024;
const IMAGE_LIMIT: usize = 10 * 1024 * 1024;

fn read(cwd: &Path, profile: &Path, path: &Path, limit: usize) -> Result<Vec<u8>> {
    let root = cwd.canonicalize()?;
    let file = root.join(path).canonicalize()?;
    ensure!(
        !file.starts_with(profile),
        "The application profile is private"
    );
    let name = file
        .strip_prefix(&root)
        .context("Choose files from the current workspace")?;
    let cap = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let handle = cap.open(name)?;
    let meta = handle.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        "File size exceeds limit"
    );
    let mut bytes = Vec::new();
    handle.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "File size exceeds limit");
    Ok(bytes)
}
fn check_layout(source: &str) -> Result<()> {
    static BLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<!--.*?-->|<style\b[^>]*>(.*?)</style\s*>|<[^>]+?\sstyle\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))|(?:\.\s*style\s*\.\s*[\w-]+|\.cssText)\s*=\s*["'\x60]([^"'\x60]*)"#).unwrap()
    });
    static UNIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?:d|l|s)?vh\b").unwrap()
    });
    static BODY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[\s,}>])(?:html|body|:root)\s*(?:,[^{]*)?\{([^}]*)").unwrap()
    });
    static FULL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:min-)?height\s*:\s*100(?:\.0+)?\s*%").unwrap());
    static COMMENTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)/\*.*?\*/|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'"#).unwrap()
    });
    for block in BLOCK.captures_iter(source) {
        for css in block.iter().skip(1).flatten() {
            let css = COMMENTS.replace_all(css.as_str(), " ");
            ensure!(
                !UNIT.is_match(&css),
                "Avoid viewport height units in an inline page"
            );
            let tag = block[0]
                .get(..6.min(block[0].len()))
                .unwrap_or("")
                .to_ascii_lowercase();
            ensure!(
                !((tag.starts_with("<body") || tag.starts_with("<html")) && FULL.is_match(&css))
                    && !BODY.captures_iter(&css).any(|c| FULL.is_match(&c[1])),
                "Set the page height from content"
            );
        }
    }
    Ok(())
}
fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a") {
        return Some("image/gif");
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some("image/webp");
    }
    if bytes.get(4..12) == Some(b"ftypavif") {
        return Some("image/avif");
    }
    if bytes.starts_with(b"BM") {
        return Some("image/bmp");
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some("image/x-icon");
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let head = text.trim_start_matches(['\u{feff}', ' ', '\r', '\n', '\t']);
        if head.starts_with("<svg") || head.starts_with("<?xml") && head.contains("<svg") {
            return Some("image/svg+xml");
        }
    }
    None
}
pub(super) struct Source {
    pub html: String,
    pub missing: Vec<String>,
}

pub(super) fn prepare(cwd: &Path, profile: &Path, input: &Value, full: bool) -> Result<Source> {
    let source = match (input["path"].as_str(), input["html"].as_str()) {
        (None, Some(html)) => html.to_string(),
        (Some(path), None) => {
            ensure!(full, "Only full-access threads may pass a path");
            String::from_utf8(read(cwd, profile, Path::new(path), PAGE_LIMIT)?)?
        }
        _ => bail!("Pass exactly one of html or path"),
    };
    ensure!(
        !source.trim().is_empty() && source.len() <= PAGE_LIMIT,
        "HTML must be non-empty and at most 25 MiB"
    );
    check_layout(&source)?;
    static IMAGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:["'\x60]|url\(\s*)((?:/|[a-z]:[\\/])[^"'\x60\r\n()<>]*?\.(?:png|jpe?g|webp|gif|avif|bmp|ico|svg))(?:#[^"'\x60\r\n()<>]*)?(?:["'\x60]|\s*\))"#).unwrap()
    });
    let mut html = String::new();
    let mut missing = Vec::new();
    let mut last = 0;
    let mut bytes = 0;
    for (i, m) in IMAGE.captures_iter(&source).enumerate() {
        let raw = m.get(1).unwrap();
        let file = raw.as_str();
        if file.starts_with("//") {
            continue;
        }
        ensure!(
            i < 256 && file.len() <= 4096,
            "Too many local image references"
        );
        ensure!(full, "Only full-access threads may reference local images");
        let mut path = PathBuf::from(file);
        if !path.exists()
            && let Ok(url) = Url::parse(&format!("file://{file}"))
            && let Ok(decoded) = url.to_file_path()
        {
            path = decoded;
        }
        if !path.exists() {
            missing.push(file.into());
            continue;
        }
        let content = read(cwd, profile, &path, IMAGE_LIMIT)?;
        let kind = mime(&content).context("Expected a supported local image")?;
        bytes += content.len().div_ceil(3) * 4;
        ensure!(
            bytes <= PAGE_LIMIT,
            "HTML with embedded images exceeds 25 MiB"
        );
        html.push_str(&source[last..raw.start()]);
        html.push_str("data:");
        html.push_str(kind);
        html.push_str(";base64,");
        STANDARD.encode_string(content, &mut html);
        last = raw.end();
    }
    html.push_str(&source[last..]);
    ensure!(
        html.len() <= PAGE_LIMIT,
        "HTML with embedded images exceeds 25 MiB"
    );
    Ok(Source { html, missing })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn figures_and_text_are_not_page_dimensions() {
        assert!(
            check_layout("<p>height:100% or 100vh</p><style>p{height:100%}/*5vh*/</style>").is_ok()
        );
        for markup in [
            "<body style='height: 100%'>",
            "<style>body { min-height:100%}</style>",
            "<style>div{height:50dvh}</style>",
            "<p style=\"height: .5vh\">",
        ] {
            assert!(check_layout(markup).is_err(), "{markup}");
        }
    }
    #[test]
    fn local_images_are_scoped_and_verified() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = folder.path();
        let inside = root.join("user");
        std::fs::create_dir(&inside)?;
        let file = root.join("photo.svg");
        let figure = json!({"html":format!("<img src='{}'>",file.display())});
        std::fs::write(&file, "secret")?;
        assert!(prepare(root, &inside, &figure, true).is_err());
        std::fs::write(&file, "<svg></svg>")?;
        assert!(prepare(root, &inside, &figure, false).is_err());
        assert!(prepare(&inside, &inside, &figure, true).is_err());
        assert!(
            prepare(root, &inside, &figure, true)?
                .html
                .contains("image/svg+xml;base64")
        );
        Ok(())
    }
}
