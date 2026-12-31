//! Exactly one writable destination. Opening a file explicitly never makes it
//! the current Rust workspace, and a damaged workspace never becomes a seed.
use crate::Options;
use flickd_preview::{store::Store, workspace::{Edit, Workspace}};
use std::sync::Arc;

pub struct Session {
    pub data: Arc<Workspace>,
    pub store: Option<Store>,
    pub error: Option<String>,
}

impl Session {
    pub fn open(options: &Options) -> Self {
        if let Some(count) = options.demo {
            return Self::readonly(Workspace::demo(count), None);
        }
        let result = if let Some(path) = &options.config {
            Workspace::load(Some(path)).map(|data| Self::readonly(data, None))
        } else {
            Store::open().and_then(|(store, existing)| Self::load(store, existing, Workspace::seed))
        };
        result.unwrap_or_else(|error| {
            let mut data = Workspace::empty();
            data.notice = "加载失败 · 已阻止保存".into();
            Self::readonly(data, Some(error))
        })
    }

    fn readonly(data: Workspace, error: Option<String>) -> Self {
        Self { data: Arc::new(data), store: None, error }
    }

    fn load(store: Store, existing: Option<Vec<u8>>, seed: impl FnOnce() -> Result<Workspace, String>) -> Result<Self, String> {
        let data = match existing {
            Some(bytes) => Workspace::from_bytes(&bytes, store.source_directory())
                .map_err(|error| format!("Rust 工作区读取失败，已保留原件：{error}"))?,
            None => seed()?,
        };
        Ok(Self { data: Arc::new(data), store: Some(store), error: None })
    }
}

pub type Snapshot = (Arc<Workspace>, Option<usize>);

pub enum Change {
    Edit(Edit),
    Undo(Snapshot),
    Restore(Arc<Workspace>),
}

/// Run off the UI thread. No changes reach the active snapshot until save succeeds.
pub fn commit(store: &mut Store, current: &Workspace, change: Change) -> Result<Snapshot, String> {
    let (next, group) = match change {
        Change::Edit(edit) => {
            let (next, group) = current.edited(edit)?;
            (Arc::new(next), group)
        }
        Change::Undo(snapshot) => snapshot,
        Change::Restore(data) => (data,None),
    };
    let bytes = next.to_bytes()?;
    store.save(&bytes)?;
    Ok((next, group))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn change_restart_undo_and_conflict_leave_source_intact() {
        let tmp = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let rust = tmp.path().join("rust");
        let legacy = tmp.path().join("wpf.json");
        let source = r#"{"groups":[{"name":"办公","items":[{"name":"备忘","path":"C:\\notes.txt"}]}]}"#;
        fs::write(&legacy, source).unwrap();
        let (store, existing) = Store::open_in(rust.clone()).unwrap();
        let session = Session::load(store, existing, || Workspace::load(Some(&legacy))).unwrap();
        let mut store = session.store.unwrap();
        assert!(!rust.join("workspace.json").exists());
        let (removed, _) = commit(&mut store, &session.data, Change::Edit(Edit::Remove(0))).unwrap();
        assert!(removed.items.is_empty());
        let (second, existing) = Store::open_in(rust.clone()).unwrap();
        let session2 = Session::load(second, existing, || panic!("a saved empty workspace must win")).unwrap();
        assert!(session2.data.items.is_empty());
        commit(&mut store, &removed, Change::Undo((session.data, Some(0)))).unwrap();
        assert!(commit(&mut session2.store.unwrap(), &removed, Change::Edit(Edit::AddGroup("设计".into()))).is_err());
        let (store, existing) = Store::open_in(rust).unwrap();
        let reloaded = Session::load(store, existing, || unreachable!()).unwrap();
        assert_eq!(reloaded.data.items[0].name, "备忘");
        assert_eq!(fs::read_to_string(legacy).unwrap(), source);
    }

    #[test]
    fn corrupt_private_workspace_does_not_fall_back() {
        let tmp = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let path = tmp.path().join("workspace.json");
        fs::write(&path, b"{").unwrap();
        assert!(Store::open_in(tmp.path().to_owned()).and_then(|(s,b)| Session::load(s,b,|| panic!("no fallback"))).is_err());
        assert_eq!(fs::read(path).unwrap(), b"{");
    }
}
