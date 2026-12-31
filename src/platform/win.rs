//! Win32 基础封装：窗口类、字体、通用控件辅助、坐标与工作区。
use crate::util::{from_wide, WStr};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, Sleep};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

static MAIN: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static INST: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static FONT: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static FONT_BOLD: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static DPI: AtomicU32 = AtomicU32::new(96);

pub fn set_hwnd(h: HWND) {
    MAIN.store(h.0, Ordering::SeqCst);
}

pub fn hwnd() -> HWND {
    HWND(MAIN.load(Ordering::SeqCst))
}

pub fn raw(h: HWND) -> isize {
    h.0 as isize
}

pub fn from_raw(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

pub fn instance() -> HINSTANCE {
    HINSTANCE(INST.load(Ordering::SeqCst))
}

/// 用系统默认浏览器打开链接；系统拒绝时返回 false。
pub fn open_url(url: &str) -> bool {
    let ret = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    ret.0 as isize > 32
}

/// 进程启动时调用一次：记录模块句柄、开启每显示器 DPI 感知、创建全局字体。
pub fn init() {
    unsafe {
        if let Ok(m) = GetModuleHandleW(None::<&PCWSTR>) {
            INST.store(m.0, Ordering::SeqCst);
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem();
        DPI.store(if dpi == 0 { 96 } else { dpi }, Ordering::SeqCst);
        FONT.store(make_font(9, false).0, Ordering::SeqCst);
        FONT_BOLD.store(make_font(9, true).0, Ordering::SeqCst);
    }
}

pub fn dpi() -> u32 {
    DPI.load(Ordering::SeqCst)
}

pub fn scale() -> f64 {
    dpi() as f64 / 96.0
}

/// 把 96dpi 下的像素值换算成当前 DPI 下的像素值。
pub fn s(v: i32) -> i32 {
    (v as f64 * scale()).round() as i32
}

pub fn font() -> HFONT {
    HFONT(FONT.load(Ordering::SeqCst))
}

pub fn font_bold() -> HFONT {
    HFONT(FONT_BOLD.load(Ordering::SeqCst))
}

pub fn make_font(pt: i32, bold: bool) -> HFONT {
    make_font_at(pt, bold, dpi())
}

pub fn make_font_at(pt: i32, bold: bool, dpi: u32) -> HFONT {
    make_face_at("Microsoft YaHei UI", pt, bold, dpi)
}

pub fn make_face_at(family: &str, pt: i32, bold: bool, dpi: u32) -> HFONT {
    unsafe {
        let mut lf = LOGFONTW::default();
        lf.lfHeight = -((pt as f64 * dpi as f64 / 72.0).round() as i32);
        lf.lfWeight = if bold { 700 } else { 400 };
        lf.lfCharSet = DEFAULT_CHARSET;
        lf.lfOutPrecision = OUT_DEFAULT_PRECIS;
        lf.lfClipPrecision = CLIP_DEFAULT_PRECIS;
        lf.lfQuality = CLEARTYPE_QUALITY;
        let face = WStr::new(family);
        let n = face.0.len().min(31);
        lf.lfFaceName[..n].copy_from_slice(&face.0[..n]);
        CreateFontIndirectW(&lf)
    }
}

/// 注册窗口类。类名会被系统保存指针，因此这里把字符串泄漏到进程结束。
pub fn register_class(name: &str, proc: WNDPROC, bg: Option<HBRUSH>, icon: Option<HICON>) {
    unsafe {
        let cls: &'static [u16] = Box::leak(WStr::new(name).0.into_boxed_slice());
        let icon = icon.unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: proc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance(),
            hIcon: icon,
            hCursor: LoadCursorW(None::<&HINSTANCE>, IDC_ARROW).unwrap_or_default(),
            hbrBackground: bg.unwrap_or_default(),
            lpszMenuName: PCWSTR(null_mut()),
            lpszClassName: PCWSTR(cls.as_ptr()),
            hIconSm: icon,
        };
        RegisterClassExW(&wc);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn create(
    ex: WINDOW_EX_STYLE,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    parent: Option<HWND>,
    id: i32,
    param: Option<*const c_void>,
) -> HWND {
    let c = WStr::new(class);
    let t = WStr::new(text);
    let menu = HMENU(id as *mut c_void);
    unsafe {
        let h = CreateWindowExW(
            ex,
            c.as_ptr(),
            t.as_ptr(),
            style,
            x,
            y,
            w,
            h,
            parent.as_ref(),
            if id != 0 { Some(&menu) } else { None::<&HMENU> },
            Some(&instance()),
            param,
        )
        .unwrap_or_default();
        if !h.0.is_null() {
            SendMessageW(h, WM_SETFONT, WPARAM(font().0 as usize), LPARAM(1));
        }
        h
    }
}

/// 创建子控件。style 由调用方用 WS_* / BS_* / ES_* 等常量按位或得到。
#[allow(clippy::too_many_arguments)]
pub fn child(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: i32,
) -> HWND {
    create(
        WINDOW_EX_STYLE(0),
        class,
        text,
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
        x,
        y,
        w,
        h,
        Some(parent),
        id,
        None,
    )
}

pub fn set_text(h: HWND, s: &str) {
    let w = WStr::new(s);
    unsafe {
        let _ = SetWindowTextW(h, w.as_ptr());
    }
}

pub fn get_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize + 2];
        let got = GetWindowTextW(h, &mut buf);
        from_wide(&buf[..got.max(0) as usize])
    }
}

pub fn set_font(h: HWND, f: HFONT) {
    unsafe {
        SendMessageW(h, WM_SETFONT, WPARAM(f.0 as usize), LPARAM(1));
    }
}

pub fn set_check(h: HWND, on: bool) {
    let v = if on { BST_CHECKED.0 } else { BST_UNCHECKED.0 };
    unsafe {
        SendMessageW(h, BM_SETCHECK, WPARAM(v as usize), LPARAM(0));
    }
}

pub fn is_checked(h: HWND) -> bool {
    unsafe { SendMessageW(h, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 as u32 == BST_CHECKED.0 }
}

fn send(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(h, msg, WPARAM(w), LPARAM(l)).0 }
}

pub fn combo_add(h: HWND, s: &str) -> i32 {
    let w = WStr::new(s);
    send(h, CB_ADDSTRING, 0, w.as_ptr().0 as isize) as i32
}

pub fn combo_set(h: HWND, i: i32) {
    send(h, CB_SETCURSEL, i.max(0) as usize, 0);
}

pub fn combo_sel(h: HWND) -> i32 {
    send(h, CB_GETCURSEL, 0, 0) as i32
}

pub fn combo_count(h: HWND) -> i32 {
    send(h, CB_GETCOUNT, 0, 0) as i32
}

pub fn combo_text(h: HWND, i: i32) -> String {
    let n = send(h, CB_GETLBTEXTLEN, i.max(0) as usize, 0);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    send(h, CB_GETLBTEXT, i.max(0) as usize, buf.as_mut_ptr() as isize);
    from_wide(&buf)
}

pub fn combo_reset(h: HWND) {
    send(h, CB_RESETCONTENT, 0, 0);
}

pub fn lb_add(h: HWND, s: &str) -> i32 {
    let w = WStr::new(s);
    send(h, LB_ADDSTRING, 0, w.as_ptr().0 as isize) as i32
}

pub fn lb_set(h: HWND, i: i32) {
    send(h, LB_SETCURSEL, i.max(0) as usize, 0);
}

pub fn lb_sel(h: HWND) -> i32 {
    send(h, LB_GETCURSEL, 0, 0) as i32
}

pub fn lb_count(h: HWND) -> i32 {
    send(h, LB_GETCOUNT, 0, 0) as i32
}

pub fn lb_text(h: HWND, i: i32) -> String {
    let n = send(h, LB_GETTEXTLEN, i.max(0) as usize, 0);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    send(h, LB_GETTEXT, i.max(0) as usize, buf.as_mut_ptr() as isize);
    from_wide(&buf)
}

pub fn lb_reset(h: HWND) {
    send(h, LB_RESETCONTENT, 0, 0);
}

/// 窗口状态保存在 GWLP_USERDATA 里，随窗口销毁释放。
pub fn set_state<T>(h: HWND, st: Box<T>) {
    unsafe {
        SetWindowLongPtrW(h, GWLP_USERDATA, Box::into_raw(st) as isize);
    }
}

pub fn state<'a, T>(h: HWND) -> Option<&'a mut T> {
    unsafe {
        let p = GetWindowLongPtrW(h, GWLP_USERDATA);
        if p == 0 {
            None
        } else {
            Some(&mut *(p as *mut T))
        }
    }
}

/// 以裸指针读取窗口状态。窗口过程里用它按字段取值，避免在可重入的调用期间持有可变引用。
pub fn state_ptr<T>(h: HWND) -> *mut T {
    unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) as *mut T }
}

pub fn take_state<T>(h: HWND) -> Option<Box<T>> {
    unsafe {
        let p = GetWindowLongPtrW(h, GWLP_USERDATA);
        if p == 0 {
            None
        } else {
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            Some(Box::from_raw(p as *mut T))
        }
    }
}

pub const A_LEFT: u32 = 1;
pub const A_TOP: u32 = 2;
pub const A_RIGHT: u32 = 4;
pub const A_BOTTOM: u32 = 8;

/// 简单的锚点式布局：记录初始矩形和参考尺寸，窗口变化时按固定的边重新摆放。
pub struct Anchor {
    pub h: HWND,
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
    pub flags: u32,
    pub rw: i32,
    pub rh: i32,
}

impl Anchor {
    pub fn new(h: HWND, l: i32, t: i32, r: i32, b: i32, flags: u32, rw: i32, rh: i32) -> Anchor {
        Anchor { h, l, t, r, b, flags, rw, rh }
    }

    pub fn apply(&self, w: i32, hgt: i32) {
        let mut x1 = self.l;
        let mut y1 = self.t;
        let mut x2 = self.r;
        let mut y2 = self.b;
        if self.flags & A_RIGHT != 0 {
            x2 = w - (self.rw - self.r);
            if self.flags & A_LEFT == 0 {
                x1 = x2 - (self.r - self.l);
            }
        }
        if self.flags & A_BOTTOM != 0 {
            y2 = hgt - (self.rh - self.b);
            if self.flags & A_TOP == 0 {
                y1 = y2 - (self.b - self.t);
            }
        }
        unsafe {
            let _ = SetWindowPos(self.h, None::<&HWND>, x1, y1, (x2 - x1).max(1), (y2 - y1).max(1), SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

pub fn work_area(pt: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        }
    }
}

pub fn clamp_to_work(mut rc: RECT, pt: POINT) -> RECT {
    let wa = work_area(pt);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if rc.right > wa.right {
        rc.left = wa.right - w;
        rc.right = wa.right;
    }
    if rc.bottom > wa.bottom {
        rc.top = wa.bottom - h;
        rc.bottom = wa.bottom;
    }
    if rc.left < wa.left {
        rc.left = wa.left;
        rc.right = rc.left + w;
    }
    if rc.top < wa.top {
        rc.top = wa.top;
        rc.bottom = rc.top + h;
    }
    rc
}

/// 按想要的客户区尺寸换算窗口尺寸（含标题栏和边框）。
pub fn window_size_for_client(style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, cw: i32, ch: i32) -> (i32, i32) {
    let mut r = RECT { left: 0, top: 0, right: cw, bottom: ch };
    unsafe {
        let _ = AdjustWindowRectEx(&mut r, style, BOOL(0), ex);
    }
    (r.right - r.left, r.bottom - r.top)
}

pub fn center_on(h: HWND, w: i32, hgt: i32) {
    let wa = work_area(cursor_pos());
    let x = wa.left + (wa.right - wa.left - w) / 2;
    let y = wa.top + (wa.bottom - wa.top - hgt) / 2;
    unsafe {
        let _ = SetWindowPos(h, None::<&HWND>, x, y, w, hgt, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

pub fn place(h: HWND, x: i32, y: i32, w: i32, hgt: i32, topmost: bool) {
    unsafe {
        let after = if topmost { Some(&HWND_TOPMOST) } else { None::<&HWND> };
        let _ = SetWindowPos(h, after, x, y, w, hgt, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

pub fn show(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_SHOW);
    }
}

pub fn show_no_activate(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    }
}

pub fn hide(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_HIDE);
    }
}

pub fn visible(h: HWND) -> bool {
    unsafe { IsWindowVisible(h).as_bool() }
}

pub fn exists(h: HWND) -> bool {
    unsafe { !h.0.is_null() && IsWindow(h).as_bool() }
}

pub fn focus(h: HWND) {
    unsafe {
        let _ = SetFocus(h);
    }
}

pub fn enable(h: HWND, on: bool) {
    unsafe {
        EnableWindow(h, BOOL(on as i32));
    }
}

pub fn foreground(h: HWND) {
    unsafe {
        let _ = SetForegroundWindow(h);
    }
}

pub fn is_foreground(h: HWND) -> bool {
    unsafe { GetForegroundWindow() == h }
}

/// 点所在的顶层窗口是不是 root：确认鼠标确实停在目标窗口上。
pub fn point_in_root(pt: POINT, root: HWND) -> bool {
    unsafe {
        let h = WindowFromPoint(pt);
        !h.0.is_null() && GetAncestor(h, GA_ROOT) == root
    }
}

/// 把窗口切到前台并确认它确实获得了焦点。
/// 前台锁会挡住普通的 SetForegroundWindow，失败时借用当前前台线程的输入队列再试一次。
pub fn activate(h: HWND) -> bool {
    unsafe {
        if !exists(h) {
            return false;
        }
        if is_foreground(h) {
            return true;
        }
        let _ = SetForegroundWindow(h);
        if wait_foreground(h, 200) {
            return true;
        }
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && fg != h {
            // GetWindowThreadProcessId 的返回值才是线程 ID，输出参数是进程 ID。
            let tid = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            if tid != 0 && tid != me {
                let _ = AttachThreadInput(me, tid, BOOL(1));
                let _ = SetForegroundWindow(h);
                let _ = AttachThreadInput(me, tid, BOOL(0));
            }
        }
        wait_foreground(h, 300)
    }
}

fn wait_foreground(h: HWND, ms: u32) -> bool {
    let mut waited = 0u32;
    while waited < ms {
        if is_foreground(h) {
            return true;
        }
        unsafe {
            Sleep(20);
        }
        waited += 20;
    }
    is_foreground(h)
}

pub fn cursor_pos() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

pub fn client_size(h: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
    }
    (r.right - r.left, r.bottom - r.top)
}

pub fn window_rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    r
}

/// 窗口是否属于当前进程（用来避免对自己的窗口触发划词）。
pub fn own_window(h: HWND) -> bool {
    if h.0.is_null() {
        return false;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

/// 窗口类名。
pub fn class_name(h: HWND) -> String {
    unsafe {
        let mut buf = vec![0u16; 256];
        let n = GetClassNameW(h, &mut buf);
        from_wide(&buf[..n.max(0) as usize])
    }
}

/// 是不是编辑类控件（原生 EDIT、RichEdit、Delphi/WinForms 的编辑框等）。
pub fn is_edit_class(h: HWND) -> bool {
    class_name(h).to_ascii_lowercase().contains("edit")
}

/// 窗口所在线程当前的焦点控件；窗口不存在或取不到时返回 0。
pub fn focus_of(h: HWND) -> isize {
    unsafe {
        if !exists(h) {
            return 0;
        }
        let tid = GetWindowThreadProcessId(h, None);
        if tid == 0 {
            return 0;
        }
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(tid, &mut info).is_ok() {
            info.hwndFocus.0 as isize
        } else {
            0
        }
    }
}

/// 带超时的 SendMessage：目标应用卡住时不会把我们一起拖住。超时或失败返回 None。
pub fn send_timeout(h: HWND, msg: u32, w: usize, l: isize, ms: u32) -> Option<isize> {
    let mut result: usize = 0;
    unsafe {
        let ok = SendMessageTimeoutW(h, msg, WPARAM(w), LPARAM(l), SMTO_ABORTIFHUNG, ms, Some(&mut result));
        if ok.0 != 0 {
            Some(result as isize)
        } else {
            None
        }
    }
}

pub fn round_corners(h: HWND, w: i32, hgt: i32, radius: i32) {
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, w + 1, hgt + 1, radius, radius);
        if SetWindowRgn(h, rgn, BOOL(1)) == 0 {
            let _ = DeleteObject(HGDIOBJ(rgn.0));
        }
    }
}

pub fn message_box(h: HWND, text: &str, title: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let t = WStr::new(text);
    let c = WStr::new(title);
    unsafe { MessageBoxW(h, t.as_ptr(), c.as_ptr(), style) }
}
