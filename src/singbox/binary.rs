use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::Paths;
use crate::fsutil;

const GITHUB_API_LATEST: &str = "https://api.github.com/repos/SagerNet/sing-box/releases/latest";
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const DOWNLOAD_TOTAL_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_ASSET_BYTES: usize = 100 * 1024 * 1024;
const MAX_MANUAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 4096;
const CHECK_ERROR_SUMMARY_BYTES: usize = 1024;
const MAX_DOWNLOAD_REDIRECTS: usize = 5;
const EXEC_RETRIES: usize = 6;
const EXEC_RETRY_MIN_DELAY: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BinaryMetadata {
    pub version: String,
    pub source: String,
    pub sha256: Option<String>,
    pub installed_at: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstallJournal {
    old_metadata: Option<String>,
    new_metadata: BinaryMetadata,
    #[serde(default)]
    old_binary_sha256: Option<String>,
    #[serde(default)]
    new_binary_sha256: Option<String>,
    #[serde(default)]
    previous_metadata: Option<String>,
    old_size: Option<u64>,
    new_size: u64,
}

// RELIABILITY: written before a rollback swaps binaries so a crash between the
// renames can finish the swap and its metadata instead of leaving them mismatched.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RollbackJournal {
    new_target_sha256: String,
    new_version_metadata: String,
    new_previous_metadata: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ReleaseAsset {
    pub version: String,
    pub name: String,
    pub url: String,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InboxCandidate {
    pub path: PathBuf,
    pub label: String,
    pub has_checksum: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum BinaryError {
    #[error("network: {0}")]
    Network(String),
    #[error("HTTP {0}")]
    Http(u16),
    #[error("release API unavailable or no digest; manual download required")]
    ManualRequired,
    #[error("download failed: {0}")]
    DownloadFailed(String),
    #[error("no matching release asset for this platform")]
    NoAsset,
    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: String, actual: String },
    #[error("archive error: {0}")]
    Archive(String),
    #[error("binary version mismatch: expected {expected}, got {actual}")]
    VersionMismatch { expected: String, actual: String },
    #[error("cannot read version from binary: {0}")]
    Version(String),
    #[error("no previous sing-box binary is available")]
    NoPrevious,
    #[error("sing-box {0} is already installed")]
    AlreadyLatest(String),
    #[error("rollback incomplete: {0}")]
    RollbackIncomplete(String),
    #[error("sing-box check failed: {0}")]
    Check(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

// The verified asset stays on disk so a large download never sits in memory.
struct TempAsset {
    path: PathBuf,
}

impl TempAsset {
    fn create(dir: &Path) -> io::Result<(Self, fs::File)> {
        fsutil::ensure_owned_private_dir(dir)?;
        let (path, file) = fsutil::create_temp_private_file(dir, "asset")?;
        Ok((Self { path }, file))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempAsset {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone)]
pub struct BinaryManager {
    paths: Paths,
}

mod download;
mod install;
mod version;

#[cfg(test)]
mod tests;

pub(crate) use download::run_cli_check;
pub use version::is_newer_version;

use download::output_with_retry;
use version::{is_supported_manual_file, parse_version_output, sidecar_path};

impl BinaryManager {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn locate(&self) -> Option<PathBuf> {
        let managed = self.paths.binary();
        managed.is_file().then_some(managed)
    }

    pub fn recover_install(&self) {
        self.remove_stale_assets();
        self.recover_interrupted_install(&self.paths.binary(), &self.paths.previous_binary());
    }

    // Downloads stream through a temp asset; remove ones left by a crash.

    pub fn metadata(&self) -> Option<BinaryMetadata> {
        let text = fs::read_to_string(self.paths.binary_metadata()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn previous_metadata(&self) -> Option<BinaryMetadata> {
        let text = fs::read_to_string(self.paths.previous_binary_metadata()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub async fn version(&self, binary: &Path) -> Result<String, BinaryError> {
        let mut command = tokio::process::Command::new(binary);
        command.arg("version").kill_on_drop(true);
        let output = tokio::time::timeout(VERSION_TIMEOUT, output_with_retry(&mut command))
            .await
            .map_err(|_| BinaryError::Version("timed out".to_string()))?
            .map_err(BinaryError::Io)?;
        if !output.status.success() {
            return Err(BinaryError::Version(format!(
                "exit status {}",
                output.status
            )));
        }
        parse_version_output(&String::from_utf8_lossy(&output.stdout))
            .ok_or_else(|| BinaryError::Version("unexpected output".to_string()))
    }

    pub fn scan_inbox(&self) -> Result<Vec<InboxCandidate>, BinaryError> {
        fsutil::ensure_owned_private_dir(&self.paths.inbox_dir)?;
        let mut candidates = Vec::new();
        for entry in fs::read_dir(&self.paths.inbox_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".sha256") {
                continue;
            }
            if !is_supported_manual_file(&name) {
                continue;
            }
            let checksum = sidecar_path(&path);
            candidates.push(InboxCandidate {
                label: name,
                has_checksum: checksum.is_file(),
                path,
            });
        }
        candidates.sort_by(|a, b| a.label.cmp(&b.label));
        Ok(candidates)
    }
}
