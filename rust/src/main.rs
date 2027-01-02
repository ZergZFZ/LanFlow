#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backup;
mod clipping;
mod disclosure;
mod editor;
mod import;
mod launcher;
mod organizer;
mod panel;
mod prefs;
mod search;
mod session;
mod settings;
mod transfer;
mod ui;
mod update;

use session::Session;
use gpui::{prelude::*, *};
use gpui_component::Root;
use std::path::PathBuf;

const INITIAL_SIZE: (f32,f32) = (880.,596.);

#[derive(Default)]
struct Options {
    demo: Option<usize>,
    config: Option<PathBuf>,
    light: bool,
    smoke: bool,
    smoke_tray: bool,
    reduced_motion: bool,
    autostart: bool,
}

impl Options {
    fn parse() -> Result<Self, &'static str> {
        let mut args = std::env::args_os().skip(1);
        let mut opt = Self::default();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--demo") => opt.demo = Some(args.next().and_then(|s| s.to_str()?.parse().ok())
                    .filter(|n| (1..=100_000).contains(n)).ok_or("--demo 需指定 1 到 100000 之间的项目数")?),
                Some("--config") => opt.config = Some(args.next().ok_or("--config 需指定路径")?.into()),
                Some("--light") => opt.light = true,
                Some("--smoke") => opt.smoke = true,
                Some("--smoke-tray") => { opt.smoke_tray = true; opt.smoke = true; opt.autostart = true; }
                Some("--no-motion") => opt.reduced_motion = true,
                Some("--autostart") => opt.autostart = true,
                _ => return Err("参数：--demo 1000 | --config <可信配置路径> | --light | --no-motion | --smoke"),
            }
        }
        if opt.config.is_some() && (opt.demo.is_some() || opt.smoke) {
            return Err("演示或测试模式不能指定配置文件");
        }
        if opt.smoke { opt.demo = Some(1000); }
        Ok(opt)
    }

}

fn main() {
    let options = Options::parse().unwrap_or_else(|msg| { eprintln!("{msg}"); std::process::exit(2) });
    let Some(shell) = launcher::Shell::start(&options) else { return; };
    let show = !options.autostart || !shell.has_tray();
    let session = Session::open(&options);
    Application::new().run(move |cx| {
        gpui_component::init(cx);
        gpui_component::set_locale("zh-CN");
        let bounds = Bounds::centered(None, size(px(INITIAL_SIZE.0), px(INITIAL_SIZE.1)), cx);
        let opts = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some(concat!("FlickD · 轻启 ", env!("CARGO_PKG_VERSION")).into()), appears_transparent: true, ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(640.), px(440.))),
            show, focus: show && !options.smoke,
            ..Default::default()
        };
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() { cx.quit(); }
        }).detach();
        cx.open_window(opts, |window, cx| {
            let view = cx.new(|cx| launcher::Launcher::new(session, shell, &options, window, cx));
            let guard = view.downgrade();
            window.on_window_should_close(cx, move |win, cx| {
                guard.update(cx, |app, cx| app.should_close(win,cx)).unwrap_or(true)
            });
            cx.new(|cx| Root::new(view, window, cx))
        }).expect("无法创建 FlickD 预览窗口");
    });
}
