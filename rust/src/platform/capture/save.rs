//! PNG output and the last successful local directory. This is intentionally
//! independent of the workspace store, its read-only seed, and its undo stack.
mod location;
#[cfg(test)]
mod tests;

use crate::store::Store;
use image::RgbaImage;
use std::{
    fmt, fs::{File, OpenOptions}, io::{self, Cursor, Write},
    os::windows::{ffi::{OsStrExt, OsStringExt}, fs::OpenOptionsExt}, path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Foundation::SYSTEMTIME,
    Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
    System::SystemInformation::GetLocalTime,
    UI::Shell::{FOLDERID_LocalAppDataLow, FOLDERID_Pictures, FOLDERID_RoamingAppData},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveStage { Destination, Encode, CreateTemp, Write, Sync, Commit }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveErrorKind { Permission, AlreadyExists, Busy, DiskFull, InvalidPath, Encoding, Other }

#[derive(Debug)]
pub struct SaveError {
    pub stage: SaveStage,
    pub kind: SaveErrorKind,
    cause: String,
}

impl SaveError {
    fn io(stage: SaveStage, error: io::Error) -> Self {
        let kind = match error.raw_os_error() {
            Some(5 | 19 | 65 | 1314) => SaveErrorKind::Permission,
            Some(80 | 183) => SaveErrorKind::AlreadyExists,
            Some(32 | 33 | 170 | 1224) => SaveErrorKind::Busy,
            Some(39 | 112 | 1295) => SaveErrorKind::DiskFull,
            Some(2 | 3 | 15 | 21 | 53 | 67 | 123 | 161 | 206 | 267) => SaveErrorKind::InvalidPath,
            _ => match error.kind() {
                io::ErrorKind::PermissionDenied => SaveErrorKind::Permission,
                io::ErrorKind::AlreadyExists => SaveErrorKind::AlreadyExists,
                io::ErrorKind::StorageFull => SaveErrorKind::DiskFull,
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::InvalidInput => SaveErrorKind::InvalidPath,
                _ => SaveErrorKind::Other,
            },
        };
        Self { stage, kind, cause: error.to_string() }
    }

    fn path(cause: &str) -> Self {
        Self { stage: SaveStage::Destination, kind: SaveErrorKind::InvalidPath, cause: cause.into() }
    }

    fn image(error: image::ImageError) -> Self {
        match error {
            image::ImageError::IoError(error) => Self::io(SaveStage::Write, error),
            error => Self::encoding(error),
        }
    }

    fn encoding(error: impl fmt::Display) -> Self {
        Self { stage: SaveStage::Encode, kind: SaveErrorKind::Encoding, cause: error.to_string() }
    }
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stage = match self.stage {
            SaveStage::Destination => "检查保存位置",
            SaveStage::Encode => "编码 PNG",
            SaveStage::CreateTemp => "在目标目录创建临时文件",
            SaveStage::Write => "写入临时文件",
            SaveStage::Sync => "同步临时文件",
            SaveStage::Commit => "提交 PNG 文件",
        };
        let reason = match self.kind {
            SaveErrorKind::Permission => "当前进程没有写入权限，请选择可写目录",
            SaveErrorKind::AlreadyExists => "同名文件已存在且未被覆盖，请更换文件名",
            SaveErrorKind::Busy => "文件或目录正在使用，请稍后重试或另选位置",
            SaveErrorKind::DiskFull => "磁盘空间或配额不足",
            SaveErrorKind::InvalidPath => "保存路径无效或不可用",
            SaveErrorKind::Encoding => "无法生成 PNG",
            SaveErrorKind::Other => "操作失败",
        };
        write!(f, "{stage}：{reason}（{}）", self.cause)
    }
}

impl std::error::Error for SaveError {}

pub struct SavePlan {
    pub folder: PathBuf,
    pub name: String,
    pub low_integrity: bool,
    pub fallback: Option<PathBuf>,
    history: Option<location::History>,
}

impl SavePlan {
    /// Prepare on the worker, only for an explicit Save As action. With
    /// remember=false, do not consult history, create directories, or probe writes.
    pub fn prepare(remember: bool) -> Self {
        let Ok(low) = Store::is_low_integrity() else { return Self::explicit() };
        let known = if low { &FOLDERID_LocalAppDataLow } else { &FOLDERID_Pictures };
        let default = Store::known_folder(known).ok();
        let config = if low { default.clone() } else if remember {
            Store::known_folder(&FOLDERID_RoamingAppData).ok()
        } else { None };
        Self::for_locations(low, remember, default.as_deref(), config.as_deref())
    }

    fn for_locations(low: bool, remember: bool, default: Option<&Path>, config: Option<&Path>) -> Self {
        let mut plan = Self::explicit();
        plan.low_integrity = low;
        plan.history = config.filter(|_| remember).map(|root| location::History::new(root, low));
        let remembered = plan.history.as_ref().and_then(location::History::load);
        plan.fallback = default.and_then(|root| location::default_directory(root, low, remember && remembered.is_none()));
        plan.folder = remembered.or_else(|| plan.fallback.clone()).unwrap_or_default();
        plan
    }

    /// Use only the caller's explicit destination; perform no profile IO.
    pub fn explicit() -> Self {
        let mut time = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut time) };
        Self { folder: PathBuf::new(), name: png_name(&time), low_integrity: false, fallback: None, history: None }
    }

    pub fn save(&self, image: &RgbaImage, destination: &Path) -> Result<PathBuf, SaveError> {
        self.write(destination, |file| image.write_to(file, image::ImageFormat::Png).map_err(SaveError::image))
    }

    pub fn save_encoded(&self, png: &[u8], destination: &Path) -> Result<PathBuf, SaveError> {
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") { return Err(SaveError::encoding("缺少 PNG 签名")); }
        self.write(destination, |file| file.write_all(png).map_err(|e| SaveError::io(SaveStage::Write, e)))
    }

    fn write(&self, destination: &Path, write: impl FnOnce(&mut File) -> Result<(), SaveError>) -> Result<PathBuf, SaveError> {
        let path = png_path(destination)?;
        let parent = path.parent().ok_or_else(|| SaveError::path("请选择截图所在目录"))?;
        // Keep auto-suggested paths safe even if replaced while the dialog was
        // open. Other explicitly chosen directories still use the OS's checks.
        let _auto_directory = if same_directory(parent, &self.folder)
            || self.fallback.as_deref().is_some_and(|fallback| same_directory(parent, fallback)) {
            Some(location::Directories::open(parent).map_err(|e| SaveError::io(SaveStage::Destination, e))?)
        } else {
            None
        };
        let wide_target = verbatim_path(&path);
        let wide_parent = wide_target.parent().ok_or_else(|| SaveError::path("请选择截图所在目录"))?;
        let mut file = png_temp(wide_parent).map_err(|e| SaveError::io(SaveStage::CreateTemp, e))?;
        write(file.as_file_mut())?;
        file.as_file().sync_all().map_err(|e| SaveError::io(SaveStage::Sync, e))?;
        // Windows tempfile uses MoveFileExW with neither REPLACE_EXISTING nor
        // COPY_ALLOWED. It retains the open file through the same-dir commit.
        file.persist_noclobber(wide_target).map_err(|e| SaveError::io(SaveStage::Commit, e.error))?;
        if let Some(history) = &self.history {
            // A preference is never allowed to turn a successful PNG into an error.
            let _ = history.record(parent);
        }
        Ok(path)
    }
}

pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>, SaveError> {
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).map_err(SaveError::encoding)?;
    Ok(png.into_inner())
}

pub fn save_png(image: &RgbaImage, destination: &Path) -> Result<(), String> {
    SavePlan::explicit().save(image, destination).map(|_| ()).map_err(|e| e.to_string())
}

fn png_path(destination: &Path) -> Result<PathBuf, SaveError> {
    if !location::explicit_path(destination) || destination.file_name().is_none()
        || destination.as_os_str().encode_wide().last().is_some_and(|c| c == 47 || c == 92 || c == 46) {
        return Err(SaveError::path("请选择有效的绝对文件路径"));
    }
    let mut path = destination.to_path_buf();
    if path.extension().is_none() { path.set_extension("png"); }
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
        return Err(SaveError::path("请选择 .png 文件名"));
    }
    Ok(path)
}

fn png_temp(parent: &Path) -> io::Result<tempfile::NamedTempFile> {
    // Let tempfile choose the random name and manage cleanup. Its contextual
    // error wrapper erases raw_os_error(), so capture it where CreateFile fails.
    let mut raw = None;
    let result = tempfile::Builder::new().prefix(".flickd-png-").suffix(".tmp").make_in(parent, |path| {
        OpenOptions::new().read(true).write(true).create_new(true)
            // SetFileAttributes and the rename must be compatible with this
            // handle (the same share flags as a Windows std::fs::File).
            .share_mode(FILE_SHARE_DELETE | FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path).inspect_err(|e| {
                if e.kind() != io::ErrorKind::AlreadyExists { raw = e.raw_os_error(); }
            })
    });
    result.map_err(|wrapped| raw.map_or(wrapped, io::Error::from_raw_os_error))
}

fn verbatim_path(path: &Path) -> PathBuf {
    // CreateFile in std already handles long paths; the raw rename call needs
    // the verbatim prefix explicitly. Rebuild validated plain components to
    // normalize both slash types before adding it.
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { unreachable!("validated absolute path") };
    let mut wide = match prefix.kind() {
        Prefix::Disk(disk) | Prefix::VerbatimDisk(disk) => r"\\?\".encode_utf16().chain([u16::from(disk), 58]).collect::<Vec<_>>(),
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => r"\\?\UNC\".encode_utf16()
            .chain(host.encode_wide()).chain([92]).chain(share.encode_wide()).collect(),
        _ => return path.to_path_buf(),
    };
    let mut any = false;
    for part in parts {
        if let Component::Normal(name) = part { any = true; wide.extend([92]); wide.extend(name.encode_wide()); }
    }
    if !any { wide.push(92); }
    std::ffi::OsString::from_wide(&wide).into()
}

fn same_directory(a: &Path, b: &Path) -> bool {
    if a == b { return true; }
    if !location::explicit_path(b) { return false; }
    let a = verbatim_path(a);
    let b = verbatim_path(b);
    let fold_ascii = |c| if (65..=90).contains(&c) { c + 32 } else { c };
    a.as_os_str().encode_wide().map(fold_ascii).eq(b.as_os_str().encode_wide().map(fold_ascii))
}

fn png_name(time: &SYSTEMTIME) -> String {
    format!("FlickD-{:04}{:02}{:02}-{:02}{:02}{:02}-.png",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond)
}
