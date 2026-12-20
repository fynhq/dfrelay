use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use jiff::ZonedDateTime;
use reqwest::{Client, Proxy};
use serde::{Deserialize, Serialize};

use crate::config::{Config, Paths};
use crate::fsutil;
use crate::logging::{LogLevel, Logger};

const GITHUB_API_LATEST: &str = "https://api.github.com/repos/SagerNet/sing-box/releases/latest";
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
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

static ASSET_COUNTER: AtomicU64 = AtomicU64::new(0);

impl TempAsset {
    fn create(dir: &Path) -> io::Result<(Self, fs::File)> {
        fsutil::ensure_owned_private_dir(dir)?;
        let counter = ASSET_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".asset-{}.{}.tmp", std::process::id(), counter));
        let file = fsutil::open_private_file(&path, false)?;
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
    fn remove_stale_assets(&self) {
        let Ok(entries) = fs::read_dir(&self.paths.bin_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with(".asset-") && name.ends_with(".tmp") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    pub fn metadata(&self) -> Option<BinaryMetadata> {
        let text = fs::read_to_string(self.paths.binary_metadata()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn previous_metadata(&self) -> Option<BinaryMetadata> {
        let text = fs::read_to_string(self.paths.previous_binary_metadata()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn install_journal_path(&self) -> PathBuf {
        self.paths.bin_dir.join("install.journal")
    }

    fn read_install_journal(&self) -> Option<InstallJournal> {
        let text = fs::read_to_string(self.install_journal_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write_install_journal(&self, journal: &InstallJournal) -> Result<(), BinaryError> {
        let text = serde_json::to_string_pretty(journal)
            .map_err(|err| BinaryError::Version(err.to_string()))?;
        fsutil::write_private_atomic(&self.install_journal_path(), text.as_bytes())?;
        Ok(())
    }

    fn remove_install_journal(&self) {
        let _ = fs::remove_file(self.install_journal_path());
    }

    fn rollback_journal_path(&self) -> PathBuf {
        self.paths.bin_dir.join("rollback.journal")
    }

    fn write_rollback_journal(&self, journal: &RollbackJournal) -> Result<(), BinaryError> {
        let text = serde_json::to_string_pretty(journal)
            .map_err(|err| BinaryError::Version(err.to_string()))?;
        fsutil::write_private_atomic(&self.rollback_journal_path(), text.as_bytes())?;
        Ok(())
    }

    fn read_rollback_journal(&self) -> Option<RollbackJournal> {
        let text = fs::read_to_string(self.rollback_journal_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn remove_rollback_journal(&self) {
        let _ = fs::remove_file(self.rollback_journal_path());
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

    pub async fn latest_version(&self, config: &Config) -> Result<String, BinaryError> {
        let clients = download_clients(config)?;
        let asset = resolve_latest_release(&clients, GITHUB_API_LATEST, None).await?;
        Ok(asset.version)
    }

    pub async fn download_latest(
        &self,
        config: &Config,
        logger: &Logger,
    ) -> Result<BinaryMetadata, BinaryError> {
        logger.app(LogLevel::Info, "resolving latest sing-box release");
        let clients = download_clients(config)?;
        let asset = resolve_latest_release(&clients, GITHUB_API_LATEST, Some(logger))
            .await
            .map_err(|err| {
                logger.app(
                    LogLevel::Warn,
                    format!("GitHub release API unavailable: {err}"),
                );
                BinaryError::ManualRequired
            })?;
        let digest = asset.digest.clone().ok_or(BinaryError::ManualRequired)?;

        // RELIABILITY: the cached update state can be stale; re-check against the release
        // we actually resolved so the same version is not reinstalled or downgraded.
        let current = if let Some(binary) = self.locate() {
            match self.metadata() {
                Some(metadata) if metadata_matches_binary(&metadata, &binary) => {
                    Some(metadata.version)
                }
                Some(_) => {
                    logger.app(
                        LogLevel::Warn,
                        "sing-box metadata does not match the installed binary; using detected version",
                    );
                    self.version(&binary).await.ok()
                }
                None => self.version(&binary).await.ok(),
            }
        } else {
            None
        };
        if !release_is_newer(&asset.version, current.as_deref()) {
            let installed = current.unwrap_or_else(|| asset.version.clone());
            logger.app(
                LogLevel::Warn,
                format!("sing-box {installed} is already installed; download skipped"),
            );
            return Err(BinaryError::AlreadyLatest(installed));
        }

        let attempts = download_attempts(&clients, &config.github_mirrors, &asset.url);

        let mut last_failure: Option<BinaryError> = None;
        for (kind, client, url) in attempts {
            logger.app(
                LogLevel::Info,
                format!(
                    "download attempt {kind}: {}",
                    crate::subscription::redact_url(&url)
                ),
            );
            match self
                .attempt_install(client, &url, &digest, &asset, logger)
                .await
            {
                Ok(metadata) => {
                    logger.app(
                        LogLevel::Info,
                        format!("installed sing-box {} from {kind}", metadata.version),
                    );
                    return Ok(metadata);
                }
                Err(err) => {
                    logger.app(
                        LogLevel::Warn,
                        format!("download attempt {kind} failed: {err}"),
                    );
                    last_failure = Some(err);
                }
            }
        }

        logger.app(
            LogLevel::Warn,
            "all automatic download attempts failed; manual inbox required",
        );
        // PRESERVE the failure cause (disk full, check failed, digest mismatch)
        // instead of reporting the manual-fallback hint for every error.
        Err(match last_failure {
            Some(err) => BinaryError::DownloadFailed(err.to_string()),
            None => BinaryError::ManualRequired,
        })
    }

    async fn attempt_install(
        &self,
        client: &Client,
        url: &str,
        digest: &str,
        asset: &ReleaseAsset,
        logger: &Logger,
    ) -> Result<BinaryMetadata, BinaryError> {
        let verified = download_and_verify(client, url, digest, &self.paths.bin_dir).await?;
        self.install_archive(verified.path(), asset, digest, true, logger)
            .await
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

    pub async fn install_from_inbox(
        &self,
        path: &Path,
        logger: &Logger,
    ) -> Result<BinaryMetadata, BinaryError> {
        if fs::metadata(path)?.len() > MAX_MANUAL_BYTES {
            return Err(BinaryError::Archive("manual file is too large".to_string()));
        }
        let checksum = read_sidecar_checksum(path)?;
        if let Some(expected) = checksum.as_deref() {
            let actual = sha256_file(path)?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(BinaryError::DigestMismatch {
                    expected: expected.to_string(),
                    actual,
                });
            }
        }
        let (temp, actual_version) = self.prepare_temp_binary(path, path).await?;
        let verified = checksum.is_some();
        let metadata = self.install_temp_binary(
            &temp,
            &actual_version,
            path,
            checksum.as_deref(),
            verified,
            logger,
        )?;
        logger.app(
            LogLevel::Info,
            format!(
                "installed sing-box {actual_version} from inbox{}",
                if checksum.is_some() {
                    " (verified)"
                } else {
                    " (unverified)"
                }
            ),
        );
        Ok(metadata)
    }

    pub async fn rollback(&self, logger: &Logger) -> Result<BinaryMetadata, BinaryError> {
        let target = self.paths.binary();
        let previous = self.paths.previous_binary();
        self.recover_interrupted_install(&target, &previous);
        if !previous.is_file() {
            return Err(BinaryError::NoPrevious);
        }
        let version = self.version(&previous).await?;
        self.check_binary(&previous).await?;

        let current_metadata = fs::read_to_string(self.paths.binary_metadata()).ok();
        let saved_previous_metadata =
            fs::read_to_string(self.paths.previous_binary_metadata()).ok();
        let previous_metadata = self.previous_metadata();
        let had_current = target.exists();
        let metadata = previous_metadata
            .filter(|metadata| metadata.version == version)
            .unwrap_or_else(|| self.minimal_metadata(&version));
        let new_version_metadata = serde_json::to_string_pretty(&metadata)
            .map_err(|err| BinaryError::Version(err.to_string()))?;
        let new_target_sha256 = file_sha256(&previous).ok_or_else(|| {
            BinaryError::Io(io::Error::other("cannot hash the previous sing-box binary"))
        })?;
        self.write_rollback_journal(&RollbackJournal {
            new_target_sha256,
            new_version_metadata,
            new_previous_metadata: current_metadata.clone(),
        })?;

        // RELIABILITY: from here on a guard restores both binaries and both metadata files
        // when any step fails, so a partial rollback is never reported as success.
        let mut guard = RollbackGuard {
            target,
            previous,
            swap: self.paths.bin_dir.join("sing-box.swap"),
            version_metadata: self.paths.binary_metadata(),
            previous_metadata: self.paths.previous_binary_metadata(),
            journal: self.rollback_journal_path(),
            saved_version_metadata: current_metadata.clone(),
            saved_previous_metadata,
            version_metadata_written: false,
            previous_metadata_written: false,
            had_current,
            phase: SwapPhase::Pending,
            finished: false,
        };
        if let Err(err) = guard.swap_binaries() {
            return Err(guard.fail(err.into()));
        }

        let write_previous = match current_metadata.as_deref() {
            Some(text) => fsutil::write_private_atomic(&guard.previous_metadata, text.as_bytes()),
            None => remove_file_if_exists(&guard.previous_metadata),
        };
        if let Err(err) = write_previous {
            return Err(guard.fail(err.into()));
        }
        guard.previous_metadata_written = true;

        if let Err(err) = self.write_metadata(&metadata) {
            return Err(guard.fail(err));
        }
        guard.version_metadata_written = true;
        guard.finish();
        logger.app(LogLevel::Info, format!("rolled back sing-box to {version}"));
        Ok(metadata)
    }

    async fn install_archive(
        &self,
        archive: &Path,
        asset: &ReleaseAsset,
        digest: &str,
        verified: bool,
        logger: &Logger,
    ) -> Result<BinaryMetadata, BinaryError> {
        let (temp, version) = self
            .prepare_temp_binary(Path::new(&asset.name), archive)
            .await?;
        if version != asset.version {
            let _ = fs::remove_file(&temp);
            return Err(BinaryError::VersionMismatch {
                expected: asset.version.clone(),
                actual: version,
            });
        }
        self.install_temp_binary(
            &temp,
            &version,
            Path::new(&asset.url),
            Some(digest),
            verified,
            logger,
        )
    }

    async fn prepare_temp_binary(
        &self,
        name: &Path,
        source: &Path,
    ) -> Result<(PathBuf, String), BinaryError> {
        let temp = self.extract_temp_binary(name, source)?;
        let version = match self.version(&temp).await {
            Ok(version) => version,
            Err(err) => {
                let _ = fs::remove_file(&temp);
                return Err(err);
            }
        };
        if let Err(err) = self.check_existing_config(&temp).await {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
        Ok((temp, version))
    }

    async fn check_existing_config(&self, binary: &Path) -> Result<(), BinaryError> {
        let runtime = self.paths.runtime_config();
        if runtime.is_file() {
            self.check_config_file(binary, &runtime).await
        } else {
            self.check_binary(binary).await
        }
    }

    async fn check_binary(&self, binary: &Path) -> Result<(), BinaryError> {
        let config = self
            .paths
            .bin_dir
            .join(format!(".check-{}.json", std::process::id()));
        fsutil::write_private_file(
            &config,
            br#"{"log":{"level":"info"},"outbounds":[{"type":"direct","tag":"direct"}],"route":{"final":"direct"}}"#,
        )?;
        let result = self.check_config_file(binary, &config).await;
        let _ = fs::remove_file(&config);
        result
    }

    async fn check_config_file(&self, binary: &Path, config: &Path) -> Result<(), BinaryError> {
        run_cli_check(binary, config, CHECK_TIMEOUT)
            .await
            .map_err(BinaryError::Check)
    }

    // Stream the archive entry straight to disk; only buffers stay resident.
    fn extract_temp_binary(&self, name: &Path, source: &Path) -> Result<PathBuf, BinaryError> {
        fsutil::ensure_owned_private_dir(&self.paths.bin_dir)?;
        let temp = self.paths.bin_dir.join("sing-box.new");
        let result = (|| -> Result<(), BinaryError> {
            let mut reader = BufReader::new(fs::File::open(source)?);
            let file = fsutil::open_private_file(&temp, false)?;
            let mut writer = BufWriter::new(file);
            let lower = name
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
                crate::archive::extract_tar_gz_entry_to(
                    &mut reader,
                    "sing-box",
                    &mut writer,
                    MAX_MANUAL_BYTES,
                    "archive entry is too large",
                )
                .map_err(BinaryError::Archive)?;
            } else if lower.ends_with(".zip") {
                extract_zip_to(reader, &mut writer, MAX_MANUAL_BYTES)?;
            } else {
                crate::archive::copy_limited(
                    &mut reader,
                    &mut writer,
                    MAX_MANUAL_BYTES,
                    "manual file is too large",
                )
                .map_err(BinaryError::Archive)?;
            }
            writer.flush()?;
            writer.get_ref().sync_all()?;
            Ok(())
        })();
        if let Err(err) = result {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
        fsutil::set_executable(&temp)?;
        Ok(temp)
    }

    #[cfg(test)]
    fn write_temp_binary(&self, bytes: &[u8]) -> Result<PathBuf, BinaryError> {
        fsutil::ensure_owned_private_dir(&self.paths.bin_dir)?;
        let temp = self.paths.bin_dir.join("sing-box.new");
        fsutil::write_private_file(&temp, bytes)?;
        fsutil::set_executable(&temp)?;
        Ok(temp)
    }

    fn install_temp_binary(
        &self,
        temp: &Path,
        version: &str,
        source: &Path,
        sha256: Option<&str>,
        verified: bool,
        logger: &Logger,
    ) -> Result<BinaryMetadata, BinaryError> {
        let target = self.paths.binary();
        let previous = self.paths.previous_binary();
        // RELIABILITY: recover a leftover swap after a crash; exec may report ETXTBSY until forked write handles close.
        self.recover_interrupted_install(&target, &previous);

        let current_metadata = fs::read_to_string(self.paths.binary_metadata()).ok();
        let had_target = target.is_file();
        let staging = self.paths.bin_dir.join("sing-box.swap");
        let old_size = fs::metadata(&target).ok().map(|metadata| metadata.len());
        let new_size = fs::metadata(temp)?.len();
        let metadata = BinaryMetadata {
            version: version.to_string(),
            source: source.display().to_string(),
            sha256: sha256.map(str::to_string),
            installed_at: ZonedDateTime::now()
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string(),
            verified,
        };
        self.write_install_journal(&InstallJournal {
            old_metadata: current_metadata.clone(),
            new_metadata: metadata.clone(),
            old_size,
            new_size,
        })?;

        if had_target {
            if let Err(err) = fs::rename(&target, &staging) {
                self.remove_install_journal();
                return Err(err.into());
            }
        }
        if let Err(err) = fs::rename(temp, &target) {
            if had_target && fs::rename(&staging, &target).is_err() {
                return Err(err.into());
            }
            self.remove_install_journal();
            return Err(err.into());
        }

        if let Err(err) = self.write_metadata(&metadata) {
            let _ = fs::remove_file(&target);
            let restored = !had_target || fs::rename(&staging, &target).is_ok();
            if restored {
                self.restore_raw_metadata(&current_metadata);
                self.remove_install_journal();
            }
            return Err(err);
        }

        let previous_archive_error = if had_target {
            self.archive_previous_binary(&staging, &previous, current_metadata.as_deref())
        } else {
            None
        };
        if let Some(err) = previous_archive_error.as_deref() {
            logger.app(
                LogLevel::Warn,
                format!(
                    "sing-box {version} installed, but the previous version was not archived: {err}"
                ),
            );
        }
        self.remove_install_journal();
        Ok(metadata)
    }

    // RELIABILITY: the new current binary stays installed even when archiving the previous
    // one fails; the older previous binary is only replaced after its archive metadata is saved.
    fn archive_previous_binary(
        &self,
        staging: &Path,
        previous: &Path,
        current_metadata: Option<&str>,
    ) -> Option<String> {
        let metadata_path = self.paths.previous_binary_metadata();
        let saved_metadata = fs::read_to_string(&metadata_path).ok();
        let metadata_result = match current_metadata {
            Some(text) => fsutil::write_private_atomic(&metadata_path, text.as_bytes()),
            None => remove_file_if_exists(&metadata_path),
        };
        if let Err(err) = metadata_result {
            let _ = fs::remove_file(staging);
            return Some(format!(
                "cannot archive the previous sing-box metadata: {err}"
            ));
        }
        if let Err(err) = fs::rename(staging, previous) {
            let restored = match saved_metadata.as_deref() {
                Some(text) => fsutil::write_private_atomic(&metadata_path, text.as_bytes()),
                None => remove_file_if_exists(&metadata_path),
            };
            let _ = fs::remove_file(staging);
            let mut message = format!("cannot archive the previous sing-box binary: {err}");
            if let Err(restore_err) = restored {
                message.push_str(&format!("; previous.json restore failed: {restore_err}"));
            }
            return Some(message);
        }
        None
    }

    fn recover_interrupted_install(&self, target: &Path, previous: &Path) {
        let staging = self.paths.bin_dir.join("sing-box.swap");
        if let Some(journal) = self.read_rollback_journal() {
            self.recover_rollback(target, previous, &staging, &journal);
            self.remove_rollback_journal();
            return;
        }
        if let Some(journal) = self.read_install_journal() {
            self.recover_journal(target, previous, &staging, &journal);
            self.remove_install_journal();
            return;
        }
        if !staging.is_file() {
            return;
        }
        if !target.is_file() {
            let _ = fs::rename(&staging, target);
        } else if !previous.is_file() {
            let _ = fs::rename(&staging, previous);
        } else {
            self.preserve_recovered(&staging);
        }
    }

    fn recover_rollback(
        &self,
        target: &Path,
        previous: &Path,
        staging: &Path,
        journal: &RollbackJournal,
    ) {
        let staging_exists = staging.is_file();
        if !target.is_file() {
            // Crashed before the old previous was moved into place: put the
            // staged current binary back; metadata was not touched yet.
            if staging_exists {
                let _ = fs::rename(staging, target);
            }
            return;
        }
        let swapped = file_sha256(target).is_some_and(|sha| sha == journal.new_target_sha256);
        if swapped {
            if !previous.is_file() && staging_exists {
                let _ = fs::rename(staging, previous);
            } else if staging_exists {
                self.preserve_recovered(staging);
            }
            self.apply_rollback_journal_metadata(journal);
        } else if staging_exists {
            self.preserve_recovered(staging);
        }
    }

    fn apply_rollback_journal_metadata(&self, journal: &RollbackJournal) {
        let _ = fsutil::write_private_atomic(
            &self.paths.binary_metadata(),
            journal.new_version_metadata.as_bytes(),
        );
        match journal.new_previous_metadata.as_deref() {
            Some(text) => {
                let _ = fsutil::write_private_atomic(
                    &self.paths.previous_binary_metadata(),
                    text.as_bytes(),
                );
            }
            None => {
                let _ = remove_file_if_exists(&self.paths.previous_binary_metadata());
            }
        }
    }

    fn recover_journal(
        &self,
        target: &Path,
        previous: &Path,
        staging: &Path,
        journal: &InstallJournal,
    ) {
        let target_exists = target.is_file();
        let staging_exists = staging.is_file();
        if !target_exists {
            if staging_exists {
                let _ = fs::rename(staging, target);
                self.restore_raw_metadata(&journal.old_metadata);
            }
            return;
        }
        if journal_target_is_new(target, journal) {
            if self.write_metadata(&journal.new_metadata).is_ok() {
                if staging_exists {
                    let _ = self.archive_previous_binary(
                        staging,
                        previous,
                        journal.old_metadata.as_deref(),
                    );
                }
            } else if staging_exists {
                self.preserve_recovered(staging);
            }
            return;
        }
        if journal_target_is_old(target, journal) {
            if staging_exists {
                self.preserve_recovered(staging);
            }
            return;
        }
        if staging_exists {
            self.preserve_recovered(staging);
        }
    }

    fn restore_raw_metadata(&self, metadata: &Option<String>) {
        match metadata.as_deref() {
            Some(text) => {
                let _ =
                    fsutil::write_private_atomic(&self.paths.binary_metadata(), text.as_bytes());
            }
            None => {
                let _ = remove_file_if_exists(&self.paths.binary_metadata());
            }
        }
    }

    fn preserve_recovered(&self, staging: &Path) {
        let recovered = self.paths.bin_dir.join("sing-box.recovered");
        if fs::rename(staging, &recovered).is_err() {
            let _ = fs::remove_file(&recovered);
            let _ = fs::rename(staging, &recovered);
        }
    }

    fn write_metadata(&self, metadata: &BinaryMetadata) -> Result<(), BinaryError> {
        let text = serde_json::to_string_pretty(metadata)
            .map_err(|err| BinaryError::Version(err.to_string()))?;
        fsutil::write_private_atomic(&self.paths.binary_metadata(), text.as_bytes())?;
        Ok(())
    }

    fn minimal_metadata(&self, version: &str) -> BinaryMetadata {
        BinaryMetadata {
            version: version.to_string(),
            source: "rollback".to_string(),
            sha256: None,
            installed_at: ZonedDateTime::now()
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string(),
            verified: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SwapPhase {
    Pending,
    CurrentStaged,
    HalfSwapped,
    Complete,
}

// RELIABILITY: undo a partially applied rollback so binaries and metadata never diverge.
struct RollbackGuard {
    target: PathBuf,
    previous: PathBuf,
    swap: PathBuf,
    version_metadata: PathBuf,
    previous_metadata: PathBuf,
    journal: PathBuf,
    saved_version_metadata: Option<String>,
    saved_previous_metadata: Option<String>,
    version_metadata_written: bool,
    previous_metadata_written: bool,
    had_current: bool,
    phase: SwapPhase,
    finished: bool,
}

impl RollbackGuard {
    fn swap_binaries(&mut self) -> io::Result<()> {
        let _ = fs::remove_file(&self.swap);
        if self.had_current {
            fs::rename(&self.target, &self.swap)?;
            self.phase = SwapPhase::CurrentStaged;
        }
        fs::rename(&self.previous, &self.target)?;
        self.phase = if self.had_current {
            SwapPhase::HalfSwapped
        } else {
            SwapPhase::Complete
        };
        if self.had_current {
            fs::rename(&self.swap, &self.previous)?;
            self.phase = SwapPhase::Complete;
        }
        Ok(())
    }

    fn restore_metadata(&mut self) -> io::Result<()> {
        let mut first_error = None;
        if self.version_metadata_written {
            match restore_metadata_file(
                &self.version_metadata,
                self.saved_version_metadata.as_deref(),
            ) {
                Ok(()) => self.version_metadata_written = false,
                Err(err) => first_error = Some(err),
            }
        }
        if self.previous_metadata_written {
            match restore_metadata_file(
                &self.previous_metadata,
                self.saved_previous_metadata.as_deref(),
            ) {
                Ok(()) => self.previous_metadata_written = false,
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn restore_binaries(&mut self) -> io::Result<()> {
        match self.phase {
            SwapPhase::Pending => Ok(()),
            SwapPhase::CurrentStaged => {
                fs::rename(&self.swap, &self.target)?;
                self.phase = SwapPhase::Pending;
                Ok(())
            }
            SwapPhase::HalfSwapped => {
                fs::rename(&self.target, &self.previous)?;
                self.phase = SwapPhase::CurrentStaged;
                self.restore_binaries()
            }
            SwapPhase::Complete if !self.had_current => {
                fs::rename(&self.target, &self.previous)?;
                self.phase = SwapPhase::Pending;
                Ok(())
            }
            SwapPhase::Complete => {
                fs::rename(&self.target, &self.swap)?;
                if let Err(err) = fs::rename(&self.previous, &self.target) {
                    let _ = fs::rename(&self.swap, &self.target);
                    return Err(err);
                }
                fs::rename(&self.swap, &self.previous)?;
                self.phase = SwapPhase::Pending;
                Ok(())
            }
        }
    }

    fn restore(&mut self) -> io::Result<()> {
        self.finished = true;
        let metadata = self.restore_metadata();
        let binaries = self.restore_binaries();
        let outcome = metadata.and(binaries);
        if outcome.is_ok() {
            let _ = fs::remove_file(&self.journal);
        }
        outcome
    }

    fn finish(&mut self) {
        self.finished = true;
        let _ = fs::remove_file(&self.journal);
    }

    fn fail(&mut self, cause: BinaryError) -> BinaryError {
        match self.restore() {
            Ok(()) => cause,
            Err(restore_err) => BinaryError::RollbackIncomplete(format!(
                "{cause}; restoring the pre-rollback state failed: {restore_err}"
            )),
        }
    }
}

impl Drop for RollbackGuard {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.restore();
        }
    }
}

fn restore_metadata_file(path: &Path, snapshot: Option<&str>) -> io::Result<()> {
    match snapshot {
        Some(text) => fsutil::write_private_atomic(path, text.as_bytes()),
        None => remove_file_if_exists(path),
    }
}

fn remove_file_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DownloadChannel {
    Direct,
    EnvProxy,
    LocalProxy,
}

impl DownloadChannel {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::EnvProxy => "env-proxy",
            Self::LocalProxy => "local-proxy",
        }
    }
}

pub(crate) struct ChannelClient {
    pub(crate) channel: DownloadChannel,
    pub(crate) client: Client,
}

pub(crate) fn download_attempts<'a>(
    clients: &'a [ChannelClient],
    mirrors: &[String],
    url: &str,
) -> Vec<(&'static str, &'a Client, String)> {
    let mut attempts = Vec::new();
    for channel in clients {
        attempts.push((channel.channel.label(), &channel.client, url.to_string()));
    }
    if let Some(first) = clients.first() {
        for prefix in mirrors {
            attempts.push(("mirror", &first.client, mirror_url(prefix, url)));
        }
    }
    attempts
}

pub(crate) fn download_clients(config: &Config) -> Result<Vec<ChannelClient>, BinaryError> {
    let mut clients = vec![ChannelClient {
        channel: DownloadChannel::Direct,
        client: download_client()?,
    }];
    if let Some(url) = env_proxy_url() {
        if let Ok(client) = proxy_client(&url) {
            clients.push(ChannelClient {
                channel: DownloadChannel::EnvProxy,
                client,
            });
        }
    }
    let local_url = match config.lan_auth() {
        Some((username, password)) => {
            crate::netinfo::local_proxy_url_with_auth(config.port, username, password)
        }
        None => crate::netinfo::local_proxy_url(config.port),
    };
    if let Ok(client) = proxy_client(&local_url) {
        clients.push(ChannelClient {
            channel: DownloadChannel::LocalProxy,
            client,
        });
    }
    Ok(clients)
}

async fn output_with_retry(
    command: &mut tokio::process::Command,
) -> io::Result<std::process::Output> {
    let mut delay = EXEC_RETRY_MIN_DELAY;
    let mut attempt = 0;
    loop {
        match command.output().await {
            Err(err)
                if err.kind() == io::ErrorKind::ExecutableFileBusy && attempt < EXEC_RETRIES =>
            {
                attempt += 1;
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(1));
            }
            result => return result,
        }
    }
}

pub(crate) async fn run_cli_check(
    binary: &Path,
    config: &Path,
    timeout: Duration,
) -> Result<(), String> {
    let mut command = tokio::process::Command::new(binary);
    command.args(["check", "-c"]).arg(config).kill_on_drop(true);
    let output = tokio::time::timeout(timeout, output_with_retry(&mut command))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|err| err.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        let summary = summarize_check_stderr(&String::from_utf8_lossy(&output.stderr));
        if summary.is_empty() {
            Err(format!("sing-box check failed ({})", output.status))
        } else {
            Err(summary)
        }
    }
}

// RELIABILITY: stderr is untrusted config diagnostics; keep a bounded single-line
// summary so errors never flood the TUI, log ring, or log files.
fn summarize_check_stderr(stderr: &str) -> String {
    let cleaned = crate::text::sanitize_owned(stderr.trim().to_string());
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::text::truncate_summary(&collapsed, CHECK_ERROR_SUMMARY_BYTES)
}

fn env_proxy_url() -> Option<String> {
    const KEYS: [&str; 6] = [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ];
    KEYS.iter().find_map(|key| {
        let value = std::env::var(key).ok()?;
        let value = value.trim();
        (!value.is_empty()).then(|| normalize_proxy_url(value))
    })
}

fn normalize_proxy_url(value: &str) -> String {
    if value.contains("://") {
        value.to_string()
    } else {
        format!("http://{value}")
    }
}

fn network_error(err: reqwest::Error) -> BinaryError {
    BinaryError::Network(err.without_url().to_string())
}

fn download_client() -> Result<Client, BinaryError> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .user_agent(format!("DFRelay/{}", crate::version::BASE))
        .build()
        .map_err(network_error)
}

fn proxy_client(url: &str) -> Result<Client, BinaryError> {
    let proxy = Proxy::all(url).map_err(network_error)?;
    Client::builder()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .user_agent(format!("DFRelay/{}", crate::version::BASE))
        .build()
        .map_err(network_error)
}

async fn https_get(client: &Client, url: &str) -> Result<reqwest::Response, BinaryError> {
    let mut current = url.to_string();
    for _ in 0..=MAX_DOWNLOAD_REDIRECTS {
        let response = client.get(&current).send().await.map_err(network_error)?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| {
                BinaryError::Network("redirect without a Location header".to_string())
            })?;
        current = redirect_target(&current, location)?;
    }
    Err(BinaryError::Network("too many redirects".to_string()))
}

fn redirect_target(current: &str, location: &str) -> Result<String, BinaryError> {
    let base =
        url::Url::parse(current).map_err(|_| BinaryError::Network("invalid URL".to_string()))?;
    let target = base
        .join(location)
        .map_err(|_| BinaryError::Network("invalid redirect URL".to_string()))?;
    if target.scheme() != "https" {
        return Err(BinaryError::Network(
            "download redirected to a non-HTTPS URL".to_string(),
        ));
    }
    Ok(target.to_string())
}

async fn resolve_latest_release(
    clients: &[ChannelClient],
    api: &str,
    logger: Option<&Logger>,
) -> Result<ReleaseAsset, BinaryError> {
    let mut last_error = BinaryError::Network("no network channel available".to_string());
    for channel in clients {
        let label = channel.channel.label();
        match tokio::time::timeout(
            UPDATE_CHECK_TIMEOUT,
            fetch_latest_release(&channel.client, api),
        )
        .await
        {
            Ok(Ok(asset)) => return Ok(asset),
            Ok(Err(err)) => {
                if let Some(logger) = logger {
                    logger.app(
                        LogLevel::Warn,
                        format!("release API attempt {label} failed: {err}"),
                    );
                }
                last_error = err;
            }
            Err(_) => {
                let err = BinaryError::Network(format!("{label} timed out"));
                if let Some(logger) = logger {
                    logger.app(
                        LogLevel::Warn,
                        format!("release API attempt {label} failed: {err}"),
                    );
                }
                last_error = err;
            }
        }
    }
    Err(last_error)
}

async fn fetch_latest_release(client: &Client, api: &str) -> Result<ReleaseAsset, BinaryError> {
    let response = https_get(client, api).await?;
    let status = response.status();
    if !status.is_success() {
        return Err(BinaryError::Http(status.as_u16()));
    }
    crate::http_body::ensure_https(&response).map_err(BinaryError::Network)?;
    let bytes = crate::http_body::read_limited(response, crate::http_body::JSON_BODY_LIMIT)
        .await
        .map_err(BinaryError::Network)?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|err| BinaryError::Network(err.to_string()))?;
    let version = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .trim_start_matches('v')
        .to_string();
    let asset = release_asset(&value, std::env::consts::OS, std::env::consts::ARCH)
        .ok_or(BinaryError::NoAsset)?;
    Ok(ReleaseAsset { version, ..asset })
}

fn release_asset(value: &serde_json::Value, os: &str, arch: &str) -> Option<ReleaseAsset> {
    let version = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .trim_start_matches('v')
        .to_string();
    let name = asset_name(&version, os, arch)?;
    let assets = value.get("assets")?.as_array()?;
    let asset = assets
        .iter()
        .find(|asset| asset.get("name").and_then(|v| v.as_str()) == Some(name.as_str()))?;
    let url = asset.get("browser_download_url")?.as_str()?.to_string();
    let digest = asset
        .get("digest")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some(ReleaseAsset {
        version,
        name,
        url,
        digest,
    })
}

pub fn asset_name(version: &str, os: &str, arch: &str) -> Option<String> {
    let arch = match (os, arch) {
        ("linux", "x86_64") => "amd64",
        ("linux", "aarch64" | "arm64") => "arm64",
        ("macos", "x86_64") => "amd64",
        ("macos", "aarch64" | "arm64") => "arm64",
        _ => return None,
    };
    match os {
        "linux" => Some(format!("sing-box-{version}-linux-{arch}-musl.tar.gz")),
        "macos" => Some(format!("sing-box-{version}-darwin-{arch}.tar.gz")),
        _ => None,
    }
}

pub fn mirror_url(prefix: &str, github_url: &str) -> String {
    format!("{}/{}", prefix.trim_end_matches('/'), github_url)
}

async fn download_and_verify(
    client: &Client,
    url: &str,
    expected_digest: &str,
    dir: &Path,
) -> Result<TempAsset, BinaryError> {
    let mut response = https_get(client, url).await?;
    let status = response.status();
    if !status.is_success() {
        return Err(BinaryError::Http(status.as_u16()));
    }
    if response.url().scheme() != "https" {
        return Err(BinaryError::Network(
            "download redirected to a non-HTTPS URL".to_string(),
        ));
    }
    let (asset, file) = TempAsset::create(dir)?;
    let mut writer = BufWriter::new(file);
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut total = 0usize;
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if total.saturating_add(chunk.len()) > MAX_ASSET_BYTES {
            return Err(BinaryError::Archive("asset is too large".to_string()));
        }
        if total == 0 && chunk.starts_with(b"<") {
            return Err(BinaryError::Archive("asset looks like HTML".to_string()));
        }
        context.update(&chunk);
        writer.write_all(&chunk)?;
        total += chunk.len();
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);
    let actual = crate::hex::encode(context.finish().as_ref());
    if !digest_matches(expected_digest, &actual) {
        let expected = expected_digest.trim_start_matches("sha256:");
        return Err(BinaryError::DigestMismatch {
            expected: expected.to_string(),
            actual,
        });
    }
    Ok(asset)
}

fn digest_matches(expected: &str, actual: &str) -> bool {
    let expected = expected.trim_start_matches("sha256:");
    actual.eq_ignore_ascii_case(expected)
}

// Stream the zip entry straight to the destination writer.
fn extract_zip_to<R: Read + io::Seek, W: Write>(
    reader: R,
    writer: &mut W,
    max: u64,
) -> Result<(), BinaryError> {
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|err| BinaryError::Archive(err.to_string()))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(BinaryError::Archive("zip has too many entries".to_string()));
    }
    let mut found = false;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| BinaryError::Archive(err.to_string()))?;
        let raw_name = entry
            .name()
            .map_err(|err| BinaryError::Archive(err.to_string()))?;
        if Path::new(raw_name.as_ref())
            .file_name()
            .and_then(|name| name.to_str())
            != Some("sing-box")
        {
            continue;
        }
        let Some(path) = entry.enclosed_name() else {
            return Err(BinaryError::Archive("unsafe zip path".to_string()));
        };
        if path.file_name().and_then(|name| name.to_str()) != Some("sing-box") {
            continue;
        }
        if !entry.is_file() {
            continue;
        }
        let size = entry.size();
        if size > max {
            return Err(BinaryError::Archive("zip entry is too large".to_string()));
        }
        if found {
            return Err(BinaryError::Archive(
                "archive contains multiple sing-box files".to_string(),
            ));
        }
        found = true;
        crate::archive::copy_limited(&mut entry, writer, max, "zip entry is too large")
            .map_err(BinaryError::Archive)?;
    }
    if found {
        Ok(())
    } else {
        Err(BinaryError::Archive(
            "sing-box not found in archive".to_string(),
        ))
    }
}

fn journal_target_is_new(target: &Path, journal: &InstallJournal) -> bool {
    if let Some(old) = journal
        .old_metadata
        .as_deref()
        .and_then(|text| serde_json::from_str::<BinaryMetadata>(text).ok())
    {
        if metadata_matches_binary(&old, target) {
            return false;
        }
    }
    if metadata_matches_binary(&journal.new_metadata, target) {
        return true;
    }
    if journal.new_metadata.sha256.is_none() {
        let len = fs::metadata(target).map(|metadata| metadata.len()).ok();
        if journal.old_size.is_some_and(|size| Some(size) == len) {
            return false;
        }
        if Some(journal.new_size) == len {
            return true;
        }
    }
    false
}

fn journal_target_is_old(target: &Path, journal: &InstallJournal) -> bool {
    if let Some(old) = journal
        .old_metadata
        .as_deref()
        .and_then(|text| serde_json::from_str::<BinaryMetadata>(text).ok())
    {
        if metadata_matches_binary(&old, target) {
            return true;
        }
    }
    journal.new_metadata.sha256.is_none()
        && journal.old_size.is_some()
        && fs::metadata(target).map(|metadata| metadata.len()).ok() == journal.old_size
}

fn metadata_matches_binary(metadata: &BinaryMetadata, binary: &Path) -> bool {
    metadata.sha256.as_deref().is_some_and(|expected| {
        sha256_file(binary).is_ok_and(|actual| actual.eq_ignore_ascii_case(expected))
    })
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        context.update(&buffer[..read]);
    }
    Ok(crate::hex::encode(context.finish().as_ref()))
}

#[cfg(test)]
pub fn sha256_hex(bytes: &[u8]) -> String {
    crate::hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

fn parse_version_output(output: &str) -> Option<String> {
    let line = output.lines().next()?.trim();
    let mut parts = line.split_whitespace();
    if parts.next()? != "sing-box" || parts.next()? != "version" {
        return None;
    }
    parts.next().map(str::to_string)
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    compare_versions(latest, current) == std::cmp::Ordering::Greater
}

pub(crate) fn release_is_newer(release: &str, current: Option<&str>) -> bool {
    current.is_none_or(|current| is_newer_version(release, current))
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let (left_numbers, left_prerelease) = version_parts(left);
    let (right_numbers, right_prerelease) = version_parts(right);
    let length = left_numbers.len().max(right_numbers.len());
    for index in 0..length {
        let left = left_numbers.get(index).copied().unwrap_or(0);
        let right = right_numbers.get(index).copied().unwrap_or(0);
        match left.cmp(&right) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    match (left_prerelease, right_prerelease) {
        (false, true) => std::cmp::Ordering::Greater,
        (true, false) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Equal,
    }
}

fn version_parts(version: &str) -> (Vec<u64>, bool) {
    let without_build = version.trim().trim_start_matches('v');
    let version = without_build.split('+').next().unwrap_or(without_build);
    let (core, prerelease) = version
        .split_once('-')
        .map_or((version, false), |(core, _)| (core, true));
    let numbers = core
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect();
    (numbers, prerelease)
}

fn is_supported_manual_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".zip")
        || lower == "sing-box"
        || lower.starts_with("sing-box-")
}

fn sidecar_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".sha256");
    PathBuf::from(name)
}

fn file_sha256(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        context.update(&buffer[..read]);
    }
    Some(crate::hex::encode(context.finish().as_ref()))
}

fn read_sidecar_checksum(path: &Path) -> Result<Option<String>, BinaryError> {
    let sidecar = sidecar_path(path);
    if !sidecar.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(sidecar)?;
    let token = text
        .split_whitespace()
        .next()
        .ok_or_else(|| BinaryError::Archive("empty sha256 file".to_string()))?;
    if token.len() != 64 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(BinaryError::Archive("invalid sha256 file".to_string()));
    }
    Ok(Some(token.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use tempfile::TempDir;

    fn extract_tar_gz(bytes: &[u8]) -> Result<Vec<u8>, BinaryError> {
        let mut out = Vec::new();
        crate::archive::extract_tar_gz_entry_to(
            bytes,
            "sing-box",
            &mut out,
            MAX_MANUAL_BYTES,
            "archive entry is too large",
        )
        .map_err(BinaryError::Archive)?;
        Ok(out)
    }

    fn extract_zip(bytes: &[u8]) -> Result<Vec<u8>, BinaryError> {
        let mut out = Vec::new();
        extract_zip_to(Cursor::new(bytes), &mut out, MAX_MANUAL_BYTES)?;
        Ok(out)
    }

    #[test]
    fn asset_names_cover_release_targets() {
        assert_eq!(
            asset_name("1.14.4", "linux", "x86_64").unwrap(),
            "sing-box-1.14.4-linux-amd64-musl.tar.gz"
        );
        assert_eq!(
            asset_name("1.14.4", "linux", "aarch64").unwrap(),
            "sing-box-1.14.4-linux-arm64-musl.tar.gz"
        );
        assert_eq!(
            asset_name("1.14.4", "macos", "x86_64").unwrap(),
            "sing-box-1.14.4-darwin-amd64.tar.gz"
        );
        assert_eq!(
            asset_name("1.14.4", "macos", "aarch64").unwrap(),
            "sing-box-1.14.4-darwin-arm64.tar.gz"
        );
        assert!(asset_name("1.14.4", "android", "aarch64").is_none());
        assert!(asset_name("1.14.4", "windows", "x86_64").is_none());
        assert!(asset_name("1.14.4", "linux", "armv7").is_none());
    }

    #[test]
    fn digest_matching_accepts_sha256_prefix_and_ignores_case() {
        assert!(digest_matches("sha256:ABCDEF", "abcdef"));
        assert!(digest_matches("abcdef", "ABCDEF"));
        assert!(!digest_matches("sha256:abc", "abd"));
        assert!(!digest_matches("abc", "abcd"));
    }

    #[test]
    fn release_asset_requires_the_platform_asset_and_reads_digests() {
        let value = serde_json::json!({
            "tag_name": "v1.14.4",
            "assets": [{
                "name": "sing-box-1.14.4-linux-amd64-musl.tar.gz",
                "browser_download_url": "https://github.com/x/y/releases/download/v1.14.4/sing-box-1.14.4-linux-amd64-musl.tar.gz",
                "digest": "sha256:deadbeef"
            }]
        });
        let asset = release_asset(&value, "linux", "x86_64").unwrap();
        assert_eq!(asset.version, "1.14.4");
        assert_eq!(asset.digest.as_deref(), Some("sha256:deadbeef"));
        assert!(release_asset(&value, "linux", "aarch64").is_none());
        let no_digest = serde_json::json!({
            "tag_name": "v1.14.4",
            "assets": [{ "name": "sing-box-1.14.4-linux-amd64-musl.tar.gz", "browser_download_url": "https://example.com/a" }]
        });
        assert!(release_asset(&no_digest, "linux", "x86_64")
            .unwrap()
            .digest
            .is_none());
    }

    #[test]
    fn mirror_url_does_not_double_slash() {
        assert_eq!(
            mirror_url("https://gh-proxy.com/", "https://github.com/x/y"),
            "https://gh-proxy.com/https://github.com/x/y"
        );
        assert_eq!(
            mirror_url("https://gh-proxy.com", "https://github.com/x/y"),
            "https://gh-proxy.com/https://github.com/x/y"
        );
    }

    #[test]
    fn metadata_matches_binary_only_with_a_matching_digest() {
        let dir = TempDir::new().unwrap();
        let binary = dir.path().join("sing-box");
        fs::write(&binary, b"binary").unwrap();
        let mut metadata = BinaryMetadata {
            version: "1.14.4".to_string(),
            source: "test".to_string(),
            sha256: Some(sha256_hex(b"binary")),
            installed_at: String::new(),
            verified: true,
        };
        assert!(metadata_matches_binary(&metadata, &binary));
        metadata.sha256 = Some(sha256_hex(b"other"));
        assert!(!metadata_matches_binary(&metadata, &binary));
        metadata.sha256 = None;
        assert!(!metadata_matches_binary(&metadata, &binary));
    }

    #[test]
    fn sha256_is_lowercase_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_version_output() {
        assert_eq!(
            parse_version_output("sing-box version 1.14.4\n\nEnvironment: ..."),
            Some("1.14.4".to_string())
        );
        assert!(parse_version_output("garbage").is_none());
    }

    #[test]
    fn compares_versions_for_update_checks() {
        assert!(is_newer_version("1.15.0", "1.14.4"));
        assert!(is_newer_version("v1.15.0", "v1.14.4"));
        assert!(is_newer_version("1.14.10", "1.14.9"));
        assert!(is_newer_version("1.14.4", "1.14.4-alpha.13"));
        assert!(is_newer_version("1.14", "1.13.9"));
        assert!(!is_newer_version("1.14.4", "1.14.4"));
        assert!(!is_newer_version("1.14.4-alpha.13", "1.14.4"));
        assert!(!is_newer_version("1.14.4", "1.15.0"));
        assert!(!is_newer_version("1.14.4+build", "1.14.4"));
    }

    #[test]
    fn release_is_newer_only_for_an_actual_upgrade() {
        assert!(release_is_newer("1.15.0", None));
        assert!(release_is_newer("1.15.0", Some("1.14.4")));
        assert!(release_is_newer("1.15.0", Some("1.15.0-alpha.1")));
        assert!(!release_is_newer("1.14.4", Some("1.14.4")));
        assert!(!release_is_newer("1.14.3", Some("1.14.4")));
        assert!(!release_is_newer("1.14.4", Some("1.15.0")));
    }

    #[test]
    fn extracts_tar_gz_sing_box() {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            let data = b"#!/bin/sh\n";
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "sing-box-1.14.4/sing-box", &data[..])
                .unwrap();
            builder.finish().unwrap();
        }
        let mut gz = Vec::new();
        {
            let mut encoder =
                flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default());
            encoder.write_all(&tar_bytes).unwrap();
            encoder.finish().unwrap();
        }
        assert_eq!(extract_tar_gz(&gz).unwrap(), b"#!/bin/sh\n");
    }

    #[test]
    fn archive_without_sing_box_is_error() {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            let data = b"hello";
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "readme.txt", &data[..])
                .unwrap();
            builder.finish().unwrap();
        }
        assert!(extract_tar_gz(&tar_bytes).is_err());
    }

    fn zip_bytes(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(Cursor::new(&mut bytes));
            for (name, data, mode) in entries {
                let mut options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                if let Some(mode) = mode {
                    options = options.external_attributes((*mode) << 16);
                }
                writer.start_file(*name, options).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        bytes
    }

    #[test]
    fn extracts_zip_sing_box() {
        let bytes = zip_bytes(&[("sing-box-1.14.4/sing-box", b"#!/bin/sh\n", None)]);
        assert_eq!(extract_zip(&bytes).unwrap(), b"#!/bin/sh\n");
    }

    #[test]
    fn rejects_unsafe_zip_paths() {
        let bytes = zip_bytes(&[("../sing-box", b"payload", None)]);
        assert!(extract_zip(&bytes).is_err());
    }

    #[test]
    fn rejects_duplicate_zip_sing_box_entries() {
        let bytes = zip_bytes(&[
            ("a/sing-box", b"first", None),
            ("b/sing-box", b"second", None),
        ]);
        assert!(extract_zip(&bytes).is_err());
    }

    #[test]
    fn zip_skips_unrelated_unsafe_entries() {
        let bytes = zip_bytes(&[
            ("../unrelated.txt", b"ignored", None),
            ("nested/sing-box", b"#!/bin/sh\n", None),
        ]);
        assert_eq!(extract_zip(&bytes).unwrap(), b"#!/bin/sh\n");
    }

    #[test]
    fn zip_rejects_archives_with_too_many_entries() {
        let names: Vec<String> = (0..=MAX_ZIP_ENTRIES).map(|i| format!("f{i}.txt")).collect();
        let entries: Vec<(&str, &[u8], Option<u32>)> = names
            .iter()
            .map(|name| (name.as_str(), &b""[..], None))
            .collect();
        let bytes = zip_bytes(&entries);
        let err = extract_zip(&bytes).unwrap_err();
        assert!(err.to_string().contains("too many entries"), "{err}");
    }

    #[test]
    fn redirect_targets_must_stay_on_https() {
        let target =
            redirect_target("https://github.com/a/b", "/releases/download/v1/x.tar.gz").unwrap();
        assert_eq!(target, "https://github.com/releases/download/v1/x.tar.gz");
        assert!(redirect_target("https://github.com/a", "http://mirror.example/x").is_err());
        assert!(redirect_target("https://github.com/a", "https://cdn.example/x").is_ok());
    }

    #[test]
    fn check_stderr_summary_is_single_line_and_bounded() {
        let noisy = format!(
            "ERROR first line\nsecond\x1b[31m line {}\n",
            "x".repeat(4096)
        );
        let summary = summarize_check_stderr(&noisy);
        assert!(summary.len() <= CHECK_ERROR_SUMMARY_BYTES);
        assert!(!summary.contains('\n'));
        assert!(!summary.contains('\x1b'));
        assert!(summary.ends_with('…'));
        assert_eq!(summarize_check_stderr("  \n "), "");
    }

    #[test]
    fn rollback_journal_completes_a_half_swapped_rollback() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        // Crash state: the old current sits in sing-box.swap, the old previous
        // is already at bin/sing-box, and the previous slot is empty.
        fs::write(paths.binary(), b"old-previous").unwrap();
        fs::write(paths.bin_dir.join("sing-box.swap"), b"old-current").unwrap();
        let metadata = BinaryMetadata {
            version: "1.14.4".to_string(),
            source: "github".to_string(),
            sha256: Some("abc".to_string()),
            installed_at: "2026-12-20 00:00:00".to_string(),
            verified: true,
        };
        let journal = RollbackJournal {
            new_target_sha256: sha256_hex(b"old-previous"),
            new_version_metadata: serde_json::to_string_pretty(&metadata).unwrap(),
            new_previous_metadata: Some("{\"version\":\"1.15.0\"}".to_string()),
        };
        write_rollback_journal_for_test(&paths, &journal);
        let manager = BinaryManager::new(paths.clone());

        manager.recover_install();

        assert_eq!(fs::read(paths.binary()).unwrap(), b"old-previous");
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"old-current");
        assert_eq!(manager.metadata().unwrap().version, "1.14.4");
        assert_eq!(
            fs::read_to_string(paths.previous_binary_metadata()).unwrap(),
            "{\"version\":\"1.15.0\"}"
        );
        assert!(!paths.bin_dir.join("rollback.journal").exists());
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
    }

    #[test]
    fn rollback_journal_restores_the_staged_current_when_target_is_missing() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        fs::write(paths.previous_binary(), b"old-previous").unwrap();
        fs::write(paths.bin_dir.join("sing-box.swap"), b"old-current").unwrap();
        let journal = RollbackJournal {
            new_target_sha256: sha256_hex(b"old-previous"),
            new_version_metadata: "{}".to_string(),
            new_previous_metadata: None,
        };
        write_rollback_journal_for_test(&paths, &journal);

        BinaryManager::new(paths.clone()).recover_install();

        assert_eq!(fs::read(paths.binary()).unwrap(), b"old-current");
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"old-previous");
        assert!(!paths.binary_metadata().exists());
        assert!(!paths.bin_dir.join("rollback.journal").exists());
    }

    #[test]
    fn rollback_journal_applies_metadata_when_binaries_already_swapped() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        fs::write(paths.binary(), b"old-previous").unwrap();
        fs::write(paths.previous_binary(), b"old-current").unwrap();
        let journal = RollbackJournal {
            new_target_sha256: sha256_hex(b"old-previous"),
            new_version_metadata: "{\"version\":\"rolled\"}".to_string(),
            new_previous_metadata: Some("{\"version\":\"current\"}".to_string()),
        };
        write_rollback_journal_for_test(&paths, &journal);

        BinaryManager::new(paths.clone()).recover_install();

        assert_eq!(
            fs::read_to_string(paths.binary_metadata()).unwrap(),
            "{\"version\":\"rolled\"}"
        );
        assert_eq!(
            fs::read_to_string(paths.previous_binary_metadata()).unwrap(),
            "{\"version\":\"current\"}"
        );
        assert!(!paths.bin_dir.join("rollback.journal").exists());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_manual_file_names_keep_their_sidecar() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let name = OsString::from_vec(b"sing-box-\xff.tar.gz".to_vec());
        let archive = paths.inbox_dir.join(name);
        fs::write(&archive, b"data").unwrap();
        fs::write(sidecar_path(&archive), sha256_hex(b"data")).unwrap();
        let manager = BinaryManager::new(paths.clone());
        let candidates = manager.scan_inbox().unwrap();
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].has_checksum);
        assert_eq!(
            read_sidecar_checksum(&archive).unwrap().as_deref(),
            Some(sha256_hex(b"data").as_str())
        );
    }

    fn write_rollback_journal_for_test(paths: &Paths, journal: &RollbackJournal) {
        let text = serde_json::to_vec(journal).unwrap();
        fsutil::write_private_atomic(&paths.bin_dir.join("rollback.journal"), text.as_slice())
            .unwrap();
    }

    #[test]
    fn skips_zip_symlink_entries() {
        let bytes = zip_bytes(&[("sing-box", b"/etc/passwd", Some(0o120777))]);
        assert!(extract_zip(&bytes).is_err());
    }

    #[tokio::test]
    async fn installs_sing_box_from_zip_inbox() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        let script = fake_binary_script("1.14.4");
        let bytes = zip_bytes(&[("sing-box", script.as_bytes(), None)]);
        let archive = paths.inbox_dir.join("sing-box-1.14.4.zip");
        fs::write(&archive, bytes).unwrap();

        let metadata = manager.install_from_inbox(&archive, &logger).await.unwrap();
        assert_eq!(metadata.version, "1.14.4");
        assert_eq!(manager.version(&paths.binary()).await.unwrap(), "1.14.4");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn version_retries_while_the_binary_is_open_for_writing() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let binary = paths.bin_dir.join("fake-sing-box");
        fs::write(&binary, fake_binary_script("1.14.4")).unwrap();
        fsutil::set_executable(&binary).unwrap();

        let writer = fs::OpenOptions::new().write(true).open(&binary).unwrap();
        let target = binary.clone();
        let task = tokio::spawn(async move { manager.version(&target).await });
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(writer);

        let version = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("version task timed out")
            .expect("version task panicked")
            .expect("version failed");
        assert_eq!(version, "1.14.4");
    }

    #[test]
    fn failed_metadata_write_restores_the_current_binary() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        fs::write(paths.binary(), b"v1").unwrap();
        fs::create_dir(paths.binary_metadata()).unwrap();

        let temp = manager.write_temp_binary(b"v2").unwrap();
        let result =
            manager.install_temp_binary(&temp, "1.15.0", Path::new("test"), None, true, &logger);

        assert!(result.is_err());
        assert_eq!(fs::read(paths.binary()).unwrap(), b"v1");
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
    }

    #[test]
    fn recover_install_restores_a_binary_left_in_the_swap_file() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        fs::write(paths.bin_dir.join("sing-box.swap"), b"v1").unwrap();
        let manager = BinaryManager::new(paths.clone());

        assert_eq!(manager.locate(), None);
        manager.recover_install();
        assert_eq!(manager.locate(), Some(paths.binary()));
        assert_eq!(fs::read(paths.binary()).unwrap(), b"v1");
    }

    #[test]
    fn recover_install_preserves_an_unidentified_swap_file() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        fs::write(paths.binary(), b"current").unwrap();
        fs::write(paths.previous_binary(), b"previous").unwrap();
        fs::write(paths.bin_dir.join("sing-box.swap"), b"unidentified").unwrap();
        let manager = BinaryManager::new(paths.clone());

        manager.recover_install();

        assert_eq!(fs::read(paths.binary()).unwrap(), b"current");
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"previous");
        assert_eq!(
            fs::read(paths.bin_dir.join("sing-box.recovered")).unwrap(),
            b"unidentified"
        );
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
    }

    #[test]
    fn install_journal_finishes_a_replaced_binary_and_archives_the_swap() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let old = BinaryMetadata {
            version: "1.0.0".to_string(),
            source: "test".to_string(),
            sha256: Some(sha256_hex(b"old")),
            installed_at: "2026-11-01 00:00:00".to_string(),
            verified: true,
        };
        let new = BinaryMetadata {
            version: "1.1.0".to_string(),
            source: "test".to_string(),
            sha256: Some(sha256_hex(b"new")),
            installed_at: "2026-11-02 00:00:00".to_string(),
            verified: true,
        };
        fs::write(paths.binary(), b"new").unwrap();
        fs::write(paths.previous_binary(), b"older").unwrap();
        fs::write(paths.bin_dir.join("sing-box.swap"), b"old").unwrap();
        fs::write(
            paths.binary_metadata(),
            serde_json::to_string_pretty(&old).unwrap(),
        )
        .unwrap();
        manager
            .write_install_journal(&InstallJournal {
                old_metadata: Some(serde_json::to_string_pretty(&old).unwrap()),
                new_metadata: new.clone(),
                old_size: Some(3),
                new_size: 3,
            })
            .unwrap();

        manager.recover_install();

        assert_eq!(fs::read(paths.binary()).unwrap(), b"new");
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"old");
        assert_eq!(manager.metadata().unwrap().version, new.version);
        assert_eq!(manager.previous_metadata().unwrap().version, old.version);
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
        assert!(!manager.install_journal_path().exists());
    }

    #[test]
    fn install_journal_restores_an_interrupted_swap() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let old = BinaryMetadata {
            version: "1.0.0".to_string(),
            source: "test".to_string(),
            sha256: Some(sha256_hex(b"old")),
            installed_at: "2026-11-01 00:00:00".to_string(),
            verified: true,
        };
        let new = BinaryMetadata {
            version: "1.1.0".to_string(),
            source: "test".to_string(),
            sha256: Some(sha256_hex(b"new")),
            installed_at: "2026-11-02 00:00:00".to_string(),
            verified: true,
        };
        fs::write(paths.bin_dir.join("sing-box.swap"), b"old").unwrap();
        fs::write(
            paths.binary_metadata(),
            serde_json::to_string_pretty(&old).unwrap(),
        )
        .unwrap();
        manager
            .write_install_journal(&InstallJournal {
                old_metadata: Some(serde_json::to_string_pretty(&old).unwrap()),
                new_metadata: new,
                old_size: Some(3),
                new_size: 3,
            })
            .unwrap();

        manager.recover_install();

        assert_eq!(fs::read(paths.binary()).unwrap(), b"old");
        assert_eq!(manager.metadata().unwrap().version, old.version);
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
        assert!(!manager.install_journal_path().exists());
    }

    #[test]
    fn recover_install_removes_stale_asset_files() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let stale = paths.bin_dir.join(".asset-1.2.tmp");
        fs::write(&stale, b"partial").unwrap();
        let keep = paths.bin_dir.join("sing-box.new");
        fs::write(&keep, b"extracted").unwrap();

        manager.recover_install();

        assert!(!stale.exists());
        assert!(keep.exists());
    }

    #[test]
    fn interrupted_install_is_recovered_before_the_next_install() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        fs::write(paths.binary(), b"v1").unwrap();
        fs::write(paths.bin_dir.join("sing-box.swap"), b"v0").unwrap();

        let temp = manager.write_temp_binary(b"v2").unwrap();
        manager
            .install_temp_binary(&temp, "1.15.0", Path::new("test"), None, true, &logger)
            .unwrap();

        assert_eq!(fs::read(paths.binary()).unwrap(), b"v2");
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"v1");
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
    }

    #[test]
    fn upgrading_keeps_only_the_previous_binary_for_rollback() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        fs::write(paths.binary(), b"v1").unwrap();

        let temp = manager.write_temp_binary(b"v2").unwrap();
        manager
            .install_temp_binary(&temp, "1.15.0", Path::new("test"), None, true, &logger)
            .unwrap();
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"v1");
        assert_eq!(fs::read(paths.binary()).unwrap(), b"v2");

        let temp = manager.write_temp_binary(b"v3").unwrap();
        manager
            .install_temp_binary(&temp, "1.16.0", Path::new("test"), None, true, &logger)
            .unwrap();
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"v2");
        assert_eq!(fs::read(paths.binary()).unwrap(), b"v3");
    }

    fn fake_binary_script(version: &str) -> String {
        format!(
            "#!/bin/sh\nif [ \"$1\" = version ]; then echo \"sing-box version {version}\"; exit 0; fi\nexit 0\n"
        )
    }

    fn write_fake_binary(path: &Path, version: &str) {
        fs::write(path, fake_binary_script(version)).unwrap();
        fsutil::set_executable(path).unwrap();
    }

    fn test_metadata(version: &str) -> BinaryMetadata {
        BinaryMetadata {
            version: version.to_string(),
            source: "test".to_string(),
            sha256: None,
            installed_at: "2026-11-01 00:00:00".to_string(),
            verified: true,
        }
    }

    fn test_paths(dir: &TempDir) -> Paths {
        Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        }
    }

    fn test_logger(paths: &Paths) -> Logger {
        Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap()
    }

    #[tokio::test]
    async fn failed_previous_archive_keeps_the_new_current_online() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = test_logger(&paths);
        fs::write(paths.binary(), b"v1").unwrap();
        fs::write(
            paths.binary_metadata(),
            serde_json::to_string(&test_metadata("1.14.4")).unwrap(),
        )
        .unwrap();
        // A directory at the archive path makes the staging rename fail.
        fs::create_dir(paths.previous_binary()).unwrap();
        let script = fake_binary_script("1.15.0");
        let bytes = zip_bytes(&[("sing-box", script.as_bytes(), None)]);
        let archive = paths.inbox_dir.join("sing-box-1.15.0.zip");
        fs::write(&archive, bytes).unwrap();

        let metadata = manager.install_from_inbox(&archive, &logger).await.unwrap();

        assert_eq!(metadata.version, "1.15.0");
        assert_eq!(manager.version(&paths.binary()).await.unwrap(), "1.15.0");
        assert_eq!(manager.metadata().unwrap().version, "1.15.0");
        assert!(paths.previous_binary().is_dir());
        assert!(logger.recent(20).iter().any(|line| {
            line.level == LogLevel::Warn
                && line.message.contains("was not archived")
                && line.message.contains("previous sing-box binary")
        }));
    }

    #[tokio::test]
    async fn failed_previous_metadata_write_keeps_the_older_previous_binary() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = test_logger(&paths);
        fs::write(paths.binary(), b"v1").unwrap();
        fs::write(paths.previous_binary(), b"v0").unwrap();
        fs::write(
            paths.binary_metadata(),
            serde_json::to_string(&test_metadata("1.14.4")).unwrap(),
        )
        .unwrap();
        // A directory at previous.json makes the metadata write fail before the binary rename.
        fs::create_dir(paths.previous_binary_metadata()).unwrap();
        let script = fake_binary_script("1.15.0");
        let bytes = zip_bytes(&[("sing-box", script.as_bytes(), None)]);
        let archive = paths.inbox_dir.join("sing-box-1.15.0.zip");
        fs::write(&archive, bytes).unwrap();

        let metadata = manager.install_from_inbox(&archive, &logger).await.unwrap();

        assert_eq!(metadata.version, "1.15.0");
        assert_eq!(manager.version(&paths.binary()).await.unwrap(), "1.15.0");
        assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"v0");
        assert!(paths.previous_binary_metadata().is_dir());
        assert!(logger.recent(20).iter().any(|line| {
            line.level == LogLevel::Warn
                && line.message.contains("was not archived")
                && line.message.contains("previous sing-box metadata")
        }));
    }

    #[tokio::test]
    async fn rollback_swaps_binaries_and_metadata() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        write_fake_binary(&paths.binary(), "1.15.0");
        write_fake_binary(&paths.previous_binary(), "1.14.4");
        fs::write(
            paths.binary_metadata(),
            serde_json::to_string(&test_metadata("1.15.0")).unwrap(),
        )
        .unwrap();
        fs::write(
            paths.previous_binary_metadata(),
            serde_json::to_string(&test_metadata("1.14.4")).unwrap(),
        )
        .unwrap();

        let metadata = manager.rollback(&logger).await.unwrap();
        assert_eq!(metadata.version, "1.14.4");
        assert_eq!(manager.metadata().unwrap().version, "1.14.4");
        assert_eq!(manager.previous_metadata().unwrap().version, "1.15.0");
        let output = std::process::Command::new(paths.binary())
            .arg("version")
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("1.14.4"));

        let metadata = manager.rollback(&logger).await.unwrap();
        assert_eq!(metadata.version, "1.15.0");
        assert_eq!(manager.metadata().unwrap().version, "1.15.0");
        assert_eq!(manager.previous_metadata().unwrap().version, "1.14.4");
    }

    #[tokio::test]
    async fn rollback_restores_binaries_when_previous_metadata_write_fails() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = test_logger(&paths);
        write_fake_binary(&paths.binary(), "1.15.0");
        write_fake_binary(&paths.previous_binary(), "1.14.4");
        fs::write(
            paths.binary_metadata(),
            serde_json::to_string(&test_metadata("1.15.0")).unwrap(),
        )
        .unwrap();
        fs::create_dir(paths.previous_binary_metadata()).unwrap();

        let err = manager.rollback(&logger).await.unwrap_err();
        assert!(matches!(err, BinaryError::Io(_)));
        assert_eq!(manager.version(&paths.binary()).await.unwrap(), "1.15.0");
        assert_eq!(
            manager.version(&paths.previous_binary()).await.unwrap(),
            "1.14.4"
        );
        assert_eq!(manager.metadata().unwrap().version, "1.15.0");
        assert!(paths.previous_binary_metadata().is_dir());
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
    }

    #[tokio::test]
    async fn rollback_restores_metadata_when_version_metadata_write_fails() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = test_logger(&paths);
        write_fake_binary(&paths.binary(), "1.15.0");
        write_fake_binary(&paths.previous_binary(), "1.14.4");
        let saved_previous_metadata = serde_json::to_string(&test_metadata("1.14.4")).unwrap();
        fs::write(paths.previous_binary_metadata(), &saved_previous_metadata).unwrap();
        fs::create_dir(paths.binary_metadata()).unwrap();

        let err = manager.rollback(&logger).await.unwrap_err();
        assert!(matches!(err, BinaryError::Io(_)));
        assert_eq!(manager.version(&paths.binary()).await.unwrap(), "1.15.0");
        assert_eq!(
            manager.version(&paths.previous_binary()).await.unwrap(),
            "1.14.4"
        );
        assert_eq!(
            fs::read_to_string(paths.previous_binary_metadata()).unwrap(),
            saved_previous_metadata
        );
        assert!(paths.binary_metadata().is_dir());
        assert!(!paths.bin_dir.join("sing-box.swap").exists());
    }

    #[tokio::test]
    async fn upgrade_check_covers_the_existing_runtime_config() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let binary = paths.bin_dir.join("fake-sing-box");
        let script = "#!/bin/sh\nif [ \"$1\" = check ]; then\n  case \"$3\" in *runtime/config.json*) exit 1;; esac\nfi\nexit 0\n";
        fs::write(&binary, script).unwrap();
        fsutil::set_executable(&binary).unwrap();
        fs::write(paths.runtime_config(), "{}").unwrap();

        let manager = BinaryManager::new(paths);
        assert!(manager.check_binary(&binary).await.is_ok());
        assert!(manager.check_existing_config(&binary).await.is_err());
    }

    #[test]
    fn inbox_scan_ignores_checksum_files() {
        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        fs::write(paths.inbox_dir.join("sing-box-1.14.4.tar.gz"), b"x").unwrap();
        fs::write(paths.inbox_dir.join("sing-box-1.14.4.tar.gz.sha256"), "abc").unwrap();
        fs::write(paths.inbox_dir.join("readme.txt"), "x").unwrap();
        let manager = BinaryManager::new(paths);
        let candidates = manager.scan_inbox().unwrap();
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].has_checksum);
    }

    #[test]
    fn proxy_urls_without_a_scheme_default_to_http() {
        assert_eq!(
            normalize_proxy_url("127.0.0.1:7890"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            normalize_proxy_url("https://proxy.example:8443"),
            "https://proxy.example:8443"
        );
    }

    #[test]
    fn file_digest_matches_in_memory_digest() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("blob");
        let data: Vec<u8> = (0..200_000u32).map(|index| (index % 251) as u8).collect();
        fs::write(&path, &data).unwrap();
        assert_eq!(sha256_file(&path).unwrap(), sha256_hex(&data));
    }

    #[test]
    fn temp_asset_is_removed_on_drop() {
        let dir = TempDir::new().unwrap();
        let path = {
            let (asset, _file) = TempAsset::create(dir.path()).unwrap();
            asset.path().to_path_buf()
        };
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn installs_verified_archive_from_inbox() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = test_logger(&paths);
        let script = fake_binary_script("1.15.0");
        let bytes = zip_bytes(&[("sing-box", script.as_bytes(), None)]);
        let archive = paths.inbox_dir.join("sing-box-1.15.0.zip");
        fs::write(&archive, &bytes).unwrap();
        fs::write(format!("{}.sha256", archive.display()), sha256_hex(&bytes)).unwrap();

        let metadata = manager.install_from_inbox(&archive, &logger).await.unwrap();

        assert!(metadata.verified);
        assert_eq!(metadata.version, "1.15.0");
        assert_eq!(manager.version(&paths.binary()).await.unwrap(), "1.15.0");
    }

    #[tokio::test]
    async fn rejects_inbox_archive_with_wrong_checksum() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths.clone());
        let logger = test_logger(&paths);
        let script = fake_binary_script("1.15.0");
        let bytes = zip_bytes(&[("sing-box", script.as_bytes(), None)]);
        let archive = paths.inbox_dir.join("sing-box-1.15.0.zip");
        fs::write(&archive, &bytes).unwrap();
        fs::write(format!("{}.sha256", archive.display()), "0".repeat(64)).unwrap();

        let err = manager
            .install_from_inbox(&archive, &logger)
            .await
            .unwrap_err();

        assert!(matches!(err, BinaryError::DigestMismatch { .. }));
        assert!(!paths.binary().exists());
    }

    #[test]
    fn extracts_large_archive_entry_to_disk() {
        let dir = TempDir::new().unwrap();
        let paths = test_paths(&dir);
        paths.ensure().unwrap();
        let manager = BinaryManager::new(paths);
        let archive_path = dir.path().join("sing-box-1.99.0.tar.gz");
        let size = 16 * 1024 * 1024u64;
        {
            let file = fs::File::create(&archive_path).unwrap();
            let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            {
                let mut builder = tar::Builder::new(&mut encoder);
                let mut header = tar::Header::new_gnu();
                header.set_size(size);
                header.set_mode(0o755);
                header.set_cksum();
                builder
                    .append_data(
                        &mut header,
                        "sing-box",
                        std::io::Read::take(std::io::repeat(0), size),
                    )
                    .unwrap();
                builder.finish().unwrap();
            }
            encoder.finish().unwrap();
        }

        let temp = manager
            .extract_temp_binary(Path::new("sing-box-1.99.0.tar.gz"), &archive_path)
            .unwrap();

        assert_eq!(fs::metadata(&temp).unwrap().len(), size);
    }

    #[test]
    fn download_channels_try_direct_then_proxies() {
        let clients = download_clients(&Config::default()).unwrap();
        let channels: Vec<_> = clients.iter().map(|client| client.channel).collect();
        assert_eq!(channels.first(), Some(&DownloadChannel::Direct));
        assert_eq!(channels.last(), Some(&DownloadChannel::LocalProxy));
        if let Some(env) = channels
            .iter()
            .position(|channel| *channel == DownloadChannel::EnvProxy)
        {
            assert!(env < channels.len() - 1);
        }
    }
}
