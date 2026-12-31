//! GPUI owns the renderer and the Windows message pump. Native callbacks enqueue
//! commands rather than entering GPUI while it holds an App or Window borrow.
use super::settings::{backdrop, native};
use super::{common, theme};
use crate::{
    app::{self, JobKind, JobView},
    lang,
    platform::{clipboard, tray, win},
    util::crlf,
};
use gpui::{
    canvas, div, prelude::*, px, rgb, size, App, Application, Bounds, ClickEvent, Context,
    FontWeight, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
};
use windows::Win32::{
    Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    System::SystemInformation::GetTickCount,
    UI::{
        Controls::{EM_SETLIMITTEXT, EM_SETSEL},
        Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT},
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

pub enum Event {
    Preferences(super::settings::Signal),
    Open(String, String, String, u64),
    Progress(JobView),
    Key(isize, Action),
    Language(isize, bool, usize),
    Theme,
    Preview,
    /// 某个翻译窗口的位置或大小变了：衬底要跟上，壁纸那一块要重读。
    Backdrop(isize),
}

/// 翻译窗口四角的圆角半径（逻辑像素）：比设置窗口小一圈，和 Smooth 的面板类窗口一致。
const CORNER: i32 = 24;
static TX: OnceLock<async_channel::Sender<Event>> = OnceLock::new();
static LAST: Mutex<String> = Mutex::new(String::new());
pub fn channel() -> async_channel::Receiver<Event> {
    let (tx, rx) = async_channel::unbounded();
    let _ = TX.set(tx);
    rx
}
pub(super) fn send(e: Event) {
    if let Some(tx) = TX.get() {
        let _ = tx.try_send(e);
    }
}
pub fn show_with(source: &str, from: &str, to: &str, id: u64) {
    send(Event::Open(source.into(), from.into(), to.into(), id));
}
pub fn show_input() {
    let c = app::config_snapshot().translation;
    let source = if c.keep_last_source {
        LAST.lock().unwrap().clone()
    } else {
        String::new()
    };
    show_with(&source, &c.default_source, &c.default_target, 0);
}
pub fn update(v: JobView) {
    send(Event::Progress(v))
}
pub fn retheme() {
    send(Event::Theme)
}
pub(super) fn native(w: &Window) -> HWND {
    match HasWindowHandle::window_handle(w).unwrap().as_raw() {
        RawWindowHandle::Win32(h) => win::from_raw(h.hwnd.get()),
        _ => unreachable!(),
    }
}
// GPUI 0.2 on Windows exits when its last window is destroyed. A hidden tool
// window keeps the tray alive, without retaining any closed translation views.
struct Host;
impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
pub fn run(rx: async_channel::Receiver<Event>) {
    std::env::set_var(
        "GPUI_DISABLE_DIRECT_COMPOSITION",
        if composed() { "0" } else { "1" },
    );
    Application::new().run(move |cx: &mut App| {
        let tiny = Bounds::centered(None, size(px(8.), px(8.)), cx);
        if let Err(err) = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(tiny)),
                kind: WindowKind::PopUp,
                show: false,
                focus: false,
                ..Default::default()
            },
            |w, cx| { seal(hwnd_of(w)); cx.new(|_| Host) },
        ) {
            common::alert(win::hwnd(), &format!("图形初始化失败：{err}"));
            cx.quit();
            return;
        }
        cx.spawn(async move |cx| {
            while let Ok(event) = rx.recv().await {
                if cx.update(|cx| dispatch(cx, event)).is_err() {
                    break;
                }
            }
        })
        .detach();
    });
}
fn views(cx: &App) -> Vec<WindowHandle<Translate>> {
    cx.windows()
        .into_iter()
        .filter_map(|h| h.downcast::<Translate>())
        .collect()
}
// 新窗口按内容给高度：原文框加每个服务的空面板；译文流式到达后窗口再往下长。
fn open_height(text: &str, input: bool, services: usize) -> f32 {
    let lines = wrapped_lines(text, field_width(414.));
    let src = if input {
        idle_source_height(lines)
    } else {
        source_height(lines)
    };
    let mut total = TITLE + GUTTER * 2. + LANGUAGES + src;
    if !input {
        total += META
            + services as f32 * PANEL_MIN
            + services.saturating_sub(1) as f32 * RESULTS_GAP;
    }
    total.clamp(MIN_HEIGHT, 900.)
}
fn dispatch(cx: &mut App, event: Event) {
    let old = views(cx);
    match event {
        Event::Preferences(signal) => super::settings::dispatch(cx, signal),
        Event::Open(text, from, to, id) => {
            let pins: Vec<_> = old
                .iter()
                .filter_map(|h| {
                    h.read(cx)
                        .ok()
                        .filter(|v| v.session.pinned)
                        .map(|v| win::window_rect(v.h))
                })
                .collect();
            // 发起翻译的窗口先按服务的数量把空面板排好，译文到了再往里填。
            let view = app::current_view(id);
            let services = view.as_ref().map_or_else(
                || {
                    app::shared()
                        .cfg
                        .services
                        .iter()
                        .filter(|s| s.enabled)
                        .count()
                },
                |v| v.slots.len(),
            );
            let mut bounds = Bounds::centered(
                None,
                size(px(414.), px(open_height(&text, id == 0, services))),
                cx,
            );
            let delta = px(((pins.len() % 5) * 28) as f32);
            bounds.origin.x += delta;
            bounds.origin.y += delta;
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(342.), px(354.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("轻译".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let opened = cx.open_window(opts, |w, cx| {
                cx.new(|_| Translate::new(native(w), &text, from, to, id))
            });
            match opened {
                Ok(new) => {
                    for h in old {
                        let _ = h.update(cx, |v, w, _| {
                            if v.session.replaced_by_next() {
                                w.remove_window();
                            }
                        });
                    }
                    let _ = new.update(cx, |v, w, cx| {
                        place_window(v.h, &pins);
                        v.prefill(view);
                        v.fit(true);
                        v.refresh_backdrop(w);
                        win::foreground(v.h);
                        win::show(v.source);
                        win::focus(v.source);
                        if id == 0 {
                            unsafe {
                                SendMessageW(v.source, EM_SETSEL, WPARAM(0), LPARAM(-1));
                            }
                        }
                        cx.notify();
                    });
                }
                Err(e) => app::notify("无法打开翻译窗口", &e.to_string(), 1),
            }
        }
        Event::Progress(v) => {
            for h in old {
                if h.read(cx).is_ok_and(|t| t.session.accepts(v.id)) {
                    let _ = h.update(cx, |t, _, cx| {
                        t.result(v);
                        cx.notify();
                    });
                    break;
                }
            }
        }
        Event::Key(raw, action) => {
            for h in old {
                if h.read(cx).is_ok_and(|v| win::raw(v.h) == raw) {
                    let _ = h.update(cx, |v, w, cx| v.action(action, w, cx));
                    break;
                }
            }
        }
        Event::Language(owner, source, n) => {
            for h in old {
                if h.read(cx).is_ok_and(|t| win::raw(t.h) == owner) {
                    let _ = h.update(cx, |t, _, cx| {
                        let code = if n == 1 && source {
                            "auto"
                        } else if let Some(l) = lang::LANGS.get(n.wrapping_sub(2)) {
                            l.code
                        } else {
                            return;
                        };
                        if source {
                            t.from = code.into()
                        } else {
                            t.to = code.into()
                        }
                        if !win::get_text(t.source).trim().is_empty() {
                            t.start();
                        }
                        cx.notify();
                    });
                    break;
                }
            }
        }
        Event::Theme | Event::Preview => {
            let full = matches!(event, Event::Theme);
            // 预览只换绘制颜色，不重复进入设置页、不重建模糊衬底。
            if full { super::settings::dispatch(cx, super::settings::Signal::Theme); }
            for h in old {
                let _ = h.update(cx, |v, w, cx| {
                    if full {
                        material(v.h);
                        v.refresh_backdrop(w);
                    }
                    unsafe {
                        for field in
                            std::iter::once(v.source).chain(v.results.iter().map(|r| r.field))
                        {
                            let _ = InvalidateRect(field, None, BOOL(1));
                        }
                    }
                    cx.notify();
                });
            }
        }
        Event::Backdrop(raw) => {
            for h in old {
                if h.read(cx).is_ok_and(|v| win::raw(v.h) == raw) {
                    let _ = h.update(cx, |v, w, cx| {
                        v.refresh_backdrop(w);
                        cx.notify();
                    });
                    break;
                }
            }
        }
    }
}
fn place_window(h: HWND, pins: &[windows::Win32::Foundation::RECT]) {
    let p = win::cursor_pos();
    let wa = win::work_area(p);
    let r = win::window_rect(h);
    let w = (r.right - r.left).min(wa.right - wa.left);
    let ht = (r.bottom - r.top).min(wa.bottom - wa.top);
    let x = wa.left + (wa.right - wa.left - w) / 2;
    let y = wa.top + (wa.bottom - wa.top - ht) / 2;
    let mut pos = (x, y);
    let mut best = i64::MAX;
    for (left, top) in [
        (x, y),
        (wa.right - w, y),
        (wa.left, y),
        (wa.left, wa.top),
        (wa.right - w, wa.bottom - ht),
        (wa.left, wa.bottom - ht),
        (wa.right - w, wa.top),
    ] {
        let area = pins
            .iter()
            .map(|s| {
                i64::from((s.right.min(left + w) - s.left.max(left)).max(0))
                    * i64::from((s.bottom.min(top + ht) - s.top.max(top)).max(0))
            })
            .sum::<i64>();
        if area < best {
            best = area;
            pos = (left, top);
        }
    }
    unsafe {
        let _ = SetWindowPos(
            h,
            None::<&HWND>,
            pos.0,
            pos.1,
            w,
            ht,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    From,
    To,
    Swap,
    Go,
    Pin,
    History,
    Settings,
    Paste,
    Clear,
    Copy,
    CopySource,
    Close,
    Changed,
    Unwrap,
    Collapse(usize),
    CopyResult(usize),
    Retry(usize),
}
#[derive(Debug, Clone, Copy)]
struct Session {
    job: u64,
    pinned: bool,
}
impl Session {
    fn new(job: u64) -> Self {
        Self { job, pinned: false }
    }
    fn replaced_by_next(self) -> bool {
        !self.pinned
    }
    fn accepts(self, result: u64) -> bool {
        self.job != 0 && self.job == result
    }
}
// Only the private GPUI build puts layered native children above its swap chain.
pub(super) fn composed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        option_env!("QINGYI_COMPOSE") == Some("layered")
            && !std::env::args().any(|v| v == "--compat")
    })
}

/// 窗口自己画磨砂背景，只需要 DWM 去掉灰边并跟随深浅色。
fn material(h: HWND) {
    let t = theme::get();
    if composed() {
        t.window(h);
    } else {
        t.frame(h);
    }
}
struct Panel {
    field: HWND,
    name: String,
    body: String,
    ok: bool,
    ms: u64,
    /// 这个服务收完了：之前显示的是流式文本，之后才是最终结果。
    done: bool,
    folded: bool,
}
fn make_editor(parent: HWND, id: i32, readonly: bool) -> HWND {
    let style = WS_CHILD.0
        | WS_TABSTOP.0
        | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32
        | if readonly { ES_READONLY as u32 } else { 0 };
    let ex = if composed() {
        WS_EX_LAYERED
    } else {
        WINDOW_EX_STYLE(0)
    };
    let h = win::create(
        ex,
        "EDIT",
        "",
        WINDOW_STYLE(style),
        0,
        0,
        1,
        1,
        Some(parent),
        id,
        None,
    );
    if h.0.is_null() {
        return h;
    }
    win::set_font(h, body_font());
    unsafe {
        if composed() {
            let _ = SetLayeredWindowAttributes(
                h,
                windows::Win32::Foundation::COLORREF(0),
                255,
                LWA_ALPHA,
            );
        }
        SendMessageW(h, EM_SETLIMITTEXT, WPARAM(1_000_000), LPARAM(0));
        let _ = SetWindowSubclass(h, Some(editor), 1, win::raw(parent) as usize);
    }
    h
}
struct Translate {
    h: HWND,
    source: HWND,
    results: Vec<Panel>,
    /// 窗口下面有一层衬底：毛玻璃时它负责模糊，壁纸时窗口自己画模糊过的壁纸。
    glass: bool,
    painted: bool,
    backdrop: Option<backdrop::WallpaperImage>,
    scroll: gpui::ScrollHandle,
    hint: Option<&'static str>,
    /// 鼠标正停在哪个按钮上：悬停样式里的 text_color 到不了字形，只能靠状态改色。
    hover: Option<Action>,
    source_len: usize,
    detected: Option<String>,
    effective_target: Option<String>,
    finished: bool,
    from: String,
    to: String,
    session: Session,
    copy: String,
    status: String,
    meta: String,
    error: bool,
    /// 刚发起翻译：第一次收到进度时允许把窗口收回自然高度。
    fresh: bool,
    /// 用户自己拖过窗口大小：这一轮翻译不再替他改尺寸。
    manual: bool,
    /// 上一次自动调整设下的窗口尺寸，用来分辨尺寸变化是自动的还是用户拖的。
    fitted: (i32, i32),
}
impl Translate {
    fn new(h: HWND, text: &str, from: String, to: String, id: u64) -> Self {
        crate::platform::icon::apply(h);
        material(h);
        unsafe {
            SetWindowLongW(
                h,
                GWL_STYLE,
                GetWindowLongW(h, GWL_STYLE) | WS_CLIPCHILDREN.0 as i32,
            );
        }
        let source = make_editor(h, 1005, false);
        win::set_text(source, &crlf(text));
        *LAST.lock().unwrap() = text.to_owned();
        unsafe {
            let _ = SetWindowSubclass(h, Some(parent), 1, 0);
            // 装上子类之后再算一次边框：客户区从此就是整个窗口。
            let _ = SetWindowPos(
                h,
                None::<&HWND>,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let this = Self {
            h,
            source,
            results: Vec::new(),
            glass: false,
            painted: false,
            backdrop: None,
            scroll: gpui::ScrollHandle::new(),
            source_len: text.chars().count(),
            hint: None,
            hover: None,
            detected: None,
            effective_target: None,
            finished: false,
            from,
            to,
            session: Session::new(id),
            copy: String::new(),
            status: if id == 0 {
                "Ctrl + Enter 翻译"
            } else {
                "翻译中…"
            }
            .into(),
            meta: String::new(),
            error: false,
            fresh: true,
            manual: false,
            fitted: (0, 0),
        };
        this
    }
    /// 重画窗口背后的那一层：毛玻璃由贴在下面的衬底窗口实时模糊，壁纸自己画，
    /// 纯色什么都不画；高光和投影都在衬底里。
    ///
    /// 壁纸随主题和强调色重新校正，移动或缩放不重采样。
    fn refresh_backdrop(&mut self, w: &mut Window) {
        let t = theme::committed();
        backdrop::material(t);
        let live = !t.solid
            && t.material == theme::Material::Glass
            && composed()
            && backdrop::attach(self.h, CORNER, true);
        let was_live = self.glass && !self.painted;
        let handoff = backdrop::refresh_image(&mut self.backdrop, self.h, t, live, was_live, w);
        if !live && !handoff {
            backdrop::attach(self.h, CORNER, false);
        }
        self.painted = self.backdrop.is_some();
        self.glass = live || self.painted;
    }
    fn reset(&mut self) {
        self.session.job = 0;
        self.copy.clear();
        self.meta.clear();
        self.error = false;
        for p in self.results.drain(..) {
            unsafe {
                let _ = DestroyWindow(p.field);
            }
        }
        self.finished = false;
        self.detected = None;
        self.effective_target = None;
        self.scroll.set_offset(Default::default());
        self.status = "Ctrl + Enter 翻译".into();
        self.fresh = true;
        self.manual = false;
    }
    fn start(&mut self) {
        self.reset();
        let text = win::get_text(self.source);
        if text.trim().is_empty() {
            self.status = "请输入或粘贴原文".into();
            win::focus(self.source);
            return;
        }
        self.session.job = app::start_job(JobKind::Input, &text, &self.from, &self.to, 0, 0);
        self.status = "翻译中…".into();
    }
    fn result(&mut self, v: JobView) {
        if !self.session.accepts(v.id) || crlf(&v.source) != win::get_text(self.source) {
            return;
        }
        // 每个服务一个面板：框在发起时就建好，译文边到边填；控件不重建，保住滚动位置和折叠状态。
        for (i, s) in v.slots.iter().enumerate() {
            let body = if s.done && !s.ok {
                s.error.clone().unwrap_or_else(|| "服务暂不可用".into())
            } else {
                s.text.clone()
            };
            if i < self.results.len() {
                let p = &mut self.results[i];
                if p.body != body {
                    p.body = body.clone();
                    win::set_text(p.field, &crlf(&body));
                }
                p.ok = s.ok;
                p.ms = s.ms;
                p.done = s.done;
                waiting(p.field, !p.done && p.body.is_empty());
            } else {
                let field = make_editor(self.h, 1006 + i as i32, true);
                win::set_text(field, &crlf(&body));
                waiting(field, !s.done && body.is_empty());
                self.results.push(Panel {
                    field,
                    name: s.name.clone(),
                    body,
                    ok: s.ok,
                    ms: s.ms,
                    done: s.done,
                    folded: false,
                });
            }
        }
        self.copy = v
            .slots
            .iter()
            .find(|s| s.done && s.ok)
            .map(|s| s.text.clone())
            .unwrap_or_default();
        if v.pending == 0 && !self.finished && !self.copy.is_empty() && app::should_auto_copy(v.id)
        {
            clipboard::set_text(&self.copy);
        }
        self.finished = v.pending == 0;
        self.meta = if v.total == 0 {
            "未启用翻译服务，请打开设置".into()
        } else {
            String::new()
        };
        self.error = v.pending == 0 && self.copy.is_empty();
        let from = v
            .slots
            .iter()
            .find_map(|s| s.detected.as_deref())
            .unwrap_or(&v.from);
        self.detected = lang::LANGS
            .iter()
            .find(|l| l.code == from)
            .map(|l| l.code.to_owned());
        self.effective_target = Some(v.to.clone());
        self.status = if v.pending > 0 {
            "翻译中…".into()
        } else if self.error {
            "翻译未完成".into()
        } else {
            format!("{}  →  {}", lang::label(from), lang::label(&v.to))
        };
        // 窗口跟着译文往下长；重新发起翻译或全部收完时才收回去。
        let shrink = self.fresh || v.pending == 0;
        self.fresh = false;
        self.fit(shrink);
    }
    /// 发起翻译时先把每个服务的面板建好，译文到了再往里填。
    fn prefill(&mut self, view: Option<JobView>) {
        let Some(v) = view.filter(|v| self.session.accepts(v.id)) else {
            return;
        };
        for s in &v.slots {
            let field = make_editor(self.h, 1006 + self.results.len() as i32, true);
            waiting(field, true);
            self.results.push(Panel {
                field,
                name: s.name.clone(),
                body: String::new(),
                ok: false,
                ms: 0,
                done: false,
                folded: false,
            });
        }
        self.meta = if v.total == 0 {
            "未启用翻译服务，请打开设置".into()
        } else {
            String::new()
        };
    }
    /// 底部那行进度提示占的高度。
    fn meta_height(&self) -> f32 {
        if !self.meta.is_empty() || (self.results.is_empty() && self.session.job != 0) {
            META
        } else {
            0.
        }
    }
    /// 按内容算出的原文框高度、每个面板的高度，以及窗口的自然高度。
    fn natural(&self, width: f32) -> (f32, Vec<f32>, f32) {
        let idle = self.results.is_empty() && self.session.job == 0;
        let fw = field_width(width);
        let lines = wrapped_lines(&win::get_text(self.source), fw);
        let src = if idle {
            idle_source_height(lines)
        } else {
            source_height(lines)
        };
        let panels: Vec<f32> = self
            .results
            .iter()
            .map(|p| {
                if p.folded {
                    FOLDED
                } else {
                    panel_height(wrapped_lines(&p.body, fw))
                }
            })
            .collect();
        let gaps = self.results.len().saturating_sub(1) as f32 * RESULTS_GAP;
        let total = TITLE + GUTTER * 2. + LANGUAGES + src + gaps
            + panels.iter().sum::<f32>()
            + self.meta_height();
        (src, panels, total)
    }
    /// 按内容调整窗口高度：流式期间只往下长，重新发起翻译或全部收完时才允许收回去。
    /// 用户自己拖过窗口就不再替他改尺寸。
    fn fit(&mut self, allow_shrink: bool) {
        if self.manual || unsafe { IsZoomed(self.h).as_bool() } {
            return;
        }
        let r = win::window_rect(self.h);
        let k = win::scale() as f32;
        let size = (r.right - r.left, r.bottom - r.top);
        if self.fitted == (0, 0) {
            self.fitted = size;
        } else if (size.0 - self.fitted.0).abs() > 2 || (size.1 - self.fitted.1).abs() > 2 {
            self.manual = true;
            return;
        }
        let natural = self.natural(size.0 as f32 / k).2;
        let center = POINT {
            x: (r.left + r.right) / 2,
            y: (r.top + r.bottom) / 2,
        };
        let wa = win::work_area(center);
        let limit = ((wa.bottom - wa.top) as f32 / k - 24.).max(MIN_HEIGHT);
        let mut target = natural.clamp(MIN_HEIGHT, limit);
        if !allow_shrink {
            target = target.max(size.1 as f32 / k);
        }
        if (target * k - size.1 as f32).abs() < 1. {
            return;
        }
        let height = (target * k).round() as i32;
        let mut top = r.top;
        if top + height > wa.bottom - win::s(12) {
            top = (wa.bottom - win::s(12) - height).max(wa.top);
        }
        unsafe {
            let _ = SetWindowPos(
                self.h,
                None::<&HWND>,
                r.left,
                top,
                size.0,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let now = win::window_rect(self.h);
        self.fitted = (now.right - now.left, now.bottom - now.top);
    }
    fn action(&mut self, a: Action, w: &mut Window, cx: &mut Context<Self>) {
        use Action::*;
        match a {
            Changed => {
                let updated = win::get_text(self.source);
                self.source_len = updated.chars().count();
                *LAST.lock().unwrap() = updated;
                self.reset();
            }
            Go | Retry(_) => {
                self.hint = None;
                self.start();
            }
            Unwrap => {
                let s = crate::text::smart_unwrap(&win::get_text(self.source));
                self.set_source(&s);
                self.reset();
                win::focus(self.source);
            }
            Collapse(i) => {
                if let Some(p) = self.results.get_mut(i) {
                    p.folded = !p.folded;
                    if p.folded {
                        win::focus(self.source);
                        win::hide(p.field);
                    }
                }
            }
            Close => {
                w.remove_window();
                return;
            }
            Pin => {
                let z = if self.session.pinned {
                    HWND_NOTOPMOST
                } else {
                    HWND_TOPMOST
                };
                if unsafe {
                    SetWindowPos(
                        self.h,
                        z,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
                    )
                }
                .is_ok()
                {
                    self.session.pinned = !self.session.pinned;
                    w.set_window_title(if self.session.pinned {
                        "轻译 · 已钉住"
                    } else {
                        "轻译"
                    });
                } else {
                    self.status = "未能更改置顶状态".into();
                }
            }
            Paste => {
                if let Some(s) = clipboard::get_text() {
                    self.set_source(&s);
                    self.start();
                } else {
                    self.status = "剪贴板里没有文本".into()
                }
            }
            Clear => {
                self.set_source("");
                self.reset();
                win::focus(self.source);
            }
            History => app::open_history(),
            Settings => app::open_settings(),
            Copy | CopySource | CopyResult(_) => {
                let text = if let CopyResult(i) = a {
                    self.results
                        .get(i)
                        .filter(|p| p.ok)
                        .map(|p| p.body.clone())
                        .unwrap_or_default()
                } else if a == Copy {
                    self.copy.clone()
                } else {
                    win::get_text(self.source)
                };
                self.hint = None;
                self.status = if text.is_empty() {
                    "没有可复制的内容"
                } else if clipboard::set_text(&text) {
                    "已复制到剪贴板"
                } else {
                    "剪贴板不可用"
                }
                .into();
            }
            From | To => {
                let current = if a == From {
                    &self.from
                } else {
                    self.effective_target.as_ref().unwrap_or(&self.to)
                };
                let index = lang::LANGS
                    .iter()
                    .position(|l| l.code == current)
                    .map_or(1, |i| i + 2);
                // TrackPopupMenu runs a nested loop. Enter it only after GPUI releases its app borrow.
                unsafe {
                    let _ = PostMessageW(
                        self.h,
                        WM_LANGUAGE,
                        WPARAM((a == From) as usize),
                        LPARAM(index as isize),
                    );
                }
            }
            Swap => {
                if self.from == "auto" {
                    let Some(code) = self
                        .detected
                        .clone()
                        .filter(|c| c != self.effective_target.as_ref().unwrap_or(&self.to))
                    else {
                        return;
                    };
                    self.from = code;
                }
                if let Some(actual) = self.effective_target.take() {
                    self.to = actual;
                }
                std::mem::swap(&mut self.from, &mut self.to);
                if !self.copy.is_empty() {
                    self.set_source(&self.copy.clone());
                }
                if !win::get_text(self.source).trim().is_empty() {
                    self.start();
                }
            }
        }
        cx.notify();
    }
    fn set_source(&mut self, s: &str) {
        self.source_len = s.chars().count();
        unsafe {
            let _ = windows::Win32::UI::Shell::RemoveWindowSubclass(self.h, Some(parent), 1);
            win::set_text(self.source, &crlf(s));
            let _ = SetWindowSubclass(self.h, Some(parent), 1, 0);
        }
        *LAST.lock().unwrap() = s.to_owned();
    }
}
fn body_font() -> HFONT {
    static FONT: OnceLock<isize> = OnceLock::new();
    HFONT(*FONT.get_or_init(|| win::make_font(12, false).0 as isize) as *mut _)
}
const WM_LANGUAGE: u32 = WM_APP + 281;
/// 窗口尺寸是在 GPUI 的更新里改的：那时 App 正被借用，GPUI 的尺寸回调拿不到它，
/// 交换链变大了而视口停在旧高度，下面那一段就永远不画。从消息循环里把当前尺寸
/// 再送一次（那时 App 空闲），视口才跟上。
const WM_SETTLE: u32 = WM_APP + 282;
static SETTLING: AtomicBool = AtomicBool::new(false);
/// 译文框等流式输出时的定时器：只为让省略号动起来。
const LOADING_TIMER: usize = 0x51;
fn settle(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            return;
        }
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let (w, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        if w <= 0 || ht <= 0 {
            return;
        }
        SETTLING.store(true, Ordering::Relaxed);
        SendMessageW(h, WM_SIZE, WPARAM(0), LPARAM((ht << 16 | w) as isize));
        SETTLING.store(false, Ordering::Relaxed);
    }
}
/// 这个译文框还在等流式输出、一个字都没到：空框里画加载中的省略号。
fn waiting(h: HWND, on: bool) {
    unsafe {
        if (GetWindowLongPtrW(h, GWLP_USERDATA) != 0) == on {
            return;
        }
        SetWindowLongPtrW(h, GWLP_USERDATA, on as isize);
        if on {
            SetTimer(h, LOADING_TIMER, 350, None);
        } else {
            let _ = KillTimer(h, LOADING_TIMER);
        }
        let _ = InvalidateRect(h, None, BOOL(1));
    }
}
/// 空框里的提示字：原文框是引导语，译文框等流式输出时是省略号。
unsafe fn hint_text(h: HWND, text: &str) {
    let dc = GetDC(h);
    let old = SelectObject(dc, HGDIOBJ(body_font().0));
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    rc.left += win::s(1);
    let mut label: Vec<u16> = text.encode_utf16().collect();
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(
        dc,
        windows::Win32::Foundation::COLORREF(theme::bgr(theme::get().secondary)),
    );
    DrawTextW(
        dc,
        &mut label,
        &mut rc,
        DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    SelectObject(dc, old);
    ReleaseDC(h, dc);
}
fn choose_language(h: HWND, source: bool, current: usize) {
    let mut menu = Vec::new();
    if source {
        menu.push(("自动检测", 1, current == 1));
    }
    for (i, l) in lang::LANGS.iter().enumerate() {
        menu.push((l.name, i as u32 + 2, i + 2 == current));
    }
    let n = tray::menu(h, &menu);
    if n != 0 {
        send(Event::Language(win::raw(h), source, n as usize));
    }
}
unsafe extern "system" fn parent(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    match msg {
        WM_LANGUAGE => {
            choose_language(h, w.0 != 0, l.0 as usize);
            return LRESULT(0);
        }
        // GPUI insets the client area by the resize border, which leaves a band
        // of unpainted window around the content. The client area takes the
        // whole window; a maximized window keeps the insets that keep the
        // content on screen.
        WM_NCCALCSIZE if !IsZoomed(h).as_bool() => return LRESULT(0),
        // 圆角外的那一小块不拦点击：交给下面的窗口。
        WM_NCHITTEST => {
            let (x, y) = ((l.0 & 0xffff) as i16 as i32, (l.0 >> 16) as i16 as i32);
            let r = win::window_rect(h);
            if native::outside_corner(h, x - r.left, y - r.top, CORNER) {
                return LRESULT(-1);
            }
        }
        // 衬底跟着窗口走；位置变了还要重读壁纸那一块。
        WM_SHOWWINDOW | WM_MOVE | WM_SIZE | WM_EXITSIZEMOVE | WM_DPICHANGED => {
            backdrop::sync(h);
            send(Event::Backdrop(win::raw(h)));
        }
        WM_SETTLE => {
            settle(h);
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGED | WM_ACTIVATE => {
            backdrop::sync(h);
        }
        WM_DESTROY => backdrop::destroy(h),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            return common::field_color(HDC(w.0 as *mut _), false)
        }
        WM_COMMAND if w.0 & 65535 == 1005 && (w.0 >> 16) == EN_CHANGE as usize => {
            send(Event::Key(win::raw(h), Action::Changed))
        }
        _ => {}
    }
    DefSubclassProc(h, msg, w, l)
}
unsafe extern "system" fn editor(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    owner: usize,
) -> LRESULT {
    // Multiline EDIT does not emit EN_CHANGE for WM_SETTEXT (notably UIA).
    // Internal replacements already detach the parent subclass until they finish.
    if msg == WM_SETTEXT && GetDlgCtrlID(h) == 1005 {
        let result = DefSubclassProc(h, msg, w, l);
        if result.0 != 0 {
            SendMessageW(
                win::from_raw(owner as isize),
                WM_COMMAND,
                WPARAM((EN_CHANGE as usize) << 16 | 1005),
                LPARAM(win::raw(h)),
            );
        }
        return result;
    }
    if msg == WM_MOUSEWHEEL {
        let lines = SendMessageW(
            h,
            windows::Win32::UI::Controls::EM_GETLINECOUNT,
            WPARAM(0),
            LPARAM(0),
        )
        .0 as i32;
        let first = SendMessageW(
            h,
            windows::Win32::UI::Controls::EM_GETFIRSTVISIBLELINE,
            WPARAM(0),
            LPARAM(0),
        )
        .0 as i32;
        let mut rect = Default::default();
        let _ = GetClientRect(h, &mut rect);
        let up = (w.0 >> 16) as i16 > 0;
        if (up && first == 0) || (!up && (lines - first) * win::s(21) <= rect.bottom + win::s(4)) {
            let _ = PostMessageW(win::from_raw(owner as isize), msg, w, l);
            return LRESULT(0);
        }
    }
    if msg == WM_PAINT && GetWindowTextLengthW(h) == 0 {
        let id = GetDlgCtrlID(h);
        // 原文框空着是引导语；译文框一个字都没到时是加载中的省略号。
        let loading = id != 1005 && GetWindowLongPtrW(h, GWLP_USERDATA) != 0;
        if id == 1005 || loading {
            let result = DefSubclassProc(h, msg, w, l);
            let text = if loading {
                ".".repeat(GetTickCount() as usize / 350 % 3 + 1)
            } else {
                "输入或粘贴要翻译的文字…".to_owned()
            };
            hint_text(h, &text);
            return result;
        }
    }
    if msg == WM_TIMER && w.0 == LOADING_TIMER {
        let _ = InvalidateRect(h, None, BOOL(1));
        return LRESULT(0);
    }
    if msg == WM_KEYDOWN {
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
        let action = match w.0 {
            13 if ctrl => Some(Action::Go),
            27 => Some(Action::Close),
            67 if ctrl && shift => Some(Action::Copy),
            80 if ctrl && shift => Some(Action::Pin),
            65 if ctrl => {
                SendMessageW(h, EM_SETSEL, WPARAM(0), LPARAM(-1));
                return LRESULT(0);
            }
            _ => None,
        };
        if let Some(a) = action {
            send(Event::Key(owner as isize, a));
            return LRESULT(0);
        }
        // GPUI dispatches raw messages without a global TranslateMessage pass.
        // Its window procedure only translates its own keydowns, not our EDITs.
        if !app::shared().modal {
            let key = MSG {
                hwnd: h,
                message: msg,
                wParam: w,
                lParam: l,
                time: GetMessageTime() as u32,
                ..Default::default()
            };
            let _ = TranslateMessage(&key);
        }
    }
    if msg == WM_CHAR
        && (w.0 == 10 || w.0 == 1 || w.0 == 27 || (w.0 == 3 && GetKeyState(VK_SHIFT.0 as i32) < 0))
    {
        return LRESULT(0);
    }
    DefSubclassProc(h, msg, w, l)
}

// Keep the native input, IME and text selection aligned with the GPUI viewport.
pub(super) fn field(h: HWND) -> impl IntoElement {
    canvas(
        move |b, w, _| {
            let physical = |n: gpui::Pixels| (f32::from(n) * w.scale_factor()).round() as i32;
            let (x, y, width, height) = (
                physical(b.origin.x),
                physical(b.origin.y),
                physical(b.size.width).max(1),
                physical(b.size.height).max(1),
            );
            let clip = w.content_mask().bounds;
            let top = (physical(clip.origin.y) - y).max(0);
            let bottom = (physical(clip.origin.y + clip.size.height) - y).min(height);
            unsafe {
                if bottom <= top {
                    if IsWindowVisible(h).as_bool() {
                        win::hide(h);
                    }
                    return;
                }
                let mut old = Default::default();
                let prior = GetWindowRgnBox(h, &mut old);
                let clipped = top > 0 || bottom < height;
                if clipped
                    && (prior == RGN_ERROR
                        || old.top != top
                        || old.bottom != bottom
                        || old.right != width)
                {
                    let region = CreateRectRgn(0, top, width, bottom);
                    if SetWindowRgn(h, region, BOOL(1)) == 0 {
                        let _ = DeleteObject(HGDIOBJ(region.0));
                    }
                } else if !clipped && prior != RGN_ERROR {
                    let _ = SetWindowRgn(h, HRGN::default(), BOOL(1));
                }
                let _ = SetWindowPos(
                    h,
                    None::<&HWND>,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        },
        |_, _, _, _| {},
    )
    .w_full()
    .flex_1()
    .min_h(px(1.))
}
fn row() -> gpui::Div {
    div().flex().items_center().gap(px(3.)).flex_none()
}
pub(super) fn icon(s: &'static str, sz: f32) -> gpui::Div {
    div()
        .flex_none()
        .font_family("Segoe Fluent Icons")
        .font_weight(FontWeight::NORMAL)
        .text_size(px(sz))
        .line_height(px(sz + 2.))
        .child(s)
}
fn hair(t: theme::Theme) -> gpui::Rgba {
    gpui::rgba(t.hairline())
}
/// 面板：窗口下面有衬底时用通透的那套颜色，否则就是一块不透明的画布。
fn sheet(t: theme::Theme, glass: bool, painted: bool) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(14.))
        .bg(gpui::rgba(t.card(glass, painted)))
        .border_1()
        .border_color(gpui::rgba(t.panel_edge(glass)))
        .when(t.has_panel_shadow(glass), |d| d.shadow(vec![theme::panel_shadow(t)]))
}
/// 原生输入框的底：和设置里的输入框一样用不透明的画布色。
fn well(t: theme::Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .rounded(px(9.))
        .bg(rgb(t.surface))
        .border_1()
        .border_color(hair(t))
        .px(px(9.))
        .py(px(6.))
}
impl Action {
    fn key(self) -> usize {
        use Action::*;
        match self {
            From => 1,
            To => 2,
            Swap => 3,
            Go => 4,
            Pin => 5,
            History => 6,
            Settings => 7,
            Paste => 8,
            Clear => 9,
            Copy => 10,
            CopySource => 11,
            Close => 12,
            Changed => 13,
            Unwrap => 14,
            Collapse(i) => 20 + i * 3,
            CopyResult(i) => 21 + i * 3,
            Retry(i) => 22 + i * 3,
        }
    }
}
impl Translate {
    fn button(
        &self,
        a: Action,
        glyph: &'static str,
        tip: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use Action::*;
        let t = theme::get();
        let main = a == Go;
        let pinned = a == Pin && self.session.pinned;
        let language = matches!(a, From | To);
        let disabled = a == Swap
            && self.from == "auto"
            && !self
                .detected
                .as_ref()
                .is_some_and(|c| c != self.effective_target.as_ref().unwrap_or(&self.to));
        let mut btn = div()
            .id(("action", a.key()))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .h(px(if language { 38. } else { 32. }))
            .rounded(px(if language || a == Go { 11. } else { 9. }))
            .text_size(px(14.))
            .text_color(rgb(if language || main {
                t.text
            } else {
                t.secondary
            }))
            .when(!language, |b| {
                b.flex_none().w(px(if main { 78. } else { 32. }))
            })
            // 按钮一律用中性底：文字不随主题色变化。
            .when(main, |b| {
                b.font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(t.surface))
                    .border_1()
                    .border_color(hair(t))
            })
            .when(pinned, |b| b.bg(rgb(t.active_row())))
            .when(language, |b| {
                b.flex_1()
                    .min_w(px(0.))
                    .px(px(14.))
                    .bg(gpui::rgba(if self.glass {
                        t.frosted_panel(self.painted)
                    } else {
                        t.panel(false)
                    }))
            })
            .when(t.strong && !main, |b| {
                b.border_1().border_color(rgb(t.line))
            })
            .when(disabled, |b| b.opacity(if t.strong { 1. } else { 0.45 }))
            .when(!disabled, |b| {
                b.cursor_pointer()
                    .hover(move |b| {
                        if a == Close {
                            b.bg(rgb(t.close_colors().0))
                        } else if t.strong {
                            b.bg(rgb(t.text)).text_color(rgb(t.surface))
                        } else {
                            // 有自己的底色就在底色上压一档，没有就压在玻璃上。
                            let fill = if main {
                                t.lifted(t.surface)
                            } else if pinned {
                                t.lifted(t.active_row())
                            } else {
                                t.overlay()
                            };
                            b.bg(gpui::rgba(fill))
                        }
                    })
                    .active(move |b| b.bg(rgb(t.active_row())).text_color(rgb(t.text)))
                    .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| v.action(a, w, cx)))
            })
            .on_hover(cx.listener(move |v, inside: &bool, _, cx| {
                if *inside {
                    v.hint = Some(tip);
                    v.hover = Some(a);
                } else {
                    if v.hint == Some(tip) {
                        v.hint = None;
                    }
                    if v.hover == Some(a) {
                        v.hover = None;
                    }
                }
                cx.notify();
            }));
        if !glyph.is_empty() {
            let sz = match a {
                Close => 12.,
                Collapse(_) => 11.,
                Retry(_) => 14.,
                Go | Swap | Settings => 16.,
                _ => 15.,
            };
            let ink = if pinned && t.strong { t.on_accent }
                else if pinned || (!main && !t.strong && self.hover == Some(a)) { t.icons.accent }
                else if main { t.icons.normal } else { t.icons.muted };
            let mut mark = icon(glyph, sz).text_color(rgb(ink));
            if a == Close && self.hover == Some(a) {
                // 悬停样式里的 text_color 到不了字形：文字颜色在排版阶段就烘进了 run，
                // 而排版阶段还没有命中框、不套用 hover。只能靠状态在基础样式里改色。
                mark = mark.text_color(rgb(t.close_colors().1));
            }
            btn = btn.child(mark);
        }
        if language {
            btn = btn
                .child(div().min_w(px(0.)).flex_1().truncate().child(if a == From {
                    lang::label(&self.from)
                } else {
                    lang::label(self.effective_target.as_ref().unwrap_or(&self.to))
                }))
                .child(icon("\u{e70d}", 10.).text_color(rgb(t.icons.muted)));
        }
        if a == Go {
            btn = btn.child("翻译");
        }
        btn
    }
}
// 窗口高度按内容算：标题 + 原文框 + 语言栏 + 每个译文面板。译文流式到达时窗口跟着往下长；
// 窗口比内容高时把富余的摊给原文框和展开的面板，比内容矮时保持自然高度让内容区滚动。
const TITLE: f32 = 42.;
const LANGUAGES: f32 = 54.;
const GUTTER: f32 = 12.;
const RESULTS_GAP: f32 = 9.;
const FOLDED: f32 = 40.;
/// 12 号正文一行的高度，以及原生输入框自带的上下留白。
const LINE: f32 = 21.;
const FIELD_PAD: f32 = 6.;
/// 面板自己占的高度：标题行 + 底部留白 + 输入框的边框与内边距。
const PANEL_CHROME: f32 = FOLDED + 10. + 14.;
const PANEL_MIN: f32 = 110.;
/// 原文框自己占的高度：上下留白 + 输入框的边框与内边距 + 按钮行。
const SOURCE_CHROME: f32 = 9. + 8. + 14. + 7. + 32.;
const SOURCE_MIN: f32 = 108.;
const SOURCE_MAX: f32 = 236.;
/// 底部那行进度提示，以及窗口允许的最小高度。
const META: f32 = 55.;
const MIN_HEIGHT: f32 = 354.;

/// 窗口宽度里扣掉两层内边距、面板边框和输入框内边距之后，原生输入框能排文字的宽度。
fn field_width(window: f32) -> f32 {
    (window - 66.).max(40.)
}

fn panel_height(lines: usize) -> f32 {
    (PANEL_CHROME + lines as f32 * LINE + FIELD_PAD).max(PANEL_MIN)
}

fn source_height(lines: usize) -> f32 {
    (SOURCE_CHROME + lines as f32 * LINE + FIELD_PAD).clamp(SOURCE_MIN, SOURCE_MAX)
}

/// 还没开始翻译时原文框占得更满：整段原文都要看得见。
fn idle_source_height(lines: usize) -> f32 {
    (SOURCE_CHROME + lines as f32 * LINE + FIELD_PAD).clamp(SOURCE_MIN, 440.)
}

/// 用正文实际用的字体量出每段的宽度，折算成输入框里换行后的行数。
/// 英文按词换行会空出半行，所以按 94% 的可用宽度折算，多行的段落再留一行余量。
fn wrapped_lines(text: &str, width: f32) -> usize {
    let physical = width * win::scale() as f32;
    let mut total = 0usize;
    unsafe {
        let dc = GetDC(HWND::default());
        if dc.0.is_null() {
            // 量不了就按字宽估：ASCII 7 像素，其余 16 像素。
            return text
                .split('\n')
                .map(|line| {
                    let w: f32 = line
                        .chars()
                        .map(|c| if c.is_ascii() { 7. } else { 16. })
                        .sum();
                    (w / physical).ceil().max(1.) as usize
                })
                .sum::<usize>()
                .max(1);
        }
        let old = SelectObject(dc, HGDIOBJ(body_font().0));
        for line in text.split('\n') {
            let wide: Vec<u16> = line.trim_end_matches('\r').encode_utf16().collect();
            if wide.is_empty() {
                total += 1;
                continue;
            }
            let mut extent = SIZE { cx: 0, cy: 0 };
            let _ = GetTextExtentPoint32W(dc, &wide, &mut extent);
            let w = extent.cx as f32;
            total += if w <= physical {
                1
            } else {
                (w / (physical * 0.94)).ceil() as usize + 1
            };
        }
        SelectObject(dc, old);
        ReleaseDC(HWND::default(), dc);
    }
    total.max(1)
}
impl Render for Translate {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use Action::*;
        let t = theme::get();
        // 在含有壁纸的首帧中预约交接。快速切回玻璃时旧回调不能关掉新模糊层。
        if self.backdrop.as_mut().is_some_and(|pic| std::mem::take(&mut pic.handoff)) {
            cx.on_next_frame(w, |v, _, _| {
                if backdrop::can_finish_handoff(v.painted, theme::get().material) {
                    backdrop::attach(v.h, CORNER, false);
                }
            });
        }
        let (top, bottom) = if self.painted {
            t.painted()
        } else if self.glass {
            t.veil()
        } else {
            t.frost(false)
        };
        // 窗口把整个矩形铺满，高光由衬底画在窗口外面那一圈。
        let radius = if w.is_maximized() { 0. } else { CORNER as f32 };
        let pin = self.session.pinned;
        let title = row()
            .h(px(TITLE))
            .px(px(9.))
            .child(self.button(
                Pin,
                if pin { "\u{e77a}" } else { "\u{e718}" },
                if pin {
                    "取消置顶"
                } else {
                    "置顶并保留窗口"
                },
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .pl(px(4.))
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .text_color(rgb(if self.error && self.hint.is_none() {
                        t.error
                    } else {
                        t.secondary
                    }))
                    .text_size(px(12.))
                    .child(
                        div()
                            .truncate()
                            .child(self.hint.unwrap_or(&self.status).to_string()),
                    ),
            )
            .child(self.button(History, "\u{e81c}", "翻译历史", cx))
            .child(self.button(Settings, "\u{e713}", "设置", cx))
            .child(self.button(Close, "\u{e711}", "关闭 · Esc", cx));
        let height = f32::from(w.viewport_size().height);
        let width = f32::from(w.viewport_size().width);
        // 视口和窗口对不上（尺寸是在更新里改的）就让消息循环再送一次尺寸。
        unsafe {
            let mut client = RECT::default();
            let _ = GetClientRect(self.h, &mut client);
            let scale = w.scale_factor();
            if !IsIconic(self.h).as_bool()
                && ((width * scale - (client.right - client.left) as f32).abs() > 1.
                    || (height * scale - (client.bottom - client.top) as f32).abs() > 1.)
            {
                let _ = PostMessageW(self.h, WM_SETTLE, WPARAM(0), LPARAM(0));
            }
        }
        let idle = self.results.is_empty() && self.session.job == 0;
        let (mut src_height, mut panel_heights, natural) = self.natural(width);
        if idle {
            src_height = (height - TITLE - LANGUAGES - GUTTER * 2.).clamp(128., 440.);
        } else {
            // 窗口比内容高时把富余的摊给原文框和展开的面板；比内容矮时保持自然高度，让内容区滚动。
            let slack = height - natural;
            if slack > 0. {
                let open: Vec<usize> = self
                    .results
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| !p.folded)
                    .map(|(i, _)| i)
                    .collect();
                let to_src = (slack * 0.35).min((440. - src_height).max(0.));
                src_height += to_src;
                let rest = slack - to_src;
                if open.is_empty() {
                    src_height = (src_height + rest).min(440.);
                } else {
                    let each = rest / open.len() as f32;
                    for i in open {
                        panel_heights[i] += each;
                    }
                }
            }
        }
        let source = sheet(t, self.glass, self.painted)
            .h(px(src_height))
            .pt(px(9.))
            .pb(px(8.))
            .px(px(9.))
            .child(well(t).child(field(self.source)))
            .child(
                row()
                    .mt(px(7.))
                    .child(self.button(CopySource, "\u{e8c8}", "复制原文", cx))
                    .child(self.button(Paste, "\u{e77f}", "粘贴并翻译", cx))
                    .child(self.button(Unwrap, "\u{e8e4}", "智能合并换行", cx))
                    .child(self.button(Clear, "\u{e74d}", "清空原文", cx))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_right()
                            .pr(px(8.))
                            .text_size(px(12.))
                            .text_color(rgb(t.secondary))
                            .child(if self.source_len == 0 {
                                String::new()
                            } else {
                                format!("{} 字", self.source_len)
                            }),
                    )
                    .child(self.button(Go, "\u{f2b7}", "翻译 · Ctrl + Enter", cx)),
            );
        let languages = row()
            .h(px(LANGUAGES))
            .gap(px(5.))
            .child(self.button(From, "", "选择原文语言", cx))
            .child(self.button(Swap, "\u{e8ab}", "交换语言", cx))
            .child(self.button(To, "", "选择目标语言", cx));
        let mut content = div()
            .id("stack")
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(GUTTER))
            .pb(px(GUTTER))
            .child(source)
            .child(languages);
        for (i, p) in self.results.iter().enumerate() {
            let (glyph, title_ink) = if !p.done {
                ("\u{e753}", t.icons.muted)
            } else if p.ok {
                ("\u{e753}", t.icons.accent)
            } else {
                ("\u{e7ba}", t.icons.error)
            };
            // 这一条整条压在面板上（第三层）：圆角和面板对齐，才不会切到面板的角。
            let header = row()
                .h(px(FOLDED - 2.))
                .pl(px(13.))
                .pr(px(4.))
                .rounded(px(14.))
                .when(!t.strong, |b| {
                    b.bg(gpui::rgba(t.accent << 8 | 0x0c))
                })
                .child(icon(glyph, 16.).text_color(rgb(title_ink)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .ml(px(5.))
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(p.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(t.secondary))
                        .mr(px(4.))
                        .child(if p.done {
                            format!("{} ms", p.ms)
                        } else {
                            "…".to_owned()
                        }),
                )
                .children(p.done.then(|| {
                    if p.ok {
                        self.button(CopyResult(i), "\u{e8c8}", "复制此译文", cx)
                    } else {
                        self.button(Retry(i), "\u{e72c}", "重新翻译", cx)
                    }
                }))
                .child(self.button(
                    Collapse(i),
                    if p.folded { "\u{e70d}" } else { "\u{e70e}" },
                    if p.folded {
                        "展开译文"
                    } else {
                        "折叠译文"
                    },
                    cx,
                ));
            let mut panel = sheet(t, self.glass, self.painted)
                .when(i > 0, |b| b.mt(px(RESULTS_GAP)))
                .child(header);
            if !p.folded {
                panel = panel.h(px(panel_heights[i])).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.))
                        .px(px(10.))
                        .pb(px(10.))
                        .child(well(t).child(field(p.field))),
                );
            }
            content = content.child(panel);
        }
        if !self.meta.is_empty() || (self.results.is_empty() && self.session.job != 0) {
            content = content.child(
                row()
                    .justify_center()
                    .h(px(55.))
                    .text_color(rgb(if self.error { t.error } else { t.text }))
                    .child(if self.meta.is_empty() {
                        "正在翻译…".to_owned()
                    } else {
                        self.meta.clone()
                    }),
            );
        }
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .font_family("Microsoft YaHei UI")
                    .text_size(px(13.))
                    .text_color(rgb(t.text))
                    .children(self.backdrop.as_mut().map(|wallpaper| {
                        gpui::img(wallpaper.display(self.h, t, w))
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(gpui::ObjectFit::Fill)
                            .rounded(px(radius))
                    }))
                    .children((self.glass && !self.painted).then(|| {
                        // 衬底里的模糊不带颜色，强调色在这里淡淡地染一层。
                        div().absolute().inset_0().rounded(px(radius)).bg(t.under_gradient())
                    }))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(radius))
                            .bg(gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(gpui::rgba(top), 0.),
                                gpui::linear_color_stop(gpui::rgba(bottom), 1.),
                            )),
                    )
                    .child(title)
                    .child(content),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiple_pins_survive_and_unpinned_is_replaced() {
        let mut list = vec![Session::new(1)];
        let open = |list: &mut Vec<Session>, id| {
            list.retain(|s| !s.replaced_by_next());
            list.push(Session::new(id));
        };
        list[0].pinned = true;
        open(&mut list, 2);
        list[1].pinned = true;
        open(&mut list, 3);
        open(&mut list, 4);
        assert_eq!(list.iter().map(|v| v.job).collect::<Vec<_>>(), [1, 2, 4]);
        list[0].pinned = false;
        open(&mut list, 5);
        assert_eq!(list.iter().map(|v| v.job).collect::<Vec<_>>(), [2, 5]);
    }
    #[test]
    fn height_adapts_to_content_and_services() {
        let tiny = open_height("hello", false, 1);
        assert!(tiny < 400.);
        assert!(open_height("hello", false, 2) > tiny);
        assert!(open_height(&"例子".repeat(5000), false, 3) <= 900.);
        assert!(open_height("one\ntwo\nthree", false, 1) > tiny);
        assert!(open_height("hello", true, 0) >= MIN_HEIGHT);
    }
    #[test]
    fn an_open_window_matches_its_natural_stack() {
        let stack = TITLE
            + GUTTER * 2.
            + LANGUAGES
            + source_height(1)
            + META
            + PANEL_MIN * 2.
            + RESULTS_GAP;
        assert!((open_height("hello", false, 2) - stack).abs() < 0.5);
    }
    #[test]
    fn panels_grow_with_the_text_they_hold() {
        assert_eq!(panel_height(0), PANEL_MIN);
        assert!(panel_height(8) > panel_height(1));
        assert!(source_height(1) >= SOURCE_MIN && source_height(99) <= SOURCE_MAX);
        assert_eq!(wrapped_lines("", field_width(414.)), 1);
        assert_eq!(wrapped_lines("hello\r\nworld", field_width(414.)), 2);
        assert!(wrapped_lines(&"字".repeat(400), field_width(414.)) > 8);
    }
    #[test]
    fn service_commands_are_independent() {
        use std::collections::HashSet;
        let mut keys = HashSet::new();
        for i in 0..100 {
            assert!(keys.insert(Action::Collapse(i).key()));
            assert!(keys.insert(Action::CopyResult(i).key()));
            assert!(keys.insert(Action::Retry(i).key()));
        }
        assert!(keys.insert(Action::CopySource.key()));
        assert!(keys.insert(Action::Copy.key()));
    }
    #[test]
    fn stale_results_are_not_delivered() {
        let mut first = Session::new(1);
        first.pinned = true;
        let mut next = Session::new(2);
        assert!(first.accepts(1));
        assert!(!next.accepts(1));
        next.job = 3;
        assert!(!next.accepts(2));
        assert!(next.accepts(3));
        next.job = 0;
        assert!(!next.accepts(3));
        assert!(!next.accepts(0));
    }
}

/// 保活窗口正在被压回去：拦住自己触发的重入。
static SEALING: AtomicBool = AtomicBool::new(false);

/// 保活窗口的 HWND。
fn hwnd_of(w: &Window) -> HWND {
    match HasWindowHandle::window_handle(w).unwrap().as_raw() {
        RawWindowHandle::Win32(h) => win::from_raw(h.hwnd.get()),
        _ => unreachable!(),
    }
}

/// 保活窗口永远不该出现在桌面上。GPUI 在显示器变化时会把「从未显示过」的窗口显示出来
/// （`handle_display_change_msg`），而它带 `WS_EX_NOREDIRECTIONBITMAP`，于是变成一块
/// 透明、还会吃掉点击的大矩形。这里把它压成 8×8、设成点击穿透，并拦下任何显示它的企图。
fn seal(h: HWND) {
    unsafe {
        let _ = SetWindowPos(
            h,
            None::<&HWND>,
            0,
            0,
            win::s(8),
            win::s(8),
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        );
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let _ = SetWindowLongPtrW(
            h,
            GWL_EXSTYLE,
            ex | WS_EX_TRANSPARENT.0 as isize | WS_EX_NOACTIVATE.0 as isize,
        );
        let _ = SetWindowSubclass(h, Some(keep_hidden), 1, 0);
    }
}

/// 任何把保活窗口显示出来的企图都压回去；重入时直接放行，免得自己和自己打架。
unsafe extern "system" fn keep_hidden(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        WM_NCDESTROY => {
            let _ = windows::Win32::UI::Shell::RemoveWindowSubclass(h, Some(keep_hidden), id);
        }
        // 有人想把它显示出来：直接在 WINDOWPOS 里改成「隐藏」，这次显示就不生效。
        WM_WINDOWPOSCHANGING => {
            let pwp = l.0 as *mut WINDOWPOS;
            if !pwp.is_null() {
                let flags = (*pwp).flags.0;
                (*pwp).flags = SET_WINDOW_POS_FLAGS((flags | SWP_HIDEWINDOW.0) & !SWP_SHOWWINDOW.0);
            }
        }
        WM_SHOWWINDOW if w.0 != 0 => {
            if !SEALING.swap(true, Ordering::SeqCst) {
                let _ = ShowWindow(h, SW_HIDE);
                SEALING.store(false, Ordering::SeqCst);
            }
        }
        WM_DISPLAYCHANGE => {
            if !SEALING.swap(true, Ordering::SeqCst) {
                if IsWindowVisible(h).as_bool() {
                    let _ = ShowWindow(h, SW_HIDE);
                }
                SEALING.store(false, Ordering::SeqCst);
            }
        }
        _ => {}
    }
    DefSubclassProc(h, msg, w, l)
}
