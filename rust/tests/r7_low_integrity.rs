//! Exercise the current Rust test process, not the user's running launcher.
#![cfg(windows)]

use flickd_preview::{
    platform::capture::{SaveErrorKind, SavePlan, SaveStage, encode_png},
    store::Store,
};
use image::{Rgba, RgbaImage};
use std::fs;

#[test]
fn current_process_integrity_and_png_retry_in_temporary_directories() {
    let low = Store::is_low_integrity().expect("query this test process's integrity");
    eprintln!("R7 test process below Medium integrity: {low}");

    let temp = tempfile::tempdir().unwrap();
    let pictures = temp.path().join("synthetic Pictures");
    let alternate = temp.path().join("alternate");
    fs::create_dir(&pictures).unwrap();
    fs::create_dir(&alternate).unwrap();
    let occupied = pictures.join("截图.png");
    fs::write(&occupied, b"do not overwrite").unwrap();

    let image = RgbaImage::from_fn(3, 2, |x, y| Rgba([x as u8, y as u8, 88, 255]));
    let png = encode_png(&image).unwrap();
    // Explicit mode avoids any real known folders or screenshot history. A
    // filename collision is deterministic under both Medium and Low tokens;
    // this is not an attempted write to a Windows-protected user folder.
    let plan = SavePlan::explicit();
    let err = plan.save_encoded(&png, &occupied).unwrap_err();
    assert_eq!(
        (err.stage, err.kind),
        (SaveStage::Commit, SaveErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&occupied).unwrap(), b"do not overwrite");
    assert_eq!(fs::read_dir(&pictures).unwrap().count(), 1);

    let dest = alternate.join("截图");
    let expected = dest.with_extension("png");
    assert_eq!(plan.save_encoded(&png, &dest).unwrap(), expected);
    let saved = fs::read(&expected).unwrap();
    assert_eq!(saved.as_slice(), &png[..]);
    assert_eq!(image::load_from_memory(&saved).unwrap().into_rgba8(), image);
}
