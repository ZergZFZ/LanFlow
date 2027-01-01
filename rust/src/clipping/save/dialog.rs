use std::{
    ffi::{OsStr, OsString},
    fmt,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM,
                FOS_NOTESTFILECREATE, FOS_NOVALIDATE, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
                FOS_STRICTFILETYPES, FileSaveDialog, IFileSaveDialog, IShellItem,
                SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible},
        },
    },
    core::{GUID, HRESULT, HSTRING, PCWSTR, PWSTR, w},
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

#[derive(Clone, Copy)]
pub(crate) enum SaveFormat {
    Png,
    Json,
}

impl SaveFormat {
    fn client(self) -> GUID {
        // Keep Windows' own picker presentation/location state separate as
        // well as the two features' application-managed save plans.
        match self {
            Self::Png => GUID::from_u128(0x755d6995_84c7_48c1_b766_e859d1e68351),
            Self::Json => GUID::from_u128(0xb3116f81_74db_42f8_9bc8_04fb637e3879),
        }
    }

    fn title(self) -> PCWSTR {
        match self {
            Self::Png => w!("另存截图"),
            Self::Json => w!("导出工作区备份"),
        }
    }

    fn file_type(self) -> (COMDLG_FILTERSPEC, PCWSTR) {
        let (name, pattern, extension) = match self {
            Self::Png => (w!("PNG 图片 (*.png)"), w!("*.png"), w!("png")),
            Self::Json => (w!("JSON 备份 (*.json)"), w!("*.json"), w!("json")),
        };
        (COMDLG_FILTERSPEC { pszName: name, pszSpec: pattern }, extension)
    }
}

#[derive(Debug)]
pub(crate) struct DialogError {
    stage: &'static str,
    code: HRESULT,
}

impl DialogError {
    pub(crate) fn permission_denied(&self) -> bool {
        self.code == HRESULT(0x8007_0005u32 as i32)
    }
}

impl fmt::Display for DialogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = if self.permission_denied() { "：Windows 拒绝访问" } else { "" };
        write!(f, "无法{}{}（0x{:08X}）。", self.stage, reason, self.code.0 as u32)
    }
}

fn at<T>(stage: &'static str, result: windows::core::Result<T>) -> Result<T, DialogError> {
    result.map_err(|error| DialogError { stage, code: error.code() })
}

struct Sta;

impl Sta {
    fn enter() -> Result<Self, DialogError> {
        // GPUI's main thread is already OLE/STA. Both S_OK and S_FALSE add a
        // reference; RPC_E_CHANGED_MODE is an error and must not be unbalanced.
        at("初始化保存对话框", unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() })?;
        Ok(Self)
    }
}

impl Drop for Sta {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct ShellString(PWSTR);

impl Drop for ShellString {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.0.cast())) };
    }
}

pub(super) fn visible_owner(raw: isize) -> Option<HWND> {
    let hwnd = HWND(raw as _);
    // Never use an unrelated foreground HWND, unhide the panel, or restore a
    // minimized window just to parent a picker from the global shortcut.
    unsafe {
        (IsWindow(Some(hwnd)).as_bool()
            && GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId()
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool())
        .then_some(hwnd)
    }
}

fn configure(folder: &Path, name: &OsStr, format: SaveFormat) -> Result<IFileSaveDialog, DialogError> {
    unsafe {
        let dialog: IFileSaveDialog = at("创建保存对话框", CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER))?;
        at("设置对话框类型", dialog.SetClientGuid(&format.client()))?;
        let options = at("读取保存选项", dialog.GetOptions())?;
        // Keep shell path and file-create permission checks. Commit uses
        // no-clobber, so do not suggest that an existing file can be replaced.
        let options = (options | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_STRICTFILETYPES
            | FOS_DONTADDTORECENT) & !(FOS_OVERWRITEPROMPT | FOS_NOTESTFILECREATE | FOS_NOVALIDATE);
        at("设置保存选项", dialog.SetOptions(options))?;
        let (filter, extension) = format.file_type();
        at("设置文件类型", dialog.SetFileTypes(&[filter]))?;
        at("设置文件类型", dialog.SetFileTypeIndex(1))?;
        at("设置文件扩展名", dialog.SetDefaultExtension(extension))?;
        at("设置保存对话框标题", dialog.SetTitle(format.title()))?;
        if !folder.as_os_str().is_empty() {
            let folder = HSTRING::from_wide(&folder.as_os_str().encode_wide().collect::<Vec<_>>());
            let item: IShellItem = at("打开起始文件夹", SHCreateItemFromParsingName(&folder, None))?;
            at("打开起始文件夹", dialog.SetFolder(&item))?;
        }
        let name = HSTRING::from_wide(&name.encode_wide().collect::<Vec<_>>());
        at("设置建议的文件名", dialog.SetFileName(&name))?;
        Ok(dialog)
    }
}

pub(super) fn accepted_show(result: windows::core::Result<()>) -> Result<bool, DialogError> {
    match result {
        // HRESULT_FROM_WIN32(ERROR_CANCELLED), only from Show itself.
        Err(error) if error.code() == HRESULT(0x8007_04C7u32 as i32) => Ok(false),
        other => at("显示保存对话框", other).map(|()| true),
    }
}

/// Run on the UI STA without holding a GPUI context update/borrow. The caller
/// owns the save operation, and this adapter never writes the selected file.
pub(crate) fn pick_save_path(
    owner: isize,
    folder: &Path,
    name: &OsStr,
    format: SaveFormat,
) -> Result<Option<PathBuf>, DialogError> {
    let _sta = Sta::enter()?;
    let dialog = configure(folder, name, format)?;
    if !accepted_show(unsafe { dialog.Show(visible_owner(owner)) })? {
        return Ok(None);
    }
    let item = at("读取选中的文件", unsafe { dialog.GetResult() })?;
    let path = ShellString(at("读取保存路径", unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) })?);
    if path.0.is_null() {
        return Err(DialogError { stage: "读取保存路径", code: HRESULT(0x8000_4005u32 as i32) });
    }
    Ok(Some(OsString::from_wide(unsafe { path.0.as_wide() }).into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::Error;

    #[test]
    fn show_only_win32_cancel_is_cancellation() {
        let cancelled = HRESULT(0x8007_04C7u32 as i32);
        assert!(!accepted_show(Err(Error::from_hresult(cancelled))).unwrap());
        assert!(accepted_show(Ok(())).unwrap());
        for hr in [0x8007_0005u32, 0x8000_4005, 0x8000_4004] {
            let error = accepted_show(Err(Error::from_hresult(HRESULT(hr as i32)))).unwrap_err();
            assert_eq!(error.code.0 as u32, hr);
            assert_eq!(error.stage, "显示保存对话框");
            assert_eq!(error.permission_denied(), hr == 0x8007_0005);
        }
        assert!(at::<()>("读取保存路径", Err(Error::from_hresult(cancelled))).is_err());
    }

    #[test]
    fn configure_png_on_sta_without_showing_dialog() {
        let _sta = Sta::enter().unwrap();
        let _nested_sta = Sta::enter().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let name = OsStr::new("截图.png");
        let dialog = configure(temp.path(), name, SaveFormat::Png).unwrap();
        let options = unsafe { dialog.GetOptions().unwrap() };
        assert!(options.contains(FOS_DONTADDTORECENT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_STRICTFILETYPES));
        for off in [FOS_OVERWRITEPROMPT, FOS_NOTESTFILECREATE, FOS_NOVALIDATE] {
            assert!(!options.contains(off));
        }
        assert_eq!(unsafe { dialog.GetFileTypeIndex().unwrap() }, 1);
        let file_name = ShellString(unsafe { dialog.GetFileName().unwrap() });
        assert_eq!(OsString::from_wide(unsafe { file_name.0.as_wide() }), name);
        assert_eq!(temp.path().read_dir().unwrap().count(), 0);
    }
}
