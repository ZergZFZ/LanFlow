//! Explicit, trusted local workspace files only. Never load preferences or launch targets.
use flickd_preview::workspace::Workspace;
use std::{
    fs::{File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
};
use tempfile::NamedTempFile;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, GetDriveTypeW,
    GetFileType,
};

// Match the Rust workspace store, including after pretty printing and anchoring icons.
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const TOO_LARGE: &str = "工作区超过 16 MiB，无法备份或恢复";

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

fn check_handle(file: &File, directory: bool) -> Result<u64, String> {
    use std::os::windows::fs::MetadataExt;
    let meta = file.metadata().map_err(|e| format!("无法检查备份路径：{e}"))?;
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !(if directory { meta.is_dir() } else { meta.is_file() })
    {
        return Err("备份路径不能包含重解析点或特殊文件".into());
    }
    Ok(meta.len())
}

// Open top down without delete sharing. Keep every handle until the I/O is finished.
fn pin_directories(parent: &Path) -> Result<Vec<File>, String> {
    let ancestors: Vec<_> = parent.ancestors().take_while(|p| p.is_absolute()).collect();
    let mut pins = Vec::with_capacity(ancestors.len());
    for path in ancestors.into_iter().rev() {
        let dir = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|e| format!("无法打开备份目录：{e}"))?;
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

pub fn export(data: &Workspace, destination: &Path) -> Result<(), String> {
    let parent = local_parent(destination)?;
    let bytes = encoded(data)?;
    let _pins = pin_directories(parent)?;
    let mut temp = NamedTempFile::new_in(parent).map_err(|e| format!("无法创建备份临时文件：{e}"))?;
    temp.write_all(&bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| format!("写入备份失败：{e}"))?;
    temp.persist_noclobber(destination).map_err(|e| {
        if e.error.kind() == ErrorKind::AlreadyExists {
            "文件已存在，请选择新的备份文件名".to_owned()
        } else {
            format!("无法保存备份：{}", e.error)
        }
    })?;
    Ok(())
}

pub fn preview(path: &Path) -> Result<Workspace, String> {
    let parent = local_parent(path)?;
    let _pins = pin_directories(parent)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| format!("无法打开工作区备份：{e}"))?;
    if check_handle(&file, false)? > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("读取备份失败：{e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(TOO_LARGE.into());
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
        assert!(export(&data, &path).is_err());
        assert_eq!(fs::read(path).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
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
        assert_eq!(preview(&path).unwrap_err(), TOO_LARGE);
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
