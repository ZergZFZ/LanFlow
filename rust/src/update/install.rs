//! Explicit confirmation only. No helper, reboot queue, elevation, shell command,
//! data migration, or executable launch. The only publish operation is one
//! same-volume, by-handle Windows rename; failure does not move the original.
use super::{Verified, feed::Version};
use std::{
    ffi::{OsStr, OsString}, fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    mem::{offset_of, size_of, zeroed},
    os::windows::{ffi::{OsStrExt, OsStringExt}, fs::{MetadataExt, OpenOptionsExt}, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    path::{Component, Path, PathBuf, Prefix},
    ptr, slice,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{Win32::{System::Com as com, UI::Shell as shell}, core::{GUID, HSTRING, Interface, PCWSTR}};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, HANDLE},
    Security::{self as security, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, TokenElevation, TokenUIAccess},
    Storage::FileSystem as winfs,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const MEDIUM_RID: u32 = 0x2000;
const SHARE: u32 = winfs::FILE_SHARE_READ | winfs::FILE_SHARE_WRITE | winfs::FILE_SHARE_DELETE;
const REGULAR_FLAGS: u32 = winfs::FILE_FLAG_OPEN_REPARSE_POINT;
const ZONE: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";

// Enable only after the exact running-image replacement path has been
// validated under an unelevated Medium token on the supported Windows host.
const RUNNING_INSTALL_VERIFIED: bool = false;
pub(crate) const fn replacement_available() -> bool { RUNNING_INSTALL_VERIFIED }

#[derive(Debug)]
pub(crate) struct Installed {
    pub(crate) target: PathBuf,
    pub(crate) backup: PathBuf,
}

#[derive(Debug)]
pub(crate) struct InstallError {
    stage: &'static str,
    cause: io::Error,
    backup: Option<PathBuf>,
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "未应用更新 · {}：{}。请用浏览器从官方发布页手动下载。", self.stage, self.cause)?;
        if let Some(path) = &self.backup { write!(f, " 已保留旧版备份：{}。", path.display())?; }
        Ok(())
    }
}

impl std::error::Error for InstallError {}

fn err(stage: &'static str, cause: io::Error) -> InstallError { InstallError { stage, cause, backup: None } }
fn rejected(reason: &'static str) -> io::Error { io::Error::other(reason) }
fn os(ok: i32) -> io::Result<()> { if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) } }
fn handle(file: &File) -> HANDLE { file.as_raw_handle() }
fn wide(path: &Path) -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() }

pub(crate) fn apply(verified: &Verified) -> Result<Installed, InstallError> {
    let token = ordinary_token().map_err(|e| err("检查当前进程权限", e))?;
    let current = env!("CARGO_PKG_VERSION");
    let next = verified.release().version();
    let current_version = Version::parse(current).ok_or_else(|| err("检查当前版本", rejected("不是稳定版")))?;
    if current_version < Version::parse("3.0.1").unwrap() {
        return Err(err("检查当前版本", rejected("旧版需通过浏览器手动升级")));
    }
    if Version::parse(&next).is_none_or(|next| next <= current_version) || !amd64_pe(verified.bytes()) {
        return Err(err("验证新程序", rejected("不是更新的 AMD64 Windows 可执行程序")));
    }
    if !replacement_available() {
        return Err(err("检查替换支持", rejected("此发布未验证运行中程序的原地替换，已保留原版")));
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return Err(err("检查更新状态", rejected("本次运行已处理过安装请求")));
    }
    let target = std::env::current_exe().map_err(|e| err("定位正在运行的程序", e))?;
    if !target.file_name().is_some_and(valid_basename) {
        return Err(err("定位正在运行的程序", rejected("文件名不是官方发行名称或 FlickD.exe")));
    }
    let source = verified.release().download_url();
    let referrer = verified.release().release_url();
    transact(&target, verified.bytes(), Some(&token), |old, new| match new {
        None => version_resource(old, current),
        Some(staged) => version_resource(staged, &next),
    }, |path| attachment_policy(path, &source, &referrer), rename_over)
}

/// Export only to a directory explicitly selected by the user, under the
/// canonical publisher filename. No overwrite, execution, backup or exit.
pub(crate) fn save_verified(verified: &Verified, selected_folder: &Path) -> Result<PathBuf, InstallError> {
    ordinary_token().map_err(|e| err("检查当前进程权限", e))?;
    let next = verified.release().version();
    let name = format!("FlickD-Rust-{next}-win-x64.exe");
    if Version::parse(&next).is_none() || !amd64_pe(verified.bytes()) {
        return Err(err("验证新程序", rejected("不是官方 AMD64 Windows 可执行程序")));
    }
    let location = Location::open(&selected_folder.join(name)).map_err(|e| err("检查另存目录", e))?;
    let current = std::env::current_exe().map_err(|e| err("定位正在运行的程序", e))?;
    if location.path.to_string_lossy().eq_ignore_ascii_case(current.to_string_lossy().trim_start_matches(r"\\?\")) {
        return Err(err("检查另存位置", rejected("不能替换正在运行的程序")));
    }
    let source = verified.release().download_url();
    let referrer = verified.release().release_url();
    export(&location, verified.bytes(), |staged| version_resource(staged, &next),
        |staged| attachment_policy(staged, &source, &referrer))
}

fn export(location: &Location, bytes: &[u8], version: impl FnOnce(&Path) -> io::Result<()>,
    policy: impl FnOnce(&Path) -> io::Result<()>) -> Result<PathBuf, InstallError> {
    let (mut staged, fresh, _zone) = stage(location, bytes, version, policy)?;
    rename_to(&fresh, location, 0).map_err(|e| err("提交另存文件（不覆盖）", e))?;
    staged.committed = true;
    Ok(location.path.clone())
}

fn valid_basename(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else { return false; };
    if name.eq_ignore_ascii_case("FlickD.exe") { return true; }
    let name = name.to_ascii_lowercase();
    name.strip_prefix("flickd-rust-").and_then(|s| s.strip_suffix("-win-x64.exe"))
        .and_then(Version::parse).is_some()
}

fn ordinary_token() -> io::Result<OwnedHandle> {
    let mut raw = ptr::null_mut();
    // Only inspect the current process; never change a token or enable privileges.
    unsafe { os(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | security::TOKEN_DUPLICATE, &mut raw))?; }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let query = |class, output: *mut std::ffi::c_void, size| unsafe {
        os(security::GetTokenInformation(token.as_raw_handle(), class, output, size, &mut 0))
    };
    #[repr(C)]
    struct Label { token: TOKEN_MANDATORY_LABEL, sid: [u8; security::SECURITY_MAX_SID_SIZE as usize] }
    let mut label: Label = unsafe { zeroed() };
    query(TokenIntegrityLevel, (&raw mut label).cast(), size_of::<Label>() as u32)?;
    let sid = label.token.Label.Sid;
    let mut elevated = 0u32;
    let mut ui_access = 0u32;
    query(TokenElevation, (&raw mut elevated).cast(), 4)?;
    query(TokenUIAccess, (&raw mut ui_access).cast(), 4)?;
    let integrity = unsafe {
        if sid.is_null() || security::IsValidSid(sid) == 0 { return Err(rejected("无法读取完整性级别")); }
        let end = (*security::GetSidSubAuthorityCount(sid)).checked_sub(1).ok_or_else(|| rejected("无法读取完整性级别"))?;
        *security::GetSidSubAuthority(sid, end.into())
    };
    if integrity != MEDIUM_RID || elevated != 0 || ui_access != 0 || unsafe { security::IsTokenRestricted(token.as_raw_handle()) } != 0 {
        return Err(rejected("仅支持未提升、未受限的中等完整性普通会话"));
    }
    Ok(token)
}

struct Location {
    path: PathBuf,
    _dirs: Vec<File>,
}

impl Location {
    fn open(target: &Path) -> io::Result<Self> {
        fn invalid() -> io::Error { rejected("不是普通本地 NTFS 文件，或路径包含重解析点") }
        let mut parts = target.components();
        let Some(Component::Prefix(prefix)) = parts.next() else { return Err(invalid()); };
        let (Prefix::Disk(disk) | Prefix::VerbatimDisk(disk)) = prefix.kind() else { return Err(invalid()); };
        if parts.next() != Some(Component::RootDir) { return Err(invalid()); }
        let drive = [u16::from(disk), 58, 92, 0];
        let dos = [drive[0], 58, 0];
        let mut device = [0; 1024];
        // DRIVE_FIXED alone includes SUBST. Only accept the actual volume device.
        if unsafe { winfs::GetDriveTypeW(drive.as_ptr()) } != 3
            || unsafe { winfs::QueryDosDeviceW(dos.as_ptr(), device.as_mut_ptr(), device.len() as u32) } == 0 {
            return Err(invalid());
        }
        let device = device.split(|&c| c == 0).next().unwrap_or_default();
        let device_prefix = r"\Device\HarddiskVolume".encode_utf16().collect::<Vec<_>>();
        if device.strip_prefix(device_prefix.as_slice()).is_none_or(|id| id.is_empty() || !id.iter().all(|i| (48..=57).contains(i))) {
            return Err(invalid());
        }
        let mut path = PathBuf::from(OsString::from_wide(&drive[..3]));
        let mut dirs = vec![directory(&path)?];
        let mut parts = parts.peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else { return Err(invalid()); };
            let name_wide = name.encode_wide().collect::<Vec<_>>();
            if name_wide.last().is_none_or(|c| [32, 46].contains(c))
                || name_wide.iter().any(|c| *c < 32 || [34, 42, 47, 58, 60, 62, 63, 92, 124].contains(c)) {
                return Err(invalid());
            }
            path.push(name);
            if parts.peek().is_some() { dirs.push(directory(&path)?); }
        }
        if path.file_name().is_none() || path.as_os_str().encode_wide().count() > 225 {
            // Win32 attachment APIs do not consistently honor verbatim paths.
            return Err(invalid());
        }
        let mut fs_name = [0u16; 32];
        let mut flags = 0;
        let volume = dirs.last().ok_or_else(invalid)?;
        unsafe { os(winfs::GetVolumeInformationByHandleW(handle(volume), ptr::null_mut(), 0, ptr::null_mut(), ptr::null_mut(),
            &mut flags, fs_name.as_mut_ptr(), fs_name.len() as u32))?; }
        const NAMED_STREAMS_AND_ACLS: u32 = 0x40008;
        if !fs_name.starts_with(&[78, 84, 70, 83, 0]) || flags & NAMED_STREAMS_AND_ACLS != NAMED_STREAMS_AND_ACLS {
            return Err(invalid());
        }
        Ok(Self { path, _dirs: dirs })
    }

    fn parent(&self) -> &Path { self.path.parent().expect("validated absolute file path") }
}

fn directory(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().access_mode(winfs::FILE_TRAVERSE | winfs::FILE_READ_ATTRIBUTES)
        .share_mode(SHARE & !winfs::FILE_SHARE_DELETE)
        .custom_flags(REGULAR_FLAGS | winfs::FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & winfs::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(rejected("路径包含重解析点或不是目录"));
    }
    Ok(file)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity { volume: u64, file: [u8; 16] }

fn file_identity(file: &File, links: u32) -> io::Result<Identity> {
    let mut id: winfs::FILE_ID_INFO = unsafe { zeroed() };
    let mut info: winfs::BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    unsafe {
        os(winfs::GetFileInformationByHandle(handle(file), &mut info))?;
        os(winfs::GetFileInformationByHandleEx(handle(file), winfs::FileIdInfo, (&raw mut id).cast(), size_of::<winfs::FILE_ID_INFO>() as u32))?;
    }
    // Windows temp/profile directories can opt out of content indexing, which
    // a newly created regular file can inherit. This does not affect execution,
    // safety, or DACLs. Reparse, read-only, compressed/encrypted, recall and all
    // unfamiliar attributes still fail closed.
    const ORDINARY: u32 = winfs::FILE_ATTRIBUTE_NORMAL | winfs::FILE_ATTRIBUTE_ARCHIVE | winfs::FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    if info.nNumberOfLinks != links || info.dwFileAttributes & !ORDINARY != 0 {
        return Err(io::Error::other(format!("程序具有非预期的硬链接数或文件属性（链接数 {}，预期 {}；属性 {:#010x}）",
            info.nNumberOfLinks, links, info.dwFileAttributes)));
    }
    Ok(Identity { volume: id.VolumeSerialNumber, file: id.FileId.Identifier })
}

fn read_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().access_mode(GENERIC_READ | winfs::READ_CONTROL)
        .share_mode(winfs::FILE_SHARE_READ).custom_flags(REGULAR_FLAGS).open(path)
}

fn security_descriptor(file: &File) -> io::Result<Vec<u32>> {
    let flags = security::OWNER_SECURITY_INFORMATION | security::GROUP_SECURITY_INFORMATION | security::DACL_SECURITY_INFORMATION
        | security::LABEL_SECURITY_INFORMATION | security::ATTRIBUTE_SECURITY_INFORMATION | security::SCOPE_SECURITY_INFORMATION;
    let mut size = 0;
    let first = unsafe { security::GetKernelObjectSecurity(handle(file), flags, ptr::null_mut(), 0, &mut size) };
    if first != 0 || io::Error::last_os_error().raw_os_error() != Some(122) || size == 0 || size > 64 * 1024 {
        return Err(rejected("无法读取安全描述符"));
    }
    let mut aligned = vec![0; (size as usize).div_ceil(size_of::<u32>())];
    unsafe { os(security::GetKernelObjectSecurity(handle(file), flags, aligned.as_mut_ptr().cast(), size, &mut size))?; }
    aligned.truncate((size as usize).div_ceil(size_of::<u32>()));
    Ok(aligned)
}

fn user_may_replace(file: &File, token: &OwnedHandle) -> io::Result<()> {
    // A mapped image cannot be opened for write even if its DACL permits it.
    // Test the actual user's DACL rights without opening a write handle. NTFS
    // still enforces the file, directory, integrity and filter policy at rename.
    let mut bytes = security_descriptor(file)?;
    let mut impersonated = ptr::null_mut();
    unsafe { os(security::DuplicateToken(token.as_raw_handle(), security::SecurityImpersonation, &mut impersonated))?; }
    let impersonated = unsafe { OwnedHandle::from_raw_handle(impersonated) };
    let mapping = security::GENERIC_MAPPING { GenericRead: winfs::FILE_GENERIC_READ,
        GenericWrite: winfs::FILE_GENERIC_WRITE, GenericExecute: winfs::FILE_GENERIC_EXECUTE,
        GenericAll: winfs::FILE_ALL_ACCESS };
    let mut privileges = [0usize; 64];
    let mut len = size_of::<[usize; 64]>() as u32;
    let mut granted = 0;
    let mut access = 0;
    unsafe { os(security::AccessCheck(bytes.as_mut_ptr().cast(), impersonated.as_raw_handle(),
        winfs::FILE_WRITE_DATA | winfs::DELETE, &mapping, privileges.as_mut_ptr().cast(), &mut len,
        &mut granted, &mut access))?; }
    if access != 0 { Ok(()) } else { Err(rejected("当前用户没有权限写入并替换原程序")) }
}

fn transact(
    path: &Path,
    bytes: &[u8],
    token: Option<&OwnedHandle>,
    version: impl Fn(&Path, Option<&Path>) -> io::Result<()>,
    policy: impl FnOnce(&Path) -> io::Result<()>,
    commit: impl FnOnce(&File, &Location) -> io::Result<()>,
) -> Result<Installed, InstallError> {
    let location = Location::open(path).map_err(|e| err("检查安装目录", e))?;
    let path = &location.path;
    let old = read_file(path).map_err(|e| err("锁定旧版程序", e))?;
    let original = file_identity(&old, 1).map_err(|e| err("检查旧版程序", e))?;
    let old_security = security_descriptor(&old).map_err(|e| err("检查旧版安全属性", e))?;
    if let Some(token) = token { user_may_replace(&old, token).map_err(|e| err("检查写入权限", e))?; }
    version(path, None).map_err(|e| err("验证当前程序版本", e))?;

    let (mut staged, fresh, _zone) = stage(&location, bytes, |candidate| version(path, Some(candidate)), policy)?;
    if staged.identity.volume != original.volume { return Err(err("检查暂存文件", rejected("暂存不在同一个磁盘卷"))); }
    if security_descriptor(&fresh).map_err(|e| err("检查新程序安全属性", e))? != old_security {
        return Err(err("检查新程序安全属性", rejected("不能保持原程序的所有者、DACL 或其他安全属性")));
    }
    if let Some(token) = token { user_may_replace(&fresh, token).map_err(|e| err("检查新程序权限", e))?; }

    // A hard link preserves the original streams, file permissions and full old
    // content, without loading/running it. Fixed name, atomic no-clobber, and if
    // another attempt already backed the original up, require manual recovery.
    let backup = path.with_extension("previous.exe");
    fs::hard_link(path, &backup).map_err(|e| err("保留旧版程序（不覆盖已有备份）", e))?;
    let after_backup = |stage, cause| InstallError { stage, cause, backup: Some(backup.clone()) };
    // Hold both names without write/delete sharing. If another writer supplied
    // an anomalous hard link, security descriptor or stale path, don't publish.
    let backup_handle = read_file(&backup).map_err(|e| after_backup("锁定旧版备份", e))?;
    let current = read_file(path).map_err(|e| after_backup("复核旧版程序", e))?;
    for file in [&old, &current, &backup_handle] {
        if file_identity(file, 2).map_err(|e| after_backup("复核旧版程序和备份", e))? != original
            || security_descriptor(file).map_err(|e| after_backup("复核旧版安全属性", e))? != old_security {
            return Err(after_backup("复核旧版程序和备份", rejected("原件或备份已改变")));
        }
    }
    commit(&fresh, &location).map_err(|e| after_backup("原子替换正在运行的程序", e))?;
    staged.committed = true;
    Ok(Installed { target: path.clone(), backup })
}

struct Staged { path: PathBuf, identity: Identity, committed: bool }

impl Drop for Staged {
    fn drop(&mut self) {
        if self.committed { return; }
        // Delete only our same, exclusively guarded staging *object*. An
        // attachment filter or third party may have removed/replaced the name.
        let Ok(file) = OpenOptions::new().access_mode(winfs::DELETE | winfs::FILE_READ_ATTRIBUTES)
            .share_mode(0).custom_flags(REGULAR_FLAGS).open(&self.path) else { return; };
        if file_identity(&file, 1).ok() != Some(self.identity) { return; }
        let disposition = winfs::FILE_DISPOSITION_INFO { DeleteFile: 1 };
        unsafe { winfs::SetFileInformationByHandle(handle(&file), winfs::FileDispositionInfo,
            (&raw const disposition).cast(), size_of::<winfs::FILE_DISPOSITION_INFO>() as u32); }
    }
}

fn stage(location: &Location, bytes: &[u8], version: impl FnOnce(&Path) -> io::Result<()>,
    policy: impl FnOnce(&Path) -> io::Result<()>) -> Result<(Staged, File, File), InstallError> {
    let staging = tempfile::Builder::new().prefix(".flickd-update-").rand_bytes(20).suffix(".exe")
        .disable_cleanup(true).make_in(location.parent(), |path| {
            OpenOptions::new().read(true).write(true)
                .create_new(true).share_mode(winfs::FILE_SHARE_READ | winfs::FILE_SHARE_WRITE).custom_flags(REGULAR_FLAGS).open(path)
        }).map_err(|e| err("创建同卷暂存文件", e))?;
    let (mut file, temp) = staging.into_parts();
    let identity = file_identity(&file, 1).map_err(|e| err("检查暂存文件", e))?;
    let staged = Staged { path: temp.to_path_buf(), identity, committed: false };
    // Mark the *empty* executable before the first valid PE byte reaches disk.
    // A crash or lost disk space must not leave a complete unmarked executable.
    let mark_then_write = write_or_verify_zone(&staged.path)
        .map_err(|e| err("写入互联网来源标记", e))
        .and_then(|_| file.write_all(bytes).and_then(|_| file.sync_all()).map_err(|e| err("同步下载的程序", e)));
    drop(file);
    mark_then_write?;
    // Hold this exact name through the path-based Windows service. If a security
    // product needs to delete it, fail safely rather than granting a replacement
    // process access to an unguarded path or following another object.
    let service_guard = OpenOptions::new().access_mode(GENERIC_READ)
        .share_mode(winfs::FILE_SHARE_READ | winfs::FILE_SHARE_WRITE).custom_flags(REGULAR_FLAGS)
        .open(&staged.path).map_err(|e| err("锁定用于附件检查的文件", e))?;
    if file_identity(&service_guard, 1).map_err(|e| err("检查暂存文件", e))? != identity {
        return Err(err("检查暂存文件", rejected("暂存文件身份已改变")));
    }
    policy(&staged.path).map_err(|e| err("检查 Windows 附件策略", e))?;
    version(&staged.path).map_err(|e| err("验证新程序版本", e))?;
    drop(service_guard);
    let mut fresh = OpenOptions::new().access_mode(GENERIC_READ | winfs::READ_CONTROL | winfs::DELETE)
        .share_mode(winfs::FILE_SHARE_READ).custom_flags(REGULAR_FLAGS)
        .open(&staged.path).map_err(|e| err("锁定下载的程序", e))?;
    if file_identity(&fresh, 1).map_err(|e| err("复核下载的程序", e))? != identity {
        return Err(err("复核下载的程序", rejected("附件服务处理后文件身份已改变")));
    }
    verify_bytes(&mut fresh, bytes).map_err(|e| err("复核下载的程序", e))?;
    let zone = verify_zone(&staged.path).map_err(|e| err("复核互联网来源标记", e))?;
    Ok((staged, fresh, zone))
}

fn verify_bytes(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    let mut buf = [0u8; 16 * 1024];
    for chunk in bytes.chunks(buf.len()) {
        file.read_exact(&mut buf[..chunk.len()])?;
        if &buf[..chunk.len()] != chunk { return Err(rejected("暂存文件内容与已核验的官方程序不同")); }
    }
    if file.read(&mut buf[..1])? != 0 { return Err(rejected("暂存文件大小已改变")); }
    Ok(())
}

fn zone_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(":Zone.Identifier");
    name.into()
}

fn write_or_verify_zone(path: &Path) -> io::Result<()> {
    match OpenOptions::new().write(true).create_new(true).share_mode(SHARE)
        .custom_flags(REGULAR_FLAGS).open(zone_path(path)) {
        Ok(mut stream) => { stream.write_all(ZONE)?; stream.sync_all()?; }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {},
        Err(e) => return Err(e),
    }
    verify_zone(path).map(drop)
}

fn verify_zone(path: &Path) -> io::Result<File> {
    let mut data = Vec::new();
    let mut stream = OpenOptions::new().read(true).share_mode(SHARE & !winfs::FILE_SHARE_WRITE).custom_flags(REGULAR_FLAGS)
        .open(zone_path(path))?;
    (&mut stream).take(16 * 1024 + 1).read_to_end(&mut data)?;
    let text = std::str::from_utf8(&data).map_err(io::Error::other)?.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("[ZoneTransfer]") || data.len() > 16 * 1024 {
        return Err(rejected("无有效的互联网来源标记"));
    }
    let mut zone = lines.filter_map(|line| line.split_once('=')).filter(|(key, _)| key.trim().eq_ignore_ascii_case("ZoneId"));
    let first = zone.next().map(|(_, value)| value.trim());
    if !matches!(first, Some("3" | "4")) || zone.next().is_some() { return Err(rejected("无有效的互联网来源标记")); }
    Ok(stream)
}

fn attachment_policy(path: &Path, source: &str, referrer: &str) -> io::Result<()> {
    struct Apartment;
    impl Drop for Apartment { fn drop(&mut self) { unsafe { com::CoUninitialize() } } }
    // No Execute, SaveWithUI, zone changes or prompt overrides. Only S_OK is
    // affirmative; S_FALSE is the system asking for a confirmation of its own.
    unsafe {
        com::CoInitializeEx(None, com::COINIT_APARTMENTTHREADED).ok().map_err(io::Error::other)?;
        let _apartment = Apartment;
        let service: shell::IAttachmentExecute = com::CoCreateInstance(&shell::AttachmentServices, None, com::CLSCTX_INPROC_SERVER)
            .map_err(io::Error::other)?;
        let client = GUID::from_u128(0x43dd6c60_b897_4d7f_a2fc_6215c02d3bd2);
        service.SetClientGuid(&client).map_err(io::Error::other)?;
        service.SetSource(&HSTRING::from(source)).map_err(io::Error::other)?;
        service.SetReferrer(&HSTRING::from(referrer)).map_err(io::Error::other)?;
        service.SetLocalPath(PCWSTR(wide(path).as_ptr())).map_err(io::Error::other)?;
        let vtable = service.vtable();
        if (vtable.CheckPolicy)(service.as_raw()).0 != 0 || (vtable.Save)(service.as_raw()).0 != 0 {
            return Err(rejected("Windows 未允许静默保存，需要通过浏览器处理安全提示"));
        }
    }
    // Save may provide more restrictive evidence. Never overwrite it, or
    // manufacture approval if the system stripped the mark or removed the file.
    verify_zone(path).map(drop)
}

fn rename_over(file: &File, location: &Location) -> io::Result<()> {
    const FLAG_REPLACE: u32 = 1;
    const FLAG_POSIX: u32 = 2;
    rename_to(file, location, FLAG_REPLACE | FLAG_POSIX)
}

fn rename_to(file: &File, location: &Location, flags: u32) -> io::Result<()> {
    // The Win32 wrapper on 19044 rejects our RootDirectory-relative form.
    // Supply an absolute name with a null RootDirectory, as std's Windows
    // FileRenameInfoEx implementation does. Location retains every directory
    // handle without delete sharing through this call, and the source is the
    // verified open file, not a further pathname lookup.
    let name = wide(&location.path);
    let offset = offset_of!(winfs::FILE_RENAME_INFO, FileName);
    let length = (offset + name.len() * size_of::<u16>()).max(size_of::<winfs::FILE_RENAME_INFO>());
    let mut value = vec![0usize; length.div_ceil(size_of::<usize>())];
    let info = value.as_mut_ptr().cast::<winfs::FILE_RENAME_INFO>();
    // Ordinary FileRenameInfo is sufficient for a new destination. POSIX
    // flags are used only for the separately gated replace-existing path.
    let class = if flags == 0 { winfs::FileRenameInfo } else { winfs::FileRenameInfoEx };
    unsafe {
        (*info).Anonymous.Flags = flags;
        (*info).RootDirectory = ptr::null_mut();
        (*info).FileNameLength = ((name.len() - 1) * size_of::<u16>()) as u32;
        ptr::copy_nonoverlapping(name.as_ptr(), value.as_mut_ptr().cast::<u8>().add(offset).cast(), name.len());
        os(winfs::SetFileInformationByHandle(handle(file), class, info.cast(), length as u32))
    }
}

fn amd64_pe(bytes: &[u8]) -> bool {
    fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> { Some(u16::from_le_bytes(bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?)) }
    fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> { Some(u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?)) }
    fn check(bytes: &[u8]) -> Option<()> {
        if bytes.get(..2)? != b"MZ" { return None; }
        let pe = u32_at(bytes, 0x3c)? as usize;
        if pe < 64 || bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" { return None; }
        let header = bytes.get(pe.checked_add(4)?..)?;
        let section_count = usize::from(u16_at(header, 2)?);
        let optional = usize::from(u16_at(header, 16)?);
        let characteristics = u16_at(header, 18)?;
        if u16_at(header, 0)? != 0x8664 || !(1..=96).contains(&section_count)
            || characteristics & (0x0002 | 0x2000) != 0x0002 || optional < 112 { return None; }
        let pe32plus = header.get(20..20 + optional)?;
        if u16_at(pe32plus, 0)? != 0x20b || u32_at(pe32plus, 16)? == 0
            || !matches!(u16_at(pe32plus, 68)?, 2 | 3) { return None; }
        let _sections = header.get(20 + optional..20 + optional + section_count * 40)?;
        Some(())
    }
    check(bytes).is_some()
}

fn version_resource(path: &Path, expected: &str) -> io::Result<()> {
    let reason = || rejected("PE 版本资源与官方版号或产品身份不符");
    let mut parts = expected.split('.');
    let mut short = || parts.next().and_then(|s| s.parse::<u16>().ok()).ok_or_else(reason);
    let (major, minor, patch) = (short()?, short()?, short()?);
    let file = wide(path);
    // Require the executable's language-neutral fixed numeric version. Windows
    // may resolve strings via MUI; those are only an additional identity check.
    let flags = winfs::FILE_VER_GET_NEUTRAL;
    let size = unsafe { winfs::GetFileVersionInfoSizeExW(flags, file.as_ptr(), &mut 0) };
    if size == 0 || size > 1024 * 1024 { return Err(reason()); }
    let mut buf = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    unsafe { os(winfs::GetFileVersionInfoExW(flags, file.as_ptr(), 0, size, buf.as_mut_ptr().cast()))?; }
    let query = |key: &str| -> io::Result<(*const u8, usize)> {
        let key = key.encode_utf16().chain([0]).collect::<Vec<_>>();
        let mut data = ptr::null_mut();
        let mut size = 0u32;
        unsafe { os(winfs::VerQueryValueW(buf.as_ptr().cast(), key.as_ptr(), &mut data, &mut size))?; }
        let base = buf.as_ptr().addr();
        let max = base + buf.len() * size_of::<usize>();
        if data.is_null() || data.addr() < base || data.addr() >= max { return Err(reason()); }
        Ok((data.cast(), size as usize))
    };
    let (fixed, fixed_len) = query("\\")?;
    if fixed_len != size_of::<winfs::VS_FIXEDFILEINFO>() || fixed.addr() + fixed_len > (buf.as_ptr_range().end).addr() {
        return Err(reason());
    }
    let info = unsafe { fixed.cast::<winfs::VS_FIXEDFILEINFO>().read_unaligned() };
    let ms = (u32::from(major) << 16) | u32::from(minor);
    let ls = u32::from(patch) << 16;
    if info.dwSignature != 0xfeef04bd || info.dwFileType != 1 || info.dwFileOS != 0x00040004
        || info.dwFileVersionMS != ms || info.dwFileVersionLS != ls
        || info.dwProductVersionMS != ms || info.dwProductVersionLS != ls { return Err(reason()); }
    let file_version = format!("{expected}.0");
    for (key, expected) in [("OriginalFilename", "FlickD.exe"), ("ProductName", "FlickD"),
        ("FileDescription", "FlickD"), ("ProductVersion", expected), ("FileVersion", file_version.as_str())] {
        let (data, units) = query(&format!(r"\StringFileInfo\040904B0\{key}"))?;
        if units == 0 || units > 128 || data.addr() % 2 != 0 || data.addr() + units * 2 > (buf.as_ptr_range().end).addr() {
            return Err(reason());
        }
        let actual = unsafe { slice::from_raw_parts(data.cast::<u16>(), units) };
        if actual.split_last().is_none_or(|(nul, value)| *nul != 0 || !value.iter().copied().eq(expected.encode_utf16())) { return Err(reason()); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufRead, process::{Child, Command, Stdio}, sync::mpsc, time::Duration};

    const OLD: &[u8] = b"old executable fixture";
    const NEW: &[u8] = b"new verified fixture";
    const OLD_ZONE: &[u8] = b"[ZoneTransfer]\r\nZoneId=4\r\n";

    #[test]
    fn official_names_and_pe_errors_are_bounded() {
        for good in ["FlickD.exe", "FlickD-Rust-3.0.1-win-x64.exe", "flickd-rust-10.1.1-win-x64.exe"] {
            assert!(valid_basename(OsStr::new(good)));
        }
        for bad in ["FlickD.exe.bak", "FlickD.exe:Zone.Identifier", "FlickD-Rust-03.0.1-win-x64.exe", "FlickD-Rust-3.0.1-win-arm64.exe"] {
            assert!(!valid_basename(OsStr::new(bad)));
        }
        let mut pe = vec![0u8; 64 + 24 + 112 + 40];
        pe[..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[70..72].copy_from_slice(&1u16.to_le_bytes());
        pe[84..86].copy_from_slice(&112u16.to_le_bytes());
        pe[86..88].copy_from_slice(&2u16.to_le_bytes());
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        pe[104..108].copy_from_slice(&1u32.to_le_bytes());
        pe[156..158].copy_from_slice(&2u16.to_le_bytes());
        assert!(amd64_pe(&pe));
        for size in 0..pe.len() { assert!(!amd64_pe(&pe[..size])); }
        pe[68..70].copy_from_slice(&0xaa64u16.to_le_bytes());
        assert!(!amd64_pe(&pe));
        pe[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(!amd64_pe(&pe));
    }

    #[test]
    fn export_same_dir_is_atomic_non_clobber_and_keeps_zone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("FlickD-Rust-3.1.0-win-x64.exe");
        let target = Location::open(&path).unwrap();
        let actual = export(&target, NEW, |_| Ok(()), write_or_verify_zone).unwrap();
        assert_eq!(actual, target.path);
        assert_eq!(fs::read(&path).unwrap(), NEW);
        assert_eq!(fs::read(zone_path(&path)).unwrap(), ZONE);
        let duplicate = export(&target, OLD, |_| Ok(()), write_or_verify_zone).unwrap_err();
        assert_eq!(duplicate.stage, "提交另存文件（不覆盖）");
        assert_eq!(fs::read(&path).unwrap(), NEW);
        assert_eq!(fs::read(zone_path(&path)).unwrap(), ZONE);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn attachment_rejection_modified_bytes_and_missing_zone_do_not_publish() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("FlickD.exe");
        let target = Location::open(&path).unwrap();
        let error = export(&target, NEW, |_| Ok(()), |_| Err(rejected("test policy refusal"))).unwrap_err();
        assert_eq!(error.stage, "检查 Windows 附件策略");
        let error = export(&target, NEW, |_| Ok(()), |path| {
            assert_eq!(fs::read(zone_path(path)).unwrap(), ZONE);
            fs::write(zone_path(path), b"[ZoneTransfer]\r\nZoneId=1\r\n")
        }).unwrap_err();
        assert_eq!(error.stage, "复核互联网来源标记");
        let error = export(&target, NEW, |_| Ok(()), |stage| {
            fs::write(stage, OLD)?;
            write_or_verify_zone(stage)
        }).unwrap_err();
        assert_eq!(error.stage, "复核下载的程序");
        assert!(!path.exists());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn backup_is_no_clobber_and_a_busy_original_is_never_modified() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("FlickD.exe");
        fs::write(&path, OLD).unwrap();
        let busy = OpenOptions::new().write(true).share_mode(0).open(&path).unwrap();
        let start = || transact(&path, NEW, None, |_, _| Ok(()), write_or_verify_zone, rename_over);
        assert_eq!(start().unwrap_err().stage, "锁定旧版程序");
        drop(busy);
        let backup = path.with_extension("previous.exe");
        fs::write(&backup, b"third party file").unwrap();
        let failure = start().unwrap_err();
        assert_eq!(failure.stage, "保留旧版程序（不覆盖已有备份）", "{failure:?}");
        assert_eq!(fs::read(backup).unwrap(), b"third party file");
        assert_eq!(fs::read(path).unwrap(), OLD);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn post_backup_failure_keeps_original_and_full_backup_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("FlickD.exe");
        fs::write(&path, OLD).unwrap();
        fs::write(zone_path(&path), OLD_ZONE).unwrap();
        let failure = transact(&path, NEW, None, |_, _| Ok(()), write_or_verify_zone,
            |_, _| Err(io::Error::from_raw_os_error(32))).unwrap_err();
        assert_eq!(failure.cause.raw_os_error(), Some(32), "{failure:?}");
        let backup = failure.backup.unwrap();
        for file in [&path, &backup] {
            assert_eq!(fs::read(file).unwrap(), OLD);
            assert_eq!(fs::read(zone_path(file)).unwrap(), OLD_ZONE);
        }
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn non_running_replacement_preserves_old_bytes_and_ads_in_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("FlickD.exe");
        fs::write(&path, OLD).unwrap();
        fs::write(zone_path(&path), OLD_ZONE).unwrap();
        let outcome = transact(&path, NEW, None, |_, _| Ok(()), write_or_verify_zone, rename_over);
        match outcome {
            Ok(installed) => {
                assert_eq!(fs::read(&installed.target).unwrap(), NEW);
                assert_eq!(fs::read(zone_path(&installed.target)).unwrap(), ZONE);
                assert_eq!(fs::read(&installed.backup).unwrap(), OLD);
                assert_eq!(fs::read(zone_path(&installed.backup)).unwrap(), OLD_ZONE);
                eprintln!("FLICKD_IDLE_REPLACEMENT=SUPPORTED");
            }
            Err(failure) => {
                assert_eq!(failure.stage, "原子替换正在运行的程序", "{failure:?}");
                eprintln!("FLICKD_IDLE_REPLACEMENT=REFUSED code={:?}", failure.cause.raw_os_error());
                assert_eq!(fs::read(&path).unwrap(), OLD);
                assert_eq!(fs::read(zone_path(&path)).unwrap(), OLD_ZONE);
                let backup = failure.backup.unwrap();
                assert_eq!(fs::read(&backup).unwrap(), OLD);
                assert_eq!(fs::read(zone_path(&backup)).unwrap(), OLD_ZONE);
            }
        }
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    #[ignore = "calls Windows attachment policy on an isolated local copy of the test binary; never prompts or executes it"]
    fn actual_attachment_policy_on_own_fixture() {
        if let Err(reason) = ordinary_token() {
            eprintln!("FLICKD_ATTACHMENT_POLICY=SKIP_TOKEN reason={reason}");
            return;
        }
        let tmp = tempfile::Builder::new().prefix("flickd-rust-attachment-fixture-").tempdir().unwrap();
        let path = tmp.path().join("flickd-test-fixture.exe");
        let bytes = fs::read(std::env::current_exe().unwrap()).unwrap();
        let location = Location::open(&path).unwrap();
        let origin = "https://example.invalid/flickd-isolated-test-fixture.exe";
        let result = export(&location, &bytes, |_| Ok(()), |stage| attachment_policy(stage, origin, origin));
        match result {
            Ok(exported) => {
                assert_eq!(fs::read(&exported).unwrap(), bytes);
                verify_zone(&exported).unwrap();
                assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
                eprintln!("FLICKD_ATTACHMENT_POLICY=ALLOWED_FIXTURE");
            }
            Err(failure) => {
                assert!(!path.exists());
                assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
                eprintln!("FLICKD_ATTACHMENT_POLICY=REFUSED_FIXTURE stage={} code={:?}", failure.stage, failure.cause.raw_os_error());
            }
        }
    }

    const CHILD_MARKER: &str = "FLICKD_INTERNAL_ISOLATED_UPDATE_TEST";
    const CHILD_TEST: &str = "update::install::tests::tests_child";

    #[test]
    #[ignore = "isolated fixture child; never invoke except via running_image_19044"]
    fn tests_child() {
        if std::env::var(CHILD_MARKER).ok().as_deref() != Some("1") { return; }
        println!("FLICKD_FIXTURE_READY");
        io::stdout().flush().unwrap();
        let mut release = [0u8; 1];
        let _ = io::stdin().read(&mut release);
    }

    struct IsolatedChild(Child);
    impl Drop for IsolatedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "starts only a copied self test executable in a new isolated directory under an unelevated Medium token"]
    fn running_image_19044() {
        let token = match ordinary_token() {
            Ok(token) => token,
            Err(reason) => { eprintln!("FLICKD_RUNNING_REPLACEMENT=SKIP_TOKEN reason={reason}"); return; }
        };
        let tmp = tempfile::Builder::new().prefix("flickd-rust-image-fixture-").tempdir().unwrap();
        let path = tmp.path().join("FlickD.exe");
        let self_path = std::env::current_exe().unwrap();
        fs::copy(&self_path, &path).unwrap();
        let old = fs::read(&path).unwrap();
        assert!(amd64_pe(&old));
        let mut new = old.clone();
        new.extend_from_slice(b"isolated replacement marker; never executed");
        let mut child = IsolatedChild(Command::new(&path).args(["--ignored", "--exact", CHILD_TEST, "--nocapture"])
            .env(CHILD_MARKER, "1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
        let stdout = child.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            for line in io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.contains("FLICKD_FIXTURE_READY") { let _ = tx.send(()); break; }
            }
        });
        rx.recv_timeout(Duration::from_secs(10)).expect("fixture child never reached its readiness handshake");
        worker.join().unwrap();
        assert!(child.0.try_wait().unwrap().is_none());
        // Set old evidence after this test child has launched; don't run any
        // downloaded-marked fixture or bypass the shell's execution warnings.
        fs::write(zone_path(&path), OLD_ZONE).unwrap();
        let result = transact(&path, &new, Some(&token), |_, _| Ok(()), write_or_verify_zone, rename_over);
        assert!(child.0.try_wait().unwrap().is_none());
        child.0.stdin.take().unwrap().write_all(b"\n").unwrap();
        assert!(child.0.wait().unwrap().success());
        match result {
            Ok(installed) => {
                assert_eq!(fs::read(installed.target.as_path()).unwrap(), new);
                assert_eq!(fs::read(zone_path(&installed.target)).unwrap(), ZONE);
                assert_eq!(fs::read(installed.backup.as_path()).unwrap(), old);
                assert_eq!(fs::read(zone_path(&installed.backup)).unwrap(), OLD_ZONE);
                eprintln!("FLICKD_RUNNING_REPLACEMENT=SUPPORTED");
            }
            Err(failure) => {
                eprintln!("FLICKD_RUNNING_REPLACEMENT=REFUSED stage={} code={:?}", failure.stage, failure.cause.raw_os_error());
                assert_eq!(fs::read(&path).unwrap(), old);
                assert_eq!(fs::read(zone_path(&path)).unwrap(), OLD_ZONE);
                if let Some(backup) = failure.backup {
                    assert_eq!(fs::read(&backup).unwrap(), old);
                    assert_eq!(fs::read(zone_path(&backup)).unwrap(), OLD_ZONE);
                }
            }
        }
    }
}
