use super::{filesystem_path, wide_path, ShellApartment};
use image::{ImageReader, Limits};
use std::{
    mem::{size_of, zeroed},
    path::Path,
    ptr, slice,
};
use windows::Win32::UI::{
    Controls::{IImageList, ILD_TRANSPARENT},
    Shell::{SHGetImageList, SHIL_EXTRALARGE, SHIL_JUMBO},
};
use windows_sys::Win32::{
    Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetObjectW,
        SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
    },
    UI::{
        Shell::{
            SHGetFileInfoW, SHGetStockIconInfo, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
            SHGFI_SMALLICON, SHGFI_SYSICONINDEX, SHGSI_ICON, SHGSI_LARGEICON, SHGSI_SMALLICON,
            SHGSI_SYSICONINDEX, SHSTOCKICONINFO, SIID_DOCNOASSOC, SIID_FOLDER,
        },
        WindowsAndMessaging::{DestroyIcon, DrawIconEx, GetIconInfo, DI_NORMAL, HICON, ICONINFO},
    },
};

mod pixels;

const MAX_ICON_SIZE: u32 = 256;
const MAX_CUSTOM_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Top-down, tightly packed BGRA8 pixels with straight (non-premultiplied) alpha.
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Load a custom raster icon, its filesystem item's Shell icon, or a generic
/// stock icon, in that order. Call this on a worker, not on the window thread.
pub fn load_icon(path: &Path, custom: Option<&Path>, size: u32) -> Option<Icon> {
    if size == 0 {
        return None;
    }
    let size = size.min(MAX_ICON_SIZE);
    if let Some(icon) = custom.and_then(|custom| custom_icon(custom, size)) {
        return Some(icon);
    }

    let _apartment = ShellApartment::enter().ok()?;
    let metadata = filesystem_path(path)
        .then(|| path.metadata().ok())
        .flatten();
    let icon = metadata
        .as_ref()
        .filter(|metadata| metadata.is_dir() || metadata.is_file())
        .and_then(|_| shell_icon(path, size));
    icon.or_else(|| stock_icon(metadata.is_some_and(|metadata| metadata.is_dir()), size))
        .map(|icon| pixels::fit(icon, size))
}

fn custom_icon(path: &Path, size: u32) -> Option<Icon> {
    if !filesystem_path(path) {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CUSTOM_FILE_BYTES {
        return None;
    }
    let mut reader = ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let mut bgra = image.into_raw();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(pixels::fit(Icon { width, height, bgra }, size))
}

fn shell_icon(path: &Path, size: u32) -> Option<Icon> {
    let wide = wide_path(path)?;
    let mut info: SHFILEINFOW = unsafe { zeroed() };
    let scale = if size <= 16 {
        SHGFI_SMALLICON
    } else {
        SHGFI_LARGEICON
    };
    let result = unsafe {
        SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_SYSICONINDEX | scale,
        )
    };
    let icon = OwnedIcon::new(info.hIcon);
    if result == 0 {
        None
    } else {
        best_icon(info.iIcon, icon, size)
    }
}

fn stock_icon(folder: bool, size: u32) -> Option<Icon> {
    let mut info: SHSTOCKICONINFO = unsafe { zeroed() };
    info.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
    let scale = if size <= 16 {
        SHGSI_SMALLICON
    } else {
        SHGSI_LARGEICON
    };
    let id = if folder { SIID_FOLDER } else { SIID_DOCNOASSOC };
    let flags = SHGSI_ICON | SHGSI_SYSICONINDEX | scale;
    let result = unsafe { SHGetStockIconInfo(id, flags, &mut info) };
    let icon = OwnedIcon::new(info.hIcon);
    if result < 0 {
        None
    } else {
        best_icon(info.iSysImageIndex, icon, size)
    }
}

fn best_icon(index: i32, fallback: Option<OwnedIcon>, size: u32) -> Option<Icon> {
    // The system image lists contain icons, never file-content thumbnails.
    // Keep the original SHGet* icon alive in case list access or drawing fails.
    if index >= 0 && size > 16 {
        if size > 48 && let Some(icon) = list_icon(index, SHIL_JUMBO).filter(pixels::usable_jumbo) {
            return Some(icon);
        }
        if let Some(icon) = list_icon(index, SHIL_EXTRALARGE) {
            return Some(icon);
        }
    }
    let icon = fallback?;
    let (width, height) = icon.dimensions().unwrap_or((size, size));
    render(&icon, width, height)
}

fn list_icon(index: i32, kind: u32) -> Option<Icon> {
    let list: IImageList = unsafe { SHGetImageList(kind as i32) }.ok()?;
    let (mut width, mut height) = (0, 0);
    unsafe { list.GetIconSize(&mut width, &mut height) }.ok()?;
    let handle = unsafe { list.GetIcon(index, ILD_TRANSPARENT.0) }.ok()?;
    let icon = OwnedIcon::new(handle.0)?;
    render(&icon, width as u32, height as u32)
}

struct OwnedIcon(HICON);

impl OwnedIcon {
    fn new(handle: HICON) -> Option<Self> {
        if handle.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        let mut info: ICONINFO = unsafe { zeroed() };
        if unsafe { GetIconInfo(self.0, &mut info) } == 0 {
            return None;
        }
        // GetIconInfo returns bitmap copies owned by the caller. A monochrome
        // icon has only a double-height bitmap holding both AND and XOR masks.
        let mask = OwnedBitmap(info.hbmMask);
        let color = (!info.hbmColor.is_null()).then(|| OwnedBitmap(info.hbmColor));
        let handle = color.as_ref().unwrap_or(&mask).0;
        let mut bitmap: BITMAP = unsafe { zeroed() };
        let len = size_of::<BITMAP>() as i32;
        if unsafe { GetObjectW(handle, len, ptr::from_mut(&mut bitmap).cast()) } != len {
            return None;
        }
        let rows = if color.is_some() { 1 } else { 2 };
        Some((bitmap.bmWidth as u32, bitmap.bmHeight as u32 / rows))
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe { DeleteDC(self.0) };
    }
}

struct OwnedBitmap(HBITMAP);

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}

fn render(icon: &OwnedIcon, width: u32, height: u32) -> Option<Icon> {
    // Draw at source resolution. GDI stretching a mask to the requested size
    // would bake staircase edges into both background passes.
    if width == 0 || height == 0 || width.max(height) > 512 {
        return None;
    }
    // Declaration order ensures the DC is destroyed before the bitmap, even
    // on a failed draw. The DIB buffer remains valid until bitmap destruction.
    let bitmap;
    let dc = MemoryDc(unsafe { CreateCompatibleDC(ptr::null_mut()) });
    if dc.0.is_null() {
        return None;
    }
    let mut info: BITMAPINFO = unsafe { zeroed() };
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width as i32;
    info.bmiHeader.biHeight = -(height as i32);
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let mut bits = ptr::null_mut();
    let handle = unsafe {
        CreateDIBSection(dc.0, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0)
    };
    if handle.is_null() {
        return None;
    }
    bitmap = OwnedBitmap(handle);
    if bits.is_null() || unsafe { SelectObject(dc.0, bitmap.0) }.is_null() {
        return None;
    }
    let len = width as usize * height as usize * 4;
    let draw = |background: u8| -> bool {
        // No Rust references to the DIB survive a GDI call. Flush after each
        // draw before accessing bits through the DIB's CPU pointer.
        unsafe {
            let pixels = slice::from_raw_parts_mut(bits.cast::<u8>(), len);
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.copy_from_slice(&[background, background, background, 255]);
            }
            let success = DrawIconEx(
                dc.0,
                0,
                0,
                icon.0,
                width as i32,
                height as i32,
                0,
                ptr::null_mut(),
                DI_NORMAL,
            );
            let flushed = GdiFlush();
            success != 0 && flushed != 0
        }
    };
    if !draw(0) {
        return None;
    }
    let mut bgra = unsafe { slice::from_raw_parts(bits.cast::<u8>(), len) }.to_vec();
    if !draw(255) {
        return None;
    }
    let white = unsafe { slice::from_raw_parts(bits.cast::<u8>(), len) };
    for (black, white) in bgra.chunks_exact_mut(4).zip(white.chunks_exact(4)) {
        let pixel = straight_pixel(black, white);
        black.copy_from_slice(&pixel);
    }
    bgra.chunks_exact(4)
        .any(|p| p[3] != 0)
        .then_some(Icon { width, height, bgra })
}

fn straight_pixel(black: &[u8], white: &[u8]) -> [u8; 4] {
    // GDI decides whether to use an alpha-blended color bitmap or a legacy
    // AND/XOR mask. The two rendered backgrounds reveal opacity (white minus
    // black), without relying on undefined alpha bytes in a GDI bitmap.
    if (0..3).any(|i| white[i] < black[i]) {
        // Monochrome XOR "invert destination" cannot be represented by BGRA.
        // Keep its appearance against black as an opaque pixel.
        return [black[0], black[1], black[2], 255];
    }
    let delta = (0..3)
        .map(|i| u16::from(white[i] - black[i]))
        .sum::<u16>();
    let alpha = 255 - (delta + 1) / 3;
    if alpha == 0 {
        return [0; 4];
    }
    let straight = |value: u8| ((u16::from(value) * 255 + alpha / 2) / alpha).min(255) as u8;
    [
        straight(black[0]),
        straight(black[1]),
        straight(black[2]),
        alpha as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconstructs_nonpremultiplied_alpha() {
        assert_eq!(
            straight_pixel(&[0, 0, 0, 0], &[255, 255, 255, 0]),
            [0, 0, 0, 0]
        );
        assert_eq!(
            straight_pixel(&[24, 127, 255, 0], &[24, 127, 255, 0]),
            [24, 127, 255, 255]
        );
        assert_eq!(
            straight_pixel(&[32, 64, 128, 0], &[159, 191, 255, 0]),
            [64, 128, 255, 128]
        );
        assert_eq!(
            straight_pixel(&[255, 255, 255, 0], &[0, 0, 0, 0]),
            [255, 255, 255, 255]
        );
    }

    #[test]
    fn rejects_zero_sized_requests() {
        assert!(load_icon(Path::new(""), None, 0).is_none());
    }
}
