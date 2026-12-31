//! 右下角的轻量提示（不抢焦点，自动消失）。
use crate::platform::win;
use crate::ui::theme::{self, bgr};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_HIDE: usize = 1;
/// windows 0.58 没有导出这个常量。
const WM_MOUSE_LEAVE: u32 = 0x02A3;

pub struct Toast {
    title: String,
    text: String,
    kind: i32,
    w: i32,
    h: i32,
    /// 鼠标停在提示上：底色压一档，点一下就关掉。
    hover: bool,
}

static HWND_TOAST: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

pub fn create() {
    win::register_class("QingYiToast", Some(proc), None, None);
    let st = Box::new(Toast {
        title: String::new(),
        text: String::new(),
        kind: 0,
        w: 0,
        h: 0,
        hover: false,
    });
    let hwnd = win::create(
        WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        "QingYiToast",
        "",
        WINDOW_STYLE(WS_POPUP.0),
        0,
        0,
        10,
        10,
        None,
        0,
        Some(Box::into_raw(st) as *const c_void),
    );
    HWND_TOAST.store(hwnd.0, Ordering::SeqCst);
}

pub fn retheme() {
    let h = HWND(HWND_TOAST.load(Ordering::SeqCst));
    if !h.0.is_null() && win::visible(h) {
        unsafe { let _ = InvalidateRect(h, None, BOOL(0)); }
    }
}

fn text_width(s: &str) -> i32 {
    unsafe {
        let hdc = GetDC(HWND::default());
        let old = SelectObject(hdc, HGDIOBJ(win::font().0));
        let w: Vec<u16> = s.encode_utf16().collect();
        let mut sz = SIZE::default();
        GetTextExtentPoint32W(hdc, &w, &mut sz);
        SelectObject(hdc, old);
        ReleaseDC(HWND::default(), hdc);
        sz.cx
    }
}

/// kind 为 0 表示普通提示，非 0 表示错误提示（红色，停留更久）。
pub fn show(title: &str, text: &str, kind: i32) {
    let h = HWND(HWND_TOAST.load(Ordering::SeqCst));
    let st = win::state_ptr::<Toast>(h);
    if st.is_null() {
        return;
    }
    let w = (text_width(text).max(text_width(title)) + win::s(44)).clamp(win::s(240), win::s(460));
    let hgt = win::s(60);
    unsafe {
        (*st).title = title.to_string();
        (*st).text = text.to_string();
        (*st).kind = kind;
        (*st).w = w;
        (*st).h = hgt;
        (*st).hover = false;
        let wa = win::work_area(win::cursor_pos());
        win::round_corners(h, w, hgt, win::s(20));
        win::place(
            h,
            wa.right - w - win::s(16),
            wa.bottom - hgt - win::s(16),
            w,
            hgt,
            true,
        );
        InvalidateRect(h, None, BOOL(0));
        SetTimer(h, TIMER_HIDE, if kind == 0 { 1800 } else { 3200 }, None);
    }
}

pub fn hide() {
    let h = HWND(HWND_TOAST.load(Ordering::SeqCst));
    if h.0.is_null() {
        return;
    }
    win::hide(h);
    unsafe {
        let _ = KillTimer(h, TIMER_HIDE);
    }
}

unsafe fn paint(hwnd: HWND, st: *mut Toast) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let (w, h) = ((*st).w, (*st).h);
    let rc = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    let t = theme::get();
    let border = CreateSolidBrush(COLORREF(bgr(t.line)));
    FillRect(hdc, &rc, border);
    let _ = DeleteObject(HGDIOBJ(border.0));
    let body = if (*st).hover {
        t.lifted(t.surface) >> 8
    } else {
        t.surface
    };
    let pen = CreatePen(PS_SOLID, 1, COLORREF(bgr(body)));
    let white = CreateSolidBrush(COLORREF(bgr(body)));
    let op = SelectObject(hdc, HGDIOBJ(pen.0));
    let ob = SelectObject(hdc, HGDIOBJ(white.0));
    RoundRect(hdc, 1, 1, w - 1, h - 1, win::s(20), win::s(20));
    SelectObject(hdc, op);
    SelectObject(hdc, ob);
    let _ = DeleteObject(HGDIOBJ(pen.0));
    let _ = DeleteObject(HGDIOBJ(white.0));
    let accent = CreateSolidBrush(COLORREF(if (*st).kind == 0 {
        bgr(t.accent)
    } else {
        bgr(t.error)
    }));
    let bar = RECT {
        left: win::s(12),
        top: win::s(13),
        right: win::s(16),
        bottom: h - win::s(13),
    };
    FillRect(hdc, &bar, accent);
    let _ = DeleteObject(HGDIOBJ(accent.0));
    SetBkMode(hdc, TRANSPARENT);
    let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
    let mut title: Vec<u16> = (*st).title.encode_utf16().collect();
    let mut r = RECT {
        left: win::s(26),
        top: win::s(9),
        right: w - win::s(12),
        bottom: win::s(29),
    };
    SelectObject(hdc, HGDIOBJ(win::font_bold().0));
    SetTextColor(
        hdc,
        COLORREF(if (*st).kind == 0 {
            bgr(t.text)
        } else {
            bgr(t.error)
        }),
    );
    DrawTextW(hdc, &mut title, &mut r, flags);
    let mut t2: Vec<u16> = (*st).text.encode_utf16().collect();
    let mut r2 = RECT {
        left: win::s(26),
        top: win::s(30),
        right: w - win::s(12),
        bottom: h - win::s(8),
    };
    SelectObject(hdc, HGDIOBJ(win::font().0));
    SetTextColor(hdc, COLORREF(bgr(t.secondary)));
    DrawTextW(hdc, &mut t2, &mut r2, flags);
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(l.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, w, l);
    }
    if msg == WM_NCDESTROY {
        win::take_state::<Toast>(hwnd);
        return LRESULT(0);
    }
    let st = win::state_ptr::<Toast>(hwnd);
    if st.is_null() {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    match msg {
        WM_PAINT => {
            paint(hwnd, st);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !(*st).hover {
                (*st).hover = true;
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
                let _ = InvalidateRect(hwnd, None, BOOL(0));
            }
            LRESULT(0)
        }
        WM_MOUSE_LEAVE => {
            (*st).hover = false;
            let _ = InvalidateRect(hwnd, None, BOOL(0));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            hide();
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => LRESULT(0),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            hide();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}
