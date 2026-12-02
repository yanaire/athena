use super::{
    field, io, sha, source_key, valid_id, Artifact, BufferedManuscriptVersion, Builder, Tree,
};
use crate::{
    migration::{pi_archive, pi_tree},
    publication::{self, Publication},
    Result,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::ErrorKind,
    path::{Path, PathBuf},
};

const TREE_LIMIT: usize = 32 * 1024 * 1024;
const FILE_LIMIT: usize = 16 * 1024 * 1024;
const ANALYSIS_LIMIT: usize = 1024 * 1024;
const ASSET_ROOTS: &[&str] = &[
    "artifacts",
    "attachments",
    "files",
    "uploads",
    "projects",
    "manuscripts",
    "analysis-files",
];
const TREE_ROOTS: &[&str] = &["sessions", "agents", "pi"];

impl Builder<'_> {
    fn external_file(
        &mut self,
        key: &str,
        path: &Path,
        limit: usize,
    ) -> Result<std::result::Result<(String, Vec<u8>), &'static str>> {
        let observed = self
            .source
            .file(path)
            .and_then(|file| io::bounded_file(file, limit));
        let observation = source_key(&[key, &path.to_string_lossy()]);
        match observed {
            Ok(bytes) => {
                self.external_bytes = self
                    .external_bytes
                    .checked_add(bytes.len())
                    .ok_or_else(super::limit)?;
                if self.external_bytes > super::MAX_EXTERNAL_BYTES {
                    return Err(super::limit());
                }
                let digest = sha(&bytes);
                self.external.insert(observation, digest.clone());
                Ok(Ok((digest, bytes)))
            }
            Err(error) => {
                let reason = if error.kind() == ErrorKind::NotFound {
                    "missing_referenced_file"
                } else {
                    "unsafe_or_unreadable_file"
                };
                self.external.insert(observation, reason.into());
                Ok(Err(reason))
            }
        }
    }

    pub(super) fn tree(&mut self, id: &str, project: &str, value: &Value, raw: &str) -> Result<()> {
        let Some(file) = field(
            value,
            &["sessionFile", "session_file", "treePath", "tree_path"],
        ) else {
            return Ok(());
        };
        let result = self.tree_candidate(id, project, value, file)?;
        if let Err(reason) = result {
            self.warnings
                .insert("One or more Pi session backups require review.".into());
            self.archive("pi_tree", id, reason, raw, Some(value));
        }
        Ok(())
    }

    fn tree_candidate(
        &mut self,
        id: &str,
        project: &str,
        value: &Value,
        file: &str,
    ) -> Result<std::result::Result<(), &'static str>> {
        let Some(path) = self
            .source
            .relative(file, TREE_ROOTS)
            .filter(|path| path.extension().is_some_and(|suffix| suffix == "jsonl"))
        else {
            return Ok(Err("unsafe_session_path"));
        };
        self.tree_paths.insert(path.clone());
        if let Some(dir) = field(value, &["sessionDir", "session_dir"]) {
            if !self
                .source
                .relative(dir, TREE_ROOTS)
                .is_some_and(|dir| path.starts_with(&dir) && path != dir)
            {
                return Ok(Err("invalid_session_directory"));
            }
        }
        let key = source_key(&["tree", project, id]);
        let (sha256, bytes) = match self.external_file(&key, &path, TREE_LIMIT)? {
            Ok(value) => value,
            Err(reason) => return Ok(Err(reason)),
        };
        if field(
            value,
            &[
                "sessionSha256",
                "session_sha256",
                "treeSha256",
                "tree_sha256",
            ],
        )
        .is_some_and(|expected| !sha256.eq_ignore_ascii_case(expected))
        {
            return Ok(Err("session_digest_mismatch"));
        }
        Ok(self.store_tree(id, project, key, sha256, bytes))
    }

    fn store_tree(
        &mut self,
        id: &str,
        project: &str,
        key: String,
        sha256: String,
        bytes: Vec<u8>,
    ) -> std::result::Result<(), &'static str> {
        let receipt = match pi_tree::inspect(&bytes, &sha256) {
            Ok(receipt) if receipt.session_id == id => receipt,
            _ => return Err("invalid_pi_v3_tree"),
        };
        if self.tree_ids.contains(&(project.into(), id.into())) {
            let matches = self
                .data
                .trees
                .iter()
                .any(|tree| tree.source_key == key && tree.receipt.sha256 == sha256);
            return if matches {
                Ok(())
            } else {
                Err("conflicting_pi_tree")
            };
        }
        let branches = match pi_archive::check_projection(&receipt, &bytes) {
            Ok(count) => count,
            Err(_) => return Err("unsupported_pi_projection"),
        };
        self.tree_ids.insert((project.into(), id.into()));
        self.data.plan.counts.branches += branches;
        self.data.trees.push(Tree {
            source_key: key,
            id: id.into(),
            project: project.into(),
            receipt,
            bytes,
        });
        Ok(())
    }

    pub(super) fn discover_trees(&mut self) -> Result<()> {
        for path in self.source.session_paths()? {
            if self.tree_paths.contains(&path)
                || !path
                    .to_str()
                    .is_some_and(|name| self.source.relative(name, TREE_ROOTS).is_some())
            {
                continue;
            }
            let path_key = source_key(&["discovered_pi_tree", &path.to_string_lossy()]);
            let (digest, bytes) = match self.external_file(&path_key, &path, TREE_LIMIT)? {
                Ok(value) => value,
                Err(reason) => {
                    self.archive("pi_tree", &path_key, reason, "", None);
                    continue;
                }
            };
            let header = bytes
                .split(|&byte| byte == b'\n')
                .next()
                .and_then(|line| serde_json::from_slice::<Value>(line).ok());
            let scope = header.as_ref().and_then(|header| {
                let id = header["id"].as_str()?;
                Some((id, self.sessions.get(id)?.clone()))
            });
            let reason = if let Some((id, project)) = scope {
                let key = source_key(&["tree", &project, id]);
                self.store_tree(id, &project, key, digest.clone(), bytes)
                    .err()
            } else {
                Some("unowned_pi_tree")
            };
            if let Some(reason) = reason {
                self.warnings
                    .insert("One or more Pi session backups require review.".into());
                self.archive("pi_tree", &path_key, reason, &digest, None);
                if let Some(archive) = self.data.archives.last_mut() {
                    archive.source_sha256 = digest;
                }
            }
        }
        Ok(())
    }

    pub(super) fn file_record(
        &mut self,
        kind: &str,
        id: &str,
        project: &str,
        session: &str,
        value: &Value,
        raw: &str,
    ) -> Result<()> {
        let body = if kind == "artifact" && value["file"].is_object() {
            &value["file"]
        } else {
            value
        };
        let key = source_key(&[kind, project, session, id]);
        let path = match field(
            body,
            &[
                "relativePath",
                "relative_path",
                "path",
                "filePath",
                "file_path",
            ],
        ) {
            Some(path) => self.source.relative(path, ASSET_ROOTS),
            None if kind == "artifact" => analysis_path(value, body, id, project, session),
            None => None,
        };
        let matching_scope = [("id", id), ("projectId", project), ("sessionId", session)]
            .iter()
            .all(|(field, expected)| {
                body[*field]
                    .as_str()
                    .is_none_or(|actual| actual == *expected)
            });
        let reason = if !matching_scope {
            Some("invalid_file_scope")
        } else if let Some(path) = path.filter(|path| {
            !path.starts_with("projects")
                || (valid_segment(project) && path.starts_with(Path::new("projects").join(project)))
        }) {
            let size_limit = if body["kind"] == "analysis" {
                ANALYSIS_LIMIT
            } else {
                FILE_LIMIT
            };
            if expected(body, size_limit).is_some() {
                match self.external_file(&key, &path, size_limit)? {
                    Ok((_, bytes)) => self
                        .artifact(key, project, Some(session), body, bytes)
                        .err(),
                    Err(reason) => Some(reason),
                }
            } else {
                Some("invalid_file_receipt")
            }
        } else {
            Some("unsafe_or_unresolved_file_path")
        };
        if let Some(reason) = reason {
            self.warnings
                .insert("One or more artifact or file receipts could not be verified.".into());
            self.archive(kind, id, reason, raw, Some(value));
        } else {
            self.archive(kind, id, "verified_file_receipt", raw, Some(value));
        }
        Ok(())
    }

    pub(super) fn manuscript(
        &mut self,
        key: &str,
        project: &str,
        kind: &str,
        item_id: Option<&str>,
        value: &Value,
        raw: &str,
    ) {
        if matches!(kind, "paper" | "doc") {
            if let Some(doc_id) = value["id"]
                .as_str()
                .or(item_id)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                if let Some(versions) = value["versions"].as_array() {
                    let order = versions
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    self.manuscript_docs
                        .insert((project.into(), doc_id.into()), order);
                }
            }
        } else if kind == "version" || kind == "export" {
            let source = source_key(&["artifact", key]);
            let result = if kind == "version" {
                self.manuscript_version(source, project, value)
            } else {
                self.manuscript_export(source, project, value)
            };
            if let Err(reason) = result {
                self.warnings
                    .insert("One or more manuscript editions could not be verified.".into());
                self.archive("manuscript", key, reason, raw, Some(value));
                return;
            }
        }
        self.archive(
            "manuscript",
            key,
            "historical_manuscript_record",
            raw,
            Some(value),
        );
    }

    pub(super) fn library(
        &mut self,
        key: &str,
        project: &str,
        value: &Value,
        raw: &str,
    ) -> Result<()> {
        for (index, entry) in value.as_array().into_iter().flatten().enumerate() {
            let file = &entry["original"];
            let Some((name, expected)) = file["file"].as_str().zip(file["sha256"].as_str()) else {
                continue;
            };
            if Path::new(project).components().count() != 1
                || !valid_segment(project)
                || !valid_segment(name)
                || expected.len() != 64
                || !expected.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                continue;
            }
            let relative = Path::new("projects")
                .join(project)
                .join("Athena Library")
                .join(project)
                .join(name);
            let artifact_key = source_key(&["library", key, &index.to_string()]);
            let loaded = self.external_file(&artifact_key, &relative, 8 * 1024 * 1024)?;
            let accepted = match loaded {
                Ok((digest, bytes)) if digest.eq_ignore_ascii_case(expected) => {
                    let (name, mime) = if name.ends_with(".pdf") {
                        ("library-source.pdf", "application/pdf")
                    } else if name.ends_with(".xml") {
                        ("library-source.txt", "text/plain")
                    } else {
                        continue;
                    };
                    let receipt = serde_json::json!({
                        "name": name, "mimeType": mime, "sha256": expected, "bytes": bytes.len()
                    });
                    self.artifact(artifact_key, project, None, &receipt, bytes)
                        .is_ok()
                }
                _ => false,
            };
            if !accepted {
                self.warnings
                    .insert("One or more project library originals require review.".into());
            }
        }
        self.archive(
            "project_library",
            key,
            "historical_library_record",
            raw,
            Some(value),
        );
        Ok(())
    }

    fn manuscript_version(
        &mut self,
        key: String,
        project: &str,
        value: &Value,
    ) -> std::result::Result<(), &'static str> {
        let content = value["text"]
            .as_str()
            .filter(|text| text.len() <= FILE_LIMIT)
            .ok_or("invalid_manuscript_edition")?;
        let doc_id = value["documentId"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let name = doc_id
            .map(|id| format!("manuscript-{}.md", &sha(id.as_bytes())[..12]))
            .unwrap_or_else(|| "manuscript.md".to_string());
        let receipt = serde_json::json!({
            "name": name, "mimeType": "text/markdown",
            "sha256": value["sha256"], "bytes": content.len(),
        });
        let artifact =
            self.build_artifact(key, project, None, &receipt, content.as_bytes().to_vec())?;
        self.manuscript_versions
            .entry((project.into(), doc_id.unwrap_or_default().into()))
            .or_default()
            .push(BufferedManuscriptVersion {
                version: value["version"].as_str().map(str::to_owned),
                base_version: value["baseVersion"].as_str().map(str::to_owned),
                created_at_epoch: value["createdAt"].as_i64(),
                created_at_text: value["createdAt"].as_str().map(str::to_owned),
                artifact,
            });
        Ok(())
    }

    fn manuscript_export(
        &mut self,
        key: String,
        project: &str,
        value: &Value,
    ) -> std::result::Result<(), &'static str> {
        let session = value["sessionId"]
            .as_str()
            .filter(|session| self.scoped_session(session, project))
            .ok_or("invalid_manuscript_scope")?;
        let (_, size) = expected(value, FILE_LIMIT).ok_or("invalid_file_receipt")?;
        let content = value["content"]
            .as_str()
            .ok_or("invalid_manuscript_edition")?;
        let bytes = if value["encoding"] == "base64" {
            decode_base64(content, size).ok_or("invalid_manuscript_encoding")?
        } else if content.len() == size && value["encoding"].is_null() {
            content.as_bytes().to_vec()
        } else {
            return Err("invalid_manuscript_encoding");
        };
        self.artifact(key, project, Some(session), value, bytes)
    }

    fn build_artifact(
        &self,
        key: String,
        project: &str,
        session: Option<&str>,
        value: &Value,
        bytes: Vec<u8>,
    ) -> std::result::Result<Artifact, &'static str> {
        let (expected_sha, size) = expected(value, FILE_LIMIT).ok_or("invalid_file_receipt")?;
        let digest = sha(&bytes);
        if size != bytes.len() || !digest.eq_ignore_ascii_case(expected_sha) {
            return Err("file_digest_mismatch");
        }
        let name = field(value, &["name", "fileName", "filename"]).ok_or("invalid_file_receipt")?;
        let content_type = field(
            value,
            &["mimeType", "contentType", "media_type", "content_type"],
        )
        .ok_or("invalid_file_receipt")?;
        if super::redact_credentials(name) != name {
            return Err("unsafe_file_name");
        }
        verify_content(name, content_type, &bytes)?;
        publication::validate(&Publication {
            name,
            media_type: content_type,
            bytes: &bytes,
        })
        .map_err(|_| "unsupported_file_format")?;
        Ok(Artifact {
            source_key: key,
            project: project.into(),
            session: session.map(str::to_owned),
            name: name.into(),
            content_type: content_type.into(),
            sha256: digest,
            bytes,
        })
    }

    fn artifact(
        &mut self,
        key: String,
        project: &str,
        session: Option<&str>,
        value: &Value,
        bytes: Vec<u8>,
    ) -> std::result::Result<(), &'static str> {
        let artifact = self.build_artifact(key, project, session, value, bytes)?;
        self.data.artifacts.push(artifact);
        Ok(())
    }
}

pub(super) fn order_manuscript_versions(
    mut entries: Vec<BufferedManuscriptVersion>,
    doc_order: Option<&[String]>,
) -> Vec<Artifact> {
    entries.sort_by(|a, b| {
        a.created_at_epoch
            .cmp(&b.created_at_epoch)
            .then_with(|| a.created_at_text.cmp(&b.created_at_text))
            .then_with(|| a.artifact.source_key.cmp(&b.artifact.source_key))
    });
    let (mut ordered, mut remaining) = if let Some(order) = doc_order.filter(|o| !o.is_empty()) {
        let rank: HashMap<&str, usize> = order
            .iter()
            .enumerate()
            .map(|(index, version)| (version.as_str(), index))
            .collect();
        let (mut known, rest): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| {
            entry
                .version
                .as_deref()
                .is_some_and(|v| rank.contains_key(v))
        });
        known.sort_by_key(|entry| rank[entry.version.as_deref().unwrap()]);
        (known, rest)
    } else {
        (Vec::new(), entries)
    };
    let mut emitted: HashSet<String> = ordered
        .iter()
        .filter_map(|entry| entry.version.clone())
        .collect();
    while !remaining.is_empty() {
        let ready = remaining
            .iter()
            .position(|entry| match entry.base_version.as_deref() {
                None => true,
                Some(base) => {
                    emitted.contains(base)
                        || !remaining
                            .iter()
                            .any(|other| other.version.as_deref() == Some(base))
                }
            })
            .unwrap_or(0);
        let next = remaining.remove(ready);
        if let Some(version) = next.version.clone() {
            emitted.insert(version);
        }
        ordered.push(next);
    }
    ordered.into_iter().map(|entry| entry.artifact).collect()
}

fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !matches!(segment, "." | "..")
        && !segment.contains(['/', '\\', ':'])
        && !segment.ends_with([' ', '.'])
        && valid_id(segment)
}

fn expected(value: &Value, limit: usize) -> Option<(&str, usize)> {
    let digest = field(value, &["sha256", "digest"])?;
    let size = value["bytes"].as_u64().or(value["size"].as_u64())?;
    let size = usize::try_from(size).ok()?;
    (size <= limit && digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some((digest, size))
}

fn analysis_path(
    row: &Value,
    file: &Value,
    id: &str,
    project: &str,
    session: &str,
) -> Option<PathBuf> {
    let (digest, bytes) = expected(file, ANALYSIS_LIMIT)?;
    let task = file["taskId"].as_str().filter(|value| valid_id(value))?;
    let attempt = file["attemptId"].as_str().filter(|value| valid_id(value))?;
    let version = file["versionId"].as_str().filter(|value| valid_id(value))?;
    let name = file["name"].as_str()?;
    if row["status"] != "ready"
        || file["kind"] != "analysis"
        || file["id"] != id
        || file["projectId"] != project
        || file["sessionId"] != session
        || row["taskId"] != task
        || row["processId"] != attempt
        || row["version"] != version
    {
        return None;
    }
    let scope = serde_json::to_vec(&(project, session, task)).ok()?;
    let receipt = serde_json::to_vec(&(
        attempt,
        id,
        version,
        name,
        file["mimeType"].as_str()?,
        bytes,
        digest,
    ))
    .ok()?;
    Some(
        Path::new("analysis-files")
            .join(sha(&scope))
            .join("versions")
            .join(sha(&receipt)),
    )
}

fn verify_content(
    name: &str,
    content_type: &str,
    bytes: &[u8],
) -> std::result::Result<(), &'static str> {
    let suffix = name
        .rsplit_once('.')
        .map(|(_, suffix)| suffix.to_ascii_lowercase());
    match (suffix.as_deref(), content_type) {
        (Some("pdf"), "application/pdf") if bytes.starts_with(b"%PDF-") => Ok(()),
        (Some("png"), "image/png") if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => Ok(()),
        (Some("csv"), "text/csv")
        | (Some("json"), "application/json")
        | (Some("txt"), "text/plain")
        | (Some("md"), "text/markdown")
        | (Some("tex"), "application/x-tex")
        | (Some("bib"), "application/x-bibtex") => {
            let text = std::str::from_utf8(bytes).map_err(|_| "invalid_file_encoding")?;
            if text.contains('\0') {
                return Err("invalid_file_encoding");
            }
            if content_type == "application/json" {
                serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}'))
                    .map_err(|_| "invalid_file_encoding")?;
            }
            Ok(())
        }
        _ => Err("unsupported_file_format"),
    }
}

fn decode_base64(encoded: &str, expected: usize) -> Option<Vec<u8>> {
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    if encoded.len() != expected.div_ceil(3).checked_mul(4)? {
        return None;
    }
    let mut bytes = Vec::with_capacity(expected);
    let (chunks, _) = encoded.as_bytes().as_chunks::<4>();
    for chunk in chunks {
        let a = digit(chunk[0])?;
        let b = digit(chunk[1])?;
        bytes.push((a << 2) | (b >> 4));
        match expected.checked_sub(bytes.len())? {
            0 if chunk[2..] == *b"==" && b & 15 == 0 => {}
            0 => return None,
            remaining => {
                let c = digit(chunk[2])?;
                bytes.push((b << 4) | (c >> 2));
                if remaining == 1 {
                    if chunk[3] != b'=' || c & 3 != 0 {
                        return None;
                    }
                } else {
                    bytes.push((c << 6) | digit(chunk[3])?);
                }
            }
        }
    }
    (bytes.len() == expected).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::decode_base64;

    #[test]
    fn base64_requires_expected_size_and_canonical_padding() {
        assert_eq!(
            decode_base64("YWJjZA==", 4).as_deref(),
            Some(b"abcd".as_slice())
        );
        assert_eq!(decode_base64("YWI=", 2).as_deref(), Some(b"ab".as_slice()));
        assert_eq!(decode_base64("YWJ=", 2), None);
        assert_eq!(decode_base64("YR==", 1), None);
        assert_eq!(decode_base64("YWJj", 2), None);
        assert_eq!(decode_base64("YQ==YQ==", 4), None);
    }
}
