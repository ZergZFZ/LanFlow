//! Opt in on an unlocked Windows desktop with a working graphics device.
use std::{process::Command, time::{Duration, Instant}};

#[test]
#[ignore = "opens a GPUI window briefly; requires an interactive Windows session"]
fn smoke_preview() {
    run(&["--smoke"]);
    run(&["--smoke", "--light", "--no-motion"]);
}

fn run(args: &[&str]) {
    let mut app = Command::new(env!("CARGO_BIN_EXE_flickd-preview"))
        .args(args).spawn().unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = app.try_wait().unwrap() {
            assert!(status.success(), "preview failed: {status}");
            return;
        }
        if start.elapsed() > Duration::from_secs(25) {
            let _ = app.kill();
            let _ = app.wait();
            panic!("preview failed to finish within 25 seconds");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
