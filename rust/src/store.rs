//! Only the Rust workspace lives here. The caller validates the document before
//! enabling edits; an empty or corrupt file must never become a first run.
#![cfg(windows)]

mod profile;

use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::windows::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};

const DOCUMENT: &str = "workspace.json";
const PREFERENCES: &str = "preferences.json";
const LOCK: &str = ".workspace.lock";
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub struct Store {
    root: PathBuf,
    seed_dir: Option<PathBuf>,
    document: &'static str,
    expected: Option<Vec<u8>>,
}

impl Store {
    pub fn open() -> Result<(Self, Option<Vec<u8>>), String> {
        profile::Profile::current()?.open(DOCUMENT)
    }

    pub fn open_preferences() -> Result<(Self, Option<Vec<u8>>), String> {
        profile::Profile::current()?.open(PREFERENCES)
    }

    pub fn open_in(root: PathBuf) -> Result<(Self, Option<Vec<u8>>), String> {
        Self::open_document(root, DOCUMENT)
    }

    pub fn preferences_in(root: PathBuf) -> Result<(Self, Option<Vec<u8>>), String> {
        Self::open_document(root, PREFERENCES)
    }

    fn open_document(root: PathBuf, document: &'static str) -> Result<(Self, Option<Vec<u8>>), String> {
        if !root.is_absolute() || root.file_name().is_none_or(|name| {
            name.to_string_lossy().trim_end_matches(['.', ' ']).eq_ignore_ascii_case("FlickD")
        }) {
            return Err("请使用独立的 Rust 工作区目录".into());
        }
        let expected = match open_directory(&root) {
            Ok(_directory) => read_document(&root, document),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }.map_err(|error| format!("读取 {} 失败：{error}", root.join(document).display()))?;
        let bytes = expected.clone();
        Ok((Self { root, seed_dir: None, document, expected }, bytes))
    }

    pub fn directory(&self) -> &Path {
        &self.root
    }

    pub fn source_directory(&self) -> &Path {
        self.seed_dir.as_deref().unwrap_or(&self.root)
    }

    pub fn save(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err("Rust 工作区不能为空或超过 16 MiB".into());
        }
        let mut stage = "创建数据目录";
        self.commit(bytes, &mut stage).map_err(|error| {
            let what = if self.document == PREFERENCES { "设置" } else { "工作区" };
            format!("保存{what}失败 · {stage}：{error}（{}）", self.root.join(self.document).display())
        })?;
        self.seed_dir = None;
        self.expected = Some(bytes.to_vec());
        Ok(())
    }

    fn commit(&self, bytes: &[u8], stage: &mut &'static str) -> io::Result<()> {
        if self.expected.is_none() {
            match fs::create_dir(&self.root) {
                Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
                _ => {}
            }
        }
        *stage = "打开数据目录";
        let _directory = open_directory(&self.root)?;
        *stage = "获取写入锁";
        // Lock the handle, not the existence of a file: a crash releases it.
        // Never unlink or truncate this sidecar, even when the save fails.
        let lock = OpenOptions::new().write(true).create(true).truncate(false)
            .share_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.root.join(LOCK))?;
        check_regular(&lock)?;

        *stage = "创建临时文件";
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (temp, mut file) = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = self.root.join(format!(".workspace-{}-{id}.tmp", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).share_mode(0).open(&temp) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                result => break (temp, result?),
            }
        };
        let result = (|| {
            *stage = "写入临时文件";
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);

            // Check under the same cross-process lock as the rename. Compare
            // exact bytes, including absence; size and timestamps can collide.
            *stage = "核对原件";
            if read_document(&self.root, self.document)? != self.expected {
                return Err(io::Error::other("文件已被其他程序修改，请重新加载后再保存"));
            }
            let target = self.root.join(self.document);
            let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
            let from = wide(&temp);
            let to = wide(&target);
            let mut flags = MOVEFILE_WRITE_THROUGH;
            if self.expected.is_some() {
                flags |= MOVEFILE_REPLACE_EXISTING;
            }
            // Both names are in the same directory; never fall back to copying.
            *stage = "原子替换文件";
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })();
        if result.is_err() {
            // Only this attempt's successfully create_new'd file is ours.
            let _ = fs::remove_file(temp);
        }
        result
    }
}

// Pin the data directory without delete sharing and reject junctions/symlinks.
fn open_directory(root: &Path) -> io::Result<File> {
    let directory = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(root)?;
    let meta = directory.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("Rust 工作区不是独立目录"));
    }
    Ok(directory)
}

fn check_regular(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("工作区路径不是普通文件"));
    }
    Ok(())
}

fn read_document(root: &Path, document: &str) -> io::Result<Option<Vec<u8>>> {
    let file = match OpenOptions::new().read(true).share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(root.join(document)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    check_regular(&file)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("Rust 工作区超过 16 MiB"));
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::{Arc, Barrier}, thread};

    const OLD: &[u8] = br#"{"id":0}"#;
    const A: &[u8] = br#"{"id":1}"#;
    const B: &[u8] = br#"{"id":2}"#;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let exe = env::current_exe().unwrap();
            loop {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = exe.with_file_name(format!("store-test-{}-{n}", std::process::id()));
                match fs::create_dir(&path) {
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                    result => result.unwrap(),
                }
                return Self(path);
            }
        }

        fn open(&self) -> Store {
            Store::open_in(self.0.clone()).unwrap().0
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Never recursively delete a directory or inspect unrelated files.
            for name in [DOCUMENT, LOCK] {
                let _ = fs::remove_file(self.0.join(name));
            }
            fs::remove_dir(&self.0).unwrap(); // Also detects leaked temp files.
        }
    }

    #[test]
    fn opening_is_read_only_and_rejects_the_wpf_directory() {
        let dir = Fixture::new();
        let path = dir.0.join("FlickD-Rust");
        let (store, bytes) = Store::open_in(path.clone()).unwrap();
        assert_eq!(store.directory(), path);
        assert_eq!(bytes, None);
        assert!(!path.exists());
        assert!(Store::open_in(dir.0.join("flickD")).is_err());
        assert_eq!(Store::open_in(dir.0.clone()).unwrap().1, None);
        assert!(!dir.0.join(LOCK).exists());
    }

    #[test]
    fn failed_rename_preserves_original_and_allows_retry() {
        let dir = Fixture::new();
        let mut store = dir.open();
        store.save(OLD).unwrap();
        let path = dir.0.join(DOCUMENT);
        let reader = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path).unwrap();
        assert!(store.save(A).is_err());
        drop(reader);
        assert_eq!(fs::read(&path).unwrap(), OLD);
        store.save(B).unwrap();
        assert_eq!(Store::open_in(dir.0.clone()).unwrap().1.unwrap(), B);
    }

    #[test]
    fn external_creation_edit_and_deletion_are_conflicts() {
        let dir = Fixture::new();
        let path = dir.0.join(DOCUMENT);
        let mut absent = dir.open();
        fs::write(&path, OLD).unwrap();
        assert!(absent.save(A).is_err());
        assert_eq!(fs::read(&path).unwrap(), OLD);
        let mut existing = dir.open();
        fs::write(&path, B).unwrap();
        assert!(existing.save(A).is_err());
        assert_eq!(fs::read(&path).unwrap(), B);
        fs::remove_file(&path).unwrap();
        assert!(existing.save(A).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn only_one_writer_can_commit_the_same_snapshot() {
        let dir = Fixture::new();
        dir.open().save(OLD).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let writers = [A, B].map(|bytes| {
            let mut store = dir.open();
            let start = barrier.clone();
            thread::spawn(move || {
                start.wait();
                store.save(bytes).is_ok()
            })
        });
        let [first, second] = writers.map(|writer| writer.join().unwrap());
        assert_ne!(first, second);
        assert_eq!(fs::read(dir.0.join(DOCUMENT)).unwrap(), if first { A } else { B });
    }

    #[test]
    fn corrupt_bytes_are_not_treated_as_missing_or_repaired() {
        let dir = Fixture::new();
        let path = dir.0.join(DOCUMENT);
        for bytes in [b"".as_slice(), b"{broken", b"\xff"] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(Store::open_in(dir.0.clone()).unwrap().1.unwrap(), bytes);
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        File::create(&path).unwrap().set_len(MAX_BYTES as u64 + 1).unwrap();
        assert!(Store::open_in(dir.0.clone()).is_err());
        assert_eq!(fs::metadata(&path).unwrap().len(), MAX_BYTES as u64 + 1);
    }
}
