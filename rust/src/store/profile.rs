//! Select the storage boundary once, before reading either document. A normal
//! launcher must never automatically trust launch targets from a low-integrity app.
use super::*;
use std::{ffi::OsString, os::windows::{ffi::OsStringExt, io::{FromRawHandle, OwnedHandle, AsRawHandle}}, ptr};
use windows_sys::Win32::{
    Security::{GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
        SECURITY_MAX_SID_SIZE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel},
    System::{Com::CoTaskMemFree, Threading::{GetCurrentProcess, OpenProcessToken}},
    UI::Shell::{FOLDERID_LocalAppDataLow, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
};

fn query_low_integrity() -> io::Result<bool> {
    const MEDIUM: u32 = 0x2000;
    #[repr(C)]
    struct Label {
        token: TOKEN_MANDATORY_LABEL,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    // Query only this process. The SID pointer is valid while `label` stays put.
    unsafe {
        let mut raw = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return Err(io::Error::last_os_error());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut label: Label = std::mem::zeroed();
        let mut len = 0;
        if GetTokenInformation(handle.as_raw_handle(), TokenIntegrityLevel,
            (&raw mut label).cast(), size_of::<Label>() as u32, &mut len) == 0 {
            return Err(io::Error::last_os_error());
        }
        let sid = label.token.Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)
            .ok_or_else(|| io::Error::other("无法识别完整性级别"))?;
        Ok(*GetSidSubAuthority(sid, last.into()) < MEDIUM)
    }
}

pub(super) fn is_low_integrity() -> Result<bool, String> {
    static INTEGRITY: std::sync::OnceLock<Result<bool, String>> = std::sync::OnceLock::new();
    INTEGRITY.get_or_init(|| query_low_integrity()
        .map_err(|e| format!("无法确定当前进程的完整性级别：{e}"))).clone()
}

pub(super) fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf, String> {
    // Resolve the configured name without creating or verifying the target.
    // In particular, a redirected folder might point to a network share.
    resolve_folder(id, KF_FLAG_DONT_VERIFY as u32)
}

fn resolve_folder(id: &windows_sys::core::GUID, flags: u32) -> Result<PathBuf, String> {
    unsafe {
        let mut path = ptr::null_mut();
        let hr = SHGetKnownFolderPath(id, flags, ptr::null_mut(), &mut path);
        if hr < 0 || path.is_null() {
            CoTaskMemFree(path.cast());
            return Err(format!("无法定位 Windows 已知文件夹（{hr:#x}）"));
        }
        let mut len = 0;
        while *path.add(len) != 0 { len += 1; }
        let root = OsString::from_wide(std::slice::from_raw_parts(path,len));
        CoTaskMemFree(path.cast());
        Ok(root.into())
    }
}

pub(super) struct Profile {
    roaming: PathBuf,
    low: Option<PathBuf>,
}

impl Profile {
    pub(super) fn current() -> Result<&'static Self,String> {
        static PROFILE: std::sync::OnceLock<Result<Profile,String>> = std::sync::OnceLock::new();
        PROFILE.get_or_init(|| {
            let roaming = env::var_os("APPDATA").map(PathBuf::from).filter(|p| p.is_absolute())
                .ok_or("APPDATA 不可用")?.join("FlickD-Rust");
            let low = if is_low_integrity()? {
                Some(resolve_folder(&FOLDERID_LocalAppDataLow, 0)?.join("FlickD-Rust"))
            } else { None };
            Ok(Self { roaming, low })
        }).as_ref().map_err(Clone::clone)
    }

    pub(super) fn directory(&self) -> &Path {
        self.low.as_deref().unwrap_or(&self.roaming)
    }

    pub(super) fn open(&self, document: &'static str) -> Result<(Store,Option<Vec<u8>>),String> {
        let Some(low) = &self.low else { return Store::open_document(self.roaming.clone(),document); };
        let (mut store, bytes) = Store::open_document(low.clone(),document)?;
        if bytes.is_some() { return Ok((store,bytes)); }
        // A pre-existing Alpha workspace is a read-only seed, not an expected
        // destination snapshot. The first save must still require an absent file.
        let (_, seed) = Store::open_document(self.roaming.clone(),document)?;
        if seed.is_some() { store.seed_dir = Some(self.roaming.clone()); }
        Ok((store,seed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "uses a unique temporary sibling in the actual Windows application data folder"]
    fn real_profile_batch_move_preferences_and_restart() {
        use crate::workspace::{Edit, Workspace};
        let current = Profile::current().unwrap();
        let parent = current.low.as_ref().unwrap_or(&current.roaming).parent().unwrap();
        eprintln!("low integrity={}, data parent={}",current.low.is_some(),parent.display());
        // Same process token, parent ACL and file operations as the application;
        // never touch a real workspace, user preferences or startup registration.
        let tmp = tempfile::Builder::new().prefix("FlickD-Regression-").tempdir_in(parent).unwrap();
        let root = tmp.path().join("FlickD-Rust");
        let profile = Profile {
            roaming: if current.low.is_some() { tmp.path().join("unused") } else { root.clone() },
            low: current.low.as_ref().map(|_| root.clone()),
        };
        let (mut prefs, _) = profile.open(PREFERENCES).unwrap();
        let (mut store, _) = profile.open(DOCUMENT).unwrap();
        assert!(!root.exists());
        prefs.save(br#"{"dark":true}"#).unwrap();
        let data = Workspace::from_bytes(br#"{"groups":[{"name":"A","items":[{"name":"one","path":"C:/one.txt"},{"name":"two","path":"C:/two.txt"}]},{"name":"B","items":[]}]}"#,&root).unwrap();
        store.save(&data.to_bytes().unwrap()).unwrap();
        let (moved,_) = data.edited(Edit::BatchMove { ids: vec![0,1], group: 1 }).unwrap();
        store.save(&moved.to_bytes().unwrap()).unwrap();
        prefs.save(br#"{"dark":false}"#).unwrap();
        let (_,bytes) = profile.open(DOCUMENT).unwrap();
        let data = Workspace::from_bytes(&bytes.unwrap(),&root).unwrap();
        assert_eq!(data.search(Some(1),""),[0,1]);
        assert!(data.search(Some(0),"").is_empty());
        assert_eq!(profile.open(PREFERENCES).unwrap().1.unwrap(),br#"{"dark":false}"#);
        tmp.close().unwrap();
    }

    #[test]
    fn low_profile_seeds_once_never_writes_up_and_never_masks_corruption() {
        let tmp = tempfile::tempdir_in(env::current_exe().unwrap().parent().unwrap()).unwrap();
        let roaming = tmp.path().join("normal");
        let low = tmp.path().join("restricted");
        let normal = Profile { roaming: roaming.clone(), low: None };
        let restricted = Profile { roaming: roaming.clone(), low: Some(low.clone()) };
        for doc in [DOCUMENT, PREFERENCES] {
            normal.open(doc).unwrap().0.save(b"old").unwrap();
            let (mut dest, seed) = restricted.open(doc).unwrap();
            assert_eq!(seed.unwrap(),b"old");
            assert_eq!(dest.source_directory(),roaming);
            assert!(!low.join(doc).exists());
            dest.save(b"first").unwrap();
            dest.save(b"second").unwrap();
            assert_eq!(restricted.open(doc).unwrap().1.unwrap(),b"second");
            assert_eq!(normal.open(doc).unwrap().1.unwrap(),b"old");
            fs::write(low.join(doc),b"{").unwrap();
            assert_eq!(restricted.open(doc).unwrap().1.unwrap(),b"{");
            fs::remove_file(roaming.join(doc)).unwrap();
            assert!(normal.open(doc).unwrap().1.is_none());
        }
    }
}
