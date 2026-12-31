#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod launcher;
mod panel;

use flickd_preview::workspace::Workspace;
use gpui::{prelude::*, *};
use gpui_component::{Root, Theme, ThemeMode};
use std::{path::PathBuf, sync::Arc};

#[derive(Default)]
struct Options {
    demo: Option<usize>,
    config: Option<PathBuf>,
    light: bool,
    smoke: bool,
    reduced_motion: bool,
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
                Some("--no-motion") => opt.reduced_motion = true,
                _ => return Err("参数：--demo 1000 | --config <可信配置路径> | --light | --no-motion | --smoke"),
            }
        }
        if opt.config.is_some() && (opt.demo.is_some() || opt.smoke) {
            return Err("演示或测试模式不能指定配置文件");
        }
        if opt.smoke { opt.demo = Some(1000); }
        Ok(opt)
    }

    fn workspace(&self) -> Workspace {
        if self.smoke || self.demo.is_some() {
            return Workspace::demo(self.demo.unwrap_or(1000));
        }
        match Workspace::load(self.config.as_deref()) {
            Ok(data) if !data.items.is_empty() => data,
            result => {
                let mut data = Workspace::demo(22);
                data.notice = match result {
                    Err(error) if self.config.is_some() => format!("演示模式 · {error}"),
                    Err(_) => "演示模式 · 未能读取本机工作区".into(),
                    Ok(_) => "演示模式 · 本机工作区为空".into(),
                };
                data
            }
        }
    }
}

fn main() {
    let options = Options::parse().unwrap_or_else(|msg| { eprintln!("{msg}"); std::process::exit(2) });
    let data = Arc::new(options.workspace());
    Application::new().run(move |cx| {
        gpui_component::init(cx);
        gpui_component::set_locale("zh-CN");
        Theme::change(if options.light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
        let bounds = Bounds::centered(None, size(px(880.), px(596.)), cx);
        let opts = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("FlickD · 轻启 3.0 Preview".into()), appears_transparent: true, ..Default::default() }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(640.), px(440.))),
            focus: !options.smoke,
            ..Default::default()
        };
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.open_window(opts, |window, cx| {
            let view = cx.new(|cx| launcher::Launcher::new(data, &options, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        }).expect("无法创建 FlickD 预览窗口");
    });
}
