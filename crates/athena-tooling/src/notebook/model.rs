use crate::digest;
use athena_core::{
    surface::VerificationLevel,
    v040::{ArtifactRef, NotebookRef},
    EngineError,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

pub(crate) fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::new("invalid_notebook", message)
}

pub(crate) fn decode<T: DeserializeOwned>(value: Value) -> Result<T, EngineError> {
    serde_json::from_value(value).map_err(|e| invalid(e.to_string()))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    pub python_version: String,
    pub package_versions: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellKind {
    Markdown,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdout,
    Stderr,
    Result,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub columns: Vec<Value>,
    pub index: Vec<Value>,
    pub data: Vec<Vec<Value>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CellOutput {
    Text {
        stream: Stream,
        text: String,
        sha256: String,
    },
    Error {
        name: String,
        message: String,
        traceback: Vec<String>,
        sha256: String,
    },
    TableJson {
        table: Table,
        sha256: String,
    },
    ImagePngBase64 {
        data: String,
        sha256: String,
    },
}

impl CellOutput {
    pub fn sha256(&self) -> &str {
        match self {
            Self::Text { sha256, .. }
            | Self::Error { sha256, .. }
            | Self::TableJson { sha256, .. }
            | Self::ImagePngBase64 { sha256, .. } => sha256,
        }
    }

    pub fn artifact_bytes(&self) -> Result<Vec<u8>, EngineError> {
        match self {
            Self::Text { text, .. } => Ok(text.as_bytes().to_vec()),
            Self::Error {
                name,
                message,
                traceback,
                ..
            } => Ok(json!([name, message, traceback]).to_string().into_bytes()),
            Self::TableJson { table, .. } => {
                if table.index.len() != table.data.len()
                    || table
                        .data
                        .iter()
                        .any(|row| row.len() != table.columns.len())
                {
                    return Err(invalid("Inconsistent DataFrame dimensions."));
                }
                serde_json::to_vec(table).map_err(|e| invalid(e.to_string()))
            }
            Self::ImagePngBase64 { data, .. } => png_bytes(data),
        }
    }

    pub(crate) fn seal(mut self) -> Result<Self, EngineError> {
        let hash = digest(&self.artifact_bytes()?);
        match &mut self {
            Self::Text { sha256, .. }
            | Self::Error { sha256, .. }
            | Self::TableJson { sha256, .. }
            | Self::ImagePngBase64 { sha256, .. } => *sha256 = hash,
        }
        Ok(self)
    }

    fn media_type(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text/plain",
            Self::ImagePngBase64 { .. } => "image/png",
            Self::Error { .. } | Self::TableJson { .. } => "application/json",
        }
    }
}

// Decode the original PNG bytes without re-encoding the image or changing its digest.
fn png_bytes(data: &str) -> Result<Vec<u8>, EngineError> {
    let bad = || invalid("Invalid base64 PNG.");
    fn digit(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let (chunks, extra) = data.as_bytes().as_chunks::<4>();
    if !extra.is_empty() {
        return Err(bad());
    }
    let mut bytes = Vec::with_capacity(chunks.len() * 3);
    for (i, &[a, b, c, d]) in chunks.iter().enumerate() {
        let a = digit(a).ok_or_else(bad)?;
        let b = digit(b).ok_or_else(bad)?;
        bytes.push(a << 2 | b >> 4);
        let last = i + 1 == chunks.len();
        if last && c == b'=' && d == b'=' && b & 15 == 0 {
            break;
        }
        let c = digit(c).ok_or_else(bad)?;
        bytes.push(b << 4 | c >> 2);
        if last && d == b'=' && c & 3 == 0 {
            break;
        }
        bytes.push(c << 6 | digit(d).ok_or_else(bad)?);
    }
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(bad());
    }
    Ok(bytes)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotebookCell {
    pub cell_id: String,
    pub cell_version: u64,
    pub kind: CellKind,
    pub source: String,
    pub execution_count: Option<u64>,
    pub outputs: Vec<CellOutput>,
    pub artifact_refs: Vec<ArtifactRef>,
}

impl NotebookCell {
    pub fn new(id: &str, kind: CellKind, source: &str) -> Self {
        Self {
            cell_id: id.into(),
            cell_version: 1,
            kind,
            source: source.into(),
            execution_count: None,
            outputs: vec![],
            artifact_refs: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExecutionStep {
    pub cell_id: String,
    pub cell_version: u64,
    pub execution_count: u64,
    pub dataset_digest: String,
    pub output_artifact_digests: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReproducibilityRecord {
    pub python_version: String,
    pub package_versions: BTreeMap<String, String>,
    pub seed: u32,
    pub dataset_digest: String,
    pub cell_execution_order: Vec<ExecutionStep>,
    pub output_artifact_digests: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotebookVersion {
    pub version: u64,
    pub cells: Vec<NotebookCell>,
    pub dataset_refs: Vec<ArtifactRef>,
    pub reproducibility: ReproducibilityRecord,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotebookDocument {
    pub schema_version: u16,
    pub notebook_id: String,
    pub project_id: String,
    #[serde(flatten)]
    pub current: NotebookVersion,
    pub history: Vec<NotebookVersion>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CellExecution {
    pub execution_count: u64,
    pub outputs: Vec<CellOutput>,
    pub environment: Environment,
    pub seed: u32,
}

impl NotebookDocument {
    pub fn new(project_id: &str, notebook_id: &str, cells: Vec<NotebookCell>) -> Self {
        Self {
            schema_version: 1,
            notebook_id: notebook_id.into(),
            project_id: project_id.into(),
            current: NotebookVersion {
                version: 1,
                cells,
                dataset_refs: vec![],
                reproducibility: Default::default(),
            },
            history: vec![],
        }
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.schema_version != 1
            || self.notebook_id.trim().is_empty()
            || self.project_id.trim().is_empty()
        {
            return Err(invalid("Invalid notebook identity or schema."));
        }
        let mut prior = 0;
        for edition in self.history.iter().chain([&self.current]) {
            if edition.version <= prior {
                return Err(invalid("Notebook versions must increase."));
            }
            prior = edition.version;
            let mut ids = HashSet::new();
            for cell in &edition.cells {
                if cell.cell_id.is_empty()
                    || cell.cell_id.len() > 64
                    || !cell
                        .cell_id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                    || !ids.insert(&cell.cell_id)
                    || cell.cell_version == 0
                    || (cell.kind == CellKind::Markdown
                        && (!cell.outputs.is_empty() || cell.execution_count.is_some()))
                {
                    return Err(invalid("Invalid cell identity, version or kind."));
                }
                for output in &cell.outputs {
                    if digest(&output.artifact_bytes()?) != output.sha256() {
                        return Err(invalid("Output digest mismatch."));
                    }
                }
            }
            for pin in edition
                .dataset_refs
                .iter()
                .chain(edition.cells.iter().flat_map(|c| &c.artifact_refs))
            {
                pin.validate()?;
                if pin.project_id != self.project_id {
                    return Err(invalid("Foreign artifact reference."));
                }
            }
        }
        Ok(())
    }

    pub fn notebook_ref(&self) -> Result<NotebookRef, EngineError> {
        self.validate()?;
        Ok(NotebookRef {
            project_id: self.project_id.clone(),
            notebook_id: self.notebook_id.clone(),
            version: self.current.version,
            sha256: digest(&serde_json::to_vec(self).map_err(|e| invalid(e.to_string()))?),
            kernel_id: None,
        })
    }

    pub fn snapshot(&mut self) -> Result<(), EngineError> {
        let next = self
            .current
            .version
            .checked_add(1)
            .ok_or_else(|| invalid("Version exhausted."))?;
        self.history.push(self.current.clone());
        self.current.version = next;
        Ok(())
    }

    /// Apply a previewed edit only to the same source revision.
    pub fn apply_code_patch(
        &mut self,
        id: &str,
        expected_version: u64,
        source: String,
    ) -> Result<(), EngineError> {
        self.replace_cell_source(id, expected_version, source, Some(CellKind::Code))
    }

    pub fn edit_cell_source(
        &mut self,
        id: &str,
        expected_version: u64,
        source: String,
    ) -> Result<(), EngineError> {
        self.replace_cell_source(id, expected_version, source, None)
    }

    fn replace_cell_source(
        &mut self,
        id: &str,
        expected_version: u64,
        source: String,
        kind: Option<CellKind>,
    ) -> Result<(), EngineError> {
        self.validate()?;
        let idx = self
            .current
            .cells
            .iter()
            .position(|c| {
                c.cell_id == id
                    && c.cell_version == expected_version
                    && kind.is_none_or(|kind| c.kind == kind)
            })
            .ok_or_else(|| {
                invalid(if kind.is_some() {
                    "Stale or invalid code patch."
                } else {
                    "Stale or unknown notebook cell."
                })
            })?;
        let next = expected_version
            .checked_add(1)
            .ok_or_else(|| invalid("Cell version exhausted."))?;
        self.snapshot()?;
        let cell = &mut self.current.cells[idx];
        cell.source = source;
        cell.cell_version = next;
        if cell.kind == CellKind::Code {
            cell.execution_count = None;
            cell.outputs.clear();
            cell.artifact_refs.clear();
        }
        Ok(())
    }

    pub fn record_execution(&mut self, id: &str, run: CellExecution) -> Result<(), EngineError> {
        self.validate()?;
        let idx = self
            .current
            .cells
            .iter()
            .position(|c| c.cell_id == id && c.kind == CellKind::Code)
            .ok_or_else(|| invalid("Expected a code cell."))?;
        let version = self
            .current
            .version
            .checked_add(1)
            .ok_or_else(|| invalid("Version exhausted."))?;
        let pins: Vec<_> = run
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let bytes = o.artifact_bytes()?;
                if digest(&bytes) != o.sha256() {
                    return Err(invalid("Output digest mismatch."));
                }
                Ok(ArtifactRef {
                    project_id: self.project_id.clone(),
                    artifact_id: format!("{}/{id}/output-{i}", self.notebook_id),
                    version,
                    sha256: o.sha256().into(),
                    media_type: o.media_type().into(),
                    size_bytes: bytes.len() as u64,
                    verification_level: VerificationLevel::IntegrityVerified,
                })
            })
            .collect::<Result<_, EngineError>>()?;
        let datasets: Vec<_> = self
            .current
            .dataset_refs
            .iter()
            .map(|a| &a.sha256)
            .collect();
        let dataset_digest = match datasets.as_slice() {
            [one] => (*one).clone(),
            _ => digest(json!(datasets).to_string().as_bytes()),
        };
        self.snapshot()?;
        let cell = &mut self.current.cells[idx];
        cell.outputs = run.outputs;
        cell.execution_count = Some(run.execution_count);
        cell.artifact_refs = pins;
        let hashes: Vec<_> = cell.outputs.iter().map(|o| o.sha256().to_owned()).collect();
        let repro = &mut self.current.reproducibility;
        // Count one starts a new kernel namespace. Earlier runs remain in history.
        if run.execution_count == 1 {
            repro.cell_execution_order.clear();
            repro.output_artifact_digests.clear();
        }
        repro.python_version = run.environment.python_version;
        repro.package_versions = run.environment.package_versions;
        repro.seed = run.seed;
        repro.dataset_digest = dataset_digest.clone();
        repro.output_artifact_digests.extend(hashes.iter().cloned());
        repro.cell_execution_order.push(ExecutionStep {
            cell_id: id.into(),
            cell_version: cell.cell_version,
            execution_count: run.execution_count,
            dataset_digest,
            output_artifact_digests: hashes,
        });
        Ok(())
    }

    pub fn to_ipynb(&self) -> Result<Value, EngineError> {
        self.validate()?;
        let cells:Vec<_>=self.current.cells.iter().map(|c| {
            let meta=json!({"athena":{"cell_version":c.cell_version,"artifact_refs":c.artifact_refs}});
            match c.kind {
                CellKind::Markdown => json!({"id":c.cell_id,"cell_type":"markdown","metadata":meta,"source":c.source}),
                CellKind::Code => json!({"id":c.cell_id,"cell_type":"code","metadata":meta,"source":c.source,
                    "execution_count":c.execution_count,"outputs":c.outputs.iter().map(|o| ipynb_output(o,c.execution_count)).collect::<Vec<_>>()})
            }
        }).collect();
        Ok(
            json!({"nbformat":4,"nbformat_minor":5,"metadata":{"athena":{
            "schema_version":1,"project_id":self.project_id,"notebook_id":self.notebook_id,"version":self.current.version,
            "dataset_refs":self.current.dataset_refs,"reproducibility":self.current.reproducibility,"history":self.history}},
            "cells":cells}),
        )
    }

    pub fn from_ipynb(
        value: &Value,
        project_id: &str,
        notebook_id: &str,
    ) -> Result<Self, EngineError> {
        if value["nbformat"] != 4 {
            return Err(invalid("Expected Jupyter nbformat 4."));
        }
        let mut doc = Self::new(project_id, notebook_id, vec![]);
        if let Some(m) = value["metadata"].get("athena") {
            if m["schema_version"] != 1
                || m["project_id"] != project_id
                || m["notebook_id"] != notebook_id
            {
                return Err(invalid(
                    "Notebook metadata has a different identity or schema.",
                ));
            }
            doc.current.version = decode(m["version"].clone())?;
            doc.current.dataset_refs = decode(m["dataset_refs"].clone())?;
            doc.current.reproducibility = decode(m["reproducibility"].clone())?;
            doc.history = decode(m["history"].clone())?;
        }
        for (i, c) in value["cells"]
            .as_array()
            .ok_or_else(|| invalid("Missing notebook cells."))?
            .iter()
            .enumerate()
        {
            let kind = decode(c["cell_type"].clone())?;
            let id = c
                .get("id")
                .map(|v| decode(v.clone()))
                .transpose()?
                .unwrap_or_else(|| format!("cell-{i}"));
            let mut cell = NotebookCell::new(&id, kind, &multiline(&c["source"])?);
            if let Some(m) = c["metadata"].get("athena") {
                cell.cell_version = decode(m["cell_version"].clone())?;
                cell.artifact_refs = decode(m["artifact_refs"].clone())?;
            }
            if kind == CellKind::Code {
                cell.execution_count = decode(c["execution_count"].clone())?;
                for o in c["outputs"]
                    .as_array()
                    .ok_or_else(|| invalid("Missing code outputs."))?
                {
                    cell.outputs.push(import_output(o)?.seal()?);
                }
            }
            doc.current.cells.push(cell);
        }
        doc.validate()?;
        Ok(doc)
    }
}

fn multiline(v: &Value) -> Result<String, EngineError> {
    if let Some(text) = v.as_str() {
        Ok(text.to_owned())
    } else {
        Ok(decode::<Vec<String>>(v.clone())?.concat())
    }
}

fn ipynb_output(o: &CellOutput, count: Option<u64>) -> Value {
    match o {
        CellOutput::Text {
            stream: Stream::Result,
            text,
            ..
        } => {
            json!({"output_type":"execute_result","execution_count":count,"data":{"text/plain":text},"metadata":{}})
        }
        CellOutput::Text { stream, text, .. } => {
            json!({"output_type":"stream","name":stream,"text":text})
        }
        CellOutput::Error {
            name,
            message,
            traceback,
            ..
        } => json!({"output_type":"error","ename":name,"evalue":message,"traceback":traceback}),
        CellOutput::TableJson { table, .. } => {
            json!({"output_type":"display_data","metadata":{},"data":{"application/json":table}})
        }
        CellOutput::ImagePngBase64 { data, .. } => {
            json!({"output_type":"display_data","metadata":{},"data":{"image/png":data}})
        }
    }
}

fn import_output(o: &Value) -> Result<CellOutput, EngineError> {
    let sha256 = String::new();
    let data = &o["data"];
    match o["output_type"].as_str() {
        Some("stream") => Ok(CellOutput::Text {
            stream: decode(o["name"].clone())?,
            text: multiline(&o["text"])?,
            sha256,
        }),
        Some("error") => Ok(CellOutput::Error {
            name: decode(o["ename"].clone())?,
            message: decode(o["evalue"].clone())?,
            traceback: decode(o["traceback"].clone())?,
            sha256,
        }),
        Some("display_data" | "execute_result") if data.get("image/png").is_some() => {
            Ok(CellOutput::ImagePngBase64 {
                data: multiline(&data["image/png"])?
                    .split_ascii_whitespace()
                    .collect(),
                sha256,
            })
        }
        Some("display_data" | "execute_result")
            if data["application/json"].get("data").is_some() =>
        {
            Ok(CellOutput::TableJson {
                table: decode(data["application/json"].clone())?,
                sha256,
            })
        }
        Some("display_data" | "execute_result") => Ok(CellOutput::Text {
            stream: Stream::Result,
            text: multiline(&data["text/plain"])?,
            sha256,
        }),
        _ => Err(invalid("Unsupported Jupyter output type.")),
    }
}
