//! Non-modal GPUI main window. The hidden Win32 host owns the tray and hooks;
//! the translation workspace has its own lifetime and never enumerates this view.
pub(super) mod backdrop;
pub(super) mod draft;
mod editor;
pub(super) mod native;
mod view;

use super::{
    history::{HistoryAct, Pending, Records},
    service_dlg::{EditorAct, ServiceForm},
    theme, translate,
};
use crate::{
    app,
    config::{Appearance, Service},
    glossary,
    platform::win,
    util::{one_line, unix_now},
};
use draft::*;
use gpui::{
    px, size, App, AppContext, Bounds, Context, Pixels, ScrollHandle, TitlebarOptions, Window,
    WindowBounds, WindowHandle, WindowOptions,
};
use native::{Controls, Popup};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use windows::Win32::Foundation::HWND;

/// 关于页的项目地址；点击后用系统默认浏览器打开。
const REPO_URL: &str = "https://github.com/lrc146/QingYi";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Adjustment { Transparency, Intensity, Red, Green, Blue }
impl Adjustment {
    fn shift(self) -> Option<u32> {
        match self {
            Self::Red => Some(16), Self::Green => Some(8), Self::Blue => Some(0),
            _ => None,
        }
    }
    fn max(self) -> u8 { if self.shift().is_some() { 255 } else { 100 } }
    fn value(self, look: &Appearance) -> u8 {
        match self {
            Self::Transparency => look.transparency.min(100),
            Self::Intensity => look.intensity.min(100),
            _ => (theme::swatch(&look.accent) >> self.shift().unwrap()) as u8,
        }
    }
    fn apply(self, look: &mut Appearance, value: u8) {
        let value = value.min(self.max());
        if self.value(look) == value { return; }
        match self {
            Self::Transparency => look.transparency = value,
            Self::Intensity => look.intensity = value,
            _ => {
                let shift = self.shift().unwrap();
                let color = (theme::swatch(&look.accent) & !(255 << shift)) | (u32::from(value) << shift);
                look.accent = format!("#{color:06x}");
            }
        }
    }
    fn from_pointer(self, x: Pixels, bounds: Bounds<Pixels>) -> u8 {
        let width = (f32::from(bounds.size.width) - 16.).max(1.);
        let end = f32::from(self.max());
        ((f32::from(x - bounds.origin.x) - 8.) * end / width).round().clamp(0., end) as u8
    }
}
#[derive(Clone, Copy)]
struct Drag {
    which: Adjustment,
    value: u8,
    bounds: Bounds<Pixels>,
}
impl Drag {
    fn look(self, original: &Appearance) -> Appearance {
        let mut look = original.clone();
        self.which.apply(&mut look, self.value);
        look
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    Nav(Page),
    Input,
    Record(HistoryAct),
    Editor(EditorAct),
    Save,
    Revert,
    Quit,
    OpenRepo,
    Toggle(Flag),
    Look(Look),
    PickColor,
    Step(Adjustment, bool),
    ResetLevels,
    Edit(usize),
    Choose(Picker),
    Proxy(usize),
    AddService,
    EditService(usize),
    Test(usize),
    Enable(usize),
    Move(usize, bool),
    Delete(usize),
    AddTerm,
    RemoveTerm(usize),
    Import,
    Export,
    TermPage(usize),
    PickDataDir,
    ResetDataDir,
}
#[derive(Clone, Copy)]
pub enum Key {
    Run(Act),
    Tab(bool, Option<usize>),
    Page(bool),
    Escape,
    Activate,
    Arrow(bool),
    Scroll(bool),
}
pub enum Signal {
    Show(Option<Page>),
    HistoryChanged,
    RequestQuit,
    Theme,
    Backdrop,
    Dpi,
    Assistant(bool),
    Changed(usize),
    Commit,
    Focus,
    Mouse,
    CancelDrag,
    Key(Key),
    Color(u32),
    Picked(Picker, usize),
    EditorTested(u64, bool, String),
    Remove(usize),
    Tested(u64, bool, String),
    Terms(bool, Result<usize, String>),
    DataDir(Option<String>),
}
fn emit(signal: Signal) {
    translate::send(translate::Event::Preferences(signal));
}
/// 合成器要求创建它的线程上有调度队列；应用启动时就在主线程上建好。
pub fn prepare() {
    if translate::composed() {
        backdrop::prepare();
    }
}
pub fn open() {
    emit(Signal::Show(None));
}
pub fn open_history() {
    emit(Signal::Show(Some(Page::History)));
}
pub fn history_changed() {
    emit(Signal::HistoryChanged);
}
pub fn request_quit() {
    emit(Signal::RequestQuit);
}
pub fn assistant_changed(on: bool) {
    emit(Signal::Assistant(on));
}

fn main_size(work: (i32, i32), scale: f32) -> (f32, f32) {
    let fit =
        |n: i32, min: f32, preferred: f32| (n as f32 / scale.max(0.5) - 24.).clamp(min, preferred);
    (fit(work.0, 688., 900.), fit(work.1, 438., 672.))
}
fn existing(cx: &App) -> Option<WindowHandle<Settings>> {
    cx.windows()
        .into_iter()
        .find_map(|w| w.downcast::<Settings>())
}
pub(super) fn dispatch(cx: &mut App, signal: Signal) {
    if let Some(handle) = existing(cx) {
        let _ = handle.update(cx, |v, w, cx| v.receive(signal, w, cx));
    } else if matches!(signal, Signal::RequestQuit) {
        app::quit();
    } else if let Signal::Show(target) = signal {
        let area = win::work_area(win::cursor_pos());
        let (width, height) = main_size(
            (area.right - area.left, area.bottom - area.top),
            win::scale() as f32,
        );
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(688.), px(438.))),
            titlebar: Some(TitlebarOptions {
                title: Some(
                    if crate::util::preview() {
                        "设置 — 轻译 · 预览"
                    } else {
                        "设置 — 轻译"
                    }
                    .into(),
                ),
                appears_transparent: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        match cx.open_window(opts, |w, cx| {
            cx.new(|_| {
                let mut settings = Settings::new(translate::native(w));
                if let Some(page) = target {
                    settings.navigate(page);
                }
                settings
            })
        }) {
            Ok(h) => {
                let _ = h.update(cx, |v, _, _| native::reveal(v.h, true));
            }
            Err(e) => app::notify("无法打开轻译设置", &e.to_string(), 1),
        }
    }
}

/// 设置窗口自己画磨砂背景，只需要 DWM 去掉灰边并跟随深浅色。
fn material(h: HWND) {
    let t = theme::get();
    if translate::composed() {
        t.window(h);
    } else {
        t.frame(h);
    }
}

type FocusRect = Rc<Cell<Bounds<Pixels>>>;
struct Settings {
    h: HWND,
    fields: Controls,
    /// 窗口下面有一层磨砂：窗口、卡片和导航栏都改用通透的那套颜色。
    glass: bool,
    /// 那层磨砂是应用自己画的模糊壁纸，而不是系统的实时亚克力。
    painted: bool,
    backdrop: Option<backdrop::WallpaperImage>,
    brand: Option<(u32, std::sync::Arc<gpui::RenderImage>)>,
    /// 关于页的 GitHub 图标，按图标色缓存，颜色变了才重建。
    repo_icon: Option<(u32, std::sync::Arc<gpui::Image>)>,
    page: Page,
    draft: Draft,
    /// 上一次写进配置的内容。
    saved: Draft,
    /// 打开设置时的内容：“撤销本次”回到这里。
    origin: Draft,
    effective: [String; 6],
    notice: Option<(bool, String)>,
    invalid: Option<usize>,
    direction: usize,
    terms_page: usize,
    terms: Vec<glossary::Term>,
    records: Records,
    form: Option<ServiceForm>,
    sheet_scroll: ScrollHandle,
    probe_id: u64,
    test_id: u64,
    testing: Option<usize>,
    test_note: Option<(bool, String)>,
    scroll: ScrollHandle,
    nav_scroll: ScrollHandle,
    keyboard: Option<Act>,
    dragging: Option<Drag>,
    preview_queued: bool,
    /// 鼠标正停在标题栏的关闭按钮上：悬停样式里的 text_color 到不了字形，只能靠状态改色。
    close_hovered: bool,
    order: RefCell<Vec<(Act, FocusRect)>>,
}
impl Settings {
    fn new(h: HWND) -> Self {
        material(h);
        let saved = Draft::new(app::config_snapshot());
        Self {
            h,
            fields: Controls::new(h, &saved),
            glass: false,
            painted: false,
            backdrop: None,
            brand: None,
            repo_icon: None,
            page: Page::General,
            draft: saved.clone(),
            origin: saved.clone(),
            saved,
            effective: app::effective_hotkeys(),
            notice: None,
            invalid: None,
            direction: 0,
            terms_page: 0,
            terms: Vec::new(),
            records: Records::default(),
            form: None,
            sheet_scroll: ScrollHandle::new(),
            probe_id: 0,
            test_id: 0,
            testing: None,
            test_note: None,
            scroll: ScrollHandle::new(),
            nav_scroll: ScrollHandle::new(),
            keyboard: None,
            dragging: None,
            preview_queued: false,
            close_hovered: false,
            order: RefCell::new(Vec::new()),
        }
    }
    /// 本次打开设置以来有没有改动。改动已经自动保存，这里只决定能不能撤销。
    fn dirty(&self) -> bool {
        self.draft != self.origin
    }
    fn note(&mut self, text: impl Into<String>) {
        self.notice = Some((false, text.into()));
    }
    fn error(&mut self, text: impl Into<String>) {
        self.notice = Some((true, text.into()));
    }
    fn edited(&mut self) {
        self.notice = None;
        self.invalid = None;
    }
    fn display_look(&self) -> std::borrow::Cow<'_, Appearance> {
        let original = &self.draft.cfg.appearance;
        match self.dragging {
            Some(drag) => std::borrow::Cow::Owned(drag.look(original)),
            None => std::borrow::Cow::Borrowed(original),
        }
    }
    // 一帧只处理最后一个位置；拖动期间不改草稿、持久配置或系统材质。
    fn preview_drag(&mut self, drag: Drag, w: &mut Window, cx: &mut Context<Self>) {
        self.dragging = Some(drag);
        if self.preview_queued { return; }
        self.preview_queued = true;
        cx.on_next_frame(w, |v, _, cx| {
            v.preview_queued = false;
            let Some(drag) = v.dragging else { return };
            if theme::preview(&drag.look(&v.draft.cfg.appearance)) {
                translate::send(translate::Event::Preview);
            }
            cx.notify();
        });
    }
    fn cancel_drag(&mut self) {
        if self.dragging.take().is_some() && theme::clear_preview() {
            translate::send(translate::Event::Preview);
        }
    }
    fn set_level(&mut self, which: Adjustment, value: u8, w: &mut Window, cx: &mut Context<Self>) {
        let had_preview = self.dragging.take().is_some() && theme::clear_preview();
        let previous = self.saved.cfg.appearance.clone();
        let look = &mut self.draft.cfg.appearance;
        if which.value(look) != value {
            which.apply(look, value);
            self.edited();
            self.commit(w, cx, false);
            // 保存失败时让滑杆和实际生效的外观一致，保留错误提示。
            self.draft.cfg.appearance = self.saved.cfg.appearance.clone();
        }
        // 正常变更已由 save_config 发布 Theme；原地松开或保存失败则只撤销预览。
        if had_preview && self.saved.cfg.appearance == previous {
            translate::send(translate::Event::Preview);
        }
        cx.notify();
    }
    /// 重画窗口背后的磨砂层：毛玻璃用贴在下面的衬底窗口实时模糊，壁纸自己画，
    /// 纯色什么都不画。
    ///
    /// 壁纸随主题和强调色重新校正，移动或缩放不重采样。
    fn refresh_backdrop(&mut self, w: &mut Window) {
        let t = theme::committed();
        backdrop::material(t);
        // 衬底窗口总是要：毛玻璃时它还负责模糊，壁纸和纯色时只画高光和投影。
        // DWM 不接受背景材质时 attach 返回 false（Windows 10），往下退回壁纸。
        let live = !t.solid
            && t.material == theme::Material::Glass
            && translate::composed()
            && backdrop::attach(self.h, native::CORNER, true);
        let was_live = self.glass && !self.painted;
        let handoff = backdrop::refresh_image(&mut self.backdrop, self.h, t, live, was_live, w);
        if !live && !handoff {
            backdrop::attach(self.h, native::CORNER, false);
        }
        self.painted = self.backdrop.is_some();
        self.glass = live || self.painted;
    }
    fn reset_test(&mut self) {
        self.testing = None;
        self.test_id = self.test_id.wrapping_add(1);
        self.test_note = None;
    }
    fn refresh_terms(&mut self) {
        self.terms = app::glossary_terms();
        self.terms_page = self.terms_page.min(last_page(self.terms.len()));
    }
    fn navigate(&mut self, page: Page) {
        self.cancel_drag();
        self.fields.hide();
        self.records.pending = None;
        self.page = page;
        if page == Page::History {
            self.records.refresh();
        }
        self.keyboard = None;
        self.scroll.set_offset(Default::default());
        if page == Page::Terms {
            self.refresh_terms();
        }
        if page == Page::Keys {
            self.effective = app::effective_hotkeys();
        }
        self.notice = None;
    }
    fn sync_assistant(&mut self, on: bool) {
        self.draft.sync_assistant(&mut self.saved, on);
        self.origin.cfg.selection.enabled = on;
        self.effective = app::effective_hotkeys();
    }
    fn receive(&mut self, s: Signal, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(s, Signal::Show(_) | Signal::RequestQuit | Signal::Theme | Signal::Color(_)) {
            self.cancel_drag();
        }
        match s {
            Signal::Show(target) => {
                if app::shared().modal {
                    return;
                }
                // 先把还没提交的输入框内容存掉，再取“本次打开”的快照。
                self.commit(w, cx, false);
                self.origin = self.saved.clone();
                if let Some(page) = target {
                    self.navigate(page);
                } else if self.page == Page::History {
                    self.records.pending = None;
                    self.records.refresh();
                }
                native::reveal(self.h, false);
            }
            Signal::HistoryChanged => {
                if self.page != Page::History {
                    return;
                }
                self.records.refresh();
                self.notice = None;
            }
            Signal::RequestQuit => {
                self.invalid = None;
                self.commit(w, cx, false);
                let dirty = self.invalid.is_some() || self.form.is_some();
                if dirty {
                    native::reveal(self.h, false);
                }
                native::post(self.h, Popup::Quit(dirty));
            }
            Signal::Theme => {
                material(self.h);
                self.refresh_backdrop(w);
                self.fields.refresh(self.h);
            }
            Signal::Backdrop => self.refresh_backdrop(w),
            Signal::Dpi => self.fields.refresh(self.h),
            Signal::Assistant(on) => self.sync_assistant(on),
            Signal::Changed(i) => {
                if i == SEARCH {
                    let query = win::get_text(self.fields.edits[SEARCH]);
                    if self.page != Page::History || self.records.query == query {
                        return;
                    }
                    self.records.filter(query);
                    self.scroll.set_offset(Default::default());
                    self.notice = None;
                    cx.notify();
                    return;
                }
                if (SVC_NAME..=SVC_EMAIL).contains(&i) {
                    if let Some(form) = self.form.as_mut() {
                        form.changed();
                        cx.notify();
                    }
                    return;
                }
                if i >= SOURCE || !win::exists(self.fields.edits[i]) {
                    return;
                }
                let value = win::get_text(self.fields.edits[i]);
                if self.draft.text[i] == value {
                    return;
                }
                self.draft.text[i] = value;
                self.edited();
            }
            Signal::Focus => {
                if let Some(i) = self.fields.focused() {
                    self.keyboard = Some(Act::Edit(i));
                }
            }
            Signal::Commit => self.commit(w, cx, false),
            Signal::Mouse => self.keyboard = None,
            Signal::CancelDrag => self.cancel_drag(),
            Signal::Key(k) => self.key(k, w, cx),
            Signal::Color(rgb) => {
                self.draft.cfg.appearance.accent = format!("#{rgb:06x}");
                self.edited();
                self.commit(w, cx, false);
            }
            Signal::Picked(p, index) => {
                p.set(&mut self.draft.cfg, &mut self.direction, index);
                self.edited();
                self.commit(w, cx, false);
            }
            Signal::EditorTested(id, ok, message) => {
                if let Some(form) = self.form.as_mut() {
                    form.receive(id, ok, message);
                }
            }
            Signal::Remove(i) => {
                if i < self.draft.cfg.services.len() {
                    self.draft.cfg.services.remove(i);
                    self.reset_test();
                    self.edited();
                    self.commit(w, cx, false);
                }
            }
            Signal::Tested(id, ok, text) => {
                if self.test_id != id {
                    return;
                }
                self.testing = None;
                self.test_note = Some((ok, text));
            }
            Signal::Terms(import, result) => match result {
                Ok(n) => {
                    if import {
                        self.refresh_terms();
                        self.terms_page = 0;
                    }
                    self.note(format!(
                        "已{} {n} 条术语",
                        if import { "导入" } else { "导出" }
                    ));
                }
                Err(e) => self.error(e),
            },
            Signal::DataDir(path) => self.apply_data_dir(path, cx),
        }
        cx.notify();
    }
    /// 改动立即生效：校验通过就写进配置，写不进去的只提示、不写入。
    /// `explicit` 是用户主动要求保存（回车、Ctrl+S），失败时会跳到出错的输入框。
    fn commit(&mut self, w: &mut Window, cx: &mut Context<Self>, explicit: bool) {
        self.fields.read(&mut self.draft);
        let on = app::shared().cfg.selection.enabled;
        self.sync_assistant(on);
        if self.draft == self.saved {
            return;
        }
        let focused = self.fields.focused();
        let mut restored = None;
        let mut cfg = None;
        for _ in 0..=SOURCE {
            match self.draft.validate() {
                Ok(valid) => {
                    cfg = Some(valid);
                    break;
                }
                Err(Invalid(i, message)) => {
                    if Some(i) == focused {
                        // 还在编辑的非法内容留在框里，只提示、不写入。
                        self.invalid = Some(i);
                        self.error(message);
                        if explicit {
                            self.navigate(page_of(i));
                            cx.on_next_frame(w, move |v, w, cx| {
                                if v.invalid == Some(i) && v.page == page_of(i) {
                                    v.focus_item(Act::Edit(i), w, cx);
                                    cx.notify();
                                }
                            });
                        }
                        return;
                    }
                    // 其余输入框里的非法内容退回已保存的值，免得它卡住别的改动。
                    self.draft.text[i] = self.saved.text[i].clone();
                    self.fields.bind(&self.draft);
                    restored = Some(message);
                }
            }
        }
        let Some(cfg) = cfg else {
            self.error("设置中有无法保存的内容");
            return;
        };
        if let Err(e) = app::save_config(cfg) {
            self.error(e);
            return;
        }
        self.saved = Draft::new(app::config_snapshot());
        self.draft = self.saved.clone();
        self.fields.bind(&self.saved);
        if self.page == Page::History {
            self.records.refresh();
        }
        self.effective = app::effective_hotkeys();
        self.invalid = None;
        if self.effective.iter().any(|s| s.is_empty()) {
            self.error("已保存，部分快捷键未能注册");
        } else if self.effective.iter().map(String::as_str).ne(self
            .saved
            .cfg
            .hotkeys
            .list())
        {
            self.note("已保存，部分组合已改用备用快捷键");
        } else if let Some(message) = restored {
            self.error(format!("{message}，已恢复为保存的值"));
        } else {
            self.note("设置已保存");
        }
    }
    /// 切换数据目录：立即生效并写进配置。草稿里同步成新值，免得之后的保存把它改回去。
    fn apply_data_dir(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        match app::set_data_dir(path) {
            Ok(message) => {
                let value = app::config_snapshot().general.data_dir;
                for d in [&mut self.draft, &mut self.saved, &mut self.origin] {
                    d.cfg.general.data_dir = value.clone();
                }
                self.records.refresh();
                self.refresh_terms();
                self.note(message);
            }
            Err(message) => self.error(message),
        }
        cx.notify();
    }
    fn record_action(&mut self, action: HistoryAct, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != draft::Page::History {
            return;
        }
        use HistoryAct::*;
        self.notice = None;
        if action != Confirm {
            self.records.pending = None;
        }
        match action {
            Reset => {
                win::set_text(self.fields.edits[SEARCH], "");
                self.records.filter(String::new());
                self.scroll.set_offset(Default::default());
                self.focus_item(Act::Edit(SEARCH), w, cx);
            }
            Page(n) => {
                self.records.page(n);
                self.scroll.set_offset(Default::default());
            }
            Expand(id) => self.records.toggle(id),
            Copy(id, index) => match self.records.copy(id, index) {
                Ok(message) => self.note(message),
                Err(message) => self.error(message),
            },
            Translate(id) => {
                if let Some(e) = self.records.data.get(id) {
                    app::load_into_translate(&e.source, &e.from, &e.to);
                }
            }
            Delete(id) => {
                if self.records.data.get(id).is_some() {
                    self.records.pending = Some(Pending::Delete(id));
                }
            }
            Clear => {
                if self.records.data.total > 0 {
                    self.records.pending = Some(Pending::Clear(self.records.data.revision));
                }
            }
            Cancel => {}
            Confirm => {
                match self.records.confirm() {
                    Ok(message) => self.note(message),
                    Err(message) => self.error(message),
                }
                if self.records.query.is_empty() {
                    win::set_text(self.fields.edits[SEARCH], "");
                }
            }
        }
    }
    fn act(&mut self, a: Act, w: &mut Window, cx: &mut Context<Self>) {
        if app::shared().modal {
            return;
        }
        use Act::*;
        self.cancel_drag();
        if self.editing_service() && !matches!(a, Editor(_) | Edit(SVC_NAME..=SVC_EMAIL)) {
            return;
        }
        match a {
            Nav(p) => self.navigate(p),
            Input => app::open_input_translate(),
            Record(action) => self.record_action(action, w, cx),
            Editor(action) => self.editor_action(action, w, cx),
            Save => self.commit(w, cx, true),
            Revert => {
                if self.form.is_some() {
                    self.close_editor();
                }
                self.draft = self.origin.clone();
                self.fields.bind(&self.draft);
                self.fields.hide();
                self.invalid = None;
                self.reset_test();
                self.commit(w, cx, false);
                if self.page == Page::History {
                    self.records.refresh();
                }
                self.note("已撤销本次更改");
            }
            Quit => request_quit(),
            OpenRepo => {
                if !win::open_url(REPO_URL) {
                    self.note("无法打开浏览器，请手动访问项目地址");
                }
            }
            Edit(i) => {
                if let Some(&h) = self.fields.edits.get(i) {
                    win::focus(h);
                }
            }
            Toggle(flag) => {
                let value = flag.value(&mut self.draft.cfg);
                *value = !*value;
                self.edited();
                self.commit(w, cx, false);
            }
            Look(what) => {
                what.set(&mut self.draft.cfg.appearance);
                self.edited();
                self.commit(w, cx, false);
            }
            PickColor => native::post(self.h, Popup::Color(theme::swatch(&self.draft.cfg.appearance.accent))),
            Step(which, up) => {
                let current = which.value(&self.draft.cfg.appearance);
                self.set_level(which, if up { current.saturating_add(1).min(which.max()) } else { current.saturating_sub(1) }, w, cx);
            }
            ResetLevels => {
                let a = &mut self.draft.cfg.appearance;
                let defaults = Appearance::default();
                a.transparency = defaults.transparency;
                a.intensity = defaults.intensity;
                self.edited();
                self.commit(w, cx, false);
            }
            Choose(p) => native::post(
                self.h,
                Popup::Pick(p, p.index(&self.draft.cfg, self.direction)),
            ),
            Proxy(i) => {
                if let Some(&mode) = PROXY_MODES.get(i) {
                    self.draft.cfg.proxy.mode = mode.into();
                    if mode != "custom" {
                        win::hide(self.fields.edits[PROXY]);
                    }
                    self.edited();
                    self.commit(w, cx, false);
                }
            }
            AddService => self.open_editor(None, w, cx),
            EditService(i) => self.open_editor(Some(i), w, cx),
            Test(i) => {
                if self.testing.is_some() {
                    return;
                }
                let Some(svc) = self.draft.cfg.services.get(i).cloned() else {
                    return;
                };
                self.reset_test();
                self.testing = Some(i);
                let id = self.test_id;
                app::probe_service(svc, move |o| {
                    let name = one_line(&o.name, 20);
                    let text = format!("{name}  ·  {}", editor::probe_message(&o));
                    emit(Signal::Tested(id, o.ok, text));
                });
            }
            Enable(i) => {
                if let Some(s) = self.draft.cfg.services.get_mut(i) {
                    s.enabled = !s.enabled;
                    self.edited();
                    self.commit(w, cx, false);
                }
            }
            Move(i, up) => {
                let len = self.draft.cfg.services.len();
                let to = if up {
                    i.wrapping_sub(1)
                } else {
                    i.saturating_add(1)
                };
                if i < len && to < len {
                    self.draft.cfg.services.swap(i, to);
                    self.edited();
                    self.reset_test();
                    self.commit(w, cx, false);
                }
            }
            Delete(i) => {
                if let Some(s) = self.draft.cfg.services.get(i) {
                    native::post(self.h, Popup::Delete(i, s.name.clone()));
                }
            }
            AddTerm => {
                let src = win::get_text(self.fields.edits[SOURCE]);
                let dst = win::get_text(self.fields.edits[TARGET]);
                let (_, from, to) = glossary::DIRECTIONS[self.direction];
                if app::glossary_add(&src, &dst, from, to) {
                    for i in [SOURCE, TARGET] {
                        win::set_text(self.fields.edits[i], "");
                    }
                    self.refresh_terms();
                    self.terms_page = 0;
                    self.note("术语已保存");
                    win::focus(self.fields.edits[SOURCE]);
                } else {
                    self.error("原文和译文都不能为空");
                }
            }
            RemoveTerm(i) => {
                if i < self.terms.len() {
                    app::glossary_remove(i);
                    self.refresh_terms();
                    self.note("已移除术语");
                }
            }
            Import | Export => native::post(self.h, Popup::File(a == Import)),
            PickDataDir => native::post(self.h, Popup::Folder),
            ResetDataDir => self.apply_data_dir(None, cx),
            TermPage(n) => {
                self.terms_page = n.min(last_page(self.terms.len()));
                self.scroll.set_offset(Default::default());
            }
        }
        cx.notify();
    }
    fn focus_item(&mut self, a: Act, w: &mut Window, cx: &mut Context<Self>) {
        let bounds = self
            .order
            .borrow()
            .iter()
            .find(|(act, _)| *act == a)
            .map(|(_, r)| r.get());
        let handle = match a {
            Act::Nav(Page::About) | Act::Save | Act::Revert | Act::Input => None,
            Act::Nav(_) => Some(&self.nav_scroll),
            Act::Editor(EditorAct::Provider(_)) | Act::Edit(SVC_NAME..=SVC_EMAIL) => {
                Some(&self.sheet_scroll)
            }
            Act::Editor(_)
            | Act::Edit(SEARCH)
            | Act::Record(
                HistoryAct::Reset
                | HistoryAct::Clear
                | HistoryAct::Confirm
                | HistoryAct::Cancel
                | HistoryAct::Page(_),
            ) => None,
            _ => Some(&self.scroll),
        };
        if let (Some(handle), Some(rect)) = (handle, bounds) {
            let b = handle.bounds();
            let mut off = handle.offset();
            if rect.top() < b.top() + px(4.) {
                off.y += b.top() + px(4.) - rect.top();
            } else if rect.bottom() > b.bottom() - px(4.) {
                off.y += b.bottom() - px(4.) - rect.bottom();
            }
            handle.set_offset(off);
        }
        self.keyboard = Some(a);
        if let Act::Edit(i) = a {
            // The field may be hidden until the new scroll position is painted.
            cx.on_next_frame(w, move |v, _, _| {
                if v.keyboard == Some(Act::Edit(i)) {
                    v.fields.focus_later(v.h, i);
                }
            });
        } else {
            win::focus(self.h);
        }
    }
    fn key(&mut self, key: Key, w: &mut Window, cx: &mut Context<Self>) {
        if self.dragging.is_some() && matches!(key, Key::Escape) {
            self.cancel_drag();
            return;
        }
        if self.editing_service() {
            match key {
                Key::Escape => {
                    self.close_editor();
                    return;
                }
                Key::Page(_) | Key::Arrow(_) => return,
                Key::Run(Act::Save) => {
                    self.editor_action(EditorAct::Submit, w, cx);
                    return;
                }
                Key::Scroll(up) => {
                    let mut offset = self.sheet_scroll.offset();
                    offset.y += px(if up { 130. } else { -130. });
                    self.sheet_scroll.set_offset(offset);
                    return;
                }
                _ => {}
            }
        }
        match key {
            Key::Run(Act::Edit(SEARCH)) => {
                if self.page == Page::History {
                    self.focus_item(Act::Edit(SEARCH), w, cx);
                }
            }
            Key::Run(a) => self.act(a, w, cx),
            Key::Tab(back, field) => {
                let current = field.map(Act::Edit).or(self.keyboard);
                let a = {
                    let order = self.order.borrow();
                    let n = order.len();
                    if n == 0 {
                        return;
                    }
                    let next = match order.iter().position(|(a, _)| Some(*a) == current) {
                        Some(i) if back => (i + n - 1) % n,
                        Some(i) => (i + 1) % n,
                        None if back => n - 1,
                        None => 0,
                    };
                    order[next].0
                };
                self.focus_item(a, w, cx);
            }
            Key::Activate => {
                if let Some(a) = self.keyboard {
                    self.act(a, w, cx);
                }
            }
            Key::Escape => {
                if self.records.pending.take().is_some() {
                    self.keyboard = None;
                } else if self.fields.focused() == Some(SEARCH) && !self.records.query.is_empty() {
                    self.record_action(HistoryAct::Reset, w, cx);
                } else if self.fields.focused().is_some() {
                    win::focus(self.h);
                    self.keyboard = None;
                } else {
                    native::hide(self.h);
                }
            }
            Key::Page(back) | Key::Arrow(back)
                if matches!(key, Key::Page(_))
                    || matches!(self.keyboard, Some(Act::Nav(_)) | None) =>
            {
                let current = match self.keyboard {
                    Some(Act::Nav(p)) => p,
                    _ => self.page,
                };
                let next = current.next(back);
                self.navigate(next);
                self.focus_item(Act::Nav(next), w, cx);
            }
            Key::Scroll(up) | Key::Arrow(up) => {
                let step = if matches!(key, Key::Scroll(_)) {
                    self.scroll.bounds().size.height - px(32.)
                } else {
                    px(48.)
                };
                let mut offset = self.scroll.offset();
                if up {
                    offset.y += step;
                } else {
                    offset.y -= step;
                }
                self.scroll.set_offset(offset);
            }
            Key::Page(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slider_uses_track_centres_and_clamps_pointer_outside() {
        let b = Bounds::new(gpui::point(px(34.), px(0.)), size(px(176.), px(30.)));
        for (x, value) in [(0., 0), (42., 0), (122., 50), (202., 100), (300., 100)] {
            assert_eq!(Adjustment::Transparency.from_pointer(px(x), b), value);
        }
    }
    #[test]
    fn rgb_channels_round_trip_and_leave_other_values_alone() {
        let mut look = Appearance { accent: "#123456".into(), ..Default::default() };
        for (channel, expected) in [(Adjustment::Red, "#ff3456"), (Adjustment::Green, "#ffff56"), (Adjustment::Blue, "#ffffff")] {
            for value in 0..=255 {
                channel.apply(&mut look, value);
                assert_eq!(channel.value(&look), value);
            }
            assert_eq!(look.accent, expected);
        }
        assert_eq!((look.transparency, look.intensity), (85, 20));
    }
    #[test]
    fn dragging_previews_from_the_original_without_mutating_it() {
        let original = Appearance::default();
        let bounds = Bounds::new(gpui::point(px(12.), px(0.)), size(px(272.), px(30.)));
        for which in [Adjustment::Transparency, Adjustment::Intensity, Adjustment::Red, Adjustment::Green, Adjustment::Blue] {
            assert_eq!(which.from_pointer(px(-1.), bounds), 0);
            assert_eq!(which.from_pointer(px(400.), bounds), which.max());
            for value in 0..=which.max() {
                let x = 20. + 256. * value as f32 / which.max() as f32;
                assert_eq!(which.from_pointer(px(x), bounds), value);
                let drag = Drag { which, value, bounds };
                let preview = drag.look(&original);
                assert_eq!(which.value(&preview), value);
                if value == which.value(&original) { assert_eq!(preview, original); }
            }
        }
        assert_eq!(original, Appearance::default());
    }
    #[test]
    fn primary_window_respects_work_area_and_scale() {
        assert_eq!(main_size((1920, 1040), 1.), (900., 672.));
        assert_eq!(main_size((1536, 900), 1.5), (900., 576.));
        assert_eq!(main_size((1366, 720), 1.25), (900., 552.));
    }
}
