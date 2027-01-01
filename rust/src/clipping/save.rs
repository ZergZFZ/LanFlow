pub(super) mod dialog;

use dialog::{DialogError, SaveFormat, pick_save_path, visible_owner};
use flickd_preview::platform::capture::{self, SaveError, SaveErrorKind, SavePlan, SaveStage};
use gpui::BackgroundExecutor;
use image::RgbaImage;
use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    future::Future,
    path::{Path, PathBuf},
};
use windows::{
    Win32::UI::{
        Controls::{
            TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TD_ERROR_ICON, TDF_ALLOW_DIALOG_CANCELLATION,
            TaskDialogIndirect,
        },
        WindowsAndMessaging::{
            IDCANCEL, IDRETRY, MB_ICONERROR, MB_RETRYCANCEL, MB_SETFOREGROUND, MessageBoxW,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

thread_local! { static PENDING: Cell<bool> = const { Cell::new(false) }; }

pub(super) fn pending() -> bool {
    PENDING.get()
}

struct PendingSave;

impl PendingSave {
    fn enter() -> Self {
        assert!(!PENDING.replace(true), "only one screenshot save may be active");
        Self
    }
}

impl Drop for PendingSave {
    fn drop(&mut self) {
        PENDING.set(false);
    }
}

enum Failure<'a> {
    Picker(&'a DialogError),
    Save(&'a Path, &'a SaveError),
}

impl Failure<'_> {
    fn is_encoding(&self) -> bool {
        matches!(self, Self::Save(_, error) if error.stage == SaveStage::Encode)
    }
}

enum Payload {
    Image(RgbaImage),
    Png(Vec<u8>),
}

impl Payload {
    fn write(self, plan: &SavePlan, path: &Path) -> (Self, Result<(), SaveError>) {
        let png = match self {
            Self::Image(image) => match capture::encode_png(&image) {
                Ok(png) => png,
                Err(error) => return (Self::Image(image), Err(error)),
            },
            Self::Png(png) => png,
        };
        let result = plan.save_encoded(&png, path).map(|_| ());
        (Self::Png(png), result)
    }
}

/// One screenshot moves through this workflow; choose and recover are native
/// UI on the caller's STA, while attempting a write may yield to a worker.
async fn workflow<F>(
    mut payload: Payload,
    plan: &SavePlan,
    mut choose: impl FnMut(&Path, &OsStr) -> Result<Option<PathBuf>, DialogError>,
    mut recover: impl FnMut(Failure<'_>) -> Result<bool, String>,
    mut attempt: impl FnMut(Payload, PathBuf) -> F,
) -> Result<bool, String>
where
    F: Future<Output = (Payload, Result<(), SaveError>)>,
{
    let mut folder = plan.folder.clone();
    let mut name = OsString::from(plan.name.as_str());
    let mut retry_path = None;
    loop {
        let path = if let Some(path) = retry_path.take() {
            path
        } else {
            match choose(&folder, &name) {
                Ok(Some(path)) => path,
                Ok(None) => return Ok(false),
                Err(error) => {
                    if !recover(Failure::Picker(&error))? {
                        return Ok(false);
                    }
                    // Never silently switch a failed selection to some other
                    // output path. This only changes the next picker's start.
                    if !folder.as_os_str().is_empty() {
                        folder = plan.fallback.as_ref().filter(|p| p.as_path() != folder.as_path())
                            .cloned().unwrap_or_default();
                    }
                    continue;
                }
            }
        };
        let result;
        (payload, result) = attempt(payload, path.clone()).await;
        match result {
            Ok(()) => return Ok(true),
            Err(error) => {
                let failure = Failure::Save(&path, &error);
                let encoding = failure.is_encoding();
                if !recover(failure)? {
                    return Ok(false);
                }
                if encoding {
                    retry_path = Some(path);
                } else {
                    folder = if matches!(error.kind, SaveErrorKind::Permission | SaveErrorKind::InvalidPath | SaveErrorKind::DiskFull) {
                        plan.fallback.clone().unwrap_or_default()
                    } else {
                        path.parent().map(Path::to_path_buf).unwrap_or_default()
                    };
                    if let Some(file) = path.file_name() {
                        name = file.into();
                    }
                }
            }
        }
    }
}

fn retry(owner: isize, plan: &SavePlan, failure: Failure<'_>) -> Result<bool, String> {
    let (title, detail) = match &failure {
        Failure::Picker(error) => ("无法选择保存位置", error.to_string()),
        Failure::Save(path, error) => ("截图未保存", format!("{}\n{error}。", path.display())),
    };
    let hint = if failure.is_encoding() {
        "截图仍在内存中。可以重试编码，或取消保存。".to_owned()
    } else if plan.low_integrity {
        plan.fallback.as_ref().map_or_else(
            || "当前权限受限。请另选 Windows 允许写入的位置，或取消保存。".to_owned(),
            |path| format!("当前权限受限。可以选择截图目录：\n{}", path.display()),
        )
    } else {
        "截图仍在内存中。可以另选位置或文件名，或取消保存。".to_owned()
    };
    let detail = HSTRING::from(format!("{detail}\n\n{hint}"));
    let title = HSTRING::from(title);
    let action = if failure.is_encoding() { w!("重试编码") } else { w!("重新选择位置…") };
    let buttons = [
        TASKDIALOG_BUTTON { nButtonID: IDRETRY.0, pszButtonText: action },
        TASKDIALOG_BUTTON { nButtonID: IDCANCEL.0, pszButtonText: w!("取消保存") },
    ];
    let owner = visible_owner(owner);
    let mut config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner.unwrap_or_default(),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        pszWindowTitle: w!("FlickD · 另存截图"),
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(detail.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDRETRY.0,
        ..Default::default()
    };
    config.Anonymous1.pszMainIcon = TD_ERROR_ICON;
    let mut clicked = 0;
    if unsafe { TaskDialogIndirect(&config, Some(&mut clicked), None, None) }.is_ok() {
        match clicked {
            id if id == IDRETRY.0 => return Ok(true),
            id if id == IDCANCEL.0 => return Ok(false),
            _ => {}
        }
    }
    // The system message box remains available without themed Common Controls.
    let clicked = unsafe {
        MessageBoxW(owner, &detail, &title, MB_RETRYCANCEL | MB_ICONERROR | MB_SETFOREGROUND)
    };
    match clicked {
        IDRETRY => Ok(true),
        IDCANCEL => Ok(false),
        _ => Err("Windows 无法显示截图保存恢复提示。".into()),
    }
}

pub(super) async fn run(owner: isize, image: RgbaImage, remember: bool, executor: BackgroundExecutor) -> Result<bool, String> {
    let _pending = PendingSave::enter();
    let plan = executor.spawn(async move { SavePlan::prepare(remember) }).await;
    let plan = std::sync::Arc::new(plan);
    workflow(
        Payload::Image(image),
        &plan,
        |folder, name| pick_save_path(owner, folder, name, SaveFormat::Png),
        |failure| retry(owner, &plan, failure),
        |payload, path| {
            let plan = plan.clone();
            executor.spawn(async move { payload.write(&plan, &path) })
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, future::ready, task::{Context, Poll, Waker}};

    fn run_ready<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("mock workflow must not do async I/O"),
        }
    }

    #[test]
    fn picker_denial_and_write_errors_retry_the_same_annotated_png() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing").join("截图.png");
        let occupied = temp.path().join("已有.png");
        let fresh = temp.path().join("新截图.png");
        std::fs::write(&occupied, b"unchanged").unwrap();
        let mut image = RgbaImage::from_pixel(3, 2, image::Rgba([31, 41, 59, 255]));
        image.put_pixel(2, 1, image::Rgba([255, 51, 64, 255]));
        let mut expected = VecDeque::from([SaveErrorKind::InvalidPath, SaveErrorKind::AlreadyExists]);
        let denial = dialog::accepted_show(Err(windows::core::Error::from_hresult(
            windows::core::HRESULT(0x8007_0005u32 as i32),
        ))).unwrap_err();
        let mut picks = VecDeque::from([Err(denial), Ok(Some(missing)), Ok(Some(occupied.clone())), Ok(Some(fresh.clone()))]);
        let mut picker_denials = 0;
        let mut encode_attempts = 0;
        let mut png_pointer = None;
        let plan = SavePlan::explicit();
        let saved = run_ready(workflow(
            Payload::Image(image.clone()),
            &plan,
            |_, _| picks.pop_front().unwrap(),
            |failure| {
                match failure {
                    Failure::Picker(error) => { assert!(error.permission_denied()); picker_denials += 1; }
                    Failure::Save(_, error) => assert_eq!(Some(error.kind), expected.pop_front()),
                }
                Ok(true)
            },
            |payload, path| {
                if let Payload::Image(_) = &payload { encode_attempts += 1; }
                let (payload, result) = payload.write(&plan, &path);
                let Payload::Png(png) = &payload else { panic!("encoding should succeed") };
                assert_eq!(*png_pointer.get_or_insert(png.as_ptr()), png.as_ptr());
                ready((payload, result))
            },
        )).unwrap();
        assert!(saved);
        assert!(picks.is_empty() && expected.is_empty());
        assert_eq!(picker_denials, 1);
        assert_eq!(encode_attempts, 1);
        assert_eq!(std::fs::read(occupied).unwrap(), b"unchanged");
        assert_eq!(image::open(fresh).unwrap().to_rgba8(), image);
    }

    #[test]
    fn picker_cancel_never_encodes_writes_or_reports_a_failure() {
        assert!(!run_ready(workflow(
            Payload::Image(RgbaImage::new(1, 1)),
            &SavePlan::explicit(),
            |_, _| Ok(None),
            |_| panic!("cancel is not a failure"),
            |_, _| -> std::future::Ready<_> { panic!("must not attempt a write") },
        )).unwrap());
    }

    #[test]
    fn explicit_cancel_after_error_does_not_reopen_picker() {
        let plan = SavePlan::explicit();
        let denial = dialog::accepted_show(Err(windows::core::Error::from_hresult(
            windows::core::HRESULT(0x8007_0005u32 as i32),
        ))).unwrap_err();
        let mut denial = Some(denial);
        assert!(!run_ready(workflow(
            Payload::Image(RgbaImage::new(1, 1)),
            &plan,
            |_, _| Err(denial.take().expect("must not reopen picker")),
            |_| Ok(false),
            |_, _| -> std::future::Ready<_> { panic!("must not attempt a write") },
        )).unwrap());
    }

    #[test]
    fn retry_uses_fallback_then_clears_an_unavailable_start_folder() {
        let temp = tempfile::tempdir().unwrap();
        let mut plan = SavePlan::explicit();
        plan.folder = temp.path().join("unavailable-old-folder");
        let fallback = temp.path().join("unavailable-fallback");
        plan.fallback = Some(fallback.clone());
        let mut folders = VecDeque::from([plan.folder.clone(), fallback, PathBuf::new()]);
        assert!(!run_ready(workflow(
            Payload::Image(RgbaImage::new(1, 1)),
            &plan,
            |folder, _| {
                assert_eq!(folder, folders.pop_front().unwrap().as_path());
                if folders.is_empty() { return Ok(None); }
                Err(dialog::accepted_show(Err(windows::core::Error::from_hresult(
                    windows::core::HRESULT(0x8007_0005u32 as i32),
                ))).unwrap_err())
            },
            |_| Ok(true),
            |_, _| -> std::future::Ready<_> { panic!("must not attempt a write") },
        )).unwrap());
        assert!(folders.is_empty());
    }

    #[test]
    fn screenshot_exit_guard_is_scoped_to_the_save() {
        assert!(!pending());
        {
            let _pending = PendingSave::enter();
            assert!(pending());
        }
        assert!(!pending());
    }
}
