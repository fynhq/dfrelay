use super::*;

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
    let result = manager.install_temp_binary(&temp, "1.15.0", Path::new("test"), true, &logger);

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
            old_binary_sha256: Some(sha256_hex(b"old")),
            new_binary_sha256: Some(sha256_hex(b"new")),
            old_size: Some(3),
            new_size: 3,
            previous_metadata: None,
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
            old_binary_sha256: Some(sha256_hex(b"old")),
            new_binary_sha256: Some(sha256_hex(b"new")),
            old_size: Some(3),
            new_size: 3,
            previous_metadata: None,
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
    assert!(!keep.exists());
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
        .install_temp_binary(&temp, "1.15.0", Path::new("test"), true, &logger)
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
        .install_temp_binary(&temp, "1.15.0", Path::new("test"), true, &logger)
        .unwrap();
    assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"v1");
    assert_eq!(fs::read(paths.binary()).unwrap(), b"v2");

    let temp = manager.write_temp_binary(b"v3").unwrap();
    manager
        .install_temp_binary(&temp, "1.16.0", Path::new("test"), true, &logger)
        .unwrap();
    assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"v2");
    assert_eq!(fs::read(paths.binary()).unwrap(), b"v3");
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
fn temp_asset_is_removed_on_drop() {
    let dir = TempDir::new().unwrap();
    let path = {
        let (asset, _file) = TempAsset::create(dir.path()).unwrap();
        asset.path().to_path_buf()
    };
    assert!(!path.exists());
}

#[tokio::test]
async fn installs_unverified_raw_binary_with_its_own_digest() {
    let dir = TempDir::new().unwrap();
    let paths = test_paths(&dir);
    paths.ensure().unwrap();
    let manager = BinaryManager::new(paths.clone());
    let logger = test_logger(&paths);
    let binary = paths.inbox_dir.join("sing-box-custom");
    fs::write(&binary, fake_binary_script("1.15.1")).unwrap();

    let metadata = manager.install_from_inbox(&binary, &logger).await.unwrap();

    assert!(!metadata.verified);
    assert_eq!(
        metadata.sha256.as_deref(),
        Some(sha256_file(&paths.binary()).unwrap().as_str())
    );
    assert!(metadata_matches_binary(&metadata, &paths.binary()));
}

#[test]
fn install_journal_uses_binary_digests_when_legacy_metadata_is_stale() {
    let dir = TempDir::new().unwrap();
    let paths = test_paths(&dir);
    paths.ensure().unwrap();
    let manager = BinaryManager::new(paths.clone());
    let stale = |version: &str| BinaryMetadata {
        version: version.to_string(),
        source: "test".to_string(),
        sha256: Some(sha256_hex(b"archive-digest")),
        installed_at: "2026-11-01 00:00:00".to_string(),
        verified: true,
    };
    fs::write(paths.binary(), b"new").unwrap();
    fs::write(paths.previous_binary(), b"older").unwrap();
    fs::write(paths.bin_dir.join("sing-box.swap"), b"old").unwrap();
    fs::write(
        paths.binary_metadata(),
        serde_json::to_string_pretty(&stale("1.0.0")).unwrap(),
    )
    .unwrap();
    manager
        .write_install_journal(&InstallJournal {
            old_metadata: Some(serde_json::to_string_pretty(&stale("1.0.0")).unwrap()),
            new_metadata: stale("1.1.0"),
            old_binary_sha256: Some(sha256_hex(b"old")),
            new_binary_sha256: Some(sha256_hex(b"new")),
            old_size: Some(3),
            new_size: 3,
            previous_metadata: None,
        })
        .unwrap();

    manager.recover_install();

    assert_eq!(fs::read(paths.binary()).unwrap(), b"new");
    assert_eq!(fs::read(paths.previous_binary()).unwrap(), b"old");
    assert_eq!(manager.metadata().unwrap().version, "1.1.0");
    assert!(!paths.bin_dir.join("sing-box.swap").exists());
    assert!(!manager.install_journal_path().exists());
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
    assert_eq!(
        metadata.sha256.as_deref(),
        Some(sha256_file(&paths.binary()).unwrap().as_str())
    );
    assert!(metadata_matches_binary(
        &manager.metadata().unwrap(),
        &paths.binary()
    ));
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
