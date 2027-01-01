//! Preserve the Rust destination's exact bytes before an explicit restore.
use super::*;
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetSystemTime};

impl Store {
    /// Save an explicitly restored workspace, returning the retained copy if one was needed.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<Option<PathBuf>, String> {
        if self.document != DOCUMENT {
            return Err("恢复只适用于工作区，不会更改设置".into());
        }
        self.save_document(bytes, Some(preserve_original))
    }
}

fn preserve_original(root: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut time = std::mem::MaybeUninit::<SYSTEMTIME>::uninit();
    let time = unsafe {
        GetSystemTime(time.as_mut_ptr());
        time.assume_init()
    };
    let stamp = format!("{:04}{:02}{:02}T{:02}{:02}{:02}.{:03}Z",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond, time.wMilliseconds);
    static NEXT: AtomicU64 = AtomicU64::new(0);
    publish_copy(root, bytes, || {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        format!("workspace-before-restore-{stamp}-{}-{id}.json", std::process::id())
    })
}

fn publish_copy(root: &Path, bytes: &[u8], mut name: impl FnMut() -> String) -> io::Result<PathBuf> {
    let mut staged = StagedFile::create(root)?;
    staged.write_and_sync(bytes)?;
    // A filename collision is never permission to replace an earlier backup.
    for _ in 0..32 {
        let path = root.join(name());
        match staged.publish(&path, false) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(ErrorKind::AlreadyExists, "无法分配唯一副本名称"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::ERROR_DISK_FULL;

    const ORIGINAL: &[u8] = b"\xef\xbb\xbf{\r\n  \"Groups\" : [] , \"Unknown\" : true\r\n}\r\n";
    const NEXT: &[u8] = br#"{"groups":[{"name":"Restored","items":[]}]}"#;

    fn fixture() -> tempfile::TempDir {
        tempfile::tempdir_in(env::current_exe().unwrap().parent().unwrap()).unwrap()
    }

    fn paths(root: &Path) -> Vec<PathBuf> {
        fs::read_dir(root).unwrap().map(|entry| entry.unwrap().path()).collect()
    }

    #[test]
    fn restore_keeps_exact_bytes_across_store_reopen_and_does_not_scan_backups() {
        let root = fixture();
        let path = root.path().join(DOCUMENT);
        fs::write(&path, ORIGINAL).unwrap();
        let (mut store, _) = Store::open_in(root.path().into()).unwrap();
        let copy = store.restore(NEXT).unwrap().unwrap();
        assert_eq!(copy.parent(), Some(root.path()));
        let name = copy.file_name().unwrap().to_str().unwrap();
        let stamp = name.strip_prefix("workspace-before-restore-").unwrap().split('-').next().unwrap();
        assert_eq!(stamp.len(), 20); // YYYYMMDDTHHMMSS.mmmZ
        assert!(stamp.ends_with('Z') && name.ends_with(".json"));
        assert_eq!(fs::read(&copy).unwrap(), ORIGINAL);
        drop(store);

        let (mut reopened, bytes) = Store::open_in(root.path().into()).unwrap();
        assert_eq!(bytes.unwrap(), NEXT);
        let copy2 = reopened.restore(ORIGINAL).unwrap().unwrap();
        assert_ne!(copy, copy2);
        assert_eq!(fs::read(copy2).unwrap(), NEXT);
        assert_eq!(fs::read(&copy).unwrap(), ORIGINAL);
        fs::remove_file(path).unwrap();
        assert!(Store::open_in(root.path().into()).unwrap().1.is_none());
        assert_eq!(paths(root.path()).len(), 3); // Lock and both copies, no staging files.
        root.close().unwrap();
    }

    #[test]
    fn restore_repairs_no_original_from_seed_and_normal_saves_create_no_copy() {
        let root = fixture();
        let destination = root.path().join("destination");
        let source = root.path().join("seed");
        fs::create_dir(&source).unwrap();
        fs::write(source.join(DOCUMENT), ORIGINAL).unwrap();
        let (mut store, _) = Store::open_in(destination.clone()).unwrap();
        store.seed_dir = Some(source.clone());
        assert!(store.restore(NEXT).unwrap().is_none());
        assert_eq!(fs::read(source.join(DOCUMENT)).unwrap(), ORIGINAL);
        store.save(ORIGINAL).unwrap();
        let (mut prefs, _) = Store::preferences_in(destination.clone()).unwrap();
        prefs.save(b"{}\n").unwrap();
        assert!(prefs.restore(b"{\"dark\":true}").is_err());
        assert_eq!(fs::read(destination.join(PREFERENCES)).unwrap(), b"{}\n");
        assert_eq!(paths(&destination).len(), 3);
        root.close().unwrap();
    }

    #[test]
    fn restore_backup_name_collision_is_no_clobber() {
        let root = fixture();
        let first = root.path().join("existing.json");
        fs::write(&first, NEXT).unwrap();
        let mut names = ["existing.json", "unique.json"].into_iter();
        let second = publish_copy(root.path(), ORIGINAL, || names.next().unwrap().into()).unwrap();
        assert_eq!(fs::read(&first).unwrap(), NEXT);
        assert_eq!(fs::read(second).unwrap(), ORIGINAL);
        let err = publish_copy(root.path(), b"will not publish", || "existing.json".into()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(first).unwrap(), NEXT);
        assert_eq!(paths(root.path()).len(), 2);
        root.close().unwrap();
    }

    #[test]
    fn restore_backup_failure_and_stale_snapshot_do_not_overwrite() {
        let root = fixture();
        let path = root.path().join(DOCUMENT);
        fs::write(&path, ORIGINAL).unwrap();
        let (mut store, _) = Store::open_in(root.path().into()).unwrap();
        let denied = store.save_document(NEXT, Some(|_, original| {
            assert_eq!(original, ORIGINAL);
            Err(io::Error::from_raw_os_error(ERROR_DISK_FULL as i32))
        })).unwrap_err();
        assert!(denied.contains("保留恢复前副本"));
        assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
        assert_eq!(paths(root.path()).len(), 2);

        fs::write(&path, b"other editor").unwrap();
        let stale = store.restore(NEXT).unwrap_err();
        assert!(stale.contains("文件已被其他程序修改"));
        assert_eq!(fs::read(&path).unwrap(), b"other editor");
        assert_eq!(paths(root.path()).len(), 2);
        fs::write(&path, ORIGINAL).unwrap();

        let reader = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path).unwrap();
        let locked = store.restore(NEXT).unwrap_err();
        assert!(locked.contains("原子替换文件") && locked.contains("恢复前副本已保留"));
        assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
        drop(reader);
        let files = paths(root.path());
        assert_eq!(files.len(), 3);
        let saved = files.iter().find(|path| path.file_name().unwrap().to_string_lossy()
            .starts_with("workspace-before-restore-")).unwrap();
        assert_eq!(fs::read(saved).unwrap(), ORIGINAL);
        assert!(store.restore(NEXT).unwrap().is_some());
        root.close().unwrap();
    }
}
