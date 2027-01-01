//! Explicit, trusted local workspace files only. Never load preferences or launch targets.
use flickd_preview::workspace::{MAX_WORKSPACE_BYTES, Workspace};
use std::{
    fmt,
    fs::{File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
};
use tempfile::NamedTempFile;
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_DELETE_PENDING, ERROR_FILE_EXISTS, ERROR_LOCK_VIOLATION,
        ERROR_SHARING_VIOLATION, ERROR_WRITE_PROTECT},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_TYPE_DISK,
        GetDriveTypeW, GetFileType,
    },
};

// Match the Rust workspace store, including after pretty printing and anchoring icons.
const MAX_BYTES: u64 = MAX_WORKSPACE_BYTES as u64;
const TOO_LARGE: &str = "工作区超过 16 MiB，无法备份或恢复；请保留原件，并在原程序中准备较小的备份副本";

#[derive(Debug)]
pub enum Error {
    Invalid(String),
    Io(&'static str, io::Error),
}

impl Error {
    pub fn kind(&self) -> ErrorKind {
        let Self::Io(_, error) = self else { return ErrorKind::InvalidData; };
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => ErrorKind::AlreadyExists,
            Some(ERROR_LOCK_VIOLATION | ERROR_SHARING_VIOLATION | ERROR_DELETE_PENDING) => ErrorKind::ResourceBusy,
            Some(ERROR_WRITE_PROTECT) => ErrorKind::ReadOnlyFilesystem,
            _ => error.kind(),
        }
    }
}

impl From<String> for Error {
    fn from(error: String) -> Self { Self::Invalid(error) }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => f.write_str(error),
            Self::Io(stage, error) => write!(f, "{stage}：{error}"),
        }
    }
}

fn ordinary_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    !name.ends_with(['.', ' '])
        && !name.contains([':', '/', '\\', '\0'])
        && !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        && !["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(*prefix).is_some_and(|n| {
                matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            })
        })
}

fn local_parent(path: &Path) -> Result<&Path, String> {
    let invalid = "请选择本地磁盘上的 .json 文件";
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return Err(invalid.into()) };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(invalid.into());
    };
    if parts.next() != Some(Component::RootDir)
        || !parts.all(|part| matches!(part, Component::Normal(n) if n.to_str().is_some_and(ordinary_name)))
        || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        || path.as_os_str().as_encoded_bytes().ends_with(b"\\")
        || path.as_os_str().as_encoded_bytes().ends_with(b"/")
    {
        return Err(invalid.into());
    }
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // DRIVE_REMOVABLE, DRIVE_FIXED or DRIVE_RAMDISK; a mapped share also has a letter.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6) {
        return Err(invalid.into());
    }
    path.parent().ok_or_else(|| invalid.into())
}

fn check_handle(file: &File, directory: bool) -> Result<u64, Error> {
    use std::os::windows::fs::MetadataExt;
    let meta = file.metadata().map_err(|e| Error::Io("无法检查备份路径", e))?;
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(if directory { meta.is_dir() } else { meta.is_file() })
    {
        return Err(Error::Invalid("备份路径不能包含重解析点或特殊文件".into()));
    }
    Ok(meta.len())
}

// Open top down without delete sharing. Keep every handle until the I/O is finished.
fn pin_directories(parent: &Path) -> Result<Vec<File>, Error> {
    let ancestors: Vec<_> = parent.ancestors().take_while(|p| p.is_absolute()).collect();
    let mut pins = Vec::with_capacity(ancestors.len());
    for path in ancestors.into_iter().rev() {
        let dir = OpenOptions::new()
            // A metadata-only handle does not participate in delete sharing.
            // FILE_TRAVERSE makes the pin effective without listing the directory
            // or asking for permissions to write/delete a higher-integrity parent.
            .access_mode(FILE_READ_ATTRIBUTES | FILE_TRAVERSE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|e| Error::Io("无法打开备份目录", e))?;
        check_handle(&dir, true)?;
        pins.push(dir);
    }
    Ok(pins)
}

fn encoded(data: &Workspace) -> Result<Vec<u8>, String> {
    let bytes = data.to_bytes()?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    Ok(bytes)
}

pub fn export(data: &Workspace, destination: &Path) -> Result<(), Error> {
    let parent = local_parent(destination)?;
    let bytes = encoded(data)?;
    let _pins = pin_directories(parent)?;
    let mut temp = NamedTempFile::new_in(parent).map_err(|e| Error::Io("无法创建备份临时文件", e))?;
    // Write through the file handle so raw Windows I/O error codes are kept.
    let file = temp.as_file_mut();
    file.write_all(&bytes).and_then(|_| file.sync_all())
        .map_err(|e| Error::Io("写入备份失败", e))?;
    temp.persist_noclobber(destination).map_err(|e| Error::Io("无法保存备份", e.error))?;
    Ok(())
}

pub fn preview(path: &Path) -> Result<Workspace, Error> {
    let parent = local_parent(path)?;
    let _pins = pin_directories(parent)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| Error::Io("无法打开工作区备份", e))?;
    if check_handle(&file, false)? > MAX_BYTES {
        return Err(Error::Invalid(TOO_LARGE.into()));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| Error::Io("读取备份失败", e))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Error::Invalid(TOO_LARGE.into()));
    }
    let data = Workspace::from_bytes(&bytes, parent)?;
    encoded(&data)?; // Reject a compact WPF file that would not fit in the Rust store.
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn wpf_round_trip_preserves_unknown_fields_and_anchors_icons() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("config.json");
        let raw = "\u{feff}".to_owned() + r#"{"Future":7,"Groups":[{"Name":"A","Extra":true,
            "Items":[{"Icon":"a.ico","Name":"one","Unknown":[1,2]}]}]}"#;
        fs::write(&source, &raw).unwrap();
        let data = preview(&source).unwrap();
        let other = tempdir().unwrap();
        let copy = other.path().join("copy.JSON");
        export(&data, &copy).unwrap();
        let restored = preview(&copy).unwrap();
        assert_eq!(restored.groups, ["A"]);
        assert_eq!(restored.items[0].icon.as_deref(), dir.path().join("a.ico").to_str());
        let doc: serde_json::Value = serde_json::from_slice(&fs::read(&copy).unwrap()).unwrap();
        assert_eq!(doc["Future"], 7);
        assert_eq!(doc["Groups"][0]["Extra"], true);
        assert_eq!(doc["Groups"][0]["Items"][0]["Unknown"][1], 2);
        assert_eq!(fs::read_to_string(source).unwrap(), raw);
    }

    #[test]
    fn never_overwrites_or_leaves_staging_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("existing.json");
        fs::write(&path, b"original").unwrap();
        let data = Workspace::from_bytes(br#"{"groups":[]}"#, dir.path()).unwrap();
        assert_eq!(export(&data, &path).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn rejects_non_workspace_or_ambiguous_backup_before_restore() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("selected.json");
        for (raw, expected) in [
            (r#"{"schemaVersion":"1.0","groups":[{"name":"A","items":[{"name":"B","path":"C:/B.exe"}]}]}"#, "导入清单"),
            (r#"{"ConfigVersion":42,"groups":[]}"#, "高于当前版本"),
            (r#"{"configVersion":"1","groups":[]}"#, "非负整数"),
            (r#"{"groups":[],"groups":[]}"#, "完全重复"),
            (r#"{"groups":[{"items":[{"path":"C:/A.exe","Path":"C:/B.exe"}]}]}"#, "大小写重复"),
        ] {
            fs::write(&path, raw).unwrap();
            let error = preview(&path).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData);
            assert!(error.to_string().contains(expected), "{raw}: {error}");
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        for raw in [r#"{"groups":[]}"#, r#"{"configVersion":0,"groups":[]}"#, r#"{"configVersion":1,"groups":[]}"#] {
            fs::write(&path, raw).unwrap();
            let data = preview(&path).unwrap();
            assert!(data.groups.is_empty());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
    }

    #[test]
    fn pins_keep_every_ancestor_in_place_until_released() {
        let dir = tempdir().unwrap();
        let first = dir.path().join("first");
        let child = first.join("child");
        fs::create_dir_all(&child).unwrap();
        let moved = dir.path().join("moved");
        let pins = pin_directories(&child).unwrap();
        // Use a DELETE handle directly: rename could fail independently just
        // because another handle exists in a subdirectory.
        let delete_open = |name: &Path| OpenOptions::new()
            .access_mode(windows_sys::Win32::Storage::FileSystem::DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(name);
        for path in [&first, &child] {
            assert_eq!(delete_open(path).unwrap_err().raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
        }
        assert!(fs::rename(&first, &moved).is_err());
        drop(pins);
        assert!(delete_open(&first).is_ok());
        fs::rename(&first, &moved).unwrap();
    }

    #[test]
    fn distinguishes_denied_and_read_only_from_occupied_backup() {
        use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
        let reported = |code| Error::Io("test", io::Error::from_raw_os_error(code as i32)).kind();
        assert_eq!(reported(ERROR_ACCESS_DENIED), ErrorKind::PermissionDenied);
        assert_eq!(reported(ERROR_WRITE_PROTECT), ErrorKind::ReadOnlyFilesystem);
        assert_eq!(reported(ERROR_LOCK_VIOLATION), ErrorKind::ResourceBusy);
        let dir = tempdir().unwrap();
        let path = dir.path().join("locked.json");
        fs::write(&path, br#"{"groups":[]}"#).unwrap();
        let lock = OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert_eq!(preview(&path).unwrap_err().kind(), ErrorKind::ResourceBusy);
        drop(lock);
        assert!(preview(&path).is_ok());
    }

    #[test]
    #[ignore = "uses a unique LocalLow temporary sibling with an existing low-integrity test token"]
    fn low_integrity_local_low_export_round_trip() {
        use flickd_preview::store::Store;
        use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
        use windows_sys::Win32::{System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_LocalAppDataLow, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath}};

        if !Store::is_low_integrity().unwrap() {
            assert!(std::env::var_os("FLICKD_TEST_REQUIRE_LOW").is_none(), "expected a real low-integrity token");
            eprintln!("SKIP low-integrity backup round trip: the test process is not low integrity");
            return;
        }
        // Query only the known folder path. Never open the real FlickD-Rust store
        // or change integrity labels, ACLs, registry keys or process tokens.
        let low = unsafe {
            let mut raw = ptr::null_mut();
            let hr = SHGetKnownFolderPath(&FOLDERID_LocalAppDataLow, KF_FLAG_DONT_VERIFY as u32, ptr::null_mut(), &mut raw);
            if hr < 0 || raw.is_null() {
                CoTaskMemFree(raw.cast());
                panic!("cannot resolve LocalLow ({hr:#x})");
            }
            let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
            let low = OsString::from_wide(std::slice::from_raw_parts(raw, len));
            CoTaskMemFree(raw.cast());
            low
        };
        let temp = tempfile::Builder::new().prefix("FlickD-Regression-").tempdir_in(low).unwrap();
        let folder = temp.path().join("FlickD-Rust-fixture");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("工作区备份.json");
        let original = Workspace::from_bytes(
            br#"{"groups":[{"name":"test","items":[{"name":"one"}]}]}"#, &folder).unwrap();
        export(&original, &path).unwrap_or_else(|e| panic!("low-integrity export failed: {e}"));
        let bytes = fs::read(&path).unwrap();
        let restored = preview(&path).unwrap_or_else(|e| panic!("low-integrity preview failed: {e}"));
        assert_eq!(restored.groups, ["test"]);
        assert_eq!(restored.items[0].name, "one");
        let other = Workspace::from_bytes(br#"{"groups":[]}"#, &folder).unwrap();
        assert_eq!(export(&other, &path).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
        temp.close().unwrap();
        eprintln!("PASS low-integrity backup round trip: LocalLow, checked all ancestors, no overwrite");
    }

    #[test]
    fn rejects_invalid_documents_directories_and_oversize_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("bad.json");
        for raw in ["", "{", "{}", r#"{"groups":{}}"#, r#"{"groups":[{"items":[null]}]}"#] {
            fs::write(&path, raw).unwrap();
            assert!(preview(&path).is_err());
        }
        File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(preview(&path).unwrap_err().to_string(), TOO_LARGE);
        let folder = dir.path().join("folder.json");
        fs::create_dir(&folder).unwrap();
        assert!(preview(&folder).is_err());
    }

    #[test]
    fn rejects_non_local_and_special_names_before_opening() {
        for path in [r"relative.json", r"C:relative.json", r"\\server\share\file.json",
            r"\\?\UNC\server\share\file.json", r"\\.\C:\file.json", r"C:\NUL.json",
            r"C:\file:stream.json", r"C:\folder\..\file.json", r"C:\file.txt"] {
            assert!(local_parent(Path::new(path)).is_err(), "{path}");
        }
    }

    #[test]
    fn rejects_reparse_points_when_symlink_creation_is_available() {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        let dir = tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        let source = real.join("config.json");
        fs::write(&source, br#"{"groups":[]}"#).unwrap();
        let alias = dir.path().join("alias");
        if let Err(e) = symlink_dir(&real, &alias) {
            if e.raw_os_error() == Some(1314) { return; } // No symlink privilege.
            panic!("{e}");
        }
        let link = dir.path().join("link.json");
        symlink_file(&source, &link).unwrap();
        assert!(preview(&link).is_err());
        assert!(preview(&alias.join("config.json")).is_err());
        assert!(export(&preview(&source).unwrap(), &alias.join("new.json")).is_err());
        assert!(!real.join("new.json").exists());
    }
}
