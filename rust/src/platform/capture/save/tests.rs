use super::*;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;

const NORMAL: &str = "FlickD-Rust/capture-save-location.txt";
const LOW: &str = "FlickD-Rust/capture-save-location-low.txt";

fn shots() -> Vec<u8> { encode_png(&RgbaImage::from_pixel(2, 3, image::Rgba([12, 34, 56, 255]))).unwrap() }

#[test]
fn screenshot_name_uses_local_24_hour_time_to_the_second() {
    let mut time = SYSTEMTIME { wYear: 2027, wMonth: 1, wDay: 1, wHour: 9, wMinute: 22,
        wSecond: 33, wMilliseconds: 987, wDayOfWeek: 5 };
    assert_eq!(png_name(&time), "FlickD-20270101-092233-.png");
    time.wHour = 23;
    time.wMinute = 0;
    time.wSecond = 4;
    assert_eq!(png_name(&time), "FlickD-20270101-230004-.png");
}

#[test]
fn read_only_default_uses_system_pictures_when_requested_by_qa() {
    let plan = SavePlan::prepare(false);
    if !plan.low_integrity && let Some(path) = std::env::var_os("FLICKD_TEST_PICTURES") {
        assert_eq!(plan.folder, PathBuf::from(path));
    }
    assert!(plan.name.starts_with("FlickD-") && plan.name.ends_with("-.png"));
    assert_eq!(plan.name.len(), "FlickD-20270101-092233-.png".len());
}

#[test]
fn save_locations_are_separate_and_keep_only_the_last_successful_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pictures = root.join("Pictures");
    let roaming = root.join("Roaming");
    let low = root.join("LocalLow");
    let picked = root.join("选中的普通目录");
    for p in [&pictures, &roaming, &low, &picked] { fs::create_dir(p).unwrap(); }
    let png = shots();

    let normal = || SavePlan::for_locations(false, true, Some(&pictures), Some(&roaming));
    let restricted = || SavePlan::for_locations(true, true, Some(&low), Some(&low));
    assert_eq!(normal().folder, pictures);
    normal().save_encoded(&png, &picked.join("普通.PNG")).unwrap();
    assert_eq!(normal().folder, picked);

    let first_low = restricted();
    let preferred = low.join("FlickD-Rust/Screenshots");
    assert_eq!(first_low.folder, preferred);
    assert!(!low.join(LOW).exists());
    first_low.save_encoded(&png, &preferred.join("低权限.png")).unwrap();
    assert_eq!(restricted().folder, preferred);
    assert_eq!(normal().folder, picked);
    for (history, directory) in [(roaming.join(NORMAL), &picked), (low.join(LOW), &preferred)] {
        assert_eq!(fs::read_to_string(history).unwrap(), directory.to_str().unwrap());
    }
    assert!(!roaming.join(LOW).exists());
    assert!(!low.join(NORMAL).exists());

    // Also partition by document name, even if both known roots alias.
    let collision = SavePlan::for_locations(false, true, Some(&pictures), Some(&low));
    assert_eq!(collision.folder, pictures);
    let collision = SavePlan::for_locations(true, true, Some(&roaming), Some(&roaming));
    assert_eq!(collision.folder, roaming.join("FlickD-Rust/Screenshots"));
}

#[test]
fn missing_malformed_network_and_device_history_use_safe_fallback_without_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pictures = root.join("Pictures");
    fs::create_dir(&pictures).unwrap();
    let create = || SavePlan::for_locations(false, true, Some(&pictures), Some(root));
    let other = root.join("临时目录");
    fs::create_dir(&other).unwrap();
    create().save_encoded(&shots(), &other.join("file")).unwrap();
    fs::remove_dir_all(other).unwrap();
    assert_eq!(create().folder, pictures);
    for invalid in [b"relative".as_slice(), r"\\invalid.test\share".as_bytes(), r"\\.\NUL".as_bytes(),
        r"\\?\GLOBALROOT\Device\HarddiskVolume1".as_bytes(), b"C:\\bad\0suffix", b"\xff"] {
        let history = root.join(NORMAL);
        fs::write(&history, invalid).unwrap();
        assert_eq!(create().folder, pictures);
        assert_eq!(fs::read(&history).unwrap(), invalid);
    }
    fs::write(root.join(NORMAL), vec![b'a'; 128 * 1024 + 1]).unwrap();
    assert_eq!(create().folder, pictures);
}

#[test]
fn low_default_is_lazy_and_falls_back_when_children_are_unusable() {
    let tmp = tempfile::tempdir().unwrap();
    let low = tmp.path();
    let app = low.join("FlickD-Rust");
    let png_path = low.join("demo.png");
    let read_only = SavePlan::for_locations(true, false, Some(low), Some(low));
    assert_eq!(read_only.folder, low);
    assert!(!app.exists());
    read_only.save_encoded(&shots(), &png_path).unwrap();
    assert!(!app.exists());

    fs::write(&app, b"a third-party file").unwrap();
    let make = || SavePlan::for_locations(true, true, Some(low), Some(low));
    assert_eq!(make().folder, low);
    fs::remove_file(&app).unwrap();
    fs::create_dir(&app).unwrap();
    fs::write(app.join("Screenshots"), b"another file").unwrap();
    assert_eq!(make().folder, app);
    assert_eq!(fs::read(app.join("Screenshots")).unwrap(), b"another file");
}

#[test]
fn non_ascii_and_extension_round_trip_without_overwriting_or_updating_on_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let other = dir.join("另一处");
    fs::create_dir(&other).unwrap();
    let plan = SavePlan::for_locations(false, true, Some(dir), Some(dir));
    let png = shots();
    let saved = plan.save_encoded(&png, &dir.join("汉字 🎉")).unwrap();
    assert_eq!(saved, dir.join("汉字 🎉.png"));
    assert_eq!(image::open(&saved).unwrap().to_rgba8().dimensions(), (2, 3));
    let history = fs::read(dir.join(NORMAL)).unwrap();

    let same = other.join("已有.PNG");
    fs::write(&same, b"external").unwrap();
    let error = plan.save_encoded(&png, &same).unwrap_err();
    assert_eq!(error.stage, SaveStage::Commit);
    assert_eq!(error.kind, SaveErrorKind::AlreadyExists);
    assert_eq!(fs::read(same).unwrap(), b"external");
    assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    for filename in ["x.jpg", "x.", "NUL.png", "test:stream.png", "dir/"] {
        assert_eq!(plan.save_encoded(&png, &other.join(filename)).unwrap_err().kind, SaveErrorKind::InvalidPath);
    }
    let error = plan.save_encoded(&png, &other.join("missing/file.png")).unwrap_err();
    assert_eq!((error.stage, error.kind), (SaveStage::CreateTemp, SaveErrorKind::InvalidPath));
    let error = plan.save_encoded(b"", &other.join("bad.png")).unwrap_err();
    assert_eq!((error.stage, error.kind), (SaveStage::Encode, SaveErrorKind::Encoding));
    let error = plan.write(&other.join("partial.png"), |file| {
        file.write_all(b"partial").unwrap();
        Err(SaveError::io(SaveStage::Write, io::Error::from_raw_os_error(112)))
    }).unwrap_err();
    assert_eq!((error.stage, error.kind), (SaveStage::Write, SaveErrorKind::DiskFull));
    assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    assert_eq!(fs::read(dir.join(NORMAL)).unwrap(), history);
}

#[test]
fn third_party_history_lock_never_turns_a_successful_image_into_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let other = root.join("Another directory");
    fs::create_dir(&other).unwrap();
    let plan = SavePlan::for_locations(false, true, Some(root), Some(root));
    let png = shots();
    plan.save_encoded(&png, &root.join("initial")).unwrap();
    let history = root.join(NORMAL);
    let locked = OpenOptions::new().read(true).share_mode(0).open(&history).unwrap();
    let path = plan.save_encoded(&png, &other.join("image")).unwrap();
    assert_eq!(fs::read(path).unwrap(), png);
    drop(locked);
    assert_eq!(fs::read_to_string(history).unwrap(), root.to_str().unwrap());
}

#[test]
fn long_paths_use_a_same_directory_random_temp_and_delete_it_after_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = (0..4).fold(tmp.path().to_path_buf(), |p, i| p.join(format!("第{i}-{}", "节".repeat(75))));
    fs::create_dir_all(&dir).unwrap();
    let png = shots();
    let target = dir.join("图片.PNG");
    let a = png_temp(&verbatim_path(&dir)).unwrap();
    let b = png_temp(&verbatim_path(&dir)).unwrap();
    assert_ne!(a.path(), b.path());
    assert_eq!(a.path().parent().unwrap(), verbatim_path(&dir));
    drop((a, b));
    let plan = SavePlan::explicit();
    assert_eq!(plan.save_encoded(&png, &target).unwrap(), target);
    assert_eq!(plan.save_encoded(&png, &target).unwrap_err().kind, SaveErrorKind::AlreadyExists);
    assert_eq!(fs::read(target).unwrap(), png);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn raw_win32_errors_keep_the_phase_and_reason() {
    for (code, kind) in [(5, SaveErrorKind::Permission), (80, SaveErrorKind::AlreadyExists),
        (183, SaveErrorKind::AlreadyExists), (32, SaveErrorKind::Busy), (33, SaveErrorKind::Busy),
        (112, SaveErrorKind::DiskFull), (3, SaveErrorKind::InvalidPath), (123, SaveErrorKind::InvalidPath)] {
        let e = SaveError::io(SaveStage::Commit, io::Error::from_raw_os_error(code));
        assert_eq!((e.stage, e.kind), (SaveStage::Commit, kind));
    }
}

#[test]
fn reparse_directories_are_not_automatically_followed_when_symlinks_are_available() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let target = root.join("target");
    fs::create_dir(&target).unwrap();
    let app = root.join("FlickD-Rust");
    if let Err(e) = std::os::windows::fs::symlink_dir(&target, &app) {
        if matches!(e.raw_os_error(), Some(5 | 1314)) { eprintln!("symlink privilege unavailable; skipping: {e}"); return; }
        panic!("could not create isolated directory symlink: {e}");
    }
    let plan = SavePlan::for_locations(true, true, Some(root), Some(root));
    assert_eq!(plan.folder, root);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    let png = shots();
    let saved = plan.save_encoded(&png, &app.join("explicit.png")).unwrap();
    assert_eq!(fs::read(saved).unwrap(), png);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
#[ignore = "uses an auto-cleaned unique LocalLow sibling only when the running process is Low"]
fn real_low_token_creates_and_remembers_only_in_a_unique_locallow_sibling() {
    if !Store::is_low_integrity().unwrap() {
        eprintln!("process is not Low; skipping real LocalLow write");
        return;
    }
    let known = Store::known_folder(&FOLDERID_LocalAppDataLow).unwrap();
    let root = tempfile::Builder::new().prefix("FlickD-R7-save-").tempdir_in(known).unwrap();
    let plan = || SavePlan::for_locations(true, true, Some(root.path()), Some(root.path()));
    let preferred = root.path().join("FlickD-Rust/Screenshots");
    let prepared = plan();
    assert_eq!(prepared.folder, preferred);
    let png = shots();
    let saved = prepared.save_encoded(&png, &preferred.join("权限试验")).unwrap();
    assert_eq!(fs::read(&saved).unwrap(), png);
    let reloaded = plan();
    assert_eq!(reloaded.folder, preferred);
    assert_eq!(reloaded.save_encoded(&png, &saved).unwrap_err().kind, SaveErrorKind::AlreadyExists);
    let history = root.path().join(LOW);
    let current = fs::read(&history).unwrap();
    assert!(reloaded.save_encoded(&png, &root.path().join("missing/test.png")).is_err());
    assert_eq!(fs::read(history).unwrap(), current);
    assert_eq!(fs::read(saved).unwrap(), png);
    root.close().unwrap();
}
