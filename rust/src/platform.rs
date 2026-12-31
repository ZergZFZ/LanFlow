#![cfg(windows)]

mod hotkey;
mod icon;
pub mod capture;
pub mod desktop;
pub mod tray;

pub use hotkey::Hotkey;
pub use icon::{load_icon, Icon};

use std::{
    mem::{size_of, zeroed},
    os::windows::ffi::OsStrExt,
    path::{Component, Path, Prefix},
    ptr,
};
use windows_sys::Win32::{
    System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE},
    UI::{
        Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

fn wide_path(path: &Path) -> Option<Vec<u16>> {
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return None;
    }
    wide.push(0);
    Some(wide)
}

fn filesystem_path(path: &Path) -> bool {
    // DOS drives and UNC shares (including long-path forms) are file paths;
    // devices, shell/URL schemes, and alternate data streams are not targets.
    let mut components = path.components();
    path.is_absolute()
        && matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(
            prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..)
        ))
        && components.all(|part| {
            !part.as_os_str().encode_wide().any(|unit| unit == b':' as u16)
        })
}

fn is_command_or_url_file(path: &Path) -> bool {
    // Windows can normalize trailing spaces/dots. Check the normalized name
    // so that `x.cmd.` cannot slip through as a different extension.
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy();
    name.trim_end_matches([' ', '.'])
        .rsplit_once('.')
        .is_some_and(|(_, extension)| {
            [
                "url", "website", "webloc", "cmd", "bat", "ps1", "ps1xml", "psc1", "vbs",
                "vbe", "js", "jse", "wsf", "wsh", "hta", "sh",
            ]
            .iter()
            .any(|blocked| extension.eq_ignore_ascii_case(blocked))
        })
}

fn launch_target(path: &Path) -> Result<Vec<u16>, String> {
    if !filesystem_path(path) {
        return Err("仅支持现有文件或目录的绝对路径".into());
    }
    let wide = wide_path(path).ok_or("启动路径包含空字符")?;
    let metadata = path
        .metadata()
        .map_err(|error| format!("无法访问启动路径：{error}"))?;
    if !metadata.is_dir() && !metadata.is_file() {
        return Err("启动路径不是文件或目录".into());
    }
    if metadata.is_file() && is_command_or_url_file(path) {
        return Err("不支持启动命令脚本或网址快捷方式".into());
    }
    // Do not canonicalize or resolve .lnk files: the shell owns shortcut
    // resolution (and preserves their saved arguments and working directory).
    Ok(wide)
}

/// Open an existing filesystem item using the Windows shell. Run on a worker.
pub fn launch(path: &Path) -> Result<(), String> {
    launch_with(path, shell_execute)
}

fn launch_with(
    path: &Path,
    execute: impl FnOnce(&[u16]) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let wide = launch_target(path)?;
    // GPUI's background thread may already be MTA. Never change its COM mode.
    std::thread::Builder::new()
        .name("flickd-shell-launch".into())
        .spawn(move || {
            let _apartment = ShellApartment::enter()?;
            execute(&wide)
        })
        .map_err(|error| format!("无法创建 Windows Shell 启动线程：{error}"))?
        .join()
        .map_err(|_| "Windows Shell 启动线程异常退出".to_owned())?
}

fn shell_execute(wide: &[u16]) -> Result<(), String> {
    let mut request: SHELLEXECUTEINFOW = unsafe { zeroed() };
    request.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    // Complete Shell/DDE hand-off before this worker can tear down its COM
    // apartment, but don't wait for the launched application or take a handle.
    request.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    request.lpFile = wide.as_ptr();
    request.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut request) } == 0 {
        return Err(format!(
            "Windows 无法打开此路径：{}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// The Shell may activate COM extensions; successful initialization (even
/// S_FALSE) must be balanced on the same thread.
struct ShellApartment;

impl ShellApartment {
    fn enter() -> Result<Self, String> {
        let result = unsafe {
            CoInitializeEx(
                ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        if result < 0 {
            return Err(format!(
                "Windows Shell COM 初始化失败（0x{:08X}）",
                result as u32
            ));
        }
        Ok(Self)
    }
}

impl Drop for ShellApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_from_mta_uses_sta_and_returns_shell_result() {
        use windows_sys::Win32::{
            Foundation::RPC_E_CHANGED_MODE,
            System::Com::{
                APTTYPE_MAINSTA, APTTYPE_MTA, APTTYPE_STA, COINIT_MULTITHREADED, CoGetApartmentType,
            },
        };

        fn apartment_type() -> i32 {
            let (mut kind, mut qualifier) = (0, 0);
            assert_eq!(unsafe { CoGetApartmentType(&mut kind, &mut qualifier) }, 0);
            kind
        }

        std::thread::spawn(|| {
            assert_eq!(
                unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) },
                0
            );
            let _mta = ShellApartment; // Balance CoInitializeEx on this thread.
            assert_eq!(
                unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) },
                RPC_E_CHANGED_MODE
            );

            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Test shortcut.lnk");
            std::fs::write(&path, []).unwrap();
            let caller = std::thread::current().id();
            for expected in [Ok(()), Err("模拟 Shell 错误".to_owned())] {
                let result = expected.clone();
                let target = wide_path(&path).unwrap();
                let actual = launch_with(&path, move |wide| {
                    assert_ne!(std::thread::current().id(), caller);
                    assert!(matches!(apartment_type(), APTTYPE_STA | APTTYPE_MAINSTA));
                    assert_eq!(wide, target.as_slice());
                    result
                });
                assert_eq!(actual, expected);
                assert_eq!(apartment_type(), APTTYPE_MTA);
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn only_accepts_absolute_filesystem_paths() {
        for path in [
            r"C:\Program Files\FlickD.lnk",
            r"\\server\share\Folder",
            r"\\?\C:\Folder\app.exe",
        ] {
            assert!(filesystem_path(Path::new(path)), "{path}");
        }
        for path in [
            r"C:app.exe",
            r"\app.exe",
            "https://example.com",
            "explorer.exe .",
            r"\\.\COM1",
            r"C:\file.exe:stream",
        ] {
            assert!(launch_target(Path::new(path)).is_err(), "{path}");
        }
        assert!(wide_path(Path::new("C:\\x\0.lnk")).is_none());
    }

    #[test]
    fn does_not_classify_shortcuts_or_executables_as_commands() {
        assert!(!is_command_or_url_file(Path::new(
            r"C:\Start Menu\App.LNK"
        )));
        assert!(!is_command_or_url_file(Path::new(r"C:\Tools\App.EXE")));
        assert!(is_command_or_url_file(Path::new(r"C:\Tools\App.CMD. ")));
        assert!(is_command_or_url_file(Path::new(r"C:\Links\Site.URL")));
    }
}
