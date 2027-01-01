mod edit;
pub use edit::{Edit, GroupDisposition};

use pinyin::ToPinyin;
use serde::{Deserialize, Deserializer, de::{self, MapAccess, SeqAccess, Visitor}};
use serde_json::Value;
use std::{
    cmp::Reverse,
    collections::HashSet,
    env, fmt, fs,
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
};

/// Shared limit for external workspace files and backup payloads.
pub const MAX_WORKSPACE_BYTES: usize = 16 * 1024 * 1024;
const MAX_LOCATOR_BYTES: usize = 256 * 1024;
const WORKSPACE_TOO_LARGE: &str = "工作区超过 16 MiB；请保留原件，并用原程序备份或准备较小的工作区副本";

#[derive(Debug)]
pub struct Workspace {
    pub groups: Vec<String>,
    pub items: Vec<Item>,
    pub notice: String,
    frequency_sorted: Vec<bool>,
    // Only the demo lacks a backing document. Never serialize the display projection.
    document: Option<Value>,
    source_dir: PathBuf,
}

#[derive(Debug)]
pub struct Item {
    pub name: String,
    pub path: String,
    pub aliases: String,
    pub group: usize,
    pub enabled: bool,
    pub icon: Option<String>,
    use_count: i64,
    launch_allowed: bool,
    labels: Vec<Label>,
    path_key: String,
    // Index within the original group, independent of display and search order.
    position: usize,
}

#[derive(Debug)]
struct Label {
    text: String,
    initials: String,
    exact_rank: u8,
}

struct SearchQuery {
    text: String,
    initials: String,
    path: String,
    path_only: bool,
}

impl SearchQuery {
    fn new(query: &str) -> Option<Self> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        let text = query.to_lowercase();
        let path_only = query.contains(['\\', '/'])
            || matches!(query.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
        // An explicit path isn't a label: C:\a must not turn into the initials "ca".
        let initials = if !path_only && text.is_ascii() { initials(&text) } else { String::new() };
        let path = text.replace('/', "\\");
        Some(Self { text, initials, path, path_only })
    }
}

impl Label {
    fn new(text: &str, exact_rank: u8) -> Self {
        Self {
            text: text.to_lowercase(),
            initials: initials(text),
            exact_rank,
        }
    }

    fn score(&self, query: &str, query_initials: &str) -> u8 {
        if self.text == query {
            self.exact_rank
        } else if self.text.starts_with(query) {
            5
        } else if !query_initials.is_empty() && self.initials.starts_with(query_initials) {
            4
        } else if self.text.contains(query) {
            3
        } else if !query_initials.is_empty() && self.initials.contains(query_initials) {
            2
        } else {
            0
        }
    }
}

fn initials(text: &str) -> String {
    let mut result = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            result.push(ch.to_ascii_lowercase());
        } else if let Some(pinyin) = ch.to_pinyin() {
            result.extend(pinyin.plain().chars().take(1));
        }
    }
    result
}

impl Item {
    // Preserve the existing ranking. If several labels tie, describe the first
    // one (the display name, then the original shortcut name, then aliases).
    fn best_match(&self, query: &SearchQuery) -> (u8, Option<&Label>) {
        if query.path_only {
            return (u8::from(self.path_key.contains(&query.path)), None);
        }
        let mut best = (0, None);
        for label in &self.labels {
            let score = label.score(&query.text, &query.initials);
            if score > best.0 {
                best = (score, Some(label));
            }
        }
        if best.0 == 0 && self.path_key.contains(&query.path) {
            return (1, None);
        }
        best
    }

    /// Explain just the selected result, without filesystem access or allocating
    /// descriptions for every row of a large search.
    pub fn match_reason(&self, query: &str) -> Option<String> {
        let query = SearchQuery::new(query)?;
        let (score, label) = self.best_match(&query);
        let Some(label) = label else {
            return (score == 1).then(|| "路径匹配".into());
        };
        let initials = matches!(score, 2 | 4);
        if label.exact_rank == 6 {
            let alias = self.aliases.split([',', '，', '、', ';', '；']).map(str::trim)
                .find(|s| s.to_lowercase() == label.text).unwrap_or(&label.text);
            let source = if initials { "别名首字母" } else { "别名" };
            return Some(format!("{source}：{alias}"));
        }
        Some(match score {
            7 => "名称完全匹配",
            5 => "名称前缀匹配",
            4 | 2 => "名称首字母匹配",
            _ => "名称包含关键词",
        }.into())
    }

    fn new(raw: WpfItem, group: usize, position: usize, directory: &Path) -> Self {
        let raw_name = raw.name.as_deref().map(str::trim).unwrap_or_default();
        let mut name = raw_name;
        for suffix in [".lnk", ".desktop"] {
            if raw_name
                .get(raw_name.len().saturating_sub(suffix.len())..)
                .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
            {
                name = &raw_name[..raw_name.len() - suffix.len()];
                break;
            }
        }
        let name = if name.trim().is_empty() {
            "未命名项目"
        } else {
            name
        };
        let mut labels = vec![Label::new(name, 7)];
        if !raw_name.is_empty() && raw_name != name {
            labels.push(Label::new(raw_name, 7));
        }
        let aliases = raw.aliases.unwrap_or_default();
        for alias in aliases.split([',', '，', '、', ';', '；']) {
            if !alias.trim().is_empty() {
                labels.push(Label::new(alias.trim(), 6));
            }
        }
        let path = raw.path.unwrap_or_default();
        let launch_allowed = raw.enabled
            && raw.kind.as_deref().is_none_or(|kind| kind.eq_ignore_ascii_case("app"))
            && raw.command.as_deref().is_none_or(|text| text.trim().is_empty())
            && safe_target(&path).is_some();
        let icon = raw
            .icon
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .and_then(|text| {
                let path = Path::new(text);
                let resolved = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    directory.join(path)
                };
                resolved.to_str().map(str::to_owned)
            });
        Self {
            name: name.to_owned(),
            path_key: path.to_lowercase().replace('/', "\\"),
            path,
            aliases,
            group,
            position,
            enabled: launch_allowed,
            icon,
            use_count: raw.use_count.max(0),
            launch_allowed,
            labels,
        }
    }

    /// Return an existing local file, folder or trusted WPF shortcut path.
    /// The preview never interprets commands, URLs or scripts as launch targets.
    /// Call on explicit activation only: loading and searching never probe target paths.
    pub fn launch_path(&self) -> Option<&Path> {
        if !self.enabled || !self.launch_allowed {
            return None;
        }
        existing_target(&self.path).ok()?;
        Some(Path::new(&self.path))
    }
}

// Probe only on explicit activation or when accepting a new target, never on import.
fn existing_target(text: &str) -> Result<fs::Metadata, String> {
    let target = safe_target(text).ok_or("请使用支持的本地绝对路径，不支持命令、脚本或网址")?;
    let metadata = fs::metadata(text).map_err(|error| format!("路径不存在或无法访问：{error}"))?;
    if metadata.is_dir() || (target == Target::FileOrDirectory && metadata.is_file()) {
        Ok(metadata)
    } else {
        Err("不支持此文件类型".into())
    }
}

#[derive(PartialEq, Eq)]
enum Target {
    DirectoryOnly,
    FileOrDirectory,
}

// Accept only drive-qualified Windows paths. Do not interpret a shell string as a path.
fn safe_target(text: &str) -> Option<Target> {
    let bytes = text.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
        || text.trim() != text
        || text[2..]
            .chars()
            .any(|ch| ch.is_control() || "\"<>|?*:%".contains(ch))
    {
        return None;
    }

    let tail = text[3..].trim_end_matches(['\\', '/']);
    if tail.is_empty() {
        return Some(Target::DirectoryOnly);
    }
    let mut last = "";
    for part in tail.split(['\\', '/']) {
        let base = part.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
        let device = matches!(base.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
            || ["com", "lpt"].into_iter().any(|prefix| {
                base.strip_prefix(prefix).is_some_and(|number| {
                    matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
                })
            });
        if part.is_empty() || part.ends_with(['.', ' ']) || device {
            return None;
        }
        last = part;
    }

    let folded = last.to_ascii_lowercase();
    // Interpreters and launch proxies are outside the preview's launch scope.
    if matches!(folded.as_str(),
        "cmd.exe" | "powershell.exe" | "powershell_ise.exe" | "pwsh.exe" |
        "wscript.exe" | "cscript.exe" | "mshta.exe" | "rundll32.exe" |
        "regsvr32.exe" | "msiexec.exe")
    {
        return None;
    }
    let Some((_, extension)) = folded.rsplit_once('.') else {
        return Some(Target::DirectoryOnly);
    };
    match extension {
        // Trusted WPF workspaces commonly contain .lnk files; open them only
        // on explicit activation. Do not allow Internet shortcuts or scripts.
        "exe" | "lnk" | "txt" | "log" | "pdf" | "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" |
        "docx" | "xlsx" | "pptx" | "csv" | "mp3" | "wav" | "mp4" | "mkv" => Some(Target::FileOrDirectory),
        "url" | "website" | "appref-ms" | "desktop" | "cmd" | "bat" | "com" |
        "ps1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "hta" | "msi" => None,
        _ => Some(Target::DirectoryOnly),
    }
}

#[derive(Deserialize)]
struct WpfConfig {
    groups: Vec<WpfGroup>,
}

#[derive(Deserialize)]
struct WpfGroup {
    name: Option<String>,
    items: Vec<WpfItem>,
    #[serde(rename = "sortmode")]
    sort_mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(default)]
struct WpfItem {
    name: Option<String>,
    path: Option<String>,
    icon: Option<String>,
    aliases: Option<String>,
    kind: Option<String>,
    command: Option<String>,
    #[serde(rename = "isenabled")]
    enabled: bool,
    #[serde(rename = "usecount")]
    use_count: i64,
}

impl Default for WpfItem {
    fn default() -> Self {
        Self {
            name: None,
            path: None,
            icon: None,
            aliases: None,
            kind: None,
            command: None,
            enabled: true,
            use_count: 0,
        }
    }
}

// Value silently takes the last value for identical decoded keys, including key
// spellings that differ only by a JSON escape. Check before constructing Value
// so a backup or an edit cannot discard even an opaque extension's data.
struct UniqueJson;

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Self)
    }
}

impl<'de> Visitor<'de> for UniqueJson {
    type Value = Self;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("JSON 数据") }
    fn visit_unit<E: de::Error>(self) -> Result<Self, E> { Ok(self) }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self, E> { Ok(self) }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self, E> { Ok(self) }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self, E> { Ok(self) }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self, E> { Ok(self) }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<Self, E> { Ok(self) }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<Self>()?.is_some() {}
        Ok(self)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("存在完全重复的 JSON 属性，请从原程序重新备份"));
            }
            map.next_value::<Self>()?;
        }
        Ok(self)
    }
}

fn json_value(bytes: &[u8]) -> serde_json::Result<Value> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    serde_json::from_slice::<UniqueJson>(bytes)?;
    serde_json::from_slice(bytes)
}

// WPF resolves its known fields case-insensitively. Fold only those keys in
// the projection copy and reject competing spellings. Other keys, and the
// original document used by edit/export, retain their original spellings.
fn fold_keys(value: &mut Value, fields: &[&str], context: &str) -> Result<(), String> {
    let map = value.as_object_mut().ok_or_else(|| format!("{context}必须是 JSON 对象"))?;
    for (key, value) in std::mem::take(map) {
        let folded = key.to_ascii_lowercase();
        let key = if fields.contains(&folded.as_str()) { folded } else { key };
        if map.contains_key(&key) {
            return Err(format!("{context}的 {key} 属性有大小写重复，请从原程序重新备份"));
        }
        map.insert(key, value);
    }
    Ok(())
}

fn decode(mut value: Value) -> Result<WpfConfig, String> {
    fold_keys(&mut value, &["groups", "settings", "configversion", "schemaversion"], "工作区")?;
    if value.get("schemaversion").is_some() {
        return Err("这是导入清单（schemaVersion），不是完整工作区；请选择 Rust 工作区备份或旧版 WPF 完整配置".into());
    }
    if let Some(version) = value.get("configversion") {
        match version.as_u64() {
            Some(0 | 1) => {}
            Some(_) => return Err("工作区版本（configVersion）高于当前版本支持的范围；请用兼容版本打开，不要改写原件".into()),
            None => return Err("工作区版本（configVersion）必须是非负整数；请从原程序重新备份".into()),
        }
    }
    let groups = value.get_mut("groups").and_then(Value::as_array_mut).ok_or("缺少 groups 数组")?;
    for group in groups {
        fold_keys(group, &["id", "name", "collapsed", "items", "sortmode"], "分组")?;
        let items = group.get_mut("items").and_then(Value::as_array_mut).ok_or("缺少 items 数组")?;
        for item in items {
            fold_keys(item, &["id", "name", "path", "icon", "aliases", "kind", "command",
                "hotkey", "isenabled", "usecount", "lastusedutc"], "项目")?;
        }
    }
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn read_optional(path: &Path, limit: usize, too_large: &str) -> io::Result<Option<Vec<u8>>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(ErrorKind::InvalidData, "请选择普通的 JSON 文件"));
    }
    let oversized = || io::Error::new(ErrorKind::InvalidData, too_large.to_owned());
    if meta.len() > limit as u64 { return Err(oversized()); }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit { return Err(oversized()); }
    Ok(Some(bytes))
}

fn read_workspace(path: &Path) -> io::Result<Option<Vec<u8>>> {
    read_optional(path, MAX_WORKSPACE_BYTES, WORKSPACE_TOO_LARGE)
}

fn appdata() -> Result<PathBuf, String> {
    env::var_os("APPDATA").map(PathBuf::from).filter(|path| path.is_absolute())
        .ok_or_else(|| "APPDATA 不可用，无法定位 FlickD WPF 配置".into())
}

fn custom_source(appdata: &Path) -> Result<Option<PathBuf>, String> {
    let path = appdata.join("FlickD/config-location.json");
    let diagnostic = |cause: &dyn fmt::Display| format!(
        "自定义配置位置无效或不可用（{}）：{cause}；请在 WPF 旧版核对配置目录或还原旧备份", path.display());
    let Some(bytes) = read_optional(&path, MAX_LOCATOR_BYTES, "位置文件超过 256 KiB")
        .map_err(|error| diagnostic(&error))? else { return Ok(None) };
    let mut locator = json_value(&bytes).map_err(|error| diagnostic(&error))?;
    fold_keys(&mut locator, &["configdirectory"], "配置位置").map_err(|error| diagnostic(&error))?;
    let directory = locator.get("configdirectory").and_then(Value::as_str).map(PathBuf::from)
        .filter(|dir| dir.is_absolute()).ok_or_else(|| diagnostic(&"需要绝对目录路径"))?;
    match directory.metadata() {
        Ok(meta) if meta.is_dir() => Ok(Some(directory.join("config.json"))),
        Ok(_) => Err(diagnostic(&format_args!("不是目录：{}", directory.display()))),
        Err(error) => Err(diagnostic(&format_args!("无法访问目录 {}：{error}", directory.display()))),
    }
}

impl Workspace {
    pub fn empty() -> Self {
        Self {
            groups: Vec::new(),
            items: Vec::new(),
            notice: String::new(),
            frequency_sorted: Vec::new(),
            document: Some(serde_json::json!({"configVersion": 1, "groups": []})),
            source_dir: PathBuf::new(),
        }
    }

    /// Seed a new Rust workspace without initializing, migrating or writing WPF files.
    pub fn seed() -> Result<Self, String> {
        Self::seed_from(&appdata()?)
    }

    fn seed_from(appdata: &Path) -> Result<Self, String> {
        let custom = custom_source(appdata)?;
        let from_custom = custom.is_some();
        let source = custom.unwrap_or_else(|| appdata.join("FlickD/config.json"));
        let Some(bytes) = read_workspace(&source)
            .map_err(|error| format!("读取 WPF 配置失败：{error}（{}）", source.display()))?
        else {
            if from_custom {
                return Err(format!("找不到 WPF 自定义配置（{}）；请在旧版确认配置目录或还原旧备份，Rust 未创建空工作区。", source.display()));
            }
            return Ok(Self::empty());
        };
        let mut data = Self::from_bytes(&bytes, source.parent().unwrap_or(appdata))
            .map_err(|error| format!("无法载入 WPF 配置：{error}（{}）", source.display()))?;
        data.notice = "WPF 配置 · 修改将另存为 Rust 工作区".into();
        Ok(data)
    }

    /// Load an explicit JSON file or directory, or resolve the default WPF locator.
    /// This does not migrate, initialize, or otherwise change any configuration.
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        let (source, warning) = match path {
            Some(path) => {
                let path = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    env::current_dir().map_err(|error| format!("无法确定配置目录：{error}"))?.join(path)
                };
                (if path.is_dir() { path.join("config.json") } else { path }, None)
            }
            None => {
                let appdata = appdata()?;
                match custom_source(&appdata) {
                    Ok(Some(source)) => (source, None),
                    Ok(None) => (appdata.join("FlickD/config.json"), None),
                    // Only the explicitly read-only path may offer the default
                    // document for inspection after an invalid locator.
                    Err(warning) => (appdata.join("FlickD/config.json"), Some(warning)),
                }
            }
        };
        Self::read_source(&source, warning.as_deref())
    }

    fn read_source(source: &Path, warning: Option<&str>) -> Result<Self, String> {
        let diagnostic = |message: &str| match warning {
            Some(warning) => format!("{warning}，已尝试默认目录；{message}（{}）", source.display()),
            None => format!("{message}（{}）", source.display()),
        };
        let bytes = read_workspace(source)
            .map_err(|error| diagnostic(&format!("读取工作区失败：{error}")))?
            .ok_or_else(|| diagnostic("找不到工作区文件，请核对路径或选择已有备份"))?;
        let directory = source.parent().unwrap_or_else(|| Path::new(""));
        let mut data = Self::from_bytes(&bytes, directory)
            .map_err(|error| diagnostic(&format!("无法载入工作区：{error}")))?;
        data.notice = match warning {
            Some(warning) => format!("WPF 配置 · 只读 · {warning}，已尝试默认目录"),
            None => "WPF 配置 · 只读".into(),
        };
        Ok(data)
    }

    pub fn from_bytes(bytes: &[u8], source_dir: &Path) -> Result<Self, String> {
        if bytes.len() > MAX_WORKSPACE_BYTES {
            return Err(WORKSPACE_TOO_LARGE.into());
        }
        let document = json_value(bytes).map_err(|error| format!("工作区 JSON 无效：{error}"))?;
        let source_dir = if source_dir.is_absolute() {
            source_dir.to_owned()
        } else {
            env::current_dir().map_err(|error| format!("无法确定配置目录：{error}"))?.join(source_dir)
        };
        Self::project(document, source_dir)
    }

    fn project(document: Value, source_dir: PathBuf) -> Result<Self, String> {
        let config = decode(document.clone())?;
        let mut groups = Vec::with_capacity(config.groups.len());
        let mut frequency_sorted = Vec::with_capacity(config.groups.len());
        let mut items = Vec::new();
        for (index, group) in config.groups.into_iter().enumerate() {
            groups.push(
                group
                    .name
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| "未命名分组".into()),
            );
            let start = items.len();
            items.extend(group.items.into_iter().enumerate().map(|(position, item)| {
                Item::new(item, index, position, &source_dir)
            }));
            let by_frequency = group.sort_mode.as_deref().is_some_and(|mode| mode.eq_ignore_ascii_case("frequency"));
            frequency_sorted.push(by_frequency);
            if by_frequency {
                items[start..].sort_by_key(|item| Reverse(item.use_count));
            }
        }
        Ok(Self {
            groups,
            items,
            frequency_sorted,
            notice: String::new(),
            document: Some(document),
            source_dir,
        })
    }

    pub fn demo(count: usize) -> Self {
        let system = env::var("SystemRoot").ok().filter(|text| safe_target(text).is_some())
            .unwrap_or_else(|| r"C:\Windows".into());
        let system_drive = &system[..3];
        let system = system.trim_end_matches(['\\', '/']);
        let entries = DEMO.iter().cycle().take(count);
        let items = entries.enumerate().map(|(i, &(name, group, target, aliases))| {
            let path = if i >= DEMO.len() {
                String::new()
            } else if target == "@drive" {
                system_drive.to_owned()
            } else if target.is_empty() {
                String::new()
            } else if target == "@windows" {
                system.to_owned()
            } else {
                format!(r"{system}\{target}")
            };
            let name = if i < DEMO.len() { name.to_owned() } else {
                format!("{name} · 演示 {:03}", i / DEMO.len() + 1)
            };
            // Check only these built-in targets; no user paths or directory scans.
            let enabled = cfg!(windows) && !path.is_empty() && Path::new(&path).exists();
            let item = WpfItem {
                name: Some(name),
                enabled,
                path: Some(path),
                aliases: Some(aliases.into()),
                ..WpfItem::default()
            };
            Item::new(item, group, i, Path::new(""))
        }).collect();
        Self {
            groups: ["日常应用", "系统工具", "文件与目录", "辅助功能", "创作", "开发与办公"]
                .into_iter().map(str::to_owned).collect(),
            items,
            notice: "演示工作区 · 示例不写入配置".into(),
            frequency_sorted: Vec::new(),
            document: None,
            source_dir: PathBuf::new(),
        }
    }

    /// Empty queries show the selected group (or all items) in display order.
    /// Nonempty searches span the workspace, preferring enabled items and then
    /// higher inherited usage within the same match rank.
    pub fn search(&self, group: Option<usize>, query: &str) -> Vec<usize> {
        let Some(query) = SearchQuery::new(query) else {
            return self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| group.is_none_or(|group| item.group == group))
                .map(|(index, _)| index)
                .collect();
        };
        let mut matches = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            let (rank, _) = item.best_match(&query);
            if rank > 0 {
                matches.push((Reverse(rank), !item.enabled, Reverse(item.use_count), index));
            }
        }
        matches.sort_unstable();
        matches.into_iter().map(|(_, _, _, index)| index).collect()
    }
}

const DEMO: &[(&str, usize, &str, &str)] = &[
    ("记事本", 0, r"System32\notepad.exe", "Notepad,文本编辑"),
    ("计算器", 0, r"System32\calc.exe", "Calculator,calc"),
    ("画图", 0, r"System32\mspaint.exe", "Paint,绘图"),
    ("资源管理器", 0, "explorer.exe", "Explorer,文件管理"),
    ("截图工具", 0, r"System32\SnippingTool.exe", "Snipping Tool,屏幕截图"),
    ("任务管理器", 1, r"System32\Taskmgr.exe", "Task Manager,进程"),
    ("系统信息", 1, r"System32\msinfo32.exe", "System Information"),
    ("控制面板", 1, r"System32\control.exe", "Control Panel"),
    ("资源监视器", 1, r"System32\resmon.exe", "Resource Monitor"),
    ("磁盘清理", 1, r"System32\cleanmgr.exe", "Disk Cleanup"),
    ("系统盘", 2, "@drive", "系统驱动器,Windows Drive"),
    ("Windows 文件夹", 2, "@windows", "系统目录"),
    ("System32 文件夹", 2, "System32", "系统组件"),
    ("放大镜", 3, r"System32\Magnify.exe", "Magnifier,缩放"),
    ("屏幕键盘", 3, r"System32\osk.exe", "On-Screen Keyboard"),
    ("字符映射表", 3, r"System32\charmap.exe", "Character Map"),
    ("Figma", 4, "", "界面设计,原型"),
    ("剪映专业版", 4, "", "视频剪辑,CapCut"),
    ("Audacity", 4, "", "音频编辑,录音"),
    ("Visual Studio Code", 5, "", "VS Code,编辑器,代码"),
    ("Microsoft Excel", 5, "", "电子表格,工作簿"),
    ("Typora", 5, "", "Markdown,写作"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            // Keep all synthetic WPF configurations inside the test target.
            let temp = env::current_exe().unwrap().parent().unwrap().join("fixtures");
            fs::create_dir_all(&temp).unwrap();
            loop {
                let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
                let root = temp.join(format!("flickd-preview-{}-{sequence}", std::process::id()));
                match fs::create_dir(&root) {
                    Ok(()) => return Self(root),
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("无法创建测试目录：{error}"),
                }
            }
        }

        fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
            let file = self.0.join(relative);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, bytes).unwrap();
            file
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn exported(data: &Workspace) -> Value {
        json_value(&data.to_bytes().unwrap()).unwrap()
    }

    #[test]
    fn reasons_follow_the_winning_label_without_changing_frequency_or_document_order() {
        let bytes = r#"{"groups":[{"sortMode":"frequency","items":[
            {"name":"计算器.lnk","aliases":"算术；CalcPro,计算","useCount":3,"path":"D:/Apps/Calc.lnk"},
            {"name":"计算器","aliases":"JSQ","useCount":9,"path":"C:/Apps/Backup.exe"}
        ]},{"items":[{"name":"计算工具","useCount":500}]}]}"#.as_bytes();
        let data = Workspace::from_bytes(bytes, Path::new(".")).unwrap();
        // Browse order still follows inherited frequency; export keeps the stored order.
        assert_eq!(data.search(Some(0), ""), [0, 1]);
        assert_eq!((data.items[0].use_count, data.items[1].use_count), (9, 3));
        assert_eq!(exported(&data), json_value(bytes).unwrap());
        assert_eq!(data.search(Some(1), "计算器"), [0, 1]);
        assert!(data.items[0].enabled && !data.items[2].enabled);
        // Exact alias outranks both prefixes. Among the prefixes the enabled item
        // wins, even though the pathless item has a higher inherited use count.
        assert_eq!(data.search(None, "计算"), [1, 0, 2]);
        let item = &data.items[1];
        for (query, reason) in [
            ("计算器", "名称完全匹配"), ("计算器.LNK", "名称完全匹配"),
            ("计算", "别名：计算"), ("  cALcp ", "别名：CalcPro"),
            ("jsq", "名称首字母匹配"), ("ss", "别名首字母：算术"),
            ("D:/apps", "路径匹配"), ("算器", "名称包含关键词"),
        ] {
            assert!(data.search(None, query).contains(&1));
            assert_eq!(item.match_reason(query).as_deref(), Some(reason));
        }
        assert_eq!(item.match_reason(" "), None);
        assert_eq!(item.match_reason("不存在"), None);
    }

    #[test]
    fn explicit_path_matches_only_the_path_and_explains_the_match() {
        let data = Workspace::from_bytes(br#"{"groups":[{"items":[
            {"name":"Calculator","aliases":"C:/Apps","path":"D:/Tools/Calc.exe","useCount":99},
            {"name":"Project","path":"C:/Apps/Project.exe"},
            {"name":"Reports","path":"C:/Work/Reports/Notes.txt"}
        ]}]}"#, Path::new(".")).unwrap();
        for query in [r"C:\a", "  c:/APPS  ", r"apps\project", "C:/Apps/Project.exe"] {
            assert_eq!(data.search(None, query), [1], "{query}");
            assert_eq!(data.items[1].match_reason(query).as_deref(), Some("路径匹配"));
            assert_eq!(data.items[0].match_reason(query), None, "{query}");
        }
        assert_eq!(data.search(None, "C:"), [1, 2]);
        assert!(data.search(None, r"Z:\nope").is_empty());
        assert_eq!(data.search(None, "Calculator"), [0]);
        assert_eq!(data.search(None, "Project"), [1]);
    }

    #[test]
    fn enabled_items_win_only_within_the_same_rank() {
        let data = Workspace::from_bytes(br#"{"groups":[{"items":[
            {"name":"Editor","path":"C:/Disabled.exe","isEnabled":false,"useCount":900},
            {"name":"Editor","path":"C:/Enabled.exe","useCount":1},
            {"name":"Editor","path":"C:/Enabled2.exe","useCount":2},
            {"name":"Editor Plus","path":"C:/Plus.exe","useCount":1000},
            {"name":"Editor","path":"https://example.test","useCount":999}
        ]}]}"#, Path::new(".")).unwrap();
        assert_eq!(data.search(None, "Editor"), [2, 1, 4, 0, 3]);
        assert_eq!(data.search(None, ""), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn seeds_only_from_a_readable_source_or_a_missing_file() {
        let fixture = Fixture::new();
        let empty = Workspace::seed_from(&fixture.0).unwrap();
        assert!(empty.groups.is_empty());
        assert!(!fixture.0.join("FlickD").exists());
        fixture.write("FlickD/config.json", br#"{"groups":[]}"#);
        fixture.write("FlickD/config-location.json", b"broken locator");
        assert!(Workspace::seed_from(&fixture.0).is_err());
        let source = fixture.write("custom/config.json", b"broken config");
        let locator = serde_json::to_vec(&serde_json::json!({
            "ConfigDirectory": source.parent().unwrap()
        })).unwrap();
        fixture.write("FlickD/config-location.json", &locator);
        assert!(Workspace::seed_from(&fixture.0).is_err());
        let bytes = br#"{"Groups":[{"Name":"empty","Items":[]}],"Extra":1}"#;
        fixture.write("custom/config.json", bytes);
        let data = Workspace::seed_from(&fixture.0).unwrap();
        assert_eq!(data.groups, ["empty"]);
        assert_eq!(exported(&data), json_value(bytes).unwrap());
        data.edited(Edit::AddGroup("new".into())).unwrap().0.to_bytes().unwrap();
        assert_eq!(fs::read(source).unwrap(), bytes);
    }

    #[test]
    fn missing_custom_config_does_not_use_empty_or_default_source() {
        let fixture = Fixture::new();
        let fallback = br#"{"groups":[{"name":"Stale","items":[]}]}"#;
        let default = fixture.write("FlickD/config.json", fallback);
        let custom = fixture.0.join("custom");
        fs::create_dir(&custom).unwrap();
        let bytes = serde_json::to_vec(&serde_json::json!({"ConfigDirectory": &custom})).unwrap();
        let locator = fixture.write("FlickD/config-location.json", &bytes);
        let error = Workspace::seed_from(&fixture.0).unwrap_err();
        assert!(error.contains("找不到 WPF 自定义配置") && error.contains("未创建空工作区"), "{error}");
        assert!(error.contains(custom.join("config.json").to_str().unwrap()), "{error}");
        assert_eq!(fs::read(default).unwrap(), fallback);
        assert_eq!(fs::read(locator).unwrap(), bytes);
        assert!(!custom.join("config.json").exists());
    }

    #[test]
    fn workspace_checks_versions_and_rejects_case_conflicts_only_for_known_fields() {
        let fixture = Fixture::new();
        for raw in [
            r#"{"Groups":[{"Name":"保留","Items":[],"Tag":1,"tag":2}]}"#,
            r#"{"CONFIGVERSION":0,"Groups":[{"Items":[{"Vendor":{"Flag":true,"flag":false}}]}]}"#,
            r#"{"configVersion":1,"groups":[],"Feature":1,"feature":2,"settings":{"Case":3,"case":4}}"#,
        ] {
            let loaded = Workspace::from_bytes(raw.as_bytes(), &fixture.0).unwrap();
            assert_eq!(exported(&loaded), json_value(raw.as_bytes()).unwrap());
        }
        for (raw, expected) in [
            (r#"{"ScHeMaVeRsIoN":"1.0","groups":[]}"#, "导入清单"),
            (r#"{"configVersion":2,"groups":[]}"#, "高于当前版本"),
            (r#"{"configVersion":-1,"groups":[]}"#, "非负整数"),
            (r#"{"configVersion":null,"groups":[]}"#, "非负整数"),
            (r#"{"configVersion":1.0,"groups":[]}"#, "非负整数"),
            (r#"{"configVersion":"1","groups":[]}"#, "非负整数"),
            (r#"{"configVersion":1,"ConfigVersion":2,"groups":[]}"#, "大小写重复"),
            (r#"{"groups":[],"Groups":[]}"#, "大小写重复"),
            (r#"{"groups":[{"items":[],"Items":[]}]}"#, "大小写重复"),
            (r#"{"groups":[{"items":[{"path":"C:/A.exe","Path":"C:/B.exe"}]}]}"#, "大小写重复"),
            (r#"{"groups":[],"\u0067roups":[]}"#, "完全重复"),
            (r#"{"groups":[],"settings":{"extension":[{"flag":1,"flag":1}]}}"#, "完全重复"),
        ] {
            let error = Workspace::from_bytes(raw.as_bytes(), &fixture.0).unwrap_err();
            assert!(error.contains(expected), "{raw}: {error}");
        }
    }

    #[test]
    fn external_source_reads_are_bounded_and_leave_files_alone() {
        let fixture = Fixture::new();
        let default = fixture.write("FlickD/config.json", b"");
        let size = MAX_WORKSPACE_BYTES as u64 + 1;
        fs::OpenOptions::new().write(true).open(&default).unwrap().set_len(size).unwrap();
        for result in [Workspace::seed_from(&fixture.0), Workspace::load(Some(&default))] {
            let error = result.unwrap_err();
            assert!(error.contains("超过 16 MiB") && error.contains("请保留原件"), "{error}");
        }
        assert_eq!(default.metadata().unwrap().len(), size);
        let locator = fixture.write("FlickD/config-location.json", b"");
        let loc_size = MAX_LOCATOR_BYTES as u64 + 1;
        fs::OpenOptions::new().write(true).open(&locator).unwrap().set_len(loc_size).unwrap();
        let error = Workspace::seed_from(&fixture.0).unwrap_err();
        assert!(error.contains("超过 256 KiB") && error.contains("核对配置目录"), "{error}");
        assert_eq!(locator.metadata().unwrap().len(), loc_size);
    }

    #[test]
    fn edits_display_indices_without_reordering_or_losing_wpf_data() {
        let fixture = Fixture::new();
        let source = fixture.0.join("source");
        let bytes = br#"{
            "Settings":{"Case":1,"case":2}, "Vendor":[1,{"X":true}],
            "gRouPS":[
                {"Name":"A","sortMode":"frequency","Collapsed":true,"ITEMS":[
                    {"Name":"first","Path":"C:/one.exe","UseCount":3},
                    {"Name":"last.lnk","Path":"C:/two.lnk","UseCount":90,"Aliases":"old",
                     "ICON":"icons/test.png","id":"keep","isEnabled":false,"HotKey":"F9",
                     "Other":{"Foo":1,"foo":2}}]},
                {"Name":"B","Items":[]}
            ]
        }"#;
        let original = Workspace::from_bytes(bytes, &source).unwrap();
        assert_eq!(original.items[0].name, "last");
        assert_eq!(original.items[0].aliases, "old");
        let rename = |group| Edit::Update {
            id: 0, group, name: "second".into(), path: "C:/two.lnk".into(), aliases: "FindMe".into(),
        };
        let (edited, group) = original.edited(rename(0)).unwrap();
        assert_eq!(group, Some(0));
        assert_eq!(edited.search(None, "FindMe"), [0]);
        assert!(!edited.items[0].enabled);
        let mut expected = json_value(bytes).unwrap();
        assert_eq!(original.document.as_ref(), Some(&expected));
        let raw = &mut expected["gRouPS"][0]["ITEMS"][1];
        raw["Name"] = "second".into();
        raw["Aliases"] = "FindMe".into();
        raw["ICON"] = serde_json::json!(source.join("icons/test.png"));
        assert_eq!(exported(&edited), expected);
        let restored = Workspace::from_bytes(&edited.to_bytes().unwrap(), &fixture.0.join("other")).unwrap();
        assert_eq!(restored.items[0].icon, original.items[0].icon);
        let (moved, group) = restored.edited(rename(1)).unwrap();
        assert_eq!(group, Some(1));
        assert_eq!(moved.items[0].name, "first");
        assert_eq!(exported(&moved)["gRouPS"][1]["Items"][0], expected["gRouPS"][0]["ITEMS"][1]);
        let (removed, group) = edited.edited(Edit::Remove(0)).unwrap();
        assert_eq!(group, Some(0));
        assert_eq!(removed.items.len(), 1);
        assert_eq!(removed.items[0].name, "first");
        assert_eq!(original.items[0].aliases, "old");
    }

    #[test]
    fn validates_names_indices_and_empty_groups_without_changing_old_snapshots() {
        let demo = Workspace::demo(1);
        assert!(demo.to_bytes().is_err());
        assert!(demo.edited(Edit::Remove(0)).is_err());
        let empty = Workspace::empty();
        assert!(empty.edited(Edit::AddGroup("  ".into())).is_err());
        let (data, selected) = empty.edited(Edit::AddGroup(" Tools ".into())).unwrap();
        assert_eq!(selected, Some(0));
        assert!(empty.groups.is_empty());
        assert_eq!(data.groups, ["Tools"]);
        assert!(data.edited(Edit::AddGroup("tools".into())).is_err());
        assert!(data.edited(Edit::Remove(0)).is_err());
        assert!(data.edited(Edit::RemoveGroup(usize::MAX)).is_err());
        let (data, _) = data.edited(Edit::AddGroup("more".into())).unwrap();
        assert!(data.edited(Edit::RenameGroup { group: 1, name: "TOOLS".into() }).is_err());
        let (data, _) = data.edited(Edit::RenameGroup { group: 1, name: "other".into() }).unwrap();
        assert_eq!(data.groups, ["Tools", "other"]);
        let (data, selected) = data.edited(Edit::RemoveGroup(1)).unwrap();
        assert_eq!(selected, Some(0));
        assert_eq!(data.edited(Edit::RemoveGroup(0)).unwrap().1, None);
    }

    #[test]
    fn rejects_unsafe_new_paths_and_duplicate_moves() {
        let data = Workspace::from_bytes(br#"{"groups":[
            {"items":[{"path":"C:/One.exe"}]},
            {"items":[{"path":"c:\\ONE.EXE"}]}
        ]}"#, Path::new(".")).unwrap();
        for path in ["relative.lnk", "C:/bad.ps1", "https://example.test"] {
            assert!(data.edited(Edit::Add {
                group: None, name: "test".into(), path: path.into(), aliases: String::new(),
            }).is_err());
        }
        assert!(data.edited(Edit::RemoveGroup(0)).is_err());
        let update = |group, name: &str| Edit::Update {
            id: 0, group, name: name.into(), path: "C:/One.exe".into(), aliases: String::new(),
        };
        assert!(data.edited(update(1, "duplicate")).is_err());
        assert!(data.edited(update(0, "  ")).is_err());
        assert!(data.edited(update(99, "bad index")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn add_and_drop_reuse_common_group_and_keep_shortcuts_and_existing_data() {
        let fixture = Fixture::new();
        let shortcut = fixture.write("folder.1/编辑器.lnk", b"fixture only");
        let file = fixture.write("notes.txt", b"fixture only");
        let script = fixture.write("unsupported.cmd", b"fixture only");
        let folder = shortcut.parent().unwrap().to_owned();
        let (base, _) = Workspace::empty().edited(Edit::AddGroup("已有".into())).unwrap();
        let add = |path: &Path| Edit::Add {
            group: None, name: String::new(), path: path.to_str().unwrap().into(), aliases: "editor".into(),
        };
        assert!(base.edited(add(&fixture.0.join("missing.exe"))).is_err());
        let (data, group) = base.edited(add(&shortcut)).unwrap();
        assert_eq!(group, Some(1));
        assert_eq!(data.items[0].name, "编辑器");
        assert_eq!(data.items[0].launch_path(), Some(shortcut.as_path()));
        assert!(data.edited(add(&shortcut)).is_err());
        let paths = vec![shortcut.clone(), file.clone(), file, script, folder.clone(), folder.join("")];
        let (after, group) = data.edited(Edit::DropPaths { group: None, paths: paths.clone() }).unwrap();
        assert_eq!(group, Some(1));
        assert_eq!(after.groups, ["已有", "常用"]);
        assert_eq!(after.items.len(), 3);
        assert_eq!(after.items[0].aliases, "editor");
        assert_eq!(after.items[1].name, "notes");
        assert_eq!(after.items[2].name, "folder.1");
        assert!(after.edited(Edit::DropPaths { group: None, paths }).is_err());
        assert_eq!(data.items.len(), 1);
        assert!(shortcut.exists());
    }

    #[test]
    fn projects_wpf_config_read_only_from_custom_location() {
        let fixture = Fixture::new();
        let contents = "\u{feff}".to_owned() + r#"{
            "configVersion": 1,
            "Groups": [
                {"Name": "工具", "SortMode": "frequency", "Items": [
                    {"Name": "计算器", "Path": "C:\\Windows\\System32\\calc.exe", "Aliases": "Calculator、运算", "UseCount": 1},
                    {"name": "计算器", "path": "C:\\Windows\\notepad.exe", "aliases": "Calc", "useCount": 8, "icon": "icons/note.png"}
                ]},
                {"name": "其它", "items": [
                    {"name": "算术", "aliases": "计算器；计算", "path": "C:\\Windows\\System32", "useCount": 999},
                    {"name": "禁用工具", "path": "C:\\Windows\\notepad.exe", "isEnabled": false},
                    {"name": "命令", "kind": "command", "command": "echo example", "path": "C:\\Windows\\notepad.exe"}
                ]}
            ],
            "settings": {"theme": "dark"}, "extra": {"untouched": true}
        }"#;
        let source = fixture.write("custom/config.json", contents.as_bytes());
        let location = serde_json::to_vec(&serde_json::json!({"ConfigDirectory": source.parent().unwrap()})).unwrap();
        let locator = fixture.write("FlickD/config-location.json", &location);
        assert_eq!(custom_source(&fixture.0).unwrap(), Some(source.clone()));
        let workspace = Workspace::seed_from(&fixture.0).unwrap();
        assert_eq!(workspace.groups, ["工具", "其它"]);
        assert_eq!(workspace.search(Some(0), " \t"), [0, 1]);
        assert_eq!(workspace.search(Some(1), "计算器"), [0, 1, 2]);
        assert_eq!(workspace.search(Some(1), "JSQ"), [2, 0, 1]);
        assert_eq!(workspace.search(Some(0), "C:/Windows/System32"), [2, 1]);
        assert_eq!(workspace.search(None, "calculator"), [1]);
        assert!(workspace.items[0].enabled);
        assert!(!workspace.items[3].enabled);
        assert!(workspace.items[3].launch_path().is_none());
        assert!(!workspace.items[4].enabled);
        assert!(workspace.items[4].launch_path().is_none());
        assert_eq!(workspace.items[0].icon.as_deref().map(Path::new), Some(source.parent().unwrap().join("icons/note.png").as_path()));
        assert_eq!(Workspace::load(Some(source.parent().unwrap())).unwrap().items.len(), 5);
        assert_eq!(Workspace::load(Some(&source)).unwrap().items.len(), 5);
        assert_eq!(fs::read(source).unwrap(), contents.as_bytes());
        assert_eq!(fs::read(locator).unwrap(), location);
        assert!(!fixture.0.join("FlickD/config.json").exists());
    }

    #[test]
    fn default_and_invalid_locator_do_not_modify_sources() {
        let fixture = Fixture::new();
        let source = fixture.write("FlickD/config.json", br#"{"groups":[]}"#);
        assert_eq!(custom_source(&fixture.0).unwrap(), None);
        for raw in ["not-json", r#"{"configDirectory":"C:/A","ConfigDirectory":"C:/B"}"#,
            r#"{"configDirectory":"C:/A","configDirectory":"C:/B"}"#] {
            let locator = fixture.write("FlickD/config-location.json", raw.as_bytes());
            let warning = custom_source(&fixture.0).unwrap_err();
            let workspace = Workspace::read_source(&source, Some(&warning)).unwrap();
            assert!(workspace.notice.contains("自定义配置位置无效"));
            assert!(workspace.items.is_empty());
            assert!(Workspace::seed_from(&fixture.0).is_err());
            assert_eq!(fs::read_to_string(locator).unwrap(), raw);
        }

        let corrupt = fixture.write("broken.json", br#"{"groups":[{}]}"#);
        assert!(Workspace::load(Some(&corrupt)).is_err());
        assert_eq!(fs::read(corrupt).unwrap(), br#"{"groups":[{}]}"#);
    }

    #[test]
    fn rejects_commands_and_ambiguous_windows_targets() {
        for bad in [
            "", "notepad.exe", "C:notepad.exe", r"\Windows\notepad.exe",
            r"\\host\share\file.exe", r"\\?\C:\Windows\notepad.exe", "https://example.test",
            r#""C:\Windows\notepad.exe""#, r"C:\Windows\notepad.exe:stream",
            r"C:\Windows\..\notepad.exe", r"C:\Windows\NUL.exe", r"C:\Windows\cmd.exe",
            r"C:\Windows\powershell.exe", r"C:\Tools\backup.cmd", r"C:\Tools\backup.url",
            r"C:\Tools\backup.exe ", r"C:\Tools\file.txt | example",
        ] {
            assert!(safe_target(bad).is_none(), "incorrectly accepted {bad}");
        }
        assert!(safe_target(r"C:\Program Files\Example\sample.exe") == Some(Target::FileOrDirectory));
        assert!(safe_target(r"C:\Tools\Editor.lnk") == Some(Target::FileOrDirectory));
        assert!(safe_target(r"C:\Example.app") == Some(Target::DirectoryOnly));
    }

    #[cfg(windows)]
    #[test]
    fn returns_trusted_shortcut_path_only_when_it_exists_and_is_enabled() {
        let fixture = Fixture::new();
        let shortcut = fixture.write("shortcuts/编辑器.lnk", b"fixture only, never executed");
        let raw = WpfItem {
            name: Some("编辑器.LNK".into()),
            path: Some(shortcut.to_str().unwrap().to_owned()),
            ..WpfItem::default()
        };
        let mut item = Item::new(raw, 0, 0, &fixture.0);
        assert_eq!(item.name, "编辑器");
        assert_eq!(item.launch_path(), Some(shortcut.as_path()));
        item.enabled = false;
        assert!(item.launch_path().is_none());
        item.enabled = true;
        fs::remove_file(shortcut).unwrap();
        assert!(item.launch_path().is_none());
    }

    #[test]
    fn searches_a_thousand_items_with_consistent_group_indices() {
        let workspace = Workspace::demo(1_000);
        assert_eq!(workspace.groups.len(), 6);
        assert_eq!(workspace.items.len(), 1_000);
        assert_eq!(workspace.search(None, "").len(), 1_000);
        assert_eq!(workspace.search(Some(0), "")[..5], [0, 1, 2, 3, 4]);
        assert_eq!(workspace.search(Some(5), "计算器")[0], 1);
        assert_eq!(workspace.search(Some(2), "JSQ")[0], 1);
        assert_eq!(workspace.search(None, "Notepad")[0], 0);
        assert!(workspace.search(None, "㐀不存在的内容").is_empty());
        assert!(workspace.items[DEMO.len()..].iter().all(|item| {
            !item.enabled && item.launch_path().is_none()
        }));
        #[cfg(windows)]
        for index in [0, 3, 10, 11, 12] {
            assert!(workspace.items[index].launch_path().is_some(), "{:?}", workspace.items[index]);
        }
    }
}
