use std::{ffi::OsStr, io, mem::size_of_val, os::windows::ffi::OsStrExt, ptr};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
            REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
            RegSetValueExW,
        },
    },
    core::{PCWSTR, w},
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("FlickD Rust");
// Run command lines are limited to 260 characters, plus the REG_SZ terminator.
const CAPACITY: usize = 261;

fn command(exe: &OsStr) -> Result<Vec<u16>, String> {
    let mut text = vec![b'"' as u16];
    text.extend(exe.encode_wide());
    if text.len() == 1 || text[1..].contains(&0) || text[1..].contains(&(b'"' as u16)) {
        return Err("启动程序路径无效".into());
    }
    text.extend("\" --autostart\0".encode_utf16());
    if text.len() > CAPACITY {
        return Err("启动命令超过 Windows Run 的 260 字符限制".into());
    }
    Ok(text)
}

fn current_command() -> Result<Vec<u16>, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
    command(exe.as_os_str())
}

struct RunKey(HKEY);

impl Drop for RunKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn check(status: u32) -> Result<(), String> {
    match status {
        ERROR_SUCCESS => Ok(()),
        _ => Err(format!("访问登录启动项失败：{}", io::Error::from_raw_os_error(status as i32))),
    }
}

impl RunKey {
    // Queries and disabling never create a missing key.
    fn open(change: Option<bool>) -> Result<Option<Self>, String> {
        let mut key = ptr::null_mut();
        let mut access = KEY_QUERY_VALUE;
        if change.is_some() {
            access |= KEY_SET_VALUE;
        }
        let status = unsafe {
            if change == Some(true) {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER, RUN, 0, ptr::null(), REG_OPTION_NON_VOLATILE,
                    access, ptr::null(), &mut key, ptr::null_mut(),
                )
            } else {
                RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, access, &mut key)
            }
        };
        if status == ERROR_FILE_NOT_FOUND && change != Some(true) {
            return Ok(None);
        }
        check(status)?;
        Ok(Some(Self(key)))
    }

    fn matches(&self, expected: &[u16]) -> Result<bool, String> {
        let mut data = [0u16; CAPACITY];
        let mut bytes = size_of_val(&data) as u32;
        let mut kind = 0;
        let status = unsafe {
            RegQueryValueExW(
                self.0, NAME, ptr::null(), &mut kind, data.as_mut_ptr().cast(), &mut bytes,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND => return Ok(false),
            ERROR_MORE_DATA => return Err(CONFLICT.into()),
            _ => check(status)?,
        }
        verify(kind, bytes, &data, expected)?;
        Ok(true)
    }
}

const CONFLICT: &str = "同名登录启动项不属于当前程序，未作更改";

fn verify(kind: u32, bytes: u32, data: &[u16], expected: &[u16]) -> Result<(), String> {
    if kind != REG_SZ || bytes as usize != size_of_val(expected) || !data.starts_with(expected) {
        return Err(CONFLICT.into());
    }
    Ok(())
}

/// Reports our exact Run registration, not Task Manager or group policy overrides.
pub fn startup_enabled() -> bool {
    startup_status().unwrap_or(false)
}

/// Read the exact Run registration; an unreadable or conflicting entry is not absent.
pub fn startup_status() -> Result<bool, String> {
    let cmd = current_command()?;
    match RunKey::open(None)? {
        Some(key) => key.matches(&cmd),
        None => Ok(false),
    }
}

/// Only call in response to an explicit user preference change.
pub fn set_startup(enable: bool) -> Result<(), String> {
    let cmd = current_command()?;
    let Some(key) = RunKey::open(Some(enable))? else {
        return Ok(());
    };
    if key.matches(&cmd)? == enable {
        return Ok(());
    }
    let status = unsafe {
        if enable {
            RegSetValueExW(
                key.0, NAME, 0, REG_SZ, cmd.as_ptr().cast(), size_of_val(cmd.as_slice()) as u32,
            )
        } else {
            RegDeleteValueW(key.0, NAME)
        }
    };
    check(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_unicode_path_and_terminates_reg_sz() {
        let cmd = command(OsStr::new(r"C:\应用 程序\FlickD.exe")).unwrap();
        assert_eq!(String::from_utf16(&cmd).unwrap(), "\"C:\\应用 程序\\FlickD.exe\" --autostart\0");
        assert!(command(OsStr::new("bad\0path")).is_err());
        assert!(command(OsStr::new("bad\"path")).is_err());
        assert!(command(OsStr::new(&"x".repeat(260))).is_err());
    }

    #[test]
    fn rejects_foreign_malformed_or_extended_registrations() {
        let cmd = command(OsStr::new(r"C:\Rust.exe")).unwrap();
        let other = command(OsStr::new(r"C:\Else.exe")).unwrap();
        let bytes = size_of_val(cmd.as_slice()) as u32;
        assert!(verify(REG_SZ, bytes, &cmd, &cmd).is_ok());
        assert!(verify(REG_SZ, bytes, &other, &cmd).is_err());
        assert!(verify(REG_SZ, bytes + 2, &cmd, &cmd).is_err());
        assert!(verify(REG_SZ, bytes - 1, &cmd, &cmd).is_err());
        assert!(verify(0, bytes, &cmd, &cmd).is_err());
    }
}
