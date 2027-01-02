//! Opt in on an unlocked Windows desktop with a working graphics device.
use std::{process::Command, time::{Duration, Instant}};

#[test]
#[ignore = "opens a GPUI window briefly; requires an interactive Windows session"]
fn smoke_preview() {
    run(&["--smoke"], false);
    run(&["--smoke", "--light", "--no-motion"], false);
    run(&["--smoke-tray"], false);
}

#[test]
#[ignore = "opt-in screenshot review; set FLICKD_SMOKE_VISUAL to an absolute marker path"]
fn visual_review() {
    assert!(std::env::var_os("FLICKD_SMOKE_VISUAL").is_some());
    run(&["--smoke", "--light", "--no-motion"], true);
}

fn run(args: &[&str], visual: bool) {
    let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_flickd-preview"));
    command.env("TMP", dir.path()).env("TEMP", dir.path()).args(args);
    if !visual {
        command.env_remove("FLICKD_SMOKE_VISUAL").env_remove("FLICKD_SMOKE_VISUAL_STAGES");
    }
    let mut app = command.spawn().unwrap();
    let limit = if visual { 390 } else { 40 };
    let start = Instant::now();
    loop {
        if let Some(status) = app.try_wait().unwrap() {
            assert!(status.success(), "preview failed: {status}");
            return;
        }
        if start.elapsed() > Duration::from_secs(limit) {
            let _ = app.kill();
            let _ = app.wait();
            panic!("preview failed to finish within {limit} seconds");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
