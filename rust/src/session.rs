//! Exactly one writable destination. Opening a file explicitly never makes it
//! the current Rust workspace, and a damaged workspace never becomes a seed.
use crate::Options;
use flickd_preview::{store::Store, workspace::{Edit, Workspace}};
use std::{path::{Path, PathBuf}, sync::Arc};

pub(crate) const RESTORE_COPY_STATUS: &str = "工作区已恢复，可撤销上一步。恢复前副本：";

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
            Store::open().map_err(|error| {
                match Store::current_workspace_path() {
                    Ok(path) => format!("{error}\n仅可查看。请先核对报错路径；若文件被占用，请关闭占用程序后重试。\n{}", recovery_steps(&path)),
                    Err(_) => format!("{error}\n仅可查看。请先修复当前 Windows 用户的数据目录，再重启。"),
                }
            }).and_then(|(store, existing)| Self::load(store, existing, Workspace::seed))
        };
        result.unwrap_or_else(|error| {
            let mut data = Workspace::empty();
            data.notice = "工作区未加载 · 只读保护".into();
            Self::readonly(data, Some(error))
        })
    }

    fn readonly(data: Workspace, error: Option<String>) -> Self {
        Self { data: Arc::new(data), store: None, error }
    }

    fn load(store: Store, existing: Option<Vec<u8>>, seed: impl FnOnce() -> Result<Workspace, String>) -> Result<Self, String> {
        let data = match existing {
            Some(bytes) => Workspace::from_bytes(&bytes, store.source_directory())
                .map_err(|error| {
                    let path = store.source_directory().join("workspace.json");
                    if store.source_directory() == store.directory() {
                        format!("Rust 工作区读取失败，原件未改动：{error}\n{}", recovery_steps(&path))
                    } else {
                        format!("旧 Rust 来源读取失败，原件未改动：{}\n{error}\n请在旧运行环境修复这一来源后重启。", path.display())
                    }
                })?,
            None => seed().map_err(|error| format!("{error}\n只读保护：未写入空工作区。请在旧版核对来源，修复后重启。"))?,
        };
        Ok(Self { data: Arc::new(data), store: Some(store), error: None })
    }
}

fn recovery_steps(workspace: &Path) -> String {
    format!("当前工作区：{}\n手动恢复：退出全部 FlickD 实例，先另存原件；没有可信备份时不要删除或覆盖原件。核对备份的启动目标和图标路径后，将它的副本放到此位置并命名为 workspace.json，再重启。", workspace.display())
}

pub type Snapshot = (Arc<Workspace>, Option<usize>);

pub enum Change {
    Edit(Edit),
    Undo(Snapshot),
    Restore(Arc<Workspace>),
}

/// Run off the UI thread. No changes reach the active snapshot until save succeeds.
pub fn commit(store: &mut Store, current: &Workspace, change: Change) -> Result<(Snapshot, Option<PathBuf>), String> {
    let restoring = matches!(change, Change::Restore(_));
    let (next, group) = match change {
        Change::Edit(edit) => {
            let (next, group) = current.edited(edit)?;
            (Arc::new(next), group)
        }
        Change::Undo(snapshot) => snapshot,
        Change::Restore(data) => (data,None),
    };
    let bytes = next.to_bytes()?;
    let backup = if restoring { store.restore(&bytes)? } else { store.save(&bytes)?; None };
    Ok(((next, group), backup))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flickd_preview::workspace::GroupDisposition;
    use serde_json::{Value, json};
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
        let ((removed, _), backup) = commit(&mut store, &session.data, Change::Edit(Edit::Remove(0))).unwrap();
        assert!(backup.is_none());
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
    fn group_deletion_reopens_and_one_undo_restores_the_complete_document() {
        let tmp = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let dir = tmp.path().join("rust");
        let file = tmp.path().join("sample.txt");
        fs::write(&file, b"do not change").unwrap();
        let source = json!({"Vendor": 1, "Groups": [
            {"Name": "常用", "Collapsed": true, "Items": [
                {"Name": "Test", "Path": file, "UseCount": 73, "Extra": {"Keep": true}},
                {"Name": "Offline", "Path": tmp.path().join("offline.txt"), "IsEnabled": false}
            ]},
            {"Name": "Other", "Items": [{"Path": file}]}
        ]});
        let (mut store, existing) = Store::open_in(dir.clone()).unwrap();
        assert!(existing.is_none());
        let bytes = serde_json::to_vec(&source).unwrap();
        store.save(&bytes).unwrap();
        let session = Session::load(store, Some(bytes.clone()), || unreachable!()).unwrap();
        let snapshot = (session.data, Some(0));
        let mut store = session.store.unwrap();
        let delete = |disposition| Change::Edit(Edit::DeleteGroup { group: 0, disposition });

        assert!(commit(&mut store, &snapshot.0, delete(GroupDisposition::MoveTo(1))).is_err());
        assert_eq!(fs::read(dir.join("workspace.json")).unwrap(), bytes);

        let ((moved, group), _) = commit(&mut store, &snapshot.0,
            delete(GroupDisposition::MoveToNew("Moved".into()))).unwrap();
        assert_eq!(group, Some(1));
        let (other_store, existing) = Store::open_in(dir.clone()).unwrap();
        let reopened = Session::load(other_store, existing, || panic!("saved deletion must win")).unwrap();
        assert_eq!(reopened.data.groups, ["Other", "Moved"]);
        let persisted: Value = serde_json::from_slice(&reopened.data.to_bytes().unwrap()).unwrap();
        assert_eq!(persisted["Vendor"], source["Vendor"]);
        assert_eq!(persisted["Groups"][1]["items"], source["Groups"][0]["Items"]);

        let ((restored, group), backup) = commit(&mut store, &moved, Change::Undo(snapshot)).unwrap();
        assert!(backup.is_none());
        assert_eq!(group, Some(0));
        let (other_store, existing) = Store::open_in(dir.clone()).unwrap();
        let reopened = Session::load(other_store, existing, || unreachable!()).unwrap();
        assert_eq!(restored.groups, ["常用", "Other"]);
        assert_eq!(serde_json::from_slice::<Value>(&reopened.data.to_bytes().unwrap()).unwrap(), source);

        let ((removed, _), _) = commit(&mut store, &restored, delete(GroupDisposition::RemoveItems)).unwrap();
        assert_eq!(removed.groups, ["Other"]);
        let ((added, group), _) = commit(&mut store, &removed, Change::Edit(Edit::Add {
            group: None, name: "Added".into(), path: file.to_str().unwrap().into(), aliases: String::new(),
        })).unwrap();
        assert_eq!(group, Some(1));
        assert_eq!(added.groups, ["Other", "常用"]);
        assert_eq!(added.items.len(), 2);
        assert_eq!(fs::read(file).unwrap(), b"do not change");
    }

    #[test]
    fn corrupt_private_workspace_does_not_fall_back() {
        let tmp = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let path = tmp.path().join("workspace.json");
        fs::write(&path, b"{").unwrap();
        let report = Store::open_in(tmp.path().to_owned())
            .and_then(|(s,b)| Session::load(s,b,|| panic!("no fallback"))).err().unwrap();
        assert!(report.contains(path.to_str().unwrap()));
        assert!(report.contains("先另存原件") && report.contains("没有可信备份时不要删除或覆盖原件"));
        assert_eq!(fs::read(path).unwrap(), b"{");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn unavailable_legacy_source_does_not_enable_or_write_an_empty_workspace() {
        let tmp = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let destination = tmp.path().join("active");
        let (store, bytes) = Store::open_in(destination.clone()).unwrap();
        let report = Session::load(store, bytes, || Err("找不到 WPF 自定义配置".into())).err().unwrap();
        assert!(report.contains("找不到 WPF 自定义配置"));
        assert!(report.contains("未写入空工作区"));
        assert!(!destination.exists());
    }
}
