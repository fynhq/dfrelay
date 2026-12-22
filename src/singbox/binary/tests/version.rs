use super::*;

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
fn file_digest_matches_in_memory_digest() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("blob");
    let data: Vec<u8> = (0..200_000u32).map(|index| (index % 251) as u8).collect();
    fs::write(&path, &data).unwrap();
    assert_eq!(sha256_file(&path).unwrap(), sha256_hex(&data));
}
