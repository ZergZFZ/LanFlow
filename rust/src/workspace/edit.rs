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
        Ok((Self::project(document, self.source_dir.clone())?, selected))
    }
}
