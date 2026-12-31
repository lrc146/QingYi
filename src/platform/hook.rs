//! 低级鼠标钩子：识别拖选和双击，并在工具条显示时把外部点击转成“隐藏工具条”通知。
use crate::platform::win;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_SELECTION_END: u32 = WM_APP + 2;
pub const WM_TOOLBAR_HIDE: u32 = WM_APP + 3;
pub const WM_TOOLBAR_FADE: u32 = WM_APP + 4;

/// 鼠标离工具条这么近时保持原样（逻辑像素）。
const FADE_START: i32 = 64;
/// 离到这个距离时完全透明，工具条收起（逻辑像素）。
const FADE_END: i32 = 232;

static HOOK: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static KEY_HOOK: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static TARGET: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static ENABLED: AtomicBool = AtomicBool::new(false);
static DOUBLE: AtomicBool = AtomicBool::new(true);
static TOOLBAR_ON: AtomicBool = AtomicBool::new(false);
static DBL_TIME: AtomicU32 = AtomicU32::new(500);

struct State {
    down: Option<POINT>,
    up_at: u32,
    up_pt: POINT,
    second: bool,
    rect: RECT,
    /// 上一次通知主窗口的不透明度，避免每次鼠标移动都重画。
    fade: u8,
}

static STATE: Mutex<State> = Mutex::new(State {
    down: None,
    up_at: 0,
    up_pt: POINT { x: 0, y: 0 },
    second: false,
    rect: RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    },
    fade: 255,
});

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn inside(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

fn post(msg: u32, w: usize) {
    let t = HWND(TARGET.load(Ordering::SeqCst));
    if !t.0.is_null() {
        unsafe {
            let _ = PostMessageW(t, msg, WPARAM(w), LPARAM(0));
        }
    }
}

unsafe extern "system" fn proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let now = GetTickCount();
        let toolbar = TOOLBAR_ON.load(Ordering::SeqCst);
        match wparam.0 as u32 {
            WM_LBUTTONDOWN => {
                let mut g = lock();
                let hit = toolbar && inside(&g.rect, ms.pt);
                if !hit {
                    post(WM_TOOLBAR_HIDE, 0);
                }
                g.second = g.up_at != 0
                    && now.wrapping_sub(g.up_at) <= DBL_TIME.load(Ordering::SeqCst)
                    && (ms.pt.x - g.up_pt.x).abs() <= 4
                    && (ms.pt.y - g.up_pt.y).abs() <= 4;
                g.down = (!hit && enabled()).then_some(ms.pt);
            }
            WM_LBUTTONUP => {
                let mut g = lock();
                let Some(start) = g.down.take() else {
                    drop(g);
                    return CallNextHookEx(None::<&HHOOK>, code, wparam, lparam);
                };
                let dragged = is_drag(start, ms.pt);
                g.up_at = if dragged { 0 } else { now };
                g.up_pt = ms.pt;
                if enabled() && (dragged || (g.second && DOUBLE.load(Ordering::SeqCst))) {
                    let packed = ((ms.pt.x as u32 as usize) << 32) | ms.pt.y as u32 as usize;
                    post(WM_SELECTION_END, packed);
                }
            }
            WM_MOUSEMOVE => {
                if toolbar {
                    // 鼠标离工具条越远越透明；只有档位变了才通知主窗口重画。
                    let mut g = lock();
                    let d = distance(&g.rect, ms.pt);
                    let level = fade_level(d, win::s(FADE_START), win::s(FADE_END));
                    if level != g.fade {
                        g.fade = level;
                        post(WM_TOOLBAR_FADE, level as usize);
                    }
                }
            }
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                lock().down = None;
                post(WM_TOOLBAR_HIDE, 0);
            }
            _ => {}
        }
    }
    CallNextHookEx(None::<&HHOOK>, code, wparam, lparam)
}

/// 任意键盘输入都让工具条立刻收起。低级键盘钩子只观察、不拦截。
unsafe extern "system" fn key_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && TOOLBAR_ON.load(Ordering::SeqCst) {
        match wparam.0 as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => post(WM_TOOLBAR_HIDE, 0),
            _ => {}
        }
    }
    CallNextHookEx(None::<&HHOOK>, code, wparam, lparam)
}

pub fn install(target: HWND) -> bool {
    unsafe {
        DBL_TIME.store(GetDoubleClickTime().clamp(200, 1000), Ordering::SeqCst);
        if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), Some(&win::instance()), 0) {
            KEY_HOOK.store(h.0, Ordering::SeqCst);
        }
        match SetWindowsHookExW(WH_MOUSE_LL, Some(proc), Some(&win::instance()), 0) {
            Ok(h) => {
                HOOK.store(h.0, Ordering::SeqCst);
                TARGET.store(target.0, Ordering::SeqCst);
                true
            }
            Err(_) => false,
        }
    }
}

pub fn uninstall() {
    for slot in [&HOOK, &KEY_HOOK] {
        let h = slot.swap(null_mut(), Ordering::SeqCst);
        if !h.is_null() {
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(h));
            }
        }
    }
}

pub fn set_enabled(v: bool) {
    ENABLED.store(v, Ordering::SeqCst);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

pub fn set_double_click(v: bool) {
    DOUBLE.store(v, Ordering::SeqCst);
}

/// 工具条显示或隐藏时同步状态，钩子据此判断外部点击。
pub fn set_toolbar(on: bool, rect: RECT) {
    let mut g = lock();
    g.rect = rect;
    // 每次弹出都从实心开始，上一次淡出的档位不能带过来。
    g.fade = 255;
    TOOLBAR_ON.store(on, Ordering::SeqCst);
}

pub fn toolbar_on() -> bool {
    TOOLBAR_ON.load(Ordering::SeqCst)
}

fn is_drag(start: POINT, end: POINT) -> bool {
    start.x.abs_diff(end.x) >= 4 || start.y.abs_diff(end.y) >= 4
}

/// 鼠标到工具条矩形的距离（像素）；在矩形里是 0。
fn distance(r: &RECT, p: POINT) -> i32 {
    let dx = (r.left - p.x).max(p.x - r.right).max(0);
    let dy = (r.top - p.y).max(p.y - r.bottom).max(0);
    ((dx as f64 * dx as f64 + dy as f64 * dy as f64).sqrt()) as i32
}

/// 距离映射成不透明度：起点以内保持原样，之后线性淡出，到终点完全透明。
/// 量化成 32 档，鼠标每动一点不至于重画一次。
fn fade_level(d: i32, start: i32, end: i32) -> u8 {
    if d <= start {
        return 255;
    }
    if d >= end {
        return 0;
    }
    let k = (d - start) as f32 / (end - start).max(1) as f32;
    ((((1. - k) * 255.) as u32 + 4) / 8 * 8).clamp(8, 248) as u8
}

#[test]
fn drag_threshold() {
    let p = POINT { x: -4, y: 20 };
    assert!(!is_drag(p, POINT { x: -1, y: 19 }));
    assert!(is_drag(p, POINT { x: 0, y: 20 }));
    assert!(is_drag(p, POINT { x: -4, y: 0 }));
}

#[test]
fn fade_follows_distance() {
    let r = RECT { left: 100, top: 100, right: 300, bottom: 142 };
    assert_eq!(distance(&r, POINT { x: 200, y: 120 }), 0);
    assert_eq!(distance(&r, POINT { x: 90, y: 120 }), 10);
    assert_eq!(distance(&r, POINT { x: 200, y: 152 }), 10);

    assert_eq!(fade_level(0, FADE_START, FADE_END), 255);
    assert_eq!(fade_level(FADE_START, FADE_START, FADE_END), 255);
    assert_eq!(fade_level(FADE_END, FADE_START, FADE_END), 0);
    assert_eq!(fade_level(FADE_END + 740, FADE_START, FADE_END), 0);
    let mid = fade_level((FADE_START + FADE_END) / 2, FADE_START, FADE_END);
    assert!(mid > 0 && mid < 255, "中间距离应当半透明：{mid}");
    // 越远越透明。
    let mut last = 255u8;
    for d in FADE_START..=FADE_END {
        let v = fade_level(d, FADE_START, FADE_END);
        assert!(v <= last, "距离 {d} 的不透明度 {v} 不应高于 {last}");
        last = v;
    }
}
