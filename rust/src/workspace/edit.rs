use super::{Item, Workspace, existing_target, safe_target};
use serde_json::{Value, json};
use std::{collections::HashSet, path::{Path, PathBuf}};

#[derive(Debug)]
pub enum Edit {
    AddGroup(String),
    RenameGroup { group: usize, name: String },
    RemoveGroup(usize),
    Add { group: Option<usize>, name: String, path: String, aliases: String },
    Update { id: usize, group: usize, name: String, path: String, aliases: String },
    Remove(usize),
    BatchRemove(Vec<usize>),
    /// Append in selection order, skipping items already in the destination.
    BatchMove { ids: Vec<usize>, group: usize },
    /// `before` is a global display index in the old snapshot, or None for the end.
    Reorder { ids: Vec<usize>, before: Option<usize> },
    /// `to` is the final index, not an insertion point in the old snapshot.
    ReorderGroup { from: usize, to: usize },
    DropPaths { group: Option<usize>, paths: Vec<PathBuf> },
}

// Follow the same case-insensitive lookup as the projection while writing through
// the original spelling. Missing fields on newly edited objects use WPF camelCase.
fn field_mut<'a>(object: &'a mut Value, name: &str) -> Result<&'a mut Value, String> {
    let map = object.as_object_mut().ok_or("工作区对象无效")?;
    let mut matches = map.keys().filter(|key| key.eq_ignore_ascii_case(name));
    let key = matches.next().map(String::as_str).unwrap_or(name).to_owned();
    if matches.next().is_some() {
        return Err(format!("存在大小写重复的 {name} 字段，无法安全编辑"));
    }
    Ok(map.entry(key).or_insert(Value::Null))
}

fn array_mut<'a>(object: &'a mut Value, name: &str) -> Result<&'a mut Vec<Value>, String> {
    field_mut(object, name)?.as_array_mut().ok_or_else(|| format!("缺少 {name} 数组"))
}

fn items_mut(groups: &mut [Value], group: usize) -> Result<&mut Vec<Value>, String> {
    array_mut(groups.get_mut(group).ok_or("分组不存在")?, "items")
}

// Items are always objects (validated by decode). Leave null placeholders until
// all original positions have been read, then compact each affected group once.
fn take_items(groups: &mut [Value], selected: &[&Item]) -> Result<Vec<Value>, String> {
    let mut affected = HashSet::new();
    let mut taken = Vec::with_capacity(selected.len());
    for item in selected {
        affected.insert(item.group);
        taken.push(items_mut(groups, item.group)?[item.position].take());
    }
    for group in affected {
        items_mut(groups, group)?.retain(|item| !item.is_null());
    }
    Ok(taken)
}

fn checked_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err("名称不能为空或包含控制字符".into());
    }
    Ok(name)
}

fn path_key(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

fn new_item(name: &str, path: &str, aliases: &str) -> Result<Value, String> {
    let metadata = existing_target(path)?;
    let name = if name.trim().is_empty() {
        let target = Path::new(path);
        let leaf = if metadata.is_dir() { target.file_name() } else { target.file_stem() };
        leaf.and_then(|leaf| leaf.to_str()).unwrap_or_else(|| path.trim_end_matches(['\\', '/']))
    } else {
        name
    };
    Ok(json!({"name": checked_name(name)?, "path": path, "aliases": aliases.trim()}))
}

impl Workspace {
    fn copy_document(&self) -> Result<Value, String> {
        self.document.clone().ok_or_else(|| "演示工作区只读".into())
    }

    /// Export a standalone Rust copy. The destination may differ from the WPF
    /// directory, so anchor relative icons before handing the bytes to storage.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut document = self.copy_document()?;
        let groups = array_mut(&mut document, "groups")?;
        for item in &self.items {
            if let Some(icon) = &item.icon {
                let raw = &mut items_mut(groups, item.group)?[item.position];
                *field_mut(raw, "icon")? = Value::String(icon.clone());
            }
        }
        serde_json::to_vec_pretty(&document).map_err(|error| format!("工作区序列化失败：{error}"))
    }

    fn group_name(&self, name: &str, except: Option<usize>) -> Result<Value, String> {
        let name = checked_name(name)?;
        let key = name.to_lowercase();
        if self.groups.iter().enumerate().any(|(id, other)| {
            Some(id) != except && other.trim().to_lowercase() == key
        }) {
            return Err("分组名已存在".into());
        }
        Ok(Value::String(name.into()))
    }

    fn destination(&self, groups: &mut Vec<Value>, group: Option<usize>) -> Result<usize, String> {
        if let Some(id) = group {
            return groups.get(id).map(|_| id).ok_or_else(|| "分组不存在".into());
        }
        if let Some(id) = self.groups.iter().position(|name| name.trim() == "常用") {
            return Ok(id);
        }
        groups.push(json!({"name": "常用", "items": []}));
        Ok(groups.len() - 1)
    }

    fn item(&self, id: usize) -> Result<&Item, String> {
        self.items.get(id).ok_or_else(|| "项目不存在".into())
    }

    /// Whether manual order controls item display in this backed group.
    pub fn can_reorder(&self, group: usize) -> bool {
        self.frequency_sorted.get(group) == Some(&false)
    }

    fn selection(&self, ids: Vec<usize>) -> Result<Vec<&Item>, String> {
        if ids.is_empty() {
            return Err("请选择项目".into());
        }
        let mut seen = HashSet::new();
        ids.into_iter().map(|id| {
            if !seen.insert(id) {
                return Err("选择中有重复项目".into());
            }
            self.item(id)
        }).collect()
    }

    fn unique_path(&self, group: usize, path: &str, except: Option<usize>) -> Result<(), String> {
        let key = path_key(path);
        if self.items.iter().enumerate().any(|(id, item)| {
            item.group == group && Some(id) != except && path_key(&item.path) == key
        }) {
            return Err("分组中已有此路径".into());
        }
        Ok(())
    }

    /// Apply display indices from this snapshot only. Call on a worker: new paths
    /// are checked on disk. Errors never mutate either the snapshot or its source.
    pub fn edited(&self, edit: Edit) -> Result<(Workspace, Option<usize>), String> {
        let mut document = self.copy_document()?;
        let groups = array_mut(&mut document, "groups")?;
        let reordering = matches!(edit, Edit::Reorder { .. } | Edit::ReorderGroup { .. });
        let selected = match edit {
            Edit::AddGroup(name) => {
                let name = self.group_name(&name, None)?;
                groups.push(json!({"name": name, "items": []}));
                Some(groups.len() - 1)
            }
            Edit::RenameGroup { group, name } => {
                let raw = groups.get_mut(group).ok_or("分组不存在")?;
                *field_mut(raw, "name")? = self.group_name(&name, Some(group))?;
                Some(group)
            }
            Edit::RemoveGroup(group) => {
                if !items_mut(groups, group)?.is_empty() {
                    return Err("只能移除空分组".into());
                }
                groups.remove(group);
                groups.len().checked_sub(1).map(|last| last.min(group))
            }
            Edit::Add { group, name, path, aliases } => {
                let group = self.destination(groups, group)?;
                self.unique_path(group, &path, None)?;
                items_mut(groups, group)?.push(new_item(&name, &path, &aliases)?);
                Some(group)
            }
            Edit::Update { id, group, name, path, aliases } => {
                let old = self.item(id)?;
                let name = checked_name(&name)?;
                // An offline target may still be renamed or moved. A replacement
                // must pass exactly the same checks as a newly added path.
                if path != old.path {
                    existing_target(&path)?;
                } else if safe_target(&path).is_none() {
                    return Err("不支持此项目路径".into());
                }
                self.unique_path(group, &path, Some(id))?;
                let original = items_mut(groups, old.group)?;
                let mut raw = original.remove(old.position);
                if name != old.name {
                    *field_mut(&mut raw, "name")? = Value::String(name.into());
                }
                if path != old.path {
                    *field_mut(&mut raw, "path")? = Value::String(path);
                }
                if aliases != old.aliases {
                    *field_mut(&mut raw, "aliases")? = Value::String(aliases.trim().into());
                }
                if group == old.group {
                    original.insert(old.position, raw);
                } else {
                    items_mut(groups, group)?.push(raw);
                }
                Some(group)
            }
            Edit::Remove(id) => {
                let old = self.item(id)?;
                items_mut(groups, old.group)?.remove(old.position);
                Some(old.group)
            }
            Edit::BatchRemove(ids) => {
                let selected = self.selection(ids)?;
                take_items(groups, &selected)?;
                Some(selected[0].group)
            }
            Edit::BatchMove { ids, group } => {
                if group >= groups.len() {
                    return Err("分组不存在".into());
                }
                let mut selected = self.selection(ids)?;
                selected.retain(|item| item.group != group);
                if selected.is_empty() {
                    return Err("所选项目已在目标分组中".into());
                }
                let mut seen: HashSet<_> = self.items.iter().filter(|item| item.group == group)
                    .map(|item| path_key(&item.path)).collect();
                for item in &selected {
                    if !seen.insert(path_key(&item.path)) {
                        return Err("目标分组或所选项目中有重复路径".into());
                    }
                }
                let moved = take_items(groups, &selected)?;
                items_mut(groups, group)?.extend(moved);
                Some(group)
            }
            Edit::Reorder { ids, before } => {
                let selected = self.selection(ids)?;
                let group = selected[0].group;
                let anchor = before.map(|id| self.item(id)).transpose()?;
                if selected.iter().any(|item| item.group != group) || anchor.is_some_and(|item| item.group != group) {
                    return Err("只能在同一分组内排序".into());
                }
                if !self.can_reorder(group) {
                    return Err("按使用频率排序的分组不支持手动排序".into());
                }
                if anchor.is_some_and(|anchor| selected.iter().any(|item| item.position == anchor.position)) {
                    return Err("顺序未改变".into());
                }
                let moved = take_items(groups, &selected)?;
                let items = items_mut(groups, group)?;
                let index = if let Some(anchor) = anchor {
                    // Only removals before the anchor shift the insertion point.
                    anchor.position - selected.iter().filter(|item| item.position < anchor.position).count()
                } else {
                    items.len()
                };
                items.splice(index..index, moved);
                Some(group)
            }
            Edit::ReorderGroup { from, to } => {
                if from >= groups.len() || to >= groups.len() {
                    return Err("分组不存在".into());
                }
                let group = groups.remove(from);
                groups.insert(to, group);
                Some(to)
            }
            Edit::DropPaths { group, paths } => {
                let group = self.destination(groups, group)?;
                let items = items_mut(groups, group)?;
                let start = items.len();
                let mut seen: HashSet<_> = self.items.iter().filter(|item| item.group == group)
                    .map(|item| path_key(&item.path)).collect();
                for path in &paths {
                    let Some(path) = path.to_str() else { continue };
                    let key = path_key(path);
                    if !seen.contains(&key) && let Ok(raw) = new_item("", path, "") {
                        seen.insert(key);
                        items.push(raw);
                    }
                }
                if items.len() == start {
                    return Err("没有可添加的新项目：路径重复、不存在或不支持".into());
                }
                Some(group)
            }
        };
        // A successful edit always saves a new snapshot and replaces undo.
        if reordering && self.document.as_ref() == Some(&document) {
            return Err("顺序未改变".into());
        }
        Ok((Self::project(document, self.source_dir.clone())?, selected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Workspace {
        Workspace::from_bytes(br#"{
            "Vendor":{"A":1,"a":2}, "Groups":[
                {"Name":"F","sOrtMode":"FREQUENCY","Items":[
                    {"Name":"a","Path":"C:/a","UseCount":1},
                    {"Name":"b.lnk","Path":"C:/b.lnk","UseCount":8,"Extra":{"x":1,"X":2}},
                    {"Name":"c","Path":"C:/c","UseCount":5,"IsEnabled":false}]},
                {"Name":"M","Collapsed":true,"ITEMS":[
                    {"Name":"d","Path":"C:/d","HotKey":"F3"},
                    {"Name":"e","Path":"C:/e"},
                    {"Name":"f","Path":"C:/f"},
                    {"Name":"g","Path":"C:/g"}]},
                {"Name":"Z","items":[{"name":"z","path":"C:/z"}]}
            ]
        }"#, Path::new(".")).unwrap()
    }

    fn names(data: &Workspace) -> Vec<&str> {
        data.items.iter().map(|item| item.name.as_str()).collect()
    }

    fn reload(data: &Workspace) -> Workspace {
        Workspace::from_bytes(&data.to_bytes().unwrap(), Path::new(".")).unwrap()
    }

    #[test]
    fn batch_edits_use_display_ids_but_move_whole_objects_in_request_order() {
        let original = fixture();
        assert_eq!(names(&original), ["b", "c", "a", "d", "e", "f", "g", "z"]);
        let (removed, group) = original.edited(Edit::BatchRemove(vec![4, 0, 2])).unwrap();
        assert_eq!(group, Some(1));
        assert_eq!(names(&reload(&removed)), ["c", "d", "f", "g", "z"]);

        let (moved, group) = original.edited(Edit::BatchMove { ids: vec![1, 4, 7, 0], group: 1 }).unwrap();
        assert_eq!(group, Some(1));
        let restored = reload(&moved);
        assert_eq!(names(&restored), ["a", "d", "e", "f", "g", "c", "z", "b"]);
        assert!(!restored.items[5].enabled);
        let mut expected = original.copy_document().unwrap();
        let groups = &mut expected["Groups"];
        let from_f = groups[0]["Items"].as_array_mut().unwrap();
        let c = from_f.pop().unwrap();
        let b = from_f.pop().unwrap();
        let z = groups[2]["items"].as_array_mut().unwrap().pop().unwrap();
        groups[1]["ITEMS"].as_array_mut().unwrap().extend([c, z, b]);
        assert_eq!(restored.document, Some(expected));
    }

    #[test]
    fn rejects_batch_conflicts_and_bad_indices_without_partial_changes() {
        let data = Workspace::from_bytes(br#"{"groups":[
            {"items":[{"path":"C:/a"},{"path":"C:/Shared/"}]},
            {"items":[{"path":"c:\\SHARED"}]},
            {"items":[]}
        ]}"#, Path::new(".")).unwrap();
        let before = data.to_bytes().unwrap();
        for edit in [
            Edit::BatchMove { ids: vec![0, 1], group: 1 },
            Edit::BatchMove { ids: vec![0, 1, 2], group: 2 },
            Edit::BatchMove { ids: vec![0, 3], group: 1 },
            Edit::BatchMove { ids: vec![0], group: 3 },
            Edit::BatchMove { ids: vec![0, 1], group: 0 },
            Edit::BatchRemove(vec![1, 1]),
            Edit::BatchRemove(vec![0, usize::MAX]),
            Edit::BatchRemove(vec![]),
        ] {
            assert!(data.edited(edit).is_err());
            assert_eq!(data.to_bytes().unwrap(), before);
        }
    }

    #[test]
    fn reorder_uses_global_anchors_and_final_group_indices_across_restart() {
        let original = fixture();
        let (items, group) = original.edited(Edit::Reorder { ids: vec![6, 3], before: Some(5) }).unwrap();
        assert_eq!(group, Some(1));
        assert_eq!(names(&items), ["b", "c", "a", "e", "g", "d", "f", "z"]);
        let (items, _) = items.edited(Edit::Reorder { ids: vec![3, 5], before: None }).unwrap();
        let (groups, group) = items.edited(Edit::ReorderGroup { from: 0, to: 2 }).unwrap();
        assert_eq!(group, Some(2));
        let restored = reload(&groups);
        assert_eq!(restored.groups, ["M", "Z", "F"]);
        assert!(restored.can_reorder(0));
        assert!(!restored.can_reorder(2));
        assert_eq!(names(&restored), ["g", "f", "e", "d", "z", "b", "c", "a"]);
        let mut expected = original.copy_document().unwrap();
        expected["Groups"].as_array_mut().unwrap().rotate_left(1);
        expected["Groups"][0]["ITEMS"].as_array_mut().unwrap().reverse();
        assert_eq!(restored.document, Some(expected));
        let (back, group) = restored.edited(Edit::ReorderGroup { from: 2, to: 0 }).unwrap();
        assert_eq!(group, Some(0));
        assert_eq!(back.groups, original.groups);
    }

    #[test]
    fn invalid_or_unchanged_reorders_do_not_produce_a_snapshot_for_save_or_undo() {
        let data = fixture();
        assert!(!data.can_reorder(0));
        assert!(data.can_reorder(1));
        assert!(!data.can_reorder(3));
        assert!(!Workspace::demo(1).can_reorder(0));
        for edit in [
            Edit::Reorder { ids: vec![0], before: None },
            Edit::Reorder { ids: vec![3, 7], before: None },
            Edit::Reorder { ids: vec![3], before: Some(7) },
            Edit::Reorder { ids: vec![3], before: Some(8) },
            Edit::Reorder { ids: vec![3, 4], before: Some(4) },
            Edit::Reorder { ids: vec![3, 4], before: Some(5) },
            Edit::Reorder { ids: vec![5, 6], before: None },
            Edit::ReorderGroup { from: 0, to: 0 },
            Edit::ReorderGroup { from: 3, to: 0 },
            Edit::ReorderGroup { from: 0, to: 3 },
        ] {
            assert!(data.edited(edit).is_err());
        }
    }
}
