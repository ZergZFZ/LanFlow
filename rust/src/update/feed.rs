use super::{MAX_ASSET, RELEASES_URL, http::{Target, Transport, fetch}};
use serde::Deserialize;
use std::{fmt, time::Instant};

pub(super) const PAGE_SIZE: usize = 30;
pub(super) const MAX_PAGES: usize = 6;
pub(super) const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Release {
    version: Version,
    size: usize,
    sha256: [u8; 32],
}

impl Release {
    pub(crate) fn version(&self) -> String { self.version.to_string() }
    pub(crate) fn tag(&self) -> String { format!("rust-v{}", self.version) }
    pub(crate) fn release_url(&self) -> String { format!("{RELEASES_URL}/tag/{}", self.tag()) }
    /// Canonical public asset origin for attachment policy, not the CDN redirect URL.
    pub(crate) fn download_url(&self) -> String { download_url(self.version) }
    pub(crate) fn size(&self) -> usize { self.size }
    pub(super) fn download_path(&self) -> String { download_path(self.version) }
    pub(super) fn sha256(&self) -> [u8; 32] { self.sha256 }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Version(u32, u32, u32);

impl Version {
    pub(super) fn parse(text: &str) -> Option<Self> {
        fn part(text: &str) -> Option<u32> {
            if text.is_empty() || (text.len() > 1 && text.starts_with('0'))
                || !text.bytes().all(|b| b.is_ascii_digit())
            { return None; }
            text.parse().ok()
        }
        let mut parts = text.split('.');
        let version = Self(part(parts.next()?)?, part(parts.next()?)?, part(parts.next()?)?);
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Deserialize)]
struct Entry {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: Option<String>,
    size: Option<u64>,
    digest: Option<String>,
    browser_download_url: Option<String>,
}

fn asset_name(version: Version) -> String { format!("FlickD-Rust-{version}-win-x64.exe") }

fn download_path(version: Version) -> String {
    format!("/ZergZFZ/LanFlow/releases/download/rust-v{version}/{}", asset_name(version))
}

fn download_url(version: Version) -> String { format!("https://github.com{}", download_path(version)) }

fn sha256(text: &str) -> Option<[u8; 32]> {
    fn nibble(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let hex = text.strip_prefix("sha256:")?.as_bytes();
    if hex.len() != 64 { return None; }
    let mut digest = [0; 32];
    for (out, pair) in digest.iter_mut().zip(hex.chunks_exact(2)) {
        *out = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    Some(digest)
}

fn release(version: Version, entry: Entry) -> Option<Release> {
    // 3.0.0 shipped as a ZIP. It is never a single-EXE automatic update source.
    if version < Version(3, 0, 1) { return None; }
    let name = asset_name(version);
    let mut exact = entry.assets.into_iter().filter(|asset| asset.name == name);
    let asset = exact.next()?;
    if exact.next().is_some() || asset.state.as_deref() != Some("uploaded")
        || asset.browser_download_url.as_deref()? != download_url(version)
    { return None; }
    let size = usize::try_from(asset.size?).ok()?;
    if !(1..=MAX_ASSET).contains(&size) { return None; }
    Some(Release { version, size, sha256: sha256(asset.digest.as_deref()?)? })
}

pub(super) fn check(transport: &mut impl Transport, current: &str, deadline: Instant) -> Result<Option<Release>, String> {
    let current = Version::parse(current).ok_or("当前版本不是受支持的稳定版，请手动打开官方发布页。")?;
    let mut newest: Option<(Version, Entry, bool)> = None;
    for page in 1..=MAX_PAGES {
        let path = format!("/repos/ZergZFZ/LanFlow/releases?per_page={PAGE_SIZE}&page={page}");
        let bytes = fetch(transport, Target::new("api.github.com", path), MAX_PAGE_BYTES, false, deadline)?;
        let entries: Vec<Entry> = serde_json::from_slice(&bytes)
            .map_err(|_| "无法读取 GitHub 发行信息，请手动打开官方发布页。")?;
        if entries.len() > PAGE_SIZE { break; }
        let last_page = entries.len() < PAGE_SIZE;
        for entry in entries {
            if entry.draft || entry.prerelease { continue; }
            let Some(version) = entry.tag_name.strip_prefix("rust-v").and_then(Version::parse) else { continue; };
            if version <= current { continue; }
            match &mut newest {
                Some((selected, _, duplicate)) if *selected == version => *duplicate = true,
                Some((selected, _, _)) if *selected > version => {},
                _ => newest = Some((version, entry, false)),
            }
        }
        if last_page {
            return match newest {
                None => Ok(None),
                Some((version, entry, duplicate)) => {
                    (!duplicate).then(|| release(version, entry)).flatten().map(Some).ok_or_else(|| {
                        format!("发现 Rust {version}，但没有可验证的 Windows x64 单文件更新包，请手动打开官方发布页。")
                    })
                }
            };
        }
    }
    Err("发行列表超出检查范围，无法确认最新 Rust 版本，请手动打开官方发布页。".into())
}
