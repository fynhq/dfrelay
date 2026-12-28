use super::*;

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
fn attempts_expand_mirrors_across_available_channels() {
    let clients = [
        ChannelClient {
            channel: DownloadChannel::Direct,
            client: reqwest::Client::new(),
        },
        ChannelClient {
            channel: DownloadChannel::EnvProxy,
            client: reqwest::Client::new(),
        },
    ];
    let attempts = download_attempts(
        &clients,
        &["https://mirror.example".to_string()],
        "https://github.com/x/y",
    );
    let labels: Vec<&str> = attempts.iter().map(|(kind, _, _)| *kind).collect();
    assert_eq!(labels, ["direct", "mirror", "env-proxy", "mirror"]);
    assert!(attempts[1].2.starts_with("https://mirror.example/"));
}

#[test]
fn redirects_to_private_or_local_targets_are_rejected() {
    let locations = [
        format!("https://{}/x", std::net::Ipv4Addr::LOCALHOST),
        format!("https://{}/x", std::net::Ipv4Addr::new(10, 0, 0, 1)),
        format!("https://[{}]/x", std::net::Ipv6Addr::LOCALHOST),
        "https://localhost/x".to_string(),
        "http://example.com/x".to_string(),
    ];
    for location in locations {
        assert!(
            redirect_target("https://github.com/a", &location).is_err(),
            "{location}"
        );
    }
    assert_eq!(
        redirect_target("https://github.com/a", "https://objects.example.com/x").unwrap(),
        "https://objects.example.com/x"
    );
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
        let mut encoder = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default());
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
    assert!(validate_https_url("https://github.com/a").is_ok());
    assert!(validate_https_url("http://github.com/a").is_err());
    assert!(validate_https_url("file:///etc/passwd").is_err());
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
fn skips_zip_symlink_entries() {
    let bytes = zip_bytes(&[("sing-box", b"/etc/passwd", Some(0o120777))]);
    assert!(extract_zip(&bytes).is_err());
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
