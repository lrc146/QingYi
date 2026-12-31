//! Native children for IME and accessibility. Popups are posted rather than
//! opened in GPUI event listeners: an OS popup may run a nested message pump.
use super::{backdrop, draft::*, emit, Act, Key, Signal};
use crate::{
    app,
    platform::{icon, tray, win},
    ui::{common, service_dlg::EditorAct, theme, translate},
};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::{
    Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::*,
    UI::{
        Controls::{EM_GETFIRSTVISIBLELINE, EM_GETLINECOUNT, EM_SETLIMITTEXT, EM_SETSEL},
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{GetFocus, GetKeyState, VK_CONTROL, VK_SHIFT},
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const FIRST: usize = 3100;
const WM_POPUP: u32 = WM_APP + 312;
const WM_FIELD_FOCUS: u32 = WM_APP + 313;
const WM_REVEAL: u32 = WM_APP + 314;
// Showing a minimized window can synchronously trigger activation, layout and
// a GPUI redraw. Dispatch it only after GPUI releases its App and Window borrows.
pub fn reveal(h: HWND, center: bool) {
    unsafe {
        let _ = PostMessageW(h, WM_REVEAL, WPARAM(center as usize), LPARAM(0));
    }
}
pub fn hide(h: HWND) {
    unsafe {
        let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// 设置窗口四角的圆角半径（逻辑像素）。系统的窗口圆角只有约 8 像素，
/// 这里按 Smooth 设置页的玻璃圆角取更大的值。窗口不再用区域裁剪（区域是锯齿的，
/// 还和衬底差一个像素）：衬底按同一个半径裁剪，窗口自己向内收 1 像素并按圆角绘制。
pub const CORNER: i32 = 28;
/// 点在不在圆角之外。圆角外的那一小块不拦点击，交给下面的窗口。
pub(crate) fn outside_corner(h: HWND, x: i32, y: i32, corner: i32) -> bool {
    unsafe {
        if IsZoomed(h).as_bool() {
            return false;
        }
        let r = win::window_rect(h);
        let (w, hgt) = (r.right - r.left, r.bottom - r.top);
        let radius = corner * GetDpiForWindow(h).max(96) as i32 / 96;
        let dx = if x < radius {
            radius - x
        } else if x >= w - radius {
            x - (w - radius - 1)
        } else {
            0
        };
        let dy = if y < radius {
            radius - y
        } else if y >= hgt - radius {
            y - (hgt - radius - 1)
        } else {
            0
        };
        dx * dx + dy * dy > radius * radius
    }
}
/// 鼠标悬停的输入框；`usize::MAX` 表示没有。GPUI 的悬停状态记在这里，
/// 原生输入框重画时读它——框和文字框要用同一个底色。
static HOVER: AtomicUsize = AtomicUsize::new(usize::MAX);
/// 现在悬停的输入框。
pub fn hovered() -> Option<usize> {
    match HOVER.load(Ordering::Relaxed) {
        usize::MAX => None,
        i => Some(i),
    }
}
/// 悬停进出输入框：记下状态并让新旧两个输入框重画，返回状态有没有变。
/// 离开时只有当前悬停的就是它才清掉——鼠标从一个输入框直接滑到下一个时，
/// 两个回调的先后顺序不定。
pub fn set_hover(field: usize, on: bool, edits: &[HWND; FIELDS]) -> bool {
    let prev = HOVER.load(Ordering::Relaxed);
    let next = if on && field < FIELDS {
        field
    } else if prev == field {
        usize::MAX
    } else {
        prev
    };
    if prev == next {
        return false;
    }
    HOVER.store(next, Ordering::Relaxed);
    for index in [prev, next] {
        if index < FIELDS && win::exists(edits[index]) {
            unsafe {
                let _ = InvalidateRect(edits[index], None, BOOL(1));
            }
        }
    }
    true
}
pub struct Controls {
    pub edits: [HWND; FIELDS],
    font: HFONT,
    dpi: u32,
}
impl Controls {
    pub fn new(h: HWND, d: &Draft) -> Self {
        unsafe {
            SetWindowLongW(
                h,
                GWL_STYLE,
                GetWindowLongW(h, GWL_STYLE) | WS_CLIPCHILDREN.0 as i32,
            );
        }
        let edits = std::array::from_fn(|i| {
            let ex = if translate::composed() {
                WS_EX_LAYERED
            } else {
                WINDOW_EX_STYLE(0)
            };
            let style = match i {
                SVC_KEY => ES_AUTOHSCROLL | ES_PASSWORD,
                SVC_PROMPT => ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN,
                _ => ES_AUTOHSCROLL,
            };
            let edit = win::create(
                ex,
                "EDIT",
                d.text.get(i).map(String::as_str).unwrap_or(""),
                WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | style as u32),
                0,
                0,
                1,
                1,
                Some(h),
                (FIRST + i) as i32,
                None,
            );
            if !edit.0.is_null() {
                unsafe {
                    if translate::composed() {
                        let _ = SetLayeredWindowAttributes(edit, COLORREF(0), 255, LWA_ALPHA);
                    }
                    let limit = match i {
                        PROXY | SVC_URL => 4096,
                        SOURCE | TARGET | SVC_PROMPT | SVC_KEY => 32767,
                        SEARCH | SVC_MODEL | SVC_NAME | SVC_EMAIL => 512,
                        _ => 64,
                    };
                    SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(limit), LPARAM(0));
                    let _ = SetWindowSubclass(edit, Some(editor), 2, win::raw(h) as usize);
                }
            }
            edit
        });
        let mut this = Self {
            edits,
            font: HFONT::default(),
            dpi: 0,
        };
        this.refresh(h);
        unsafe {
            let _ = SetWindowSubclass(h, Some(parent), 2, 0);
            // The frame is worked out again with the subclass in place, so the
            // client area grows to the whole window from here on.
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
        this
    }
    pub fn refresh(&mut self, h: HWND) {
        let dpi = unsafe { GetDpiForWindow(h) }.max(1);
        if self.dpi != dpi {
            icon::apply(h);
            let next = win::make_font_at(10, false, dpi);
            if !next.0.is_null() {
                for edit in self.edits {
                    if win::exists(edit) {
                        win::set_font(edit, next);
                    }
                }
                if !self.font.0.is_null() {
                    unsafe {
                        let _ = DeleteObject(HGDIOBJ(self.font.0));
                    }
                }
                self.font = next;
                self.dpi = dpi;
            }
        }
        for edit in self.edits {
            if win::exists(edit) {
                unsafe {
                    let _ = InvalidateRect(edit, None, BOOL(1));
                }
            }
        }
    }
    pub fn hide(&self) {
        HOVER.store(usize::MAX, Ordering::Relaxed);
        QUIET.with(|q| q.set(true));
        for edit in self.edits {
            if win::exists(edit) {
                win::hide(edit);
            }
        }
        QUIET.with(|q| q.set(false));
    }
    pub fn read(&self, d: &mut Draft) {
        for (i, s) in d.text.iter_mut().enumerate() {
            if win::exists(self.edits[i]) {
                *s = win::get_text(self.edits[i]);
            }
        }
    }
    pub fn bind(&self, d: &Draft) {
        for (i, s) in d.text.iter().enumerate() {
            let edit = self.edits[i];
            if win::exists(edit) && win::get_text(edit) != *s {
                win::set_text(edit, s);
            }
        }
    }
    pub fn focused(&self) -> Option<usize> {
        let focus = unsafe { GetFocus() };
        self.edits
            .iter()
            .position(|&h| !h.0.is_null() && focus == h)
    }
    pub fn focus_later(&self, h: HWND, i: usize) {
        unsafe {
            let _ = PostMessageW(h, WM_FIELD_FOCUS, WPARAM(i), LPARAM(0));
        }
    }
}
impl Drop for Controls {
    fn drop(&mut self) {
        for edit in self.edits {
            if win::exists(edit) {
                win::set_font(edit, win::font());
            }
        }
        if !self.font.0.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
            }
        }
    }
}

pub enum Popup {
    Color(u32),
    Pick(Picker, usize),
    Delete(usize, String),
    File(bool),
    Folder,
    Quit(bool),
}
thread_local! { static PENDING: RefCell<Option<Popup>> = const { RefCell::new(None) }; }
// 自己隐藏输入框时不让它触发保存。
thread_local! { static QUIET: Cell<bool> = const { Cell::new(false) }; }
pub fn post(h: HWND, popup: Popup) {
    PENDING.with(|q| {
        if q.borrow().is_none()
            && unsafe { PostMessageW(h, WM_POPUP, WPARAM(0), LPARAM(0)) }.is_ok()
        {
            *q.borrow_mut() = Some(popup);
        }
    });
}
fn popup(h: HWND, request: Popup) {
    match request {
        Popup::Color(rgb) => {
            use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CHOOSECOLORW, CC_FULLOPEN, CC_RGBINIT};
            // 系统对话框运行嵌套消息循环，必须通过 WM_POPUP 脱离 GPUI 借用后打开。
            let mut custom = [COLORREF(0xffffff); 16];
            let mut picker = CHOOSECOLORW {
                lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
                hwndOwner: h,
                rgbResult: COLORREF(theme::bgr(rgb)),
                lpCustColors: custom.as_mut_ptr(),
                Flags: CC_RGBINIT | CC_FULLOPEN,
                ..Default::default()
            };
            if unsafe { ChooseColorW(&mut picker) }.as_bool() {
                emit(Signal::Color(theme::bgr(picker.rgbResult.0)));
            }
        }
        Popup::Pick(p, current) => {
            let items: Vec<_> = p
                .options()
                .iter()
                .enumerate()
                .map(|(i, (name, _))| (*name, 1 + i as u32, i == current))
                .collect();
            let chosen = tray::menu(h, &items);
            if chosen > 0 {
                emit(Signal::Picked(p, chosen as usize - 1));
            }
        }
        Popup::Delete(i, name) => {
            if common::confirm(h, &format!("移除翻译服务“{name}”？此操作立即生效。"))
            {
                emit(Signal::Remove(i));
            }
        }
        Popup::File(import) => {
            let filter = "CSV 文件 (*.csv)\0*.csv\0所有文件 (*.*)\0*.*\0";
            let (label, file) = if import {
                ("导入术语库", "")
            } else {
                ("导出术语库", "glossary.csv")
            };
            if let Some(path) = common::pick_file(h, !import, label, filter, file) {
                let result = if import {
                    app::glossary_import(&path)
                } else {
                    app::glossary_export(&path)
                };
                emit(Signal::Terms(import, result));
            }
        }
        Popup::Folder => {
            if let Some(path) = common::pick_folder(h, "选择数据目录") {
                emit(Signal::DataDir(Some(path.to_string_lossy().to_string())));
            }
        }
        Popup::Quit(dirty) => {
            if !dirty || common::confirm(h, "有设置未能通过校验，仍要退出轻译？")
            {
                app::quit();
            }
        }
    }
}
fn keypress(vk: usize, field: Option<usize>) -> bool {
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    let key = match vk {
        70 if ctrl => Key::Run(Act::Edit(SEARCH)),
        83 if ctrl => Key::Run(Act::Save),
        9 if ctrl => Key::Page(shift),
        9 => Key::Tab(shift, field),
        27 => Key::Escape,
        13 if field == Some(SOURCE) || field == Some(TARGET) => Key::Run(Act::AddTerm),
        13 if field == Some(SEARCH) => return true,
        13 if field == Some(SVC_PROMPT) && !ctrl => return false,
        13 if matches!(field, Some(SVC_NAME..=SVC_EMAIL)) => {
            Key::Run(Act::Editor(EditorAct::Submit))
        }
        13 if field.is_some() => Key::Run(Act::Save),
        13 | 32 if field.is_none() => Key::Activate,
        38 | 40 if field.is_none() => Key::Arrow(vk == 38),
        33 | 34 => Key::Scroll(vk == 33),
        _ => return false,
    };
    emit(Signal::Key(key));
    true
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
        // GPUI insets the client area by the resize border, which leaves a band
        // of unpainted window around the content: that band is the grey edge.
        // The window region already carries the shape, so the client area takes
        // the whole window. Maximized windows keep the insets that keep the
        // content on screen.
        WM_NCCALCSIZE if !IsZoomed(h).as_bool() => return LRESULT(0),
        // 圆角外的那一小块不拦点击：交给下面的窗口。
        WM_NCHITTEST => {
            let (x, y) = ((l.0 & 0xffff) as i16 as i32, (l.0 >> 16) as i16 as i32);
            let r = win::window_rect(h);
            if outside_corner(h, x - r.left, y - r.top, CORNER) {
                return LRESULT(-1);
            }
        }
        WM_REVEAL => {
            if app::shared().modal {
                return LRESULT(0);
            }
            if w.0 != 0 {
                let area = win::work_area(win::cursor_pos());
                let r = win::window_rect(h);
                win::center_on(
                    h,
                    (r.right - r.left).min(area.right - area.left),
                    (r.bottom - r.top).min(area.bottom - area.top),
                );
            }
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            } else if !win::visible(h) {
                win::show(h);
            }
            win::foreground(h);
            backdrop::sync(h);
            emit(Signal::Backdrop);
            return LRESULT(0);
        }
        WM_POPUP => {
            let req = PENDING.with(|q| q.take());
            if let Some(req) = req {
                if !app::shared().modal {
                    app::shared().modal = true;
                    popup(h, req);
                    app::shared().modal = false;
                }
            }
            return LRESULT(0);
        }
        WM_FIELD_FOCUS if w.0 < FIELDS && win::is_foreground(h) => {
            if let Ok(edit) = GetDlgItem(h, (FIRST + w.0) as i32) {
                if win::visible(edit) {
                    win::focus(edit);
                    SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
                }
            }
            return LRESULT(0);
        }
        WM_CANCELMODE => emit(Signal::CancelDrag),
        WM_CAPTURECHANGED if l.0 != 0 => emit(Signal::CancelDrag),
        WM_CLOSE => {
            emit(Signal::CancelDrag);
            // Preserve the unsaved form and the current page while in the tray.
            if !app::shared().modal {
                win::hide(h);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN if keypress(w.0, None) => return LRESULT(0),
        WM_LBUTTONDOWN => {
            if GetFocus() != h {
                win::focus(h);
            }
            emit(Signal::Mouse);
        }
        WM_SHOWWINDOW => {
            backdrop::sync(h);
            if w.0 != 0 {
                emit(Signal::Backdrop);
            }
        }
        // 层叠顺序变化时衬底要跟着贴在设置窗口下面。
        WM_WINDOWPOSCHANGED | WM_ACTIVATE => {
            if msg == WM_ACTIVATE && w.0 & 0xffff == 0 { emit(Signal::CancelDrag); }
            if !backdrop::sync(h) {
                emit(Signal::Backdrop);
            }
        }
        WM_MOVE | WM_SIZE | WM_EXITSIZEMOVE => {
            backdrop::sync(h);
            emit(Signal::Backdrop);
        }
        WM_DPICHANGED => {
            backdrop::sync(h);
            emit(Signal::Dpi);
        }
        WM_DESTROY => backdrop::destroy(h),
        // 获得焦点或鼠标悬停的输入框用提示色：GPUI 画的框和原生输入框要始终是同一个颜色。
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let edit = win::from_raw(l.0);
            let index = (GetDlgCtrlID(edit) as usize).wrapping_sub(FIRST);
            let hint = GetFocus() == edit || (index < FIELDS && hovered() == Some(index));
            return common::field_color(HDC(w.0 as *mut _), hint);
        }
        WM_COMMAND => {
            let index = (w.0 & 0xffff).wrapping_sub(FIRST);
            if index < FIELDS && l.0 != 0 {
                match (w.0 >> 16) as u32 {
                    EN_CHANGE if index < SOURCE || index >= SEARCH => {
                        if index >= SEARCH {
                            let _ = InvalidateRect(win::from_raw(l.0), None, BOOL(1));
                        }
                        emit(Signal::Changed(index));
                    }
                    EN_SETFOCUS => {
                        // 底色跟着焦点走，重画一次。
                        let _ = InvalidateRect(win::from_raw(l.0), None, BOOL(1));
                        emit(Signal::Focus);
                    }
                    EN_KILLFOCUS => {
                        let _ = InvalidateRect(win::from_raw(l.0), None, BOOL(1));
                        emit(Signal::Focus);
                        // 离开输入框就把内容存掉；自己隐藏输入框时不触发。
                        if index < SOURCE && !QUIET.with(Cell::get) {
                            emit(Signal::Commit);
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    DefSubclassProc(h, msg, w, l)
}
fn hint(index: usize) -> Option<&'static str> {
    Some(match index {
        SEARCH => "搜索原文或译文",
        SVC_NAME => "为服务起一个名称",
        SVC_URL => "https://api.example.com/v1",
        SVC_KEY => "输入服务提供方的密钥",
        SVC_MODEL => "输入模型标识",
        SVC_PROMPT => "选填，使用 {target} 表示目标语言",
        SVC_EMAIL => "选填，例如 name@example.com",
        _ => return None,
    })
}
// Native cue banners are single-line and do not use the selected dark theme.
unsafe fn draw_hint(edit: HWND, text: &str) {
    let dc = GetDC(edit);
    let font = SendMessageW(edit, WM_GETFONT, WPARAM(0), LPARAM(0));
    let old = SelectObject(dc, HGDIOBJ(font.0 as *mut _));
    let mut rc = Default::default();
    let _ = GetClientRect(edit, &mut rc);
    rc.left += win::s(2);
    let mut label: Vec<u16> = text.encode_utf16().collect();
    let t = theme::get();
    let color = t.secondary;
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, COLORREF(theme::bgr(color)));
    DrawTextW(
        dc,
        &mut label,
        &mut rc,
        DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    SelectObject(dc, old);
    ReleaseDC(edit, dc);
}
unsafe extern "system" fn editor(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    owner: usize,
) -> LRESULT {
    let index = (GetDlgCtrlID(h) as usize).wrapping_sub(FIRST);
    if msg == WM_PAINT {
        let result = DefSubclassProc(h, msg, w, l);
        if let Some(text) = hint(index) {
            if GetWindowTextLengthW(h) == 0 {
                draw_hint(h, text);
            }
        }
        return result;
    }
    if msg == WM_SETTEXT && index == SVC_PROMPT {
        // WM_SETTEXT on a multiline EDIT does not generate EN_CHANGE.
        let result = DefSubclassProc(h, msg, w, l);
        emit(Signal::Changed(index));
        return result;
    }
    if msg == WM_MOUSEWHEEL {
        if index == SVC_PROMPT {
            let lines = SendMessageW(h, EM_GETLINECOUNT, WPARAM(0), LPARAM(0)).0 as i32;
            let first = SendMessageW(h, EM_GETFIRSTVISIBLELINE, WPARAM(0), LPARAM(0)).0 as i32;
            let mut rc = Default::default();
            let _ = GetClientRect(h, &mut rc);
            let up = (w.0 >> 16) as i16 > 0;
            if (up && first > 0) || (!up && (lines - first) * win::s(18) > rc.bottom + win::s(3)) {
                return DefSubclassProc(h, msg, w, l);
            }
        }
        let _ = PostMessageW(win::from_raw(owner as isize), msg, w, l);
        return LRESULT(0);
    }
    if msg == WM_KEYDOWN {
        if keypress(w.0, Some(index)) {
            return LRESULT(0);
        }
        if w.0 == 65 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
            SendMessageW(h, EM_SETSEL, WPARAM(0), LPARAM(-1));
            return LRESULT(0);
        }
        // GPUI translates its own key events only. The modal Win32 pump already
        // performs this step, so never translate twice while it is active.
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
        && (matches!(w.0, 1 | 6 | 9 | 10 | 19 | 27) || (w.0 == 13 && index != SVC_PROMPT))
    {
        return LRESULT(0);
    }
    DefSubclassProc(h, msg, w, l)
}
