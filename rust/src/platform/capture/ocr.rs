//! Local Windows OCR. The caller supplies the pixels and owns the worker thread.

use image::{GrayImage, Luma, RgbaImage, imageops};
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

/// Blocks until recognition finishes. Call from an MTA or uninitialized worker, not the UI.
pub fn recognize(image: &RgbaImage) -> Result<String, String> {
    if image.width() == 0 || image.height() == 0 {
        return Err("图片为空，请重新选择截图区域。".into());
    }

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: this local guard never leaves the initializing thread.
            unsafe { RoUninitialize() };
        }
    }
    // SAFETY: balance both S_OK and S_FALSE, never an incompatible apartment error.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
        .map_err(|e| format!("无法初始化 Windows OCR 工作线程：{e}"))?;
    let _apartment = Apartment;

    let engines = OcrEngine::AvailableRecognizerLanguages().map_err(ocr_error)?;
    let mut languages = Vec::new();
    for i in 0..engines.Size().map_err(ocr_error)? {
        let language = engines.GetAt(i).map_err(ocr_error)?;
        let tag = language.LanguageTag().map_err(ocr_error)?.to_string();
        languages.push((priority(&tag), language));
    }
    languages.sort_by_key(|(rank, _)| *rank);
    // Try at most one model per target language. Use another installed language
    // only when neither target is available, not on every empty screenshot.
    languages.dedup_by_key(|(rank, _)| *rank);
    if languages.len() > 1 {
        languages.retain(|(rank, _)| *rank < 2);
    }
    if languages.is_empty() {
        return Err("未安装 Windows OCR 语言包。请在 Windows 设置的“语言和区域”中安装简体中文或英语的光学字符识别功能。".into());
    }

    let limit = OcrEngine::MaxImageDimension().map_err(ocr_error)?;
    let pixels = prepare(image, limit)?;
    let bitmap = to_bitmap(&pixels).map_err(ocr_error)?;
    let mut last_error = None;
    let mut recognized = false;
    for (_, language) in languages {
        let result = OcrEngine::TryCreateFromLanguage(&language)
            .and_then(|engine| read_lines(&engine, &bitmap));
        match result {
            Ok(text) if !text.is_empty() => return Ok(text),
            Ok(_) => recognized = true,
            Err(e) => last_error = Some(e),
        }
    }
    match last_error {
        Some(e) if !recognized => Err(ocr_error(e)),
        _ => Err("未识别到文字，请框选更清晰的文字区域后重试。".into()),
    }
}

fn ocr_error(error: windows::core::Error) -> String {
    format!("Windows 本地文字识别失败：{error}")
}

fn priority(tag: &str) -> u8 {
    let tag = tag.to_ascii_lowercase();
    if matches!(tag.as_str(), "zh-cn" | "zh-sg" | "zh-hans") || tag.starts_with("zh-hans-") {
        0
    } else if tag == "en" || tag.starts_with("en-") {
        1
    } else {
        2
    }
}

fn prepare(image: &RgbaImage, limit: u32) -> Result<GrayImage, String> {
    const MIN_SIDE: u32 = 40;
    if limit < MIN_SIDE {
        return Err("Windows OCR 返回的图片尺寸限制无效。".into());
    }
    let (w, h) = image.dimensions();
    let gray = GrayImage::from_fn(w, h, |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0.map(u32::from);
        // Composite straight RGBA onto white before filtering to avoid transparent fringes.
        let luma = (77 * r + 150 * g + 29 * b + 128) >> 8;
        Luma([(255 - ((255 - luma) * a + 127) / 255) as u8])
    });
    let preferred: f64 = if w.min(h) < 100 || w.max(h) < 800 {
        2.0
    } else {
        1.0
    };
    let scale = preferred.min(f64::from(limit) / f64::from(w.max(h)));
    let scaled = |n: u32| (f64::from(n) * scale).round().max(1.0) as u32;
    let (width, height) = (scaled(w), scaled(h));
    let resized = if (width, height) == (w, h) {
        gray
    } else {
        imageops::resize(&gray, width, height, imageops::FilterType::Triangle)
    };
    // Very thin crops may hit the maximum long edge before the short edge is usable.
    if width >= MIN_SIDE && height >= MIN_SIDE {
        return Ok(resized);
    }
    let mut padded = GrayImage::from_pixel(width.max(MIN_SIDE), height.max(MIN_SIDE), Luma([255]));
    let x = i64::from((padded.width() - width) / 2);
    let y = i64::from((padded.height() - height) / 2);
    imageops::replace(&mut padded, &resized, x, y);
    Ok(padded)
}

fn to_bitmap(pixels: &GrayImage) -> windows::core::Result<SoftwareBitmap> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(pixels.as_raw())?;
    SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Gray8,
        pixels.width() as i32,
        pixels.height() as i32,
    )
}

fn read_lines(engine: &OcrEngine, bitmap: &SoftwareBitmap) -> windows::core::Result<String> {
    let lines = engine.RecognizeAsync(bitmap)?.get()?.Lines()?;
    let mut text = Vec::new();
    for i in 0..lines.Size()? {
        let line = lines.GetAt(i)?.Text()?.to_string();
        if !line.trim().is_empty() {
            text.push(line);
        }
    }
    Ok(text.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn prefers_simplified_chinese_then_english() {
        for tag in ["zh-CN", "zh-Hans", "zh-Hans-CN", "zh-SG"] {
            assert!(priority(tag) < priority("en-US"));
        }
        assert!(priority("en-GB") < priority("zh-Hant-TW"));
    }

    #[test]
    fn rejects_empty_images_before_initializing_winrt() {
        assert!(recognize(&RgbaImage::new(0, 1)).unwrap_err().contains("图片为空"));
    }

    #[test]
    fn scales_and_pads_without_stretching() {
        for (w, h, expected) in [(80, 24, (160, 48)), (640, 160, (320, 80)), (640, 2, (320, 40))] {
            let pixels = prepare(&RgbaImage::new(w, h), 320).unwrap();
            assert_eq!(pixels.dimensions(), expected);
        }
    }

    #[test]
    fn uses_rgba_order_and_blends_onto_white() {
        let mut image = RgbaImage::new(40, 40);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([0, 0, 255, 255]));
        image.put_pixel(2, 0, Rgba([0, 0, 0, 128]));
        assert_eq!(&prepare(&image, 40).unwrap().as_raw()[..4], &[77, 29, 127, 255]);
    }

    #[test]
    #[ignore = "requires Windows with a local OCR language pack supporting English"]
    fn recognizes_synthetic_hello() {
        // Five-column glyphs, most significant bit on the left. No display or file access.
        let h = [17, 17, 17, 31, 17, 17, 17];
        let e = [31, 16, 16, 30, 16, 16, 31];
        let l = [16, 16, 16, 16, 16, 16, 31];
        let o = [14, 17, 17, 17, 17, 17, 14];
        let mut image = RgbaImage::from_pixel(300, 120, Rgba([255; 4]));
        for (index, glyph) in [h, e, l, l, o].into_iter().enumerate() {
            for (row, bits) in glyph.into_iter().enumerate() {
                for x in 0..40 {
                    if bits & (16 >> (x / 8)) != 0 {
                        for y in 0..8 {
                            let px = 34 + index as u32 * 48 + x;
                            let py = 32 + row as u32 * 8 + y;
                            image.put_pixel(px, py, Rgba([0, 0, 0, 255]));
                        }
                    }
                }
            }
        }
        let text = recognize(&image).unwrap();
        let compact: String = text.split_whitespace().collect();
        assert_eq!(compact.to_ascii_uppercase(), "HELLO");
    }
}
