use std::{ffi::c_void, io, ptr::{null, null_mut}, time::Instant};
use windows_sys::{Win32::{Foundation::ERROR_INSUFFICIENT_BUFFER, Networking::WinHttp::*}, core::w};

const MAX_REDIRECTS: usize = 3;
const MAX_LOCATION: usize = 8192;
const MAX_OPERATION_MS: i32 = 8_000;
const HEADERS: usize = 32 * 1024;
pub(super) const TIMEOUT: &str = "连接或读取更新超时，请稍后重试或打开官方发布页。";
const SIZE: &str = "更新响应超过允许大小，未应用更新。";
const REDIRECT: &str = "更新地址重定向不受信任，请手动打开官方发布页。";

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Target {
    pub(super) host: &'static str,
    pub(super) path: String,
}

impl Target {
    pub(super) fn new(host: &'static str, path: String) -> Self { Self { host, path } }

    fn cdn(location: &str) -> Option<Self> {
        if location.len() > MAX_LOCATION || !location.bytes().all(|b| b.is_ascii_graphic())
            || location.contains(['\\', '#'])
        { return None; }
        let (authority, path) = location.strip_prefix("https://")?.split_once('/')?;
        let host = match authority {
            "release-assets.githubusercontent.com" => "release-assets.githubusercontent.com",
            "objects.githubusercontent.com" => "objects.githubusercontent.com",
            _ => return None,
        };
        if path.is_empty() || path.starts_with(['/', '?']) { return None; }
        Some(Self::new(host, format!("/{path}")))
    }
}

pub(super) enum Reply {
    Body(Vec<u8>),
    Redirect(String),
}

pub(super) trait Transport {
    fn get(&mut self, target: &Target, limit: usize, deadline: Instant) -> Result<Reply, String>;
}

pub(super) fn fetch(transport: &mut impl Transport, mut target: Target, limit: usize,
                    allow_cdn: bool, deadline: Instant) -> Result<Vec<u8>, String> {
    for redirects in 0..=MAX_REDIRECTS {
        remaining_ms(deadline)?;
        let reply = transport.get(&target, limit, deadline)?;
        remaining_ms(deadline)?;
        match reply {
            Reply::Body(bytes) if bytes.len() <= limit => return Ok(bytes),
            Reply::Body(_) => return Err(SIZE.into()),
            Reply::Redirect(location) if allow_cdn && redirects < MAX_REDIRECTS => {
                target = Target::cdn(&location).ok_or(REDIRECT)?;
            }
            Reply::Redirect(_) => return Err(REDIRECT.into()),
        }
    }
    Err(REDIRECT.into())
}

fn remaining_ms(deadline: Instant) -> Result<i32, String> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() { return Err(TIMEOUT.into()); }
    Ok(left.as_millis().clamp(1, MAX_OPERATION_MS as u128) as i32)
}

struct Handle(*mut c_void);

impl Handle {
    fn open(raw: *mut c_void) -> Result<Self, String> {
        if raw.is_null() { return Err(network_error()); }
        Ok(Self(raw))
    }

    fn option(&self, option: u32, value: u32) -> Result<(), String> {
        ok(unsafe { WinHttpSetOption(self.0, option, (&raw const value).cast(), size_of::<u32>() as u32) })
    }

    fn timeouts(&self, deadline: Instant) -> Result<(), String> {
        let ms = remaining_ms(deadline)?;
        ok(unsafe { WinHttpSetTimeouts(self.0, ms, ms, ms, ms) })
    }

    fn header(&self, name: u32, max_units: usize) -> Result<Option<String>, String> {
        let mut out = vec![0u16; max_units + 1];
        let mut len = (out.len() * size_of::<u16>()) as u32;
        let mut index = 0;
        let result = unsafe { WinHttpQueryHeaders(self.0, name, null(), out.as_mut_ptr().cast(), &mut len, &mut index) };
        if result == 0 {
            let error = io::Error::last_os_error().raw_os_error().unwrap_or_default() as u32;
            return match error {
                ERROR_WINHTTP_HEADER_NOT_FOUND => Ok(None),
                ERROR_INSUFFICIENT_BUFFER => Err("更新响应的标头过长。".into()),
                _ => Err(network_error_code(error)),
            };
        }
        // Reject ambiguous duplicates without trusting a combined header value.
        let mut next_unit = 0u16;
        let mut next_len = size_of::<u16>() as u32;
        let duplicate = unsafe { WinHttpQueryHeaders(self.0, name, null(), (&raw mut next_unit).cast(), &mut next_len, &mut index) };
        let next_error = io::Error::last_os_error().raw_os_error().unwrap_or_default() as u32;
        if duplicate != 0 || next_error != ERROR_WINHTTP_HEADER_NOT_FOUND {
            return Err("更新响应的标头不明确。".into());
        }
        if len as usize % size_of::<u16>() != 0 || len as usize / 2 > max_units {
            return Err("更新响应的标头无效。".into());
        }
        String::from_utf16(&out[..len as usize / 2]).map(Some).map_err(|_| "更新响应的标头无效。".into())
    }
}

impl Drop for Handle {
    fn drop(&mut self) { unsafe { WinHttpCloseHandle(self.0); } }
}

fn network_error_code(code: u32) -> String {
    if code == ERROR_WINHTTP_TIMEOUT { return TIMEOUT.into(); }
    // No redirect URL, signed query, server text, or local path is logged/shown.
    format!("无法通过 HTTPS 读取更新（Windows 错误 {code}），请稍后重试或打开官方发布页。")
}

fn network_error() -> String {
    network_error_code(io::Error::last_os_error().raw_os_error().unwrap_or_default() as u32)
}

fn ok(result: i32) -> Result<(), String> {
    if result == 0 { Err(network_error()) } else { Ok(()) }
}

pub(super) struct WinHttp;

impl Transport for WinHttp {
    fn get(&mut self, target: &Target, limit: usize, deadline: Instant) -> Result<Reply, String> {
        // Honor explicit Windows WinHTTP proxy settings, without WPAD/PAC
        // discovery or account credentials. Normal Windows certificate
        // validation remains enabled, including through a configured proxy.
        let session = Handle::open(unsafe {
            WinHttpOpen(w!("FlickD-Rust-Updater"), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, null(), null(), 0)
        })?;
        session.timeouts(deadline)?;
        session.option(WINHTTP_OPTION_MAX_RESPONSE_HEADER_SIZE, HEADERS as u32)?;
        let host: Vec<_> = target.host.encode_utf16().chain([0]).collect();
        let path: Vec<_> = target.path.encode_utf16().chain([0]).collect();
        let connection = Handle::open(unsafe { WinHttpConnect(session.0, host.as_ptr(), 443, 0) })?;
        let request = Handle::open(unsafe {
            WinHttpOpenRequest(connection.0, w!("GET"), path.as_ptr(), null(), null(), null(),
                WINHTTP_FLAG_SECURE | WINHTTP_FLAG_ESCAPE_DISABLE)
        })?;
        request.option(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_REDIRECTS
            | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION)?;
        request.option(WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH)?;
        request.timeouts(deadline)?;
        let headers = if target.host == "api.github.com" {
            w!("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n")
        } else {
            w!("Accept: application/octet-stream\r\n")
        };
        ok(unsafe { WinHttpSendRequest(request.0, headers, u32::MAX, null(), 0, 0, 0) })?;
        request.timeouts(deadline)?;
        ok(unsafe { WinHttpReceiveResponse(request.0, null_mut()) })?;
        remaining_ms(deadline)?;

        let mut code = 0u32;
        let mut len = size_of::<u32>() as u32;
        ok(unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(), (&raw mut code).cast(), &mut len, null_mut()) })?;
        match code {
            200 => {},
            301 | 302 | 303 | 307 | 308 => return request.header(WINHTTP_QUERY_LOCATION, MAX_LOCATION)?
                .map(Reply::Redirect).ok_or_else(|| REDIRECT.into()),
            403 | 429 => return Err("GitHub 拒绝或限制了请求，请稍后重试或打开官方发布页。".into()),
            _ => return Err(format!("读取更新失败（HTTP {code}），请稍后重试或打开官方发布页。")),
        }

        let declared = request.header(WINHTTP_QUERY_CONTENT_LENGTH, 20)?.map(|text| {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) { return Err(SIZE); }
            text.parse::<usize>().ok().filter(|&size| size <= limit).ok_or(SIZE)
        }).transpose()?;
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        loop {
            request.timeouts(deadline)?;
            let count = buffer.len().min(limit - bytes.len() + 1);
            let mut read = 0;
            ok(unsafe { WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), count as u32, &mut read) })?;
            remaining_ms(deadline)?;
            if read == 0 { break; }
            let needed = bytes.len() + read as usize;
            if needed > limit || declared.is_some_and(|size| needed > size) { return Err(SIZE.into()); }
            if needed > bytes.capacity() {
                let capacity = needed.max((bytes.capacity() * 2).min(limit));
                bytes.try_reserve_exact(capacity - bytes.len()).map_err(|_| "没有足够内存读取更新。")?;
            }
            bytes.extend_from_slice(&buffer[..read as usize]);
        }
        if declared.is_some_and(|size| size != bytes.len()) {
            return Err("更新响应不完整，请重试。".into());
        }
        Ok(Reply::Body(bytes))
    }
}
