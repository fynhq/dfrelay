use super::download::{extract_zip_to, run_cli_check};
use super::version::{metadata_matches_binary, read_sidecar_checksum, sha256_file};
use super::*;

use std::io::{BufReader, BufWriter, Write};

use jiff::ZonedDateTime;

use crate::logging::{LogLevel, Logger};

impl BinaryManager {
    // Downloads stream through a temp asset; remove ones left by a crash.
    pub(super) fn remove_stale_assets(&self) {
        let Ok(entries) = fs::read_dir(&self.paths.bin_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if (name.starts_with(".asset") && name.ends_with(".tmp"))
                || name == "sing-box.new"
                || name == "sing-box.recovered"
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    pub(super) fn install_journal_path(&self) -> PathBuf {
        self.paths.bin_dir.join("install.journal")
    }

    fn read_install_journal(&self) -> Option<InstallJournal> {
        let text = fs::read_to_string(self.install_journal_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub(super) fn write_install_journal(
        &self,
        journal: &InstallJournal,
    ) -> Result<(), BinaryError> {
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
            let source = path.to_path_buf();
            let actual = tokio::task::spawn_blocking(move || sha256_file(&source))
                .await
                .map_err(blocking_join_error)??;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(BinaryError::DigestMismatch {
                    expected: expected.to_string(),
                    actual,
                });
            }
        }
        let (temp, actual_version) = self.prepare_temp_binary(path, path).await?;
        let verified = checksum.is_some();
        let manager = self.clone();
        let temp_copy = temp.clone();
        let version_copy = actual_version.clone();
        let source = path.to_path_buf();
        let worker_logger = logger.clone();
        let metadata = tokio::task::spawn_blocking(move || {
            manager.install_temp_binary(
                &temp_copy,
                &version_copy,
                &source,
                verified,
                &worker_logger,
            )
        })
        .await
        .map_err(blocking_join_error)??;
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
        let new_target_sha256 = sha256_file(&previous).map_err(|err| {
            BinaryError::Io(io::Error::new(
                err.kind(),
                format!("cannot hash the previous sing-box binary: {err}"),
            ))
        })?;
        let metadata = match previous_metadata.as_ref() {
            Some(metadata)
                if metadata.version == version && metadata_matches_binary(metadata, &previous) =>
            {
                metadata.clone()
            }
            Some(metadata) if metadata.version == version => BinaryMetadata {
                sha256: Some(new_target_sha256.clone()),
                verified: false,
                ..metadata.clone()
            },
            _ => self.minimal_metadata(&version, &new_target_sha256),
        };
        let new_version_metadata = serde_json::to_string_pretty(&metadata)
            .map_err(|err| BinaryError::Version(err.to_string()))?;
        let archived_current_metadata = if had_current {
            let normalized = self.metadata().and_then(|metadata| {
                normalized_metadata_for_binary(&metadata, &target)
                    .and_then(|metadata| serde_json::to_string_pretty(&metadata).ok())
            });
            normalized.or(current_metadata.clone())
        } else {
            None
        };
        self.write_rollback_journal(&RollbackJournal {
            new_target_sha256,
            new_version_metadata,
            new_previous_metadata: archived_current_metadata.clone(),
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

        let write_previous = match archived_current_metadata.as_deref() {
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

    pub(super) async fn install_archive(
        &self,
        archive: &Path,
        asset: &ReleaseAsset,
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
        let manager = self.clone();
        let temp_copy = temp.clone();
        let version_copy = version.clone();
        let source = PathBuf::from(&asset.url);
        let worker_logger = logger.clone();
        let metadata = tokio::task::spawn_blocking(move || {
            manager.install_temp_binary(
                &temp_copy,
                &version_copy,
                &source,
                verified,
                &worker_logger,
            )
        })
        .await
        .map_err(blocking_join_error)??;
        Ok(metadata)
    }

    async fn prepare_temp_binary(
        &self,
        name: &Path,
        source: &Path,
    ) -> Result<(PathBuf, String), BinaryError> {
        let manager = self.clone();
        let name = name.to_path_buf();
        let source = source.to_path_buf();
        let temp = tokio::task::spawn_blocking(move || manager.extract_temp_binary(&name, &source))
            .await
            .map_err(blocking_join_error)??;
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

    pub(super) async fn check_existing_config(&self, binary: &Path) -> Result<(), BinaryError> {
        let runtime = self.paths.runtime_config();
        if runtime.is_file() {
            self.check_config_file(binary, &runtime).await
        } else {
            self.check_binary(binary).await
        }
    }

    pub(super) async fn check_binary(&self, binary: &Path) -> Result<(), BinaryError> {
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
    pub(super) fn extract_temp_binary(
        &self,
        name: &Path,
        source: &Path,
    ) -> Result<PathBuf, BinaryError> {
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
    pub(super) fn write_temp_binary(&self, bytes: &[u8]) -> Result<PathBuf, BinaryError> {
        fsutil::ensure_owned_private_dir(&self.paths.bin_dir)?;
        let temp = self.paths.bin_dir.join("sing-box.new");
        fsutil::write_private_file(&temp, bytes)?;
        fsutil::set_executable(&temp)?;
        Ok(temp)
    }

    pub(super) fn install_temp_binary(
        &self,
        temp: &Path,
        version: &str,
        source: &Path,
        verified: bool,
        logger: &Logger,
    ) -> Result<BinaryMetadata, BinaryError> {
        let target = self.paths.binary();
        let previous = self.paths.previous_binary();
        // RELIABILITY: recover a leftover swap after a crash; exec may report ETXTBSY until forked write handles close.
        self.recover_interrupted_install(&target, &previous);

        let current_metadata = fs::read_to_string(self.paths.binary_metadata()).ok();
        let previous_metadata = fs::read_to_string(self.paths.previous_binary_metadata()).ok();
        let had_target = target.is_file();
        let old_binary_sha256 = had_target.then(|| sha256_file(&target).ok()).flatten();
        let new_binary_sha256 = sha256_file(temp)?;
        let staging = self.paths.bin_dir.join("sing-box.swap");
        let old_size = fs::metadata(&target).ok().map(|metadata| metadata.len());
        let new_size = fs::metadata(temp)?.len();
        let metadata = BinaryMetadata {
            version: version.to_string(),
            source: source.display().to_string(),
            sha256: Some(new_binary_sha256.clone()),
            installed_at: ZonedDateTime::now()
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string(),
            verified,
        };
        self.write_install_journal(&InstallJournal {
            old_metadata: current_metadata.clone(),
            new_metadata: metadata.clone(),
            old_binary_sha256,
            new_binary_sha256: Some(new_binary_sha256),
            previous_metadata: previous_metadata.clone(),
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
            self.archive_previous_binary(
                &staging,
                &previous,
                current_metadata.as_deref(),
                previous_metadata,
            )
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
        saved_metadata: Option<String>,
    ) -> Option<String> {
        let metadata_path = self.paths.previous_binary_metadata();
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

    pub(super) fn recover_interrupted_install(&self, target: &Path, previous: &Path) {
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
        let swapped = sha256_file(target)
            .is_ok_and(|sha| sha.eq_ignore_ascii_case(&journal.new_target_sha256));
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
                        journal.previous_metadata.clone(),
                    );
                }
            } else if staging_exists {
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

    fn minimal_metadata(&self, version: &str, sha256: &str) -> BinaryMetadata {
        BinaryMetadata {
            version: version.to_string(),
            source: "rollback".to_string(),
            sha256: Some(sha256.to_string()),
            installed_at: ZonedDateTime::now()
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string(),
            verified: false,
        }
    }
}

fn normalized_metadata_for_binary(
    metadata: &BinaryMetadata,
    binary: &Path,
) -> Option<BinaryMetadata> {
    if metadata_matches_binary(metadata, binary) {
        return Some(metadata.clone());
    }
    let sha256 = sha256_file(binary).ok()?;
    Some(BinaryMetadata {
        sha256: Some(sha256),
        verified: false,
        ..metadata.clone()
    })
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

fn journal_target_is_new(target: &Path, journal: &InstallJournal) -> bool {
    let actual = sha256_file(target).ok();
    if hash_matches(journal.old_binary_sha256.as_deref(), actual.as_deref()) {
        return false;
    }
    if hash_matches(journal.new_binary_sha256.as_deref(), actual.as_deref()) {
        return true;
    }
    if journal.old_binary_sha256.is_some() || journal.new_binary_sha256.is_some() {
        return false;
    }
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

fn blocking_join_error(err: tokio::task::JoinError) -> BinaryError {
    BinaryError::Io(io::Error::other(format!("blocking task failed: {err}")))
}

fn hash_matches(expected: Option<&str>, actual: Option<&str>) -> bool {
    expected
        .is_some_and(|expected| actual.is_some_and(|actual| actual.eq_ignore_ascii_case(expected)))
}
