//! Offline release documents. The Windows resource is mapped, never extracted.
use std::{borrow::Cow, sync::OnceLock};
#[cfg(any(flickd_release_disclosure, test))]
use std::collections::HashSet;

const HELP: &str = "README.md";
const LICENSE: &str = "LICENSE";
#[cfg(not(flickd_release_disclosure))]
const BUILTIN: &[(&str, &str)] = &[
    (LICENSE, include_str!("../../LICENSE")),
    (HELP, include_str!("../README.md")),
];
#[cfg(any(flickd_release_disclosure, test))]
const ROOTS: &[&str] = &[LICENSE, HELP, "RELEASE-NOTES.md", "WINSHUN-NOTICE.txt", "THIRD-PARTY.txt"];
#[cfg(any(flickd_release_disclosure, test))]
const MAGIC: &[u8] = b"FDRDOC1\0";
#[cfg(any(flickd_release_disclosure, test))]
const MAX_ARCHIVE: usize = 16 * 1024 * 1024;
#[cfg(any(flickd_release_disclosure, test))]
const MAX_TOTAL: usize = 32 * 1024 * 1024;
#[cfg(any(flickd_release_disclosure, test))]
const MAX_ENTRY: usize = 2 * 1024 * 1024;
#[cfg(any(flickd_release_disclosure, test))]
const MAX_ENTRIES: usize = 4096;
#[cfg(any(flickd_release_disclosure, test))]
const MAX_PATH: usize = 240;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: &'static str,
    pub byte_len: usize,
    packed: Option<&'static [u8]>,
}

#[derive(Debug)]
pub struct Disclosure {
    release: bool,
    entries: Vec<Entry>,
}

impl Disclosure {
    pub fn current() -> Result<&'static Self, &'static str> {
        static INDEX: OnceLock<Result<Disclosure, &'static str>> = OnceLock::new();
        INDEX.get_or_init(|| {
            #[cfg(flickd_release_disclosure)]
            { Self::parse(resource()?) }
            #[cfg(not(flickd_release_disclosure))]
            { Ok(Self::development()) }
        }).as_ref().map_err(|message| *message)
    }

    #[cfg(not(flickd_release_disclosure))]
    fn development() -> Self {
        Self {
            release: false,
            entries: BUILTIN.iter().map(|&(path, text)| Entry { path, byte_len: text.len(), packed: None }).collect(),
        }
    }

    pub fn is_release(&self) -> bool { self.release }

    /// An immutable, path-sorted index. Slice or filter this list for paging.
    pub fn entries(&self) -> &[Entry] { &self.entries }

    /// Show only the selected item; the original bytes are also available for explicit export.
    pub fn text(&self, path: &str) -> Result<Cow<'static, str>, &'static str> {
        match self.bytes(path)? {
            Cow::Borrowed(bytes) => std::str::from_utf8(bytes).map(Cow::Borrowed).map_err(|_| "文档不是有效 UTF-8"),
            Cow::Owned(bytes) => String::from_utf8(bytes).map(Cow::Owned).map_err(|_| "文档不是有效 UTF-8"),
        }
    }

    /// Expand only the selected item, with a fixed output bound. No filesystem access.
    pub fn bytes(&self, path: &str) -> Result<Cow<'static, [u8]>, &'static str> {
        let i = self.entries.binary_search_by(|entry| entry.path.cmp(path)).map_err(|_| "文档不存在")?;
        let entry = &self.entries[i];
        if let Some(packed) = entry.packed {
            use flate2::{Decompress, FlushDecompress, Status};
            let mut decoder = Decompress::new(false);
            let mut bytes = vec![0; entry.byte_len + 1];
            let status = decoder.decompress(packed, &mut bytes, FlushDecompress::Finish)
                .map_err(|_| "文档解压失败")?;
            if status != Status::StreamEnd || decoder.total_in() != packed.len() as u64 || decoder.total_out() != entry.byte_len as u64 {
                return Err("文档压缩长度不符");
            }
            bytes.truncate(entry.byte_len);
            Ok(Cow::Owned(bytes))
        } else {
            #[cfg(not(flickd_release_disclosure))]
            { BUILTIN.iter().find(|item| item.0 == path).map(|item| Cow::Borrowed(item.1.as_bytes())).ok_or("文档不存在") }
            #[cfg(flickd_release_disclosure)]
            { Err("缺少发行文档数据") }
        }
    }

    #[cfg(any(flickd_release_disclosure, test))]
    fn parse(mut data: &'static [u8]) -> Result<Self, &'static str> {
        if data.len() > MAX_ARCHIVE || take(&mut data, MAGIC.len())? != MAGIC {
            return Err("发行文档资源的格式或大小无效");
        }
        let count = read_u32(&mut data)?;
        if !(ROOTS.len() + 1..=MAX_ENTRIES).contains(&count) { return Err("发行文档数量无效"); }
        let mut entries = Vec::with_capacity(count);
        let mut names = HashSet::with_capacity(count);
        let mut total = 0;
        let mut previous = "";
        for _ in 0..count {
            let path_len = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap()) as usize;
            let byte_len = read_u32(&mut data)?;
            let packed_len = read_u32(&mut data)?;
            take(&mut data, 32)?; // Per-entry SHA-256 is checked independently against the final PE.
            if !(1..=MAX_PATH).contains(&path_len) || !(1..=MAX_ENTRY).contains(&byte_len) || packed_len == 0 {
                return Err("发行文档条目长度无效");
            }
            total += byte_len;
            if total > MAX_TOTAL { return Err("发行文档总长度过大"); }
            let path = std::str::from_utf8(take(&mut data, path_len)?).map_err(|_| "发行文档路径无效")?;
            if path <= previous || !path_ok(path) || !names.insert(path.to_ascii_lowercase()) {
                return Err("发行文档路径重复或无效");
            }
            previous = path;
            let packed = Some(take(&mut data, packed_len)?);
            entries.push(Entry { path, byte_len, packed });
        }
        if !data.is_empty() || ROOTS.iter().any(|path| !entries.iter().any(|entry| entry.path == *path)) {
            return Err("发行文档资源不完整");
        }
        Ok(Self { release: true, entries })
    }
}

#[cfg(any(flickd_release_disclosure, test))]
fn take(data: &mut &'static [u8], count: usize) -> Result<&'static [u8], &'static str> {
    let (head, tail) = (*data).split_at_checked(count).ok_or("发行文档资源被截断")?;
    *data = tail;
    Ok(head)
}

#[cfg(any(flickd_release_disclosure, test))]
fn read_u32(data: &mut &'static [u8]) -> Result<usize, &'static str> {
    Ok(u32::from_le_bytes(take(data, 4)?.try_into().unwrap()) as usize)
}

#[cfg(any(flickd_release_disclosure, test))]
fn path_ok(path: &str) -> bool {
    if ROOTS.contains(&path) { return true; }
    let Some(rest) = path.strip_prefix("licenses/") else { return false };
    let Some((package, member)) = rest.split_once('/') else { return false };
    let Some((package_name, hash)) = package.rsplit_once('-') else { return false };
    let safe_part = |part: &str| {
        let stem = part.split('.').next().unwrap_or_default().to_ascii_uppercase();
        !part.is_empty() && !part.starts_with('.') && !part.ends_with(['.', ' ']) &&
            !matches!(stem.trim_end(), "CON" | "PRN" | "AUX" | "NUL") &&
            !(stem.trim_end().len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit()) &&
            part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_. +()@-".contains(&b))
    };
    !package_name.is_empty() && hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) &&
        safe_part(package) && member.ends_with(".txt") && member.split('/').all(safe_part)
}

#[cfg(flickd_release_disclosure)]
fn resource() -> Result<&'static [u8], &'static str> {
    use std::ptr::null;
    use windows_sys::Win32::System::LibraryLoader::{FindResourceW, GetModuleHandleW, LoadResource, LockResource, SizeofResource};
    // SAFETY: integer PE resource IDs, and the current executable remains mapped for
    // the process lifetime; the slice is bounded by SizeofResource and never mutated.
    unsafe {
        let module = GetModuleHandleW(null());
        if module.is_null() { return Err("不能读取本程序资源"); }
        let found = FindResourceW(module, 301usize as *const u16, 10usize as *const u16); // RT_RCDATA
        if found.is_null() { return Err("缺少发行文档资源"); }
        let len = SizeofResource(module, found) as usize;
        if len == 0 || len > MAX_ARCHIVE { return Err("发行文档资源大小无效"); }
        let loaded = LoadResource(module, found);
        if loaded.is_null() { return Err("不能载入发行文档资源"); }
        let data = LockResource(loaded).cast::<u8>();
        if data.is_null() { return Err("不能读取发行文档资源"); }
        Ok(std::slice::from_raw_parts(data, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;

    fn fixture(names: &[&str]) -> Vec<u8> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(b"text").unwrap();
        let packed = encoder.finish().unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&(names.len() as u32).to_le_bytes());
        for name in names {
            bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&4u32.to_le_bytes());
            bytes.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&[0; 32]);
            bytes.extend_from_slice(name.as_bytes());
            bytes.extend_from_slice(&packed);
        }
        bytes
    }

    #[test]
    fn bounded_index_rejects_malformed_archives() {
        let mut names = ROOTS.to_vec();
        names.push("licenses/pkg-1-0123456789abcdef/LICENSE.txt");
        names.sort_unstable();
        let data = fixture(&names);
        assert!(Disclosure::parse(data[..data.len() - 1].to_vec().leak()).is_err());
        let docs = Disclosure::parse(data.leak()).unwrap();
        assert!(docs.is_release());
        assert_eq!(docs.text(HELP).unwrap(), "text");
        assert!(docs.text("missing").is_err());
        names.push("licenses/pkg-1-0123456789abcdef/license.txt");
        assert!(Disclosure::parse(fixture(&names).leak()).is_err());
        assert!(!path_ok("licenses/pkg-1-0123456789abcdef/../NOTICE.txt"));
    }

    #[test]
    #[cfg(not(flickd_release_disclosure))]
    fn development_fallback() {
        let fallback = Disclosure::development();
        assert!(!fallback.is_release());
        assert!(!fallback.text(LICENSE).unwrap().is_empty());
    }
}
