//! Capture starts only from an explicit user command. No screen history or disk cache.
pub mod ocr;
pub mod pin;
mod save;
pub mod snip;

pub use save::{SaveError, SaveErrorKind, SavePlan, SaveStage, encode_png, save_png};
use image::RgbaImage;
use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND},
    System::{DataExchange::{OpenClipboard, EmptyClipboard, SetClipboardData, CloseClipboard},
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE}, Ole::{CF_DIB,CF_UNICODETEXT}},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { Copy, Save, Pin, Ocr, CopyText }

pub struct Shot {
    pub image: RgbaImage,
    pub x: i32,
    pub y: i32,
    pub action: Action,
}

// CF_DIB expects a BITMAPINFOHEADER, then bottom-up BGRX rows, not a BMP file.
fn dib(image: &RgbaImage) -> Result<Vec<u8>,String> {
    let (w,h) = image.dimensions();
    let len = image.as_raw().len();
    if len == 0 || len > 512 * 1024 * 1024 { return Err("截图尺寸超出范围".into()); }
    let mut data = vec![0u8;40+len];
    for (index,field) in [(0,40u32),(4,w),(8,h),(12,(32<<16)|1),(20,len as u32)] {
        data[index..index+4].copy_from_slice(&field.to_le_bytes());
    }
    let stride = w as usize * 4;
    for (row,source) in data[40..].chunks_exact_mut(stride).zip(image.as_raw().rchunks_exact(stride)) {
        for (out,p) in row.chunks_exact_mut(4).zip(source.chunks_exact(4)) {
            out.copy_from_slice(&[p[2],p[1],p[0],255]);
        }
    }
    Ok(data)
}

pub fn copy_image(image: &RgbaImage, owner: isize) -> Result<(),String> {
    copy_data(&dib(image)?,CF_DIB as u32,owner)
}

pub fn copy_text(text: &str, owner: isize) -> Result<(),String> {
    copy_text_with(text, |bytes| copy_data(bytes,CF_UNICODETEXT as u32,owner))
}

fn copy_text_with(text: &str, write: impl FnOnce(&[u8]) -> Result<(),String>) -> Result<(),String> {
    if text.is_empty() { return Err("没有可以复制的文字。".into()); }
    if text.contains('\0') { return Err("文字含有无法复制的空字符，请移除后重试。".into()); }
    // CF_UNICODETEXT requires CRLF and one terminating NUL. Preserve existing
    // CRLF while translating either form of a standalone line break.
    let mut units = text.encode_utf16().peekable();
    let mut bytes = Vec::new();
    while let Some(unit) = units.next() {
        match unit {
            13 => {
                if units.peek() == Some(&10) { units.next(); }
                bytes.extend_from_slice(&[13,0,10,0]);
            }
            10 => bytes.extend_from_slice(&[13,0,10,0]),
            _ => bytes.extend_from_slice(&unit.to_le_bytes()),
        }
    }
    bytes.extend_from_slice(&[0,0]);
    write(&bytes)
}

fn copy_data(data: &[u8], format: u32, owner: isize) -> Result<(),String> {
    if owner == 0 { return Err("复制需要有效的窗口".into()); }
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE,data.len());
        if memory.is_null() { return Err("没有足够的内存进行复制".into()); }
        let bytes = GlobalLock(memory);
        if bytes.is_null() { GlobalFree(memory); return Err("无法准备剪贴板数据".into()); }
        ptr::copy_nonoverlapping(data.as_ptr(),bytes.cast(),data.len());
        GlobalUnlock(memory);
        if OpenClipboard(owner as HWND) == 0 {
            GlobalFree(memory);
            return Err("剪贴板正在使用，请重试".into());
        }
        let ok = EmptyClipboard() != 0 && !SetClipboardData(format,memory).is_null();
        let error = io::Error::last_os_error();
        CloseClipboard();
        if !ok { GlobalFree(memory); return Err(format!("无法写入剪贴板：{error}")); }
        // Clipboard owns the HGLOBAL on success.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_clipboard_validates_input_normalizes_newlines_and_propagates_failure() {
        for text in ["", "before\0after"] {
            assert!(copy_text_with(text, |_| panic!("invalid text must not call the writer")).is_err());
        }
        let text = "中文😀\na\r\nb\rc";
        let expected: Vec<u8> = "中文😀\r\na\r\nb\r\nc\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(copy_text_with(text, |bytes| {
            assert_eq!(bytes, expected.as_slice());
            Err("clipboard busy".into())
        }), Err("clipboard busy".into()));
        assert!(copy_text_with(text, |bytes| { assert_eq!(bytes, expected.as_slice()); Ok(()) }).is_ok());
    }
    #[test]
    fn clipboard_dib_is_bottom_up_and_preserves_red_blue() {
        let image = RgbaImage::from_raw(1,2,vec![1,2,3,255,4,5,6,255]).unwrap();
        let bytes = dib(&image).unwrap();
        assert_eq!(&bytes[12..16], &[1,0,32,0]);
        assert_eq!(&bytes[40..], &[6,5,4,255,3,2,1,255]);
        assert!(dib(&RgbaImage::new(0,1)).is_err());
    }

    #[test]
    fn png_round_trip_never_overwrites_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("截图");
        let image = RgbaImage::from_pixel(11,13,image::Rgba([11,55,88,255]));
        save_png(&image,&path).unwrap();
        let png = path.with_extension("png");
        assert!(save_png(&RgbaImage::new(2,2),&png).is_err());
        assert_eq!(image::open(png).unwrap().to_rgba8(),image);
    }
}
