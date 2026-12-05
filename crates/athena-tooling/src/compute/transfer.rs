//! Binary chunk protocol over the broker's authenticated transport.
#![forbid(unsafe_code)]

use super::ssh::SshTransport;
use super::{
    integrity, invalid, protocol, safe_component, scoped_argv, validate_relative, ComputeBroker,
    Result,
};
use athena_core::{surface::VerificationLevel, v040::ArtifactRef};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};
use tokio_util::sync::CancellationToken;

pub const MAX_CHUNK: usize = 256 * 1024;
pub const DEFAULT_MAX_TRANSFER_BYTES: u64 = 256 * 1024 * 1024;

fn default_max_transfer_bytes() -> u64 {
    DEFAULT_MAX_TRANSFER_BYTES
}

fn download_limit_error() -> athena_core::EngineError {
    athena_core::EngineError::new(
        "compute_download_limit",
        "Download exceeds the approved byte limit.",
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferCheckpoint {
    scope: String,
    project_id: String,
    remote_path: String,
    direction: Direction,
    chunk_size: usize,
    #[serde(default = "default_max_transfer_bytes")]
    max_total_bytes: u64,
    expected_sha256: String,
    offset: u64,
    prefix_sha256: String,
}

impl TransferCheckpoint {
    pub fn offset(&self) -> u64 {
        self.offset
    }
    pub fn prefix_sha256(&self) -> &str {
        &self.prefix_sha256
    }
    fn advance(&mut self, count: usize, hash: &Sha256) {
        self.offset += count as u64;
        self.prefix_sha256 = format!("{:x}", hash.clone().finalize());
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct TransferReceipt {
    pub artifact: ArtifactRef,
    pub direction: Direction,
    pub chunks: u64,
    pub target_id: String,
    pub origin: super::ComputeOrigin,
}

// All file operations are relative to a pinned directory descriptor. flock also covers
// retries that arrive while the original SSH request is still finishing remotely.
const FILE_PROTOCOL: &str = r#"
import fcntl, hashlib
def hash_prefix(file, count=None):
    h = hashlib.sha256()
    while count is None or count:
        block = file.read(262144 if count is None else min(262144, count))
        if not block:
            if count:
                raise ValueError()
            break
        h.update(block)
        if count is not None:
            count -= len(block)
    return h.hexdigest()

def action():
    op, name, pin, pos, extra = sys.argv[1:]
    pos = int(pos)
    parent = os.open('.', DIR)
    stage = '.athena-part-' + hashlib.sha256((name + ':' + pin).encode()).hexdigest()
    try:
        info = os.stat(name, dir_fd=parent, follow_symlinks=False)
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            raise ValueError()
    except FileNotFoundError:
        pass
    if op == 'read':
        with os.fdopen(regular(parent, name, os.O_RDONLY), 'rb') as f:
            f.seek(pos)
            data = f.read(int(extra))
            sys.stdout.buffer.write(hashlib.sha256(data).hexdigest().encode() + data)
        return
    if op == 'prefix':
        try:
            fd = regular(parent, stage if extra == 'stage' else name, os.O_RDONLY)
        except FileNotFoundError:
            if extra != 'stage':
                raise
            fd = regular(parent, name, os.O_RDONLY)
        with os.fdopen(fd, 'rb') as f:
            fcntl.flock(fd, fcntl.LOCK_SH)
            sys.stdout.write(hash_prefix(f, pos))
        return
    if op == 'seal':
        try:
            fd = regular(parent, stage, os.O_RDWR)
        except FileNotFoundError:
            # The previous seal may have committed before its reply was lost.
            if pos:
                with os.fdopen(regular(parent, name, os.O_RDONLY), 'rb') as f:
                    if os.fstat(f.fileno()).st_size != pos or hash_prefix(f) != pin:
                        raise ValueError()
                sys.stdout.write(pin)
                return
            fd = regular(parent, stage, os.O_CREAT | os.O_RDWR)
    elif op == 'append':
        fd = regular(parent, stage, os.O_CREAT | os.O_RDWR)
    else:
        raise ValueError()
    with os.fdopen(fd, 'r+b', buffering=0) as f:
        fcntl.flock(fd, fcntl.LOCK_EX)
        if not os.path.samestat(os.fstat(fd), os.stat(stage, dir_fd=parent, follow_symlinks=False)):
            raise ValueError()
        size = os.fstat(fd).st_size
        if op == 'seal':
            if size != pos or hash_prefix(f) != pin:
                raise ValueError()
            os.fsync(fd)
            os.replace(stage, name, src_dir_fd=parent, dst_dir_fd=parent)
            os.fsync(parent)
            sys.stdout.write(pin)
            return
        data = sys.stdin.buffer.read(262145)
        if len(data) > 262144 or hashlib.sha256(data).hexdigest() != extra or size < pos:
            raise ValueError()
        f.seek(pos)
        existing = f.read(len(data))
        if not data.startswith(existing):
            raise ValueError()
        if len(existing) < len(data):
            if f.write(data[len(existing):]) != len(data) - len(existing):
                raise OSError()
        os.fsync(fd)
        os.fsync(parent)
        f.seek(pos)
        digest = hashlib.sha256(f.read(len(data))).hexdigest()
        if digest != extra:
            raise ValueError()
        sys.stdout.write(digest)
"#;

fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn local_prefix(file: &mut File, offset: u64) -> Result<Sha256> {
    file.rewind().map_err(crate::io_error)?;
    let mut hash = Sha256::new();
    let count = std::io::copy(&mut file.take(offset), &mut hash).map_err(crate::io_error)?;
    if count != offset {
        return Err(integrity());
    }
    Ok(hash)
}

/// The local endpoint is an already-authorized file descriptor, never a remote-supplied path.
pub struct ChunkedTransferEngine<'a, T> {
    broker: &'a ComputeBroker<T>,
    project: &'a str,
    chunk_size: usize,
    max_download_bytes: u64,
}
impl<'a, T: SshTransport> ChunkedTransferEngine<'a, T> {
    pub fn new(broker: &'a ComputeBroker<T>, project: &'a str, chunk_size: usize) -> Result<Self> {
        if !safe_component(project)
            || project.starts_with(".athena-")
            || !(1..=MAX_CHUNK).contains(&chunk_size)
        {
            return Err(invalid());
        }
        Ok(Self {
            broker,
            project,
            chunk_size,
            max_download_bytes: DEFAULT_MAX_TRANSFER_BYTES,
        })
    }

    /// Set the caller-approved ceiling for new and resumed downloads.
    pub fn with_download_limit(mut self, max_total_bytes: u64) -> Self {
        self.max_download_bytes = max_total_bytes;
        self
    }

    pub fn begin(
        &self,
        direction: Direction,
        path: &str,
        expected_sha256: &str,
    ) -> Result<TransferCheckpoint> {
        validate_relative(path, false)?;
        if !valid_digest(expected_sha256) {
            return Err(invalid());
        }
        Ok(TransferCheckpoint {
            scope: self.broker.scope.clone(),
            project_id: self.project.into(),
            remote_path: path.into(),
            direction,
            chunk_size: self.chunk_size,
            max_total_bytes: self.max_download_bytes,
            expected_sha256: expected_sha256.into(),
            offset: 0,
            prefix_sha256: crate::digest(&[]),
        })
    }
    fn validate(&self, cp: &TransferCheckpoint, direction: Direction) -> Result<()> {
        if cp.scope != self.broker.scope
            || cp.project_id != self.project
            || cp.direction != direction
            || cp.chunk_size != self.chunk_size
            || !valid_digest(&cp.expected_sha256)
            || !valid_digest(&cp.prefix_sha256)
            || cp.offset > i64::MAX as u64
        {
            return Err(invalid());
        }
        validate_relative(&cp.remote_path, false)
    }

    async fn request(
        &self,
        cp: &TransferCheckpoint,
        op: &str,
        extra: &str,
        input: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let (dir, name) = cp
            .remote_path
            .rsplit_once('/')
            .unwrap_or((".", &cp.remote_path));
        let args = [
            op.into(),
            name.into(),
            cp.expected_sha256.clone(),
            cp.offset.to_string(),
            extra.into(),
        ];
        let argv = scoped_argv(&self.broker.root, self.project, dir, FILE_PROTOCOL, &args)?;
        self.broker.checked(&argv, input, true, cancel).await
    }
    async fn resume(
        &self,
        file: &mut File,
        cp: &TransferCheckpoint,
        direction: Direction,
        cancel: &CancellationToken,
    ) -> Result<Sha256> {
        self.validate(cp, direction)?;
        if cancel.is_cancelled() {
            return Err(crate::cancelled());
        }
        let hash = local_prefix(file, cp.offset)?;
        if format!("{:x}", hash.clone().finalize()) != cp.prefix_sha256 {
            return Err(integrity());
        }
        if cp.offset > 0 {
            let source = if direction == Direction::Upload {
                "stage"
            } else {
                "source"
            };
            let remote = self.request(cp, "prefix", source, &[], cancel).await?;
            if remote != cp.prefix_sha256.as_bytes() {
                return Err(integrity());
            }
        }
        Ok(hash)
    }

    pub async fn upload(
        &self,
        file: &mut File,
        cp: &mut TransferCheckpoint,
        cancel: &CancellationToken,
        mut progress: impl FnMut(&TransferCheckpoint),
    ) -> Result<TransferReceipt> {
        let mut hash = self.resume(file, cp, Direction::Upload, cancel).await?;
        let mut bytes = vec![0; self.chunk_size];
        loop {
            if cancel.is_cancelled() {
                return Err(crate::cancelled());
            }
            // File::read may return a short read. Fill the chunk up to actual EOF.
            let mut count = 0;
            while count < bytes.len() {
                let n = file.read(&mut bytes[count..]).map_err(crate::io_error)?;
                if n == 0 {
                    break;
                }
                count += n;
            }
            if count == 0 {
                break;
            }
            let data = &bytes[..count];
            let digest = crate::digest(data);
            if self.request(cp, "append", &digest, data, cancel).await? != digest.as_bytes() {
                return Err(integrity());
            }
            hash.update(data);
            cp.advance(count, &hash);
            progress(cp);
        }
        if cp.prefix_sha256 != cp.expected_sha256 {
            return Err(integrity());
        }
        if self.request(cp, "seal", "", &[], cancel).await? != cp.expected_sha256.as_bytes() {
            return Err(protocol());
        }
        Ok(self.receipt(cp))
    }

    /// Use a private read/write staging file. Publish it locally only after the receipt.
    pub async fn download(
        &self,
        file: &mut File,
        cp: &mut TransferCheckpoint,
        cancel: &CancellationToken,
        mut progress: impl FnMut(&TransferCheckpoint),
    ) -> Result<TransferReceipt> {
        let limit = self.max_download_bytes.min(cp.max_total_bytes);
        if cp.offset > limit {
            return Err(download_limit_error());
        }
        let mut hash = self.resume(file, cp, Direction::Download, cancel).await?;
        file.set_len(cp.offset).map_err(crate::io_error)?;
        loop {
            let frame = self
                .request(cp, "read", &self.chunk_size.to_string(), &[], cancel)
                .await?;
            if frame.len() < 64 || frame.len() > 64 + self.chunk_size {
                return Err(protocol());
            }
            let (digest, data) = frame.split_at(64);
            if cp
                .offset
                .checked_add(data.len() as u64)
                .is_none_or(|end| end > limit)
            {
                return Err(download_limit_error());
            }
            if crate::digest(data).as_bytes() != digest {
                return Err(integrity());
            }
            if data.is_empty() {
                break;
            }
            file.write_all(data).map_err(crate::io_error)?;
            file.sync_data().map_err(crate::io_error)?;
            hash.update(data);
            cp.advance(data.len(), &hash);
            progress(cp);
        }
        let written = local_prefix(file, cp.offset)?;
        if file.metadata().map_err(crate::io_error)?.len() != cp.offset
            || cp.prefix_sha256 != cp.expected_sha256
            || format!("{:x}", written.finalize()) != cp.expected_sha256
        {
            return Err(integrity());
        }
        file.seek(SeekFrom::End(0)).map_err(crate::io_error)?;
        Ok(self.receipt(cp))
    }

    fn receipt(&self, cp: &TransferCheckpoint) -> TransferReceipt {
        TransferReceipt {
            direction: cp.direction,
            target_id: self.broker.target.target_id.clone(),
            origin: self.broker.origin,
            chunks: cp.offset.div_ceil(cp.chunk_size as u64),
            artifact: ArtifactRef {
                project_id: self.project.into(),
                artifact_id: cp.remote_path.clone(),
                version: 1,
                sha256: cp.expected_sha256.clone(),
                media_type: "application/octet-stream".into(),
                size_bytes: cp.offset,
                verification_level: VerificationLevel::IntegrityVerified,
            },
        }
    }
}
