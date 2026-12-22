use super::*;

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
