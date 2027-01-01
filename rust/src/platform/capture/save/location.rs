use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::windows::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}},
    path::{Component, Path, PathBuf, Prefix},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
    GetDriveTypeW, QueryDosDeviceW,
};

const APP: &str = "FlickD-Rust";
const SHOTS: &str = "Screenshots";
const LOW_FILE: &str = "capture-save-location-low.txt";
const NORMAL_FILE: &str = "capture-save-location.txt";
const MAX_HISTORY_BYTES: u64 = 128 * 1024;

pub(super) struct History {
    base: PathBuf,
    file: &'static str,
}

impl History {
    pub(super) fn new(base: &Path, low: bool) -> Self {
        Self { base: base.to_path_buf(), file: if low { LOW_FILE } else { NORMAL_FILE } }
    }

    pub(super) fn load(&self) -> Option<PathBuf> {
        let mut base = Directories::open(&self.base).ok()?;
        base.child(APP, false).ok()?;
        let file = open_history(&base.path.join(self.file)).ok()??;
        let mut bytes = Vec::new();
        file.take(MAX_HISTORY_BYTES + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_HISTORY_BYTES { return None; }
        let path = PathBuf::from(String::from_utf8(bytes).ok()?);
        // Validate before opening anything named by a possibly stale or hostile file.
        let directory = Directories::open(&path).ok()?;
        directory.probe_write().ok()?;
        Some(path)
    }

    pub(super) fn record(&self, path: &Path) -> io::Result<()> {
        // Explicit saves to UNC, redirected/reparse locations, or other unusual
        // paths may succeed; these must not become implicit future accesses.
        let path_guard = Directories::open(path)?;
        let path_text = path.as_os_str().to_str().filter(|s| s.len() as u64 <= MAX_HISTORY_BYTES)
            .ok_or_else(invalid)?;
        let mut base = Directories::open(&self.base)?;
        base.child(APP, true)?;
        let parent = super::verbatim_path(&base.path);
        let target = parent.join(self.file);
        let existing = open_history(&target)?;
        let mut file = tempfile::Builder::new().prefix(".capture-save-").suffix(".tmp").tempfile_in(parent)?;
        file.write_all(path_text.as_bytes())?;
        file.as_file().sync_all()?;
        // Do not truncate the prior preference; a failed replacement keeps it.
        drop(existing);
        file.persist(target).map_err(|e| e.error)?;
        drop(path_guard);
        Ok(())
    }
}

fn open_history(path: &Path) -> io::Result<Option<File>> {
    match OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path) {
        Ok(file) => {
            let metadata = file.metadata()?;
            if metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                Ok(Some(file))
            } else {
                Err(invalid())
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn default_directory(root: &Path, low: bool, probe: bool) -> Option<PathBuf> {
    let mut directory = Directories::open(root).ok()?;
    let usable = |dir: &Directories| !probe || dir.probe_write().is_ok();
    if !low { return usable(&directory).then_some(directory.path); }

    let local_low = directory.path.clone();
    if directory.child(APP, probe).is_ok() {
        if directory.child(SHOTS, probe).is_ok() {
            if usable(&directory) { return Some(directory.path); }
            directory.pop_child();
        }
        if usable(&directory) { return Some(directory.path); }
        directory.pop_child();
    }
    usable(&directory).then_some(local_low)
}

/// Guards every automatically traversed component against rename/delete while
/// examining descendants. OPEN_REPARSE_POINT stops junctions, mount points,
/// symlinks, and other reparse targets before opening any descendant of them.
pub(super) struct Directories { path: PathBuf, guards: Vec<File> }

impl Directories {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let mut components = path.components();
        let Some(Component::Prefix(volume)) = components.next() else { return Err(invalid()); };
        let (Prefix::Disk(disk) | Prefix::VerbatimDisk(disk)) = volume.kind() else { return Err(invalid()); };
        if components.next() != Some(Component::RootDir) || !explicit_path(path) { return Err(invalid()); }
        // Reject remote mapped drives, not just syntactic UNC prefixes. Restrict
        // automatic access to fixed disks; explicit saves are not so restricted.
        let drive = [u16::from(disk), b':' as u16, b'\\' as u16, 0];
        const DRIVE_FIXED: u32 = 3;
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED { return Err(invalid()); }
        // GetDriveType may also report FIXED for SUBST drives. Their root can
        // skip unverified directory components, so require a real disk volume.
        let dos = [u16::from(disk), b':' as u16, 0];
        let mut device = [0u16; 1024];
        if unsafe { QueryDosDeviceW(dos.as_ptr(), device.as_mut_ptr(), device.len() as u32) } == 0 {
            return Err(invalid());
        }
        let prefix = r"\Device\HarddiskVolume".encode_utf16().collect::<Vec<_>>();
        let Some(volume_number) = device.split(|&c| c == 0).next().and_then(|name| name.strip_prefix(prefix.as_slice())) else {
            return Err(invalid());
        };
        if volume_number.is_empty() || !volume_number.iter().all(|n| (48..=57).contains(n)) { return Err(invalid()); }
        let mut root = PathBuf::from(volume.as_os_str());
        root.push("\\");
        let first = directory_handle(&root)?;
        let mut result = Self { path: root, guards: vec![first] };
        for component in components {
            let Component::Normal(name) = component else { return Err(invalid()); };
            result.child_impl(name, false)?;
        }
        Ok(result)
    }

    fn child(&mut self, name: &str, create: bool) -> io::Result<()> {
        self.child_impl(OsStr::new(name), create)
    }

    fn child_impl(&mut self, name: &OsStr, create: bool) -> io::Result<()> {
        let path = self.path.join(name);
        let guard = match directory_handle(&path) {
            Err(error) if create && error.kind() == ErrorKind::NotFound => {
                match fs::create_dir(&path) {
                    Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                    _ => directory_handle(&path)?,
                }
            }
            result => result?,
        };
        self.guards.push(guard);
        self.path = path;
        Ok(())
    }

    fn pop_child(&mut self) {
        self.guards.pop();
        self.path.pop();
    }

    fn probe_write(&self) -> io::Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..8 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = self.path.join(format!(".flickd-write-test-{}-{id}.tmp", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(path) {
                Ok(file) => { drop(file); return Ok(()); }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::from(ErrorKind::AlreadyExists))
    }
}

fn directory_handle(path: &Path) -> io::Result<File> {
    let directory = OpenOptions::new().access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let metadata = directory.metadata()?;
    if metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        Ok(directory)
    } else {
        Err(invalid())
    }
}

fn invalid() -> io::Error { io::Error::new(ErrorKind::InvalidInput, "不是安全的本地目录") }

pub(super) fn explicit_path(path: &Path) -> bool {
    // Absolute file-system paths only, including explicitly selected UNC. Never
    // accept Win32 device namespaces, DOS device names, or alternate streams.
    if !path.is_absolute() { return false; }
    for component in path.components() {
        match component {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {},
                Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share)
                    if safe_component(host) && safe_component(share) => {},
                _ => return false,
            },
            Component::RootDir => {},
            Component::Normal(name) if safe_component(name) => {},
            _ => return false,
        }
    }
    // `components()` hides single-dot segments on ordinary Windows paths.
    let wide: Vec<_> = path.as_os_str().encode_wide().collect();
    !wide.split(|&c| c == 47 || c == 92).any(|segment| segment == [46] || segment == [46, 46])
}

fn safe_component(name: &OsStr) -> bool {
    let wide: Vec<_> = name.encode_wide().collect();
    if wide.is_empty() || wide.last().is_some_and(|&c| c == 46 || c == 32)
        || wide.iter().any(|&c| c < 32 || matches!(c, 34 | 42 | 47 | 58 | 60 | 62 | 63 | 92 | 124)) {
        return false;
    }
    let text = name.to_string_lossy();
    let stem = text.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") { return false; }
    for prefix in ["COM", "LPT"] {
        if let Some(suffix) = stem.strip_prefix(prefix) {
            if matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³") {
                return false;
            }
        }
    }
    true
}
