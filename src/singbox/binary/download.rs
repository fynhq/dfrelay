use super::version::{metadata_matches_binary, release_is_newer};
use super::*;

use std::io::{BufWriter, Read, Write};

use reqwest::{Client, Proxy};

use crate::config::Config;
use crate::logging::{LogLevel, Logger};

impl BinaryManager {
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
                err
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
                    let retryable = is_retryable_download_error(&err);
                    last_failure = Some(err);
                    if !retryable {
                        break;
                    }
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
        self.install_archive(verified.path(), asset, true, logger)
            .await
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
        for prefix in mirrors {
            attempts.push(("mirror", &channel.client, mirror_url(prefix, url)));
        }
    }
    attempts
}

fn is_retryable_download_error(err: &BinaryError) -> bool {
    match err {
        BinaryError::Network(_) | BinaryError::DigestMismatch { .. } | BinaryError::Archive(_) => {
            true
        }
        BinaryError::Http(status) => {
            *status == 408 || *status == 429 || (500..=599).contains(status)
        }
        _ => false,
    }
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

pub(super) async fn output_with_retry(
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
pub(super) fn summarize_check_stderr(stderr: &str) -> String {
    let cleaned = crate::text::sanitize_owned(stderr.trim().to_string());
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::text::truncate_summary(&collapsed, CHECK_ERROR_SUMMARY_BYTES)
}

pub(super) fn env_proxy_url() -> Option<String> {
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

pub(super) fn normalize_proxy_url(value: &str) -> String {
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

pub(super) fn validate_https_url(url: &str) -> Result<(), BinaryError> {
    let parsed =
        url::Url::parse(url).map_err(|_| BinaryError::Network("invalid URL".to_string()))?;
    if parsed.scheme() != "https" {
        return Err(BinaryError::Network(
            "downloaded URL must use HTTPS".to_string(),
        ));
    }
    Ok(())
}

async fn https_get(client: &Client, url: &str) -> Result<reqwest::Response, BinaryError> {
    let mut current = url.to_string();
    for _ in 0..=MAX_DOWNLOAD_REDIRECTS {
        validate_https_url(&current)?;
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

pub(super) fn redirect_target(current: &str, location: &str) -> Result<String, BinaryError> {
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
    match target.host() {
        Some(url::Host::Ipv4(ip)) if crate::subscription::fetch::is_blocked_target(&ip.into()) => {
            return Err(BinaryError::Network(
                "download redirected to a non-public address".to_string(),
            ));
        }
        Some(url::Host::Ipv6(ip)) if crate::subscription::fetch::is_blocked_target(&ip.into()) => {
            return Err(BinaryError::Network(
                "download redirected to a non-public address".to_string(),
            ));
        }
        Some(url::Host::Domain(domain))
            if domain.eq_ignore_ascii_case("localhost") || domain.ends_with(".localhost") =>
        {
            return Err(BinaryError::Network(
                "download redirected to a non-public address".to_string(),
            ));
        }
        _ => {}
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
    let bytes = crate::http_body::read_limited(response, crate::http_body::JSON_BODY_LIMIT)
        .await
        .map_err(BinaryError::Network)?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|err| BinaryError::Network(err.to_string()))?;
    release_asset(&value, std::env::consts::OS, std::env::consts::ARCH).ok_or(BinaryError::NoAsset)
}

pub(super) fn release_asset(
    value: &serde_json::Value,
    os: &str,
    arch: &str,
) -> Option<ReleaseAsset> {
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
    tokio::time::timeout(
        DOWNLOAD_TOTAL_TIMEOUT,
        download_and_verify_inner(client, url, expected_digest, dir),
    )
    .await
    .map_err(|_| BinaryError::Network("download timed out".to_string()))?
}

async fn download_and_verify_inner(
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

pub(super) fn digest_matches(expected: &str, actual: &str) -> bool {
    let expected = expected.trim_start_matches("sha256:");
    actual.eq_ignore_ascii_case(expected)
}

// Stream the zip entry straight to the destination writer.
pub(super) fn extract_zip_to<R: Read + io::Seek, W: Write>(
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
