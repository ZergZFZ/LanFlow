//! Offline documents and explicitly requested updates, scoped to a settings session.
use super::*;
use crate::{disclosure::Disclosure, update::{self, Release, Verified}};
use gpui_component::input::Input;
use std::{borrow::Cow, ops::Range, sync::{Arc, atomic::{AtomicBool, Ordering}}};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DOCS_PER_PAGE: usize = 4;
const TEXT_PAGE_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Request(u64);

enum Status<R, V> {
    Idle,
    Checking(Request),
    Current,
    Available(R),
    Downloading(Request, R),
    Verified(R, V),
    Installing(Request, R),
    Installed(Installed),
    Failed { reason: String, release: Option<R> },
}

struct Installed { version: String, target: String, backup: String }

struct Flow<R, V> {
    status: Status<R, V>,
    sequence: u64,
    closed: bool,
}

impl<R: Clone, V> Flow<R, V> {
    fn new() -> Self { Self { status: Status::Idle, sequence: 0, closed: false } }

    fn request(&mut self) -> Request {
        self.sequence += 1;
        Request(self.sequence)
    }

    fn busy(&self) -> bool {
        matches!(self.status, Status::Checking(_) | Status::Downloading(..) | Status::Installing(..))
    }

    fn can_check(&self) -> bool {
        !self.closed && !self.busy() && !matches!(self.status, Status::Installed(_))
    }

    fn start_check(&mut self) -> Option<Request> {
        if !self.can_check() { return None; }
        let ticket = self.request();
        self.status = Status::Checking(ticket);
        Some(ticket)
    }

    fn checked(&mut self, ticket: Request, result: Result<Option<R>, String>) -> bool {
        if self.closed || !matches!(self.status, Status::Checking(active) if active == ticket) { return false; }
        self.status = match result {
            Ok(Some(release)) => Status::Available(release),
            Ok(None) => Status::Current,
            Err(reason) => Status::Failed { reason, release: None },
        };
        true
    }

    fn downloadable(&self) -> Option<&R> {
        match &self.status {
            Status::Available(release) | Status::Failed { release: Some(release), .. } if !self.closed => Some(release),
            _ => None,
        }
    }

    fn start_download(&mut self) -> Option<(Request, R)> {
        let release = self.downloadable()?.clone();
        let ticket = self.request();
        self.status = Status::Downloading(ticket, release.clone());
        Some((ticket, release))
    }

    fn downloaded(&mut self, ticket: Request, result: Result<V, String>) -> bool {
        let Status::Downloading(active, release) = &self.status else { return false; };
        if self.closed || *active != ticket { return false; }
        let release = release.clone();
        self.status = match result {
            Ok(verified) => Status::Verified(release, verified),
            Err(reason) => Status::Failed { reason, release: Some(release) },
        };
        true
    }

    fn start_install(&mut self, confirmed: bool) -> Option<(Request, V)> {
        if self.closed || !confirmed || !matches!(self.status, Status::Verified(..)) { return None; }
        let Status::Verified(release, verified) = std::mem::replace(&mut self.status, Status::Idle) else { unreachable!() };
        let ticket = self.request();
        self.status = Status::Installing(ticket, release);
        Some((ticket, verified))
    }

    fn installed(&mut self, ticket: Request, result: Result<Installed, String>) -> bool {
        let Status::Installing(active, release) = &self.status else { return false; };
        if self.closed || *active != ticket { return false; }
        let release = release.clone();
        self.status = match result {
            Ok(installed) => Status::Installed(installed),
            Err(reason) => Status::Failed { reason, release: Some(release) },
        };
        true
    }

    fn close(&mut self) {
        self.closed = true;
        self.status = Status::Idle;
    }
}

// WinHTTP calls can take time to unwind after settings is closed. Keep one
// worker in flight across reopened windows without tying up the UI thread.
struct WorkerSlot;
static WORKER: AtomicBool = AtomicBool::new(false);
impl WorkerSlot {
    fn acquire() -> Option<Self> {
        WORKER.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self)
    }
}
impl Drop for WorkerSlot {
    fn drop(&mut self) { WORKER.store(false, Ordering::Release); }
}

enum Document {
    Loading,
    Text { text: Cow<'static, str>, pages: Vec<Range<usize>>, page: usize },
    Unavailable(&'static str),
}

enum Screen {
    Home,
    Documents,
    Reading { path: &'static str, from_index: bool, doc: Document },
    Confirm,
}

pub(super) struct About {
    screen: Screen,
    filter: Entity<InputState>,
    docs_page: usize,
    docs_ticket: u64,
    local: Option<String>,
    flow: Flow<Release, Arc<Verified>>,
    exported: Option<String>,
    export_stage: Option<ExportStage>,
    focus: FocusHandle,
    back: FocusHandle,
    open_index: FocusHandle,
    help: FocusHandle,
    release_notes: FocusHandle,
    apply_review: FocusHandle,
    row_focus: [FocusHandle; DOCS_PER_PAGE],
    home_focus: Option<FocusHandle>,
    document_return: Option<(FocusHandle, Point<Pixels>)>,
    _subscription: Subscription,
}

enum ExportStage { Choosing, Writing }

impl About {
    pub(super) fn new(win: &mut Window, cx: &mut Context<Launcher>) -> Self {
        let filter = cx.new(|cx| InputState::new(win, cx).placeholder("按名称筛选文档与许可"));
        let subscription = cx.subscribe(&filter, |app, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) && let Some(s) = &mut app.settings {
                s.about.docs_page = 0;
                cx.notify();
            }
        });
        Self {
            screen: Screen::Home, filter, docs_page: 0, docs_ticket: 0, local: None,
            flow: Flow::new(), exported: None, export_stage: None,
            focus: cx.focus_handle(), back: cx.focus_handle().tab_stop(true),
            open_index: cx.focus_handle().tab_stop(true), help: cx.focus_handle().tab_stop(true),
            release_notes: cx.focus_handle().tab_stop(true), apply_review: cx.focus_handle().tab_stop(true),
            row_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            home_focus: None, document_return: None, _subscription: subscription,
        }
    }

    pub(super) fn filter(&self) -> &Entity<InputState> { &self.filter }

    pub(super) fn leave_page(&mut self) {
        self.docs_ticket += 1;
        self.screen = Screen::Home;
        self.home_focus = None;
        self.document_return = None;
    }

    pub(super) fn close(&mut self) {
        self.leave_page();
        self.flow.close();
        self.export_stage = None;
    }

    pub(super) fn writing_export(&self) -> bool { matches!(self.export_stage, Some(ExportStage::Writing)) }
}

fn text_pages(text: &str) -> Vec<Range<usize>> {
    let mut pages = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = (start + TEXT_PAGE_BYTES).min(text.len());
        while !text.is_char_boundary(end) { end -= 1; }
        if end != text.len() && let Some(newline) = text.as_bytes()[start + TEXT_PAGE_BYTES / 2..end]
            .iter().rposition(|&byte| byte == b'\n') {
            end = start + TEXT_PAGE_BYTES / 2 + newline + 1;
        }
        pages.push(start..end);
        start = end;
    }
    if pages.is_empty() { pages.push(0..0); }
    pages
}

fn doc_name(path: &'static str) -> &'static str {
    match path {
        "README.md" => "使用说明",
        "RELEASE-NOTES.md" => "本版更新说明",
        "LICENSE" => "FlickD 许可证",
        "THIRD-PARTY.txt" => "第三方许可清单",
        "WINSHUN-NOTICE.txt" => "WinShun 版权说明",
        other => other,
    }
}

fn matches_filter(path: &'static str, query: &str) -> bool {
    path.to_ascii_lowercase().contains(query) || doc_name(path).to_ascii_lowercase().contains(query)
}

fn size_label(bytes: usize) -> String {
    if bytes >= 1024 * 1024 { format!("{:.1} MiB", bytes as f64 / (1024. * 1024.)) }
    else if bytes >= 1024 { format!("{:.1} KiB", bytes as f64 / 1024.) }
    else { format!("{bytes} B") }
}

impl Launcher {
    pub(crate) fn update_installing(&self) -> bool {
        self.settings.as_ref().is_some_and(|s| matches!(s.about.flow.status, Status::Installing(..)))
    }

    fn is_real_settings_session(&self) -> bool {
        // This existing shell helper reads only integration (not any screenshot
        // preference). Demo, custom-config and both smoke modes are not integrated.
        !self.smoke && self.remembers_screenshot_folder()
    }

    fn can_use_release_network(&self) -> bool {
        self.is_real_settings_session() && !VERSION.contains('-')
            && Disclosure::current().is_ok_and(Disclosure::is_release)
    }

    fn about_in(&mut self, handle: AnyWindowHandle) -> Option<&mut Settings> {
        self.settings.as_mut().filter(|s| s.window == handle && !s.about.flow.closed)
    }

    fn about_action(&mut self, win: &mut Window, cx: &mut Context<Self>) -> Option<&mut Settings> {
        if self.settings_busy() { return None; }
        let s = self.about_in(win.window_handle())?;
        if s.page != Page::About || s.composing(win, cx) { return None; }
        Some(s)
    }

    fn show_document_index(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.about_action(win, cx) else { return; };
        s.about.home_focus = Some(s.about.open_index.clone());
        s.about.screen = Screen::Documents;
        s.scroll.set_offset(point(px(0.), px(0.)));
        s.about.filter.update(cx, |state, cx| state.focus(win, cx));
        cx.notify();
    }

    fn open_about_document(&mut self, path: &'static str, win: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.about_action(win, cx) else { return; };
        let from_index = matches!(s.about.screen, Screen::Documents);
        if !from_index && !matches!(s.about.screen, Screen::Home) { return; }
        if from_index {
            s.about.document_return = win.focused(cx).map(|focus| (focus, s.scroll.offset()));
        } else {
            s.about.home_focus = Some(if path == "README.md" { s.about.help.clone() } else { s.about.release_notes.clone() });
        }
        s.about.docs_ticket += 1;
        let ticket = s.about.docs_ticket;
        let handle = s.window;
        s.about.screen = Screen::Reading { path, from_index, doc: Document::Loading };
        s.about.back.focus(win);
        s.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            Disclosure::current().and_then(|docs| docs.text(path)).map(|text| {
                let pages = text_pages(&text);
                Document::Text { text, pages, page: 0 }
            }).unwrap_or_else(Document::Unavailable)
        });
        cx.spawn_in(win, async move |app, cx| {
            let doc = task.await;
            let _ = app.update_in(cx, |app, _, cx| {
                let Some(s) = app.about_in(handle) else { return; };
                if s.about.docs_ticket == ticket && let Screen::Reading { doc: displayed, .. } = &mut s.about.screen {
                    *displayed = doc;
                    cx.notify();
                }
            });
        }).detach();
    }

    fn turn_documents(&mut self, forward: bool, win: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.about_action(win, cx) else { return; };
        if !matches!(s.about.screen, Screen::Documents) { return; }
        s.about.docs_page = if forward { s.about.docs_page + 1 } else { s.about.docs_page.saturating_sub(1) };
        s.about.filter.update(cx, |state, cx| state.focus(win, cx));
        s.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn turn_text(&mut self, forward: bool, win: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.about_action(win, cx) else { return; };
        let Screen::Reading { doc: Document::Text { pages, page, .. }, .. } = &mut s.about.screen else { return; };
        *page = if forward { (*page + 1).min(pages.len() - 1) } else { page.saturating_sub(1) };
        s.about.back.focus(win);
        s.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub(super) fn back_about(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.about_action(win, cx) else { return false; };
        let from_index = match s.about.screen {
            Screen::Home => return false,
            Screen::Reading { from_index, .. } => from_index,
            _ => false,
        };
        s.about.docs_ticket += 1;
        s.scroll.set_offset(point(px(0.), px(0.)));
        if from_index {
            s.about.screen = Screen::Documents;
            if let Some((focus, offset)) = s.about.document_return.take() {
                focus.focus(win);
                s.scroll.set_offset(offset);
            } else { s.about.filter.update(cx, |state, cx| state.focus(win, cx)); }
        } else {
            s.about.screen = Screen::Home;
            s.about.home_focus.take().unwrap_or_else(|| s.about.focus.clone()).focus(win);
        }
        cx.notify();
        true
    }

    pub(super) fn about_scroll(&self, action: &'static str, win: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &self.settings else { return; };
        if s.page != Page::About || s.about.filter.focus_handle(cx).is_focused(win) { return; }
        let scroll = &s.scroll;
        let max = scroll.max_offset().height;
        if max <= px(0.) { return; }
        let page = scroll.bounds().size.height * 0.85;
        let y = match action {
            "pageup" => scroll.offset().y + page,
            "pagedown" => scroll.offset().y - page,
            "home" => px(0.),
            "end" => -max,
            _ => return,
        }.clamp(-max, px(0.));
        scroll.set_offset(point(px(0.), y));
        win.refresh();
        cx.stop_propagation();
    }

    fn about_web(&mut self, url: &str, win: &mut Window, cx: &mut Context<Self>) {
        if !self.is_real_settings_session() || self.about_action(win, cx).is_none() { return; }
        cx.open_url(url);
    }

    fn check_release(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_use_release_network() { return; }
        let Some(s) = self.about_action(win, cx) else { return; };
        if !matches!(s.about.screen, Screen::Home) || !s.about.flow.can_check() || s.about.export_stage.is_some() { return; }
        let Some(slot) = WorkerSlot::acquire() else {
            s.about.local = Some("上一次请求尚未结束，请稍后重试。".into()); cx.notify(); return;
        };
        let ticket = s.about.flow.start_check().unwrap();
        let handle = s.window;
        s.about.local = None;
        s.about.exported = None;
        s.about.focus.focus(win);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let _slot = slot;
            update::check(VERSION)
        });
        cx.spawn_in(win, async move |app, cx| {
            let result = task.await;
            let _ = app.update_in(cx, |app, _, cx| {
                if let Some(s) = app.about_in(handle) && s.about.flow.checked(ticket, result) { cx.notify(); }
            });
        }).detach();
    }

    fn download_release(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_use_release_network() { return; }
        let Some(s) = self.about_action(win, cx) else { return; };
        if !matches!(s.about.screen, Screen::Home) || s.about.flow.downloadable().is_none() { return; }
        let Some(slot) = WorkerSlot::acquire() else {
            s.about.local = Some("上一次请求尚未结束，请稍后重试。".into()); cx.notify(); return;
        };
        let (ticket, release) = s.about.flow.start_download().unwrap();
        let handle = s.window;
        s.about.local = None;
        s.about.focus.focus(win);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let _slot = slot;
            update::download(&release).map(Arc::new)
        });
        cx.spawn_in(win, async move |app, cx| {
            let result = task.await;
            let _ = app.update_in(cx, |app, _, cx| {
                if let Some(s) = app.about_in(handle) && s.about.flow.downloaded(ticket, result) { cx.notify(); }
            });
        }).detach();
    }

    fn review_install(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_use_release_network() || !update::install::replacement_available() { return; }
        let Some(s) = self.about_action(win, cx) else { return; };
        if !matches!(s.about.screen, Screen::Home) || !matches!(s.about.flow.status, Status::Verified(..))
            || s.about.export_stage.is_some() { return; }
        s.about.home_focus = Some(s.about.apply_review.clone());
        s.about.screen = Screen::Confirm;
        s.scroll.set_offset(point(px(0.), px(0.)));
        s.about.back.focus(win);
        cx.notify();
    }

    fn apply_release(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_use_release_network() || !update::install::replacement_available() || self.screenshot_save_pending() { return; }
        let saved = (self.prefs.clone(), self.startup);
        let Some(s) = self.about_action(win, cx) else { return; };
        if !matches!(s.about.screen, Screen::Confirm) || (s.values(cx), s.startup) != saved { return; }
        let Some((ticket, verified)) = s.about.flow.start_install(true) else { return; };
        let handle = s.window;
        s.about.screen = Screen::Home;
        s.about.focus.focus(win);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            update::install::apply(&verified).map(|installed| Installed {
                version: verified.release().version(),
                target: installed.target.display().to_string(),
                backup: installed.backup.display().to_string(),
            }).map_err(|error| error.to_string())
        });
        cx.spawn_in(win, async move |app, cx| {
            let result = task.await;
            let _ = app.update_in(cx, |app, _, cx| {
                if let Some(s) = app.about_in(handle) && s.about.flow.installed(ticket, result) { cx.notify(); }
            });
        }).detach();
    }

    fn export_release(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_use_release_network() { return; }
        let screenshot = self.screenshot_save_pending();
        let Some(s) = self.about_action(win, cx) else { return; };
        if !matches!(s.about.flow.status, Status::Verified(..)) || !matches!(s.about.screen, Screen::Home)
            || s.about.export_stage.is_some() { return; }
        if screenshot {
            s.about.local = Some("截图仍在保存，请稍后再另存新版。".into());
            cx.notify();
            return;
        }
        s.about.export_stage = Some(ExportStage::Choosing);
        let handle = s.window;
        s.about.local = None;
        s.about.focus.focus(win);
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false,
            prompt: Some("选择保存已校验新版的文件夹".into()),
        });
        cx.notify();
        cx.spawn_in(win, async move |view, cx| {
            let result = result.await;
            let work = view.update_in(cx, |app, win, cx| {
                let blocked = app.settings_busy() || app.screenshot_save_pending();
                let s = app.about_in(handle)?;
                if !matches!(s.about.export_stage.take(), Some(ExportStage::Choosing)) { return None; }
                if blocked || s.page != Page::About || !matches!(s.about.screen, Screen::Home) {
                    cx.notify();
                    return None;
                }
                let folder = match result {
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.remove(0),
                    Ok(Ok(None)) => { cx.notify(); return None; }
                    _ => { s.about.local = Some("无法选择保存文件夹。".into()); cx.notify(); return None; }
                };
                let Status::Verified(_, verified) = &s.about.flow.status else { return None; };
                let payload = Arc::clone(verified);
                s.about.export_stage = Some(ExportStage::Writing);
                s.about.focus.focus(win);
                cx.notify();
                Some(cx.background_executor().spawn(async move {
                    update::install::save_verified(&payload, &folder).map(|path| path.display().to_string())
                        .map_err(|error| error.to_string())
                }))
            }).ok().flatten();
            let Some(work) = work else { return; };
            let result = work.await;
            let _ = view.update_in(cx, |app, _, cx| {
                let Some(s) = app.about_in(handle) else { return; };
                if !s.about.writing_export() { return; }
                s.about.export_stage = None;
                match result {
                    Ok(path) => s.about.exported = Some(path),
                    Err(error) => s.about.local = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }
}

fn section(c: Palette, title: &'static str) -> Div {
    div().flex().flex_col().min_w_0().gap_2().pb_4().border_b_1().border_color(c.line)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

fn plain(value: impl Into<SharedString>) -> Div {
    div().min_w_0().whitespace_normal().child(value.into())
}

impl Ui<'_, '_> {
    fn about_note(&self, text: impl Into<SharedString>) -> Div {
        plain(text).text_xs().line_height(rems(1.125)).text_color(self.c.soft)
    }

    fn about_button(&self, id: impl Into<ElementId>, caption: impl Into<SharedString>, enabled: bool) -> gpui_component::button::Button {
        command(id, caption, Tone::Outline, self.c, self.cx).tab_stop(true)
            .inactive(self.busy || !enabled)
    }

    fn about_external(&self, url: String, caption: &'static str, enabled: bool) -> Stateful<Div> {
        // The pinned Link renders no tab stop. Use the settings focusable element
        // with link styling and a guarded action for this known external URL.
        self.button("about-release-link").px_2().text_color(self.c.accent).text_decoration_1()
            .when(!enabled, |link| link.tab_stop(false).opacity(ui::DISABLED))
            .child(caption).on_click(self.cx.listener(move |app, _, win, cx| {
                if enabled { app.about_web(&url, win, cx); }
            }))
    }

    fn about_back(&self, caption: &'static str) -> Stateful<Div> {
        self.button("about-back").track_focus(&self.s.about.back).px_3().border_color(self.c.line)
            .child(caption).on_click(self.cx.listener(|app, _, win, cx| { app.back_about(win, cx); }))
    }

    fn about_focused_button(&self, id: &'static str, caption: &'static str, focus: &FocusHandle, enabled: bool) -> Stateful<Div> {
        self.button(id).px_3().border_color(self.c.line)
            .when(enabled && !self.busy, |button| button.track_focus(focus))
            .when(!enabled, |button| button.tab_stop(false).opacity(ui::DISABLED))
            .child(caption)
    }

    fn about_status(&self, app: &Launcher) -> Div {
        let about = &self.s.about;
        let can_use_network = app.can_use_release_network();
        let external = app.is_real_settings_session();
        let mut detail = div().flex().flex_col().gap_1();
        let mut offer = None;
        let mut verified = false;
        let text = match &about.flow.status {
            Status::Idle if !can_use_network => "此构建不使用应用内更新，可在官方发布页查看正式版本。".to_owned(),
            Status::Idle => "未检查更新。仅在你选择检查或下载时连接 GitHub。".to_owned(),
            Status::Checking(_) => "正在检查更新…".to_owned(),
            Status::Current => "没有可用的更新。".to_owned(),
            Status::Available(release) => {
                offer = Some(release);
                format!("可用版本 {} · {}", release.version(), size_label(release.size()))
            }
            Status::Downloading(_, release) => {
                offer = Some(release);
                format!("正在下载并验证 {} · {}…", release.version(), size_label(release.size()))
            }
            Status::Verified(release, _) => {
                offer = Some(release);
                verified = true;
                detail = detail.child(self.about_note("文件大小和 SHA-256 与官方发行信息相符，这不是代码签名验证。"));
                format!("{} · {} 已通过校验", release.version(), size_label(release.size()))
            }
            Status::Installing(_, release) => {
                offer = Some(release);
                detail = detail.child(self.about_note("请等待完成。此步骤不能取消，也不会自动重新启动。"));
                if !app.message.is_empty() { detail = detail.child(self.about_note(app.message.clone())); }
                format!("正在应用更新 {}…", release.version())
            }
            Status::Installed(Installed { version, target, backup }) => {
                detail = detail.child(self.about_note(format!("程序位置：{target}")))
                    .child(self.about_note(format!("旧版备份：{backup}")));
                format!("已替换为 {version}，当前仍运行旧版。请从托盘退出 FlickD，再从原位置重新打开。")
            }
            Status::Failed { reason, release } => {
                offer = release.as_ref();
                detail = detail.child(plain(reason.clone()).text_xs().text_color(self.c.danger))
                    .child(self.about_note("可以重试，或从官方发布页手动下载。"));
                "未能完成更新操作".to_owned()
            }
        };
        if let Some(message) = &about.local { detail = detail.child(self.about_note(message.clone()).text_color(self.c.danger)); }
        match about.export_stage {
            Some(ExportStage::Choosing) => detail = detail.child(self.about_note("请选择要保存到的文件夹。")),
            Some(ExportStage::Writing) => detail = detail.child(self.about_note("正在另存已校验的新版，不会替换或启动程序。请等待完成。")),
            None => {}
        }
        if let Some(path) = &about.exported {
            detail = detail.child(plain("已另存新版，未替换或启动程序。请从托盘退出 FlickD，再手动打开新文件。"))
                .child(self.about_note(format!("新版文件：{path}")));
        }
        let mut controls = div().flex().flex_wrap().items_center().gap_2()
            .child(self.about_button("about-check", "检查更新", can_use_network && about.flow.can_check() && about.export_stage.is_none())
                .on_click(self.cx.listener(|app, _, win, cx| app.check_release(win, cx))));
        if about.flow.downloadable().is_some() {
            controls = controls.child(self.about_button("about-download", "下载并验证", can_use_network)
                .on_click(self.cx.listener(|app, _, win, cx| app.download_release(win, cx))));
        }
        if verified {
            controls = controls.child(self.about_button("about-export", "另存新版…", can_use_network && about.export_stage.is_none())
                .on_click(self.cx.listener(|app, _, win, cx| app.export_release(win, cx))));
            if update::install::replacement_available() {
                controls = controls.child(self.about_focused_button("about-apply-review", "应用更新…", &about.apply_review,
                    can_use_network && about.export_stage.is_none())
                    .on_click(self.cx.listener(|app, _, win, cx| app.review_install(win, cx))));
            }
        }
        let url = offer.map_or_else(|| update::RELEASES_URL.to_owned(), Release::release_url);
        controls = controls.child(self.about_external(url, "官方发布页（浏览器）", external));
        section(self.c, "更新").child(plain(text)).child(detail).child(controls)
    }

    fn about_home(&self, app: &Launcher) -> Div {
        let docs = Disclosure::current();
        let mut actions = div().flex().flex_wrap().gap_2();
        if let Ok(docs) = docs {
            for path in ["README.md", "RELEASE-NOTES.md"] {
                if docs.entries().iter().any(|entry| entry.path == path) {
                    let focus = if path == "README.md" { &self.s.about.help } else { &self.s.about.release_notes };
                    actions = actions.child(self.about_focused_button(path, doc_name(path), focus, true)
                        .on_click(self.cx.listener(move |app, _, win, cx| app.open_about_document(path, win, cx))));
                }
            }
        }
        actions = actions.child(self.about_focused_button("about-docs", "离线文档与许可", &self.s.about.open_index, docs.is_ok())
            .on_click(self.cx.listener(|app, _, win, cx| app.show_document_index(win, cx))));
        let docs_hint = match docs {
            Ok(docs) if docs.is_release() => "本程序内置了这些文档，无需联网。",
            Ok(_) => "开发构建仅含基本说明和 FlickD 许可证。完整的第三方许可随正式版提供。",
            Err(reason) => reason,
        };
        div().flex().flex_col().gap_4()
            .child(div().flex().flex_col().gap_1()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("FlickD"))
                .child(self.about_note(format!("当前版本 {VERSION} · Windows x64"))))
            .child(self.about_status(app))
            .child(section(self.c, "文档与许可").child(self.about_note(docs_hint)).child(actions))
    }

    fn about_documents(&self) -> Div {
        let query = self.s.about.filter.read(self.cx).value().trim().to_ascii_lowercase();
        let docs = Disclosure::current().map(|docs| docs.entries()).unwrap_or_default();
        let matches: Vec<_> = docs.iter().filter(|entry| matches_filter(entry.path, &query)).collect();
        let total = matches.len();
        let pages = total.div_ceil(DOCS_PER_PAGE).max(1);
        let page = self.s.about.docs_page.min(pages - 1);
        let mut list = div().flex().flex_col();
        for (slot, entry) in matches.into_iter().skip(page * DOCS_PER_PAGE).take(DOCS_PER_PAGE).enumerate() {
            let path = entry.path;
            list = list.child(self.button((ElementId::from("about-doc"), path)).h_auto().min_h_8().w_full()
                .when(!self.busy, |row| row.track_focus(&self.s.about.row_focus[slot]))
                .justify_start().gap_2().px_2().py_2().border_color(self.c.line)
                .child(plain(doc_name(path)).flex_1())
                .child(self.about_note(size_label(entry.byte_len)).flex_none())
                .on_click(self.cx.listener(move |app, _, win, cx| {
                    if let Some(s) = &app.settings { s.about.row_focus[slot].focus(win); }
                    app.open_about_document(path, win, cx);
                })));
        }
        if total == 0 { list = list.child(self.about_note("没有匹配的文档，请修改筛选条件。")); }
        div().flex().flex_col().gap_3()
            .child(div().flex().items_center().gap_2().child(self.about_back("返回关于与更新")))
            .child(plain("离线文档与许可").font_weight(FontWeight::SEMIBOLD))
            .child(Input::new(&self.s.about.filter).disabled(self.busy).bg(self.c.field))
            .child(div().flex().items_center().gap_2()
                .child(self.about_button("docs-prev", "上一页", page > 0)
                    .on_click(self.cx.listener(|app, _, win, cx| app.turn_documents(false, win, cx))))
                .child(self.about_button("docs-next", "下一页", page + 1 < pages)
                    .on_click(self.cx.listener(|app, _, win, cx| app.turn_documents(true, win, cx))))
                .child(self.about_note(format!("{}/{} 页 · {total} 项", page + 1, pages))))
            .child(list)
    }

    fn about_reader(&self, path: &'static str, from_index: bool, doc: &Document) -> Div {
        let reader = div().flex().flex_col().gap_3()
            .child(div().flex().items_center().gap_2().child(self.about_back(if from_index { "返回文档列表" } else { "返回关于与更新" })))
            .child(plain(doc_name(path)).font_weight(FontWeight::SEMIBOLD));
        match doc {
            Document::Loading => reader.child(self.about_note("正在读取内置文档…")),
            Document::Unavailable(reason) => reader.child(plain(format!("无法读取文档：{reason}")).text_color(self.c.danger)),
            Document::Text { text, pages, page } => reader
                .child(div().flex().items_center().gap_2()
                    .child(self.about_button("text-prev", "上一页", *page > 0)
                        .on_click(self.cx.listener(|app, _, win, cx| app.turn_text(false, win, cx))))
                    .child(self.about_button("text-next", "下一页", *page + 1 < pages.len())
                        .on_click(self.cx.listener(|app, _, win, cx| app.turn_text(true, win, cx))))
                    .child(self.about_note(format!("{}/{} 页", page + 1, pages.len()))))
                .child(self.about_note("纯文本 · Page Up / Page Down 滚动"))
                .child(plain(text[pages[*page].clone()].to_owned()).text_xs().line_height(rems(1.125))),
        }
    }

    fn about_confirm(&self, app: &Launcher) -> Div {
        let Status::Verified(release, _) = &self.s.about.flow.status else { return div(); };
        let dirty = (self.s.values(self.cx), self.s.startup) != (app.prefs.clone(), app.startup);
        let screenshot = app.screenshot_save_pending();
        let enabled = !dirty && !screenshot && app.can_use_release_network() && update::install::replacement_available();
        div().flex().flex_col().gap_3()
            .child(plain(format!("应用更新 {}？", release.version())).text_lg().font_weight(FontWeight::SEMIBOLD))
            .child(plain("将替换原位置的 FlickD 单文件 EXE，并保留旧版备份。工作区和已保存的偏好不变。"))
            .child(plain("应用后不会自动退出或重启。请从托盘退出 FlickD，再从原位置重新打开。"))
            .when(dirty, |body| body.child(plain("你有未保存的设置，请先保存或取消这些改动再应用更新。").text_color(self.c.danger)))
            .when(screenshot, |body| body.child(plain("截图仍在保存，请等待完成。").text_color(self.c.danger)))
            .child(div().flex().items_center().gap_2().child(self.about_back("取消"))
                .child(self.about_button("about-apply-now", "应用更新", enabled)
                    .on_click(self.cx.listener(|app, _, win, cx| app.apply_release(win, cx)))))
    }

    pub(super) fn about(&self, app: &Launcher) -> Div {
        let body = match &self.s.about.screen {
            Screen::Home => self.about_home(app),
            Screen::Documents => self.about_documents(),
            Screen::Reading { path, from_index, doc } => self.about_reader(path, *from_index, doc),
            Screen::Confirm => self.about_confirm(app),
        };
        div().track_focus(&self.s.about.focus).pt_4().min_w_0().child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Flow, Status, TEXT_PAGE_BYTES, matches_filter, text_pages};

    #[test]
    fn update_is_explicit_and_never_commits_a_stale_or_unconfirmed_result() {
        let mut flow = Flow::<&str, Vec<u8>>::new();
        assert_eq!(flow.sequence, 0);
        assert!(flow.start_download().is_none());
        assert!(flow.start_install(true).is_none());
        let first = flow.start_check().unwrap();
        assert!(flow.start_check().is_none());
        assert!(flow.checked(first, Ok(None)));
        assert!(matches!(flow.status, Status::Current));
        let next = flow.start_check().unwrap();
        assert!(!flow.checked(first, Ok(Some("stale"))));
        assert!(flow.checked(next, Err("offline".into())));
        assert!(matches!(flow.status, Status::Failed { release: None, .. }));
        let offer = flow.start_check().unwrap();
        assert!(flow.checked(offer, Ok(Some("3.0.2"))));
        let (failed, release) = flow.start_download().unwrap();
        assert_eq!(release, "3.0.2");
        assert!(flow.start_download().is_none());
        assert!(flow.downloaded(failed, Err("checksum mismatch".into())));
        assert_eq!(flow.downloadable(), Some(&"3.0.2"));
        let (download, _) = flow.start_download().unwrap();
        assert!(!flow.downloaded(failed, Ok(vec![1])));
        assert!(flow.downloaded(download, Ok(vec![2])));
        assert!(flow.start_install(false).is_none());
        let (install, bytes) = flow.start_install(true).unwrap();
        assert_eq!(bytes, [2]);
        assert!(flow.start_install(true).is_none());
        assert!(!flow.installed(download, Err("stale".into())));
        assert!(flow.installed(install, Err("not allowed".into())));
        assert_eq!(flow.downloadable(), Some(&"3.0.2"));
        let (retry, _) = flow.start_download().unwrap();
        flow.close();
        assert!(!flow.downloaded(retry, Ok(vec![3])));
        assert!(flow.start_check().is_none() && flow.start_install(true).is_none());
    }

    #[test]
    fn text_paging_preserves_unicode_and_entire_document() {
        let text = format!("{}\n{}\n{}🙂", "输入法".repeat(1000), "中".repeat(1800), "é".repeat(3000));
        let pages = text_pages(&text);
        assert!(pages.len() > 1);
        assert!(pages.iter().all(|range| range.len() <= TEXT_PAGE_BYTES));
        let reassembled: String = pages.into_iter().map(|range| &text[range]).collect();
        assert_eq!(reassembled, text);
        assert_eq!(text_pages(""), [0..0]);
        assert!(matches_filter("THIRD-PARTY.txt", "第三方许可"));
        assert!(matches_filter("licenses/GPUI/LICENSE.txt", "gpui"));
        assert!(!matches_filter("README.md", "第三方"));
    }
}

impl Launcher {
    pub(crate) async fn smoke_about(view: &WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        let (prefs, draft, startup, palette, workspace) = view.update_in(cx, |app, win, cx| {
            assert!(app.smoke && !app.can_use_release_network());
            let s = app.settings.as_mut().unwrap();
            s.smoke_page(5, win);
            assert_eq!(s.about.flow.sequence, 0);
            assert!(matches!(s.about.screen, Screen::Home));
            s.about.focus.focus(win);
            cx.notify();
            (app.prefs.clone(), s.values(cx), s.startup, s.preview_palette().base, app.data.clone())
        }).unwrap();
        let key = |cx: &mut AsyncWindowContext, key: &str| {
            cx.update(|win, cx| {
                win.draw(cx).clear();
                assert!(win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx), "unhandled About key {key}");
            }).unwrap();
        };
        view.update_in(cx, |app, win, cx| {
            app.check_release(win, cx);
            assert_eq!(app.settings.as_ref().unwrap().about.flow.sequence, 0);
            app.show_document_index(win, cx);
            let s = app.settings.as_ref().unwrap();
            assert!(s.about.filter.focus_handle(cx).is_focused(win));
            s.about.filter.update(cx, |field, cx| field.set_value("使用说明", win, cx));
        }).unwrap();
        key(cx, "tab");
        let (row, row_focus) = view.update_in(cx, |app, win, cx| {
            let s = app.settings.as_ref().unwrap();
            assert!(s.about.focus.contains_focused(win, cx));
            assert!(!s.about.filter.focus_handle(cx).is_focused(win));
            let field = s.about.filter.read(cx).value().to_ascii_lowercase();
            let entries = Disclosure::current().unwrap().entries();
            let found: Vec<_> = entries.iter().filter(|entry| matches_filter(entry.path, &field)).collect();
            assert_eq!(found.len(), 1);
            (found[0].path, win.focused(cx).unwrap())
        }).unwrap();
        view.update_in(cx, |app, win, cx| app.open_about_document(row, win, cx)).unwrap();
        for _ in 0..40 {
            if view.read_with(cx, |app, _| matches!(app.settings.as_ref().unwrap().about.screen,
                Screen::Reading { doc: Document::Text { .. }, .. })).unwrap() { break; }
            Timer::after(std::time::Duration::from_millis(25)).await;
        }
        view.update_in(cx, |app, win, _| {
            let s = app.settings.as_ref().unwrap();
            assert!(matches!(s.about.screen, Screen::Reading { doc: Document::Text { .. }, .. }));
            assert!(s.about.back.is_focused(win));
        }).unwrap();
        key(cx, "escape");
        view.update_in(cx, |app, win, _| {
            let s = app.settings.as_ref().unwrap();
            assert!(matches!(s.about.screen, Screen::Documents));
            assert!(row_focus.is_focused(win));
        }).unwrap();
        key(cx, "escape");
        view.update_in(cx, |app, win, cx| {
            let s = app.settings.as_mut().unwrap();
            assert!(matches!(s.about.screen, Screen::Home));
            assert!(s.about.open_index.is_focused(win));
            assert_eq!(s.values(cx), draft);
            assert_eq!(s.startup, startup);
            assert_eq!(s.preview_palette().base, palette);
            assert_eq!(app.prefs, prefs);
            assert!(Arc::ptr_eq(&app.data, &workspace));

            // No network/installer object: inject results into the actual flow
            // while retaining a separate pure fake for offer/download/install.
            let real = &mut s.about.flow;
            let ticket = real.start_check().unwrap();
            assert!(real.checked(ticket, Ok(None)));
            assert!(matches!(real.status, Status::Current));
            let ticket = real.start_check().unwrap();
            assert!(real.checked(ticket, Err("隔离测试：离线".into())));
            assert!(matches!(real.status, Status::Failed { release: None, .. }));
            *real = Flow::new();
            cx.notify();
        }).unwrap();
        eprintln!("about smoke ok: offline filtering, keyboard focus, draft unchanged, no network or install");
    }
}
