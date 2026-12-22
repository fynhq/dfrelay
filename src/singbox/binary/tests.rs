use super::download::*;
use super::version::*;
use crate::config::Config;
use crate::logging::{LogLevel, Logger};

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

fn write_rollback_journal_for_test(paths: &Paths, journal: &RollbackJournal) {
    let text = serde_json::to_vec(journal).unwrap();
    fsutil::write_private_atomic(&paths.bin_dir.join("rollback.journal"), text.as_slice()).unwrap();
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

mod download;
mod install;
mod rollback;
mod version;
