//! Local Windows OCR. The caller supplies the pixels and owns the worker thread.

use image::{GrayImage, Luma, RgbaImage, imageops};
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

/// Coordinates in the original (unpadded) screenshot, normalized to 0..=1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct LineBounds {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Recognition {
    pub text: String,
    /// One entry per non-empty line. Missing geometry never discards good text.
    pub bounds: Vec<Option<LineBounds>>,
}

/// Blocks until recognition finishes. Call from an MTA or uninitialized worker, not the UI.
pub fn recognize(image: &RgbaImage) -> Result<String, String> {
    recognize_with_lines(image).map(|result| result.text)
}

/// Return only owned text and rectangles. No WinRT object leaves this worker.
pub fn recognize_with_lines(image: &RgbaImage) -> Result<Recognition, String> {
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
    let (pixels, content) = prepare(image, limit)?;
    let bitmap = to_bitmap(&pixels).map_err(ocr_error)?;
    let mut last_error = None;
    let mut recognized = false;
    for (_, language) in languages {
        let result = OcrEngine::TryCreateFromLanguage(&language)
            .and_then(|engine| read_lines(&engine, &bitmap, content));
        match result {
            Ok(result) if !result.text.is_empty() => return Ok(result),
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

#[derive(Clone, Copy)]
struct Content {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

fn prepare(image: &RgbaImage, limit: u32) -> Result<(GrayImage, Content), String> {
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
    let x = MIN_SIDE.saturating_sub(width) / 2;
    let y = MIN_SIDE.saturating_sub(height) / 2;
    let content = Content { x, y, width, height };
    if width >= MIN_SIDE && height >= MIN_SIDE {
        return Ok((resized, content));
    }
    let mut padded = GrayImage::from_pixel(width.max(MIN_SIDE), height.max(MIN_SIDE), Luma([255]));
    imageops::replace(&mut padded, &resized, i64::from(x), i64::from(y));
    Ok((padded, content))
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

fn line_bounds(words: impl Iterator<Item = windows::Foundation::Rect>, content: Content) -> Option<LineBounds> {
    let mut b = LineBounds { left: 1., top: 1., right: 0., bottom: 0. };
    let x = |v: f32| ((v - content.x as f32) / content.width as f32).clamp(0., 1.);
    let y = |v: f32| ((v - content.y as f32) / content.height as f32).clamp(0., 1.);
    for word in words {
        let left = x(word.X);
        let top = y(word.Y);
        let right = x(word.X + word.Width);
        let bottom = y(word.Y + word.Height);
        if left < right && top < bottom {
            b.left = b.left.min(left);
            b.top = b.top.min(top);
            b.right = b.right.max(right);
            b.bottom = b.bottom.max(bottom);
        }
    }
    (b.left < b.right && b.top < b.bottom).then_some(b)
}

fn read_lines(engine: &OcrEngine, bitmap: &SoftwareBitmap, content: Content) -> windows::core::Result<Recognition> {
    let lines = engine.RecognizeAsync(bitmap)?.get()?.Lines()?;
    let mut result = Recognition::default();
    for i in 0..lines.Size()? {
        let line = lines.GetAt(i)?;
        let text = line.Text()?.to_string();
        if text.trim().is_empty() { continue; }
        if !result.text.is_empty() {
            result.text.push('\n');
        }
        result.text.push_str(&text);
        let bounds = line.Words().ok().and_then(|words| {
            let rects = (0..words.Size().ok()?).filter_map(|j| words.GetAt(j).ok()?.BoundingRect().ok());
            line_bounds(rects, content)
        });
        result.bounds.push(bounds);
    }
    Ok(result)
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
            let (pixels, _) = prepare(&RgbaImage::new(w, h), 320).unwrap();
            assert_eq!(pixels.dimensions(), expected);
        }
    }

    #[test]
    fn uses_rgba_order_and_blends_onto_white() {
        let mut image = RgbaImage::new(40, 40);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([0, 0, 255, 255]));
        image.put_pixel(2, 0, Rgba([0, 0, 0, 128]));
        assert_eq!(&prepare(&image, 40).unwrap().0.as_raw()[..4], &[77, 29, 127, 255]);
    }

    #[test]
    fn review_rects_union_words_and_remove_ocr_padding() {
        use windows::Foundation::Rect;
        let (_, content) = prepare(&RgbaImage::new(640, 40), 320).unwrap();
        let words = [
            Rect { X: 80., Y: 15., Width: 30., Height: 6. },
            Rect { X: 180., Y: 19., Width: 60., Height: 14. },
        ];
        assert_eq!(line_bounds(words.into_iter(), content), Some(LineBounds {
            left: 0.25, top: 0.25, right: 0.75, bottom: 1.,
        }));
        let padding = Rect { X: 0., Y: 1., Width: 20., Height: 8. };
        assert_eq!(line_bounds([padding].into_iter(), content), None);
        assert_eq!(line_bounds(std::iter::empty(), content), None);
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
        let result = recognize_with_lines(&image).unwrap();
        assert_eq!(result.bounds.len(), result.text.lines().count());
        assert!(result.bounds.iter().flatten().any(|b| b.left < 0.5 && b.right > 0.5));
        let compact: String = result.text.split_whitespace().collect();
        assert_eq!(compact.to_ascii_uppercase(), "HELLO");
    }
}
