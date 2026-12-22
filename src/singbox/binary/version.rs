use super::*;

use std::io::Read;

pub(super) fn metadata_matches_binary(metadata: &BinaryMetadata, binary: &Path) -> bool {
    metadata.sha256.as_deref().is_some_and(|expected| {
        sha256_file(binary).is_ok_and(|actual| actual.eq_ignore_ascii_case(expected))
    })
}

pub(super) fn sha256_file(path: &Path) -> io::Result<String> {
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

pub(super) fn parse_version_output(output: &str) -> Option<String> {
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

pub(super) fn release_is_newer(release: &str, current: Option<&str>) -> bool {
    current.is_none_or(|current| is_newer_version(release, current))
}

pub(super) fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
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

pub(super) fn version_parts(version: &str) -> (Vec<u64>, bool) {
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

pub(super) fn is_supported_manual_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".zip")
        || lower == "sing-box"
        || lower.starts_with("sing-box-")
}

pub(super) fn sidecar_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".sha256");
    PathBuf::from(name)
}

pub(super) fn file_sha256(path: &Path) -> Option<String> {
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

pub(super) fn read_sidecar_checksum(path: &Path) -> Result<Option<String>, BinaryError> {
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
