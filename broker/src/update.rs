//! Release updates from GitHub Releases, shared by the app and the CLI.
//!
//! A check is one request to the "latest release" address of the repository,
//! and a download is accepted only if its bytes have the SHA-256 that the
//! release's `SHA256SUMS` lists for it. Nothing is installed here: the caller
//! asks the person first. Nothing about this computer is sent but the version
//! of agentkeys.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

pub const REPO: &str = "RitoGamingPLZ/agentkeys";
pub const TAG_PREFIX: &str = "app-v";
pub const MAX_SUMS_BYTES: usize = 64 * 1024;
pub const MAX_ASSET_BYTES: u64 = 150 * 1024 * 1024;

const REPO_URL: &str = "https://github.com/RitoGamingPLZ/agentkeys";
/// Where GitHub sends a download from.
const DOWNLOAD_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest wait for the next part of a download.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest a whole request of a download may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(15);

/// A release version, `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl Version {
    /// Three numbers with dots between them, written the one usual way:
    /// no sign, no leading zero, nothing before or after.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        fn number(part: &str) -> Option<u64> {
            let usual = part.bytes().all(|b| b.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'));
            if usual { part.parse().ok() } else { None }
        }
        let mut parts = s.split('.');
        let version = Self {
            major: number(parts.next()?)?,
            minor: number(parts.next()?)?,
            patch: number(parts.next()?)?,
        };
        parts.next().is_none().then_some(version)
    }

    /// The version of a release tag such as `app-v1.2.3`.
    #[must_use]
    pub fn parse_release_tag(tag: &str) -> Option<Self> {
        Self::parse(tag.strip_prefix(TAG_PREFIX)?)
    }
}

/// A release newer than the running program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub notes_url: String,
}

/// The file of a release that fits one way agentkeys is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    WindowsInstaller,
    WindowsPortable,
    WindowsCli,
    MacosDmg,
    MacosCli,
    LinuxAppImage,
    LinuxCli,
}

impl Target {
    /// The name `.github/workflows/app-release.yml` gives the file.
    #[must_use]
    pub const fn asset_name(self) -> &'static str {
        match self {
            Self::WindowsInstaller => "agentkeys-windows-x64-setup.exe",
            Self::WindowsPortable => "agentkeys-windows-x64-portable.zip",
            Self::WindowsCli => "agentkeys-cli-windows-x64.zip",
            Self::MacosDmg => "agentkeys-macos-arm64.dmg",
            Self::MacosCli => "agentkeys-cli-macos-arm64.tar.gz",
            Self::LinuxAppImage => "agentkeys-linux-x64.AppImage",
            Self::LinuxCli => "agentkeys-cli-linux-x64.tar.gz",
        }
    }
}

/// Whether `url` is exactly the page of a release of this repository, so
/// that it may be opened in a browser.
#[must_use]
pub fn is_valid_release_url(url: &str) -> bool {
    url.strip_prefix(REPO_URL)
        .and_then(|rest| rest.strip_prefix("/releases/tag/"))
        .and_then(Version::parse_release_tag)
        .is_some()
}

/// The SHA-256 that a `SHA256SUMS` file lists for `asset`. `None`: it lists
/// none, a broken one, or two that differ.
#[must_use]
pub fn parse_checksum(sums: &str, asset: &str) -> Option<[u8; 32]> {
    let mut found = None;
    for line in sums.lines() {
        let mut words = line.split_ascii_whitespace();
        let (Some(hash), Some(name), None) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        if name.strip_prefix('*').unwrap_or(name) != asset {
            continue;
        }
        let hash = parse_sha256(hash)?;
        if found.replace(hash).is_some_and(|before| before != hash) {
            return None;
        }
    }
    found
}

fn parse_sha256(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 32];
    for (byte, i) in out.iter_mut().zip((0..).step_by(2)) {
        *byte = u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// The latest release, if it is newer than `current`.
///
/// # Errors
///
/// `current` is no version, GitHub cannot be reached, or its answer is not
/// that of a release of agentkeys.
pub async fn check_latest(current: &str) -> Result<Option<Release>, String> {
    check_latest_from(REPO_URL, current, false).await
}

async fn check_latest_from(
    base_url: &str,
    current: &str,
    allow_http: bool,
) -> Result<Option<Release>, String> {
    let running =
        Version::parse(current).ok_or_else(|| format!("'{current}' is not a version number"))?;
    let base = parse_base(base_url)?;
    let base_clean = base_url.trim_end_matches('/');
    let client = client_builder(allow_http)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(CHECK_TIMEOUT)
        .user_agent(format!("agentkeys/{current}"))
        .build()
        .map_err(|e| failed("could not check for updates", e))?;

    let url = format!("{base_clean}/releases/latest");
    let mut response = client.head(&url).send().await;
    if matches!(&response, Ok(r) if r.status() == reqwest::StatusCode::METHOD_NOT_ALLOWED) {
        response = client.get(&url).send().await;
    }
    let response = response.map_err(|e| failed("could not check for updates", e))?;

    let status = response.status();
    if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Err(format!("could not check for updates: status {status}"));
    }
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| response.url().join(v).ok())
        .ok_or("could not check for updates: the answer names no release")?;
    let prefix = format!("{}/releases/tag/", base.path().trim_end_matches('/'));
    let latest = Some(&location)
        .filter(|l| same_server(l, &base) && l.query().is_none() && l.fragment().is_none())
        .and_then(|l| l.path().strip_prefix(&prefix))
        .and_then(Version::parse_release_tag)
        .ok_or("could not check for updates: the latest release is not one of agentkeys")?;
    if latest <= running {
        return Ok(None);
    }

    let tag = format!("{TAG_PREFIX}{latest}");
    let notes_url = format!("{base_clean}/releases/tag/{tag}");
    if !allow_http && !is_valid_release_url(&notes_url) {
        return Err("could not check for updates: unexpected release address".into());
    }
    Ok(Some(Release {
        version: latest.to_string(),
        tag,
        notes_url,
    }))
}

/// Download the file of `release` for `target` into `dest_dir` and check its
/// SHA-256 against the release's `SHA256SUMS`. On any error no file is left.
///
/// # Errors
///
/// The release is no release of agentkeys, the download fails or is too
/// large, no checksum is listed, or the file does not have it.
pub async fn download_verified(
    release: &Release,
    target: Target,
    dest_dir: &Path,
) -> Result<PathBuf, String> {
    download_verified_from(REPO_URL, release, target, dest_dir, false).await
}

async fn download_verified_from(
    base_url: &str,
    release: &Release,
    target: Target,
    dest_dir: &Path,
    allow_http: bool,
) -> Result<PathBuf, String> {
    let version = Version::parse_release_tag(&release.tag)
        .filter(|v| v.to_string() == release.version)
        .ok_or("that is not a release of agentkeys")?;
    let client = download_client(&parse_base(base_url)?, allow_http)?;
    let files = format!(
        "{}/releases/download/{TAG_PREFIX}{version}",
        base_url.trim_end_matches('/')
    );

    let asset = target.asset_name();
    let sums = fetch_sums(&client, &format!("{files}/SHA256SUMS")).await?;
    let expected = parse_checksum(&sums, asset)
        .ok_or_else(|| format!("the release lists no usable checksum for {asset}"))?;
    let path = dest_dir.join(asset);
    fetch_asset(
        &client,
        &format!("{files}/{asset}"),
        &path,
        &expected,
        MAX_ASSET_BYTES,
    )
    .await?;
    Ok(path)
}

fn parse_base(base_url: &str) -> Result<Url, String> {
    Url::parse(base_url).map_err(|e| format!("bad release address: {e}"))
}

fn client_builder(allow_http: bool) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .https_only(!allow_http);
    // As in mcp-warden: a proxy would read plain http.
    if allow_http {
        builder.no_proxy()
    } else {
        builder
    }
}

fn download_client(base: &Url, allow_http: bool) -> Result<reqwest::Client, String> {
    let base = base.clone();
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() <= MAX_REDIRECTS
            && redirect_allowed(attempt.url(), &base, allow_http)
        {
            attempt.follow()
        } else {
            attempt.error("redirect not allowed")
        }
    });
    client_builder(allow_http)
        .redirect(policy)
        .read_timeout(READ_TIMEOUT)
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent("agentkeys")
        .build()
        .map_err(|e| failed("could not download the update", e))
}

fn same_server(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
        && a.username().is_empty()
        && a.password().is_none()
}

/// Plain http is for tests only, and then stays on the one server.
fn redirect_allowed(to: &Url, base: &Url, allow_http: bool) -> bool {
    if allow_http {
        return same_server(to, base);
    }
    to.scheme() == "https"
        && to.port_or_known_default() == Some(443)
        && to.host_str().is_some_and(|h| DOWNLOAD_HOSTS.contains(&h))
}

/// Without the address: that of a download carries a signature.
fn failed(what: &str, e: reqwest::Error) -> String {
    format!("{what}: {}", e.without_url())
}

async fn get(client: &reqwest::Client, url: &str) -> Result<reqwest::Response, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| failed("could not download the update", e))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("could not download the update: status {status}"));
    }
    Ok(response)
}

async fn fetch_sums(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let mut response = get(client, url).await?;
    let mut out = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| failed("could not download the checksums", e))?
    {
        if out.len() + chunk.len() > MAX_SUMS_BYTES {
            return Err("the checksum file is too large".into());
        }
        out.extend_from_slice(&chunk);
    }
    String::from_utf8(out).map_err(|_| "the checksum file is not text".into())
}

/// Removes a file that was not downloaded and checked to the end.
struct Partial<'a> {
    path: &'a Path,
    keep: bool,
}

impl Drop for Partial<'_> {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(self.path);
        }
    }
}

async fn fetch_asset(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    expected: &[u8; 32],
    max_bytes: u64,
) -> Result<(), String> {
    let cannot_write = |e: io::Error| format!("could not save the update: {e}");
    let mut response = get(client, url).await?;
    // A new file, never one that is there or that a link points to.
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(cannot_write(e)),
        _ => {}
    }
    // Before the file, so that the file is closed before it is removed.
    let mut partial = Partial { path, keep: true };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(cannot_write)?;
    partial.keep = false;

    let mut hash = Sha256::new();
    let mut size = 0_u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| failed("could not download the update", e))?
    {
        size = size.saturating_add(chunk.len() as u64);
        if size > max_bytes {
            return Err("the download is too large".into());
        }
        hash.update(&chunk);
        file.write_all(&chunk).map_err(cannot_write)?;
    }
    file.sync_all().map_err(cannot_write)?;

    let different = hash
        .finalize()
        .iter()
        .zip(expected)
        .fold(0, |acc, (a, b)| acc | (a ^ b));
    if different != 0 {
        return Err("the download does not match its checksum".into());
    }
    partial.keep = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Book;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const BYTES: &[u8] = b"a new agentkeys";

    fn version(major: u64, minor: u64, patch: u64) -> Version {
        Version {
            major,
            minor,
            patch,
        }
    }

    fn release() -> Release {
        Release {
            version: "1.2.3".into(),
            tag: "app-v1.2.3".into(),
            notes_url: format!("{REPO_URL}/releases/tag/app-v1.2.3"),
        }
    }

    fn line(bytes: &[u8], name: &str) -> String {
        format!("{}  {name}\n", crate::hex(&Sha256::digest(bytes)))
    }

    async fn serve(server: &MockServer, verb: &str, at: &str, answer: ResponseTemplate) {
        Mock::given(method(verb))
            .and(path(at))
            .respond_with(answer)
            .mount(server)
            .await;
    }

    /// The files of release 1.2.3.
    async fn publish(server: &MockServer, sums: &str) {
        let files = "/releases/download/app-v1.2.3";
        let text = ResponseTemplate::new(200).set_body_string(sums);
        serve(server, "GET", &format!("{files}/SHA256SUMS"), text).await;
        let asset = ResponseTemplate::new(200).set_body_bytes(BYTES);
        let name = Target::LinuxCli.asset_name();
        serve(server, "GET", &format!("{files}/{name}"), asset).await;
    }

    async fn download(server: &MockServer, dir: &Path) -> Result<PathBuf, String> {
        download_verified_from(&server.uri(), &release(), Target::LinuxCli, dir, true).await
    }

    fn redirect_to(location: &str) -> ResponseTemplate {
        ResponseTemplate::new(302).insert_header("location", location)
    }

    fn is_empty(dir: &Path) -> bool {
        std::fs::read_dir(dir).unwrap().next().is_none()
    }

    #[test]
    fn versions_and_tags_are_read_strictly() {
        assert_eq!(Version::parse("0.1.20"), Some(version(0, 1, 20)));
        assert_eq!(version(10, 0, 3).to_string(), "10.0.3");
        assert!(version(0, 10, 0) > version(0, 9, 9));
        assert!(version(1, 0, 0) > version(0, 99, 99));
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.02.3",
            "+1.2.3",
            "1.2.3-rc1",
            "1.2.3+build",
            " 1.2.3",
            "1.2.3 ",
            "1..3",
            "v1.2.3",
            "1.2.x",
            "1.2.99999999999999999999",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert_eq!(
            Version::parse_release_tag("app-v1.2.3"),
            Some(version(1, 2, 3))
        );
        for bad in ["v1.2.3", "1.2.3", "APP-V1.2.3", "app-vapp-v1.2.3", "app-v"] {
            assert_eq!(Version::parse_release_tag(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_release_page_of_this_repository_is_a_release_url() {
        let page = format!("https://github.com/{REPO}/releases/tag/{TAG_PREFIX}1.2.3");
        assert!(is_valid_release_url(&page));
        for bad in [
            "http://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3",
            "https://github.com/someone/agentkeys/releases/tag/app-v1.2.3",
            "https://github.com.example.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/v1.2.3",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3/x",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3/../..",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3?a=b",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3#a",
            "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3\n",
            " https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v1.2.3",
        ] {
            assert!(!is_valid_release_url(bad), "{bad:?}");
        }
    }

    #[test]
    fn checksums_are_read_strictly() {
        let a = "ab".repeat(32);
        let want = Some([0xab; 32]);
        let other = format!("{}  other\n", "cd".repeat(32));
        assert_eq!(parse_checksum(&format!("{other}{a}  file\n"), "file"), want);
        assert_eq!(parse_checksum(&format!("{a} *file\r\n"), "file"), want);
        assert_eq!(
            parse_checksum(&format!("{}  file", a.to_uppercase()), "file"),
            want
        );
        assert_eq!(
            parse_checksum(&format!("{a}  file\n{a}  file\n"), "file"),
            want
        );
        for bad in [
            String::new(),
            other,
            format!("{}  file", "zz".repeat(32)),
            format!("{}  file", "+a".repeat(32)),
            format!("{}  file", &a[..62]),
            format!("{a}ab  file"),
            format!("{a}  file.sig"),
            format!("{a}  **file"),
            format!("{a}  file\n{}  file\n", "cd".repeat(32)),
            format!("{a}  file\nnonsense  file\n"),
        ] {
            assert_eq!(parse_checksum(&bad, "file"), None, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn a_newer_release_is_reported_and_no_other() {
        let server = MockServer::start().await;
        let answer = redirect_to("/releases/tag/app-v1.2.3");
        serve(&server, "HEAD", "/releases/latest", answer).await;
        let uri = server.uri();
        let found = check_latest_from(&uri, "1.2.2", true).await.unwrap();
        assert_eq!(
            found,
            Some(Release {
                notes_url: format!("{uri}/releases/tag/app-v1.2.3"),
                ..release()
            })
        );
        for current in ["1.2.3", "1.3.0"] {
            assert_eq!(check_latest_from(&uri, current, true).await, Ok(None));
        }
        assert!(check_latest_from(&uri, "dev", true).await.is_err());
        assert!(check_latest_from(&uri, "1.2.2", false).await.is_err());
    }

    #[tokio::test]
    async fn a_check_falls_back_to_get() {
        let server = MockServer::start().await;
        let refused = ResponseTemplate::new(405);
        serve(&server, "HEAD", "/releases/latest", refused).await;
        let answer = redirect_to(&format!("{}/releases/tag/app-v2.0.0", server.uri()));
        serve(&server, "GET", "/releases/latest", answer).await;
        let found = check_latest_from(&server.uri(), "1.0.0", true).await;
        assert_eq!(found.unwrap().unwrap().version, "2.0.0");
    }

    #[tokio::test]
    async fn a_check_rejects_other_answers() {
        let foreign = MockServer::start().await;
        for answer in [
            redirect_to(&format!("{}/releases/tag/app-v9.0.0", foreign.uri())),
            redirect_to("/releases/tag/v9.0.0"),
            redirect_to("/releases/tag/app-v9.0.0-rc1"),
            redirect_to("/releases/tag/app-v9.0.0?x=1"),
            redirect_to("/releases"),
            ResponseTemplate::new(302),
            ResponseTemplate::new(200),
            ResponseTemplate::new(404),
        ] {
            let server = MockServer::start().await;
            serve(&server, "HEAD", "/releases/latest", answer).await;
            let found = check_latest_from(&server.uri(), "1.0.0", true).await;
            assert!(found.is_err(), "{found:?}");
        }
    }

    #[tokio::test]
    async fn a_download_with_the_listed_checksum_is_kept() {
        let server = MockServer::start().await;
        publish(&server, &line(BYTES, Target::LinuxCli.asset_name())).await;
        let dir = tempfile::tempdir().unwrap();
        // A file left from before is replaced.
        std::fs::write(dir.path().join(Target::LinuxCli.asset_name()), "old").unwrap();
        let file = download(&server, dir.path()).await.unwrap();
        assert_eq!(file, dir.path().join(Target::LinuxCli.asset_name()));
        assert_eq!(std::fs::read(file).unwrap(), BYTES);
    }

    #[tokio::test]
    async fn a_download_with_another_checksum_is_removed() {
        let server = MockServer::start().await;
        publish(&server, &line(b"other", Target::LinuxCli.asset_name())).await;
        let dir = tempfile::tempdir().unwrap();
        let error = download(&server, dir.path()).await.unwrap_err();
        assert!(error.contains("does not match"), "{error}");
        assert!(is_empty(dir.path()));
    }

    #[tokio::test]
    async fn nothing_is_downloaded_without_a_checksum() {
        for sums in [line(BYTES, "another-file"), "x".repeat(MAX_SUMS_BYTES + 1)] {
            let server = MockServer::start().await;
            publish(&server, &sums).await;
            let dir = tempfile::tempdir().unwrap();
            assert!(download(&server, dir.path()).await.is_err());
            assert!(is_empty(dir.path()));
        }
    }

    #[tokio::test]
    async fn a_download_over_the_size_limit_is_removed() {
        let server = MockServer::start().await;
        publish(&server, "").await;
        let dir = tempfile::tempdir().unwrap();
        let name = Target::LinuxCli.asset_name();
        let file = dir.path().join(name);
        let url = format!("{}/releases/download/app-v1.2.3/{name}", server.uri());
        let base = parse_base(&server.uri()).unwrap();
        let client = download_client(&base, true).unwrap();
        let expected = Sha256::digest(BYTES).into();
        let error = fetch_asset(&client, &url, &file, &expected, 3)
            .await
            .unwrap_err();
        assert!(error.contains("too large"), "{error}");
        assert!(is_empty(dir.path()));
    }

    #[tokio::test]
    async fn a_download_is_not_redirected_to_another_server() {
        let other = MockServer::start().await;
        publish(&other, &line(BYTES, Target::LinuxCli.asset_name())).await;
        let server = MockServer::start().await;
        let sums = "/releases/download/app-v1.2.3/SHA256SUMS";
        let answer = redirect_to(&format!("{}{sums}", other.uri()));
        serve(&server, "GET", sums, answer).await;
        let dir = tempfile::tempdir().unwrap();
        assert!(download(&server, dir.path()).await.is_err());
        assert!(is_empty(dir.path()));
        assert!(other.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn only_a_release_of_agentkeys_is_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        for (version, tag) in [
            ("1.2.3", "app-v1.2.4"),
            ("1.2.3", "v1.2.3"),
            ("../x", "app-v../x"),
        ] {
            let bad = Release {
                version: version.into(),
                tag: tag.into(),
                ..release()
            };
            assert!(
                download_verified(&bad, Target::LinuxCli, dir.path())
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn redirects_stay_with_github() {
        let base = Url::parse(REPO_URL).unwrap();
        let ok = |to: &str| redirect_allowed(&Url::parse(to).unwrap(), &base, false);
        for host in DOWNLOAD_HOSTS {
            assert!(ok(&format!("https://{host}/a?sig=b")));
        }
        for bad in [
            "http://github.com/a",
            "https://github.com:8443/a",
            "https://example.com/a",
            "https://raw.githubusercontent.com/a",
            "https://github.com.example.com/a",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    #[test]
    fn update_checks_are_on_unless_turned_off() {
        let mut book = Book::default();
        assert!(!book.no_update_check);
        assert_eq!(toml::to_string(&book).unwrap(), "");
        book.no_update_check = true;
        let file = toml::to_string(&book).unwrap();
        assert_eq!(file, "no_update_check = true\n");
        assert!(toml::from_str::<Book>(&file).unwrap().no_update_check);
    }
}
