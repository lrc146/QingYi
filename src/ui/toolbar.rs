//! 划词助手工具条：拖选或双击选中文本后出现在光标附近。
//!
//! 分层窗口绘制底色、文字和悬停反馈；实时模糊、高光和投影由下层衬底提供，
//! 和设置窗口是同一套实现。形状是一个胶囊：圆角半径取高度的一半。
use crate::app;
use crate::platform::{hook, win};
use crate::ui::settings::backdrop;
use crate::ui::theme;
use crate::ui::translate;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CMD_SHOW: i32 = 1;
pub const CMD_COPY: i32 = 2;
pub const CMD_REPLACE: i32 = 3;
pub const CMD_RAW_COPY: i32 = 4;
pub const CMD_RAW_PASTE: i32 = 5;
const CMD_MORE: i32 = 6;
const CMD_CLOSE: i32 = 9;
const TIMER_HIDE: usize = 1;

struct Item {
    text: &'static str,
    x: i32,
    w: i32,
    cmd: i32,
}

pub struct Toolbar {
    hover: i32,
    expanded: bool,
    /// 整体不透明度（0~255）：鼠标离得远就淡出，移回来再变实。
    fade: u8,
    /// 实时玻璃已生效，不含只有投影的衬底。
    glass: bool,
    /// 壁纸风格下自己画的那一块模糊壁纸。
    picture: Option<backdrop::Frame>,
    items: Vec<Item>,
    w: i32,
    h: i32,
}

static HWND_TB: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

pub fn hwnd() -> HWND {
    HWND(HWND_TB.load(Ordering::SeqCst))
}

pub fn create() {
    win::register_class("QingYiToolbar", Some(proc), None, None);
    let st = Box::new(Toolbar {
        hover: -1,
        expanded: false,
        fade: 255,
        glass: false,
        picture: None,
        items: Vec::new(),
        w: 0,
        h: 0,
    });
    let hwnd = win::create(
        WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        "QingYiToolbar",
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
    HWND_TB.store(hwnd.0, Ordering::SeqCst);
}

fn items(expanded: bool) -> Vec<(&'static str, i32, i32)> {
    if expanded {
        vec![
            ("复制译文", 68, CMD_COPY),
            ("译文替换", 68, CMD_REPLACE),
            ("\u{e76b}", 32, CMD_MORE),
        ]
    } else {
        vec![
            ("翻译", 62, CMD_SHOW),
            ("\u{e8c8}", 36, CMD_RAW_COPY),
            ("\u{e77f}", 36, CMD_RAW_PASTE),
            ("\u{e712}", 32, CMD_MORE),
        ]
    }
}
unsafe fn build(st: *mut Toolbar) {
    let mut x = 5;
    (*st).items = items((*st).expanded)
        .into_iter()
        .map(|(text, width, cmd)| {
            let it = Item {
                text,
                x: win::s(x),
                w: win::s(x + width) - win::s(x),
                cmd,
            };
            x += width + 2;
            it
        })
        .collect();
    (*st).w = win::s(x + 3);
    (*st).h = win::s(42);
}

fn hit(st: *mut Toolbar, x: i32) -> i32 {
    unsafe {
        for (i, it) in (*st).items.iter().enumerate() {
            if x >= it.x && x < it.x + it.w {
                return i as i32;
            }
        }
    }
    -1
}

/// 预乘的 BGRA 像素（0xAARRGGBB）。
fn premul(rgb: u32, a: u32) -> u32 {
    let f = |shift: u32| (((rgb >> shift) & 255) * a + 127) / 255;
    (a << 24) | (f(16) << 16) | (f(8) << 8) | f(0)
}

/// 两个 0xRRGGBBAA 颜色按 k 混合，透明度取第一个的。
fn mix(a: u32, b: u32, k: f32) -> u32 {
    let f = |shift: u32| {
        let (x, y) = (((a >> shift) & 255) as f32, ((b >> shift) & 255) as f32);
        (x + (y - x) * k).round().clamp(0., 255.) as u32
    };
    f(24) << 24 | f(16) << 16 | f(8) << 8 | (a & 255)
}

/// 把预乘的 `src` 叠在 `dst` 上。
fn over(dst: u32, src: u32) -> u32 {
    let inv = 255 - (src >> 24);
    let f = |shift: u32| {
        let (s, d) = ((src >> shift) & 255, (dst >> shift) & 255);
        (s + (d * inv + 127) / 255).min(255)
    };
    (f(24) << 24) | (f(16) << 16) | (f(8) << 8) | f(0)
}

/// 圆角矩形在像素中心 (x, y) 处的覆盖率；半径取高度的一半就是胶囊。
fn cover(x: f32, y: f32, left: f32, top: f32, right: f32, bottom: f32, radius: f32) -> f32 {
    let (cx, cy) = ((left + right) / 2., (top + bottom) / 2.);
    let (dx, dy) = (
        (x - cx).abs() - ((right - left) / 2. - radius),
        (y - cy).abs() - ((bottom - top) / 2. - radius),
    );
    let outside = (dx.max(0.).powi(2) + dy.max(0.).powi(2)).sqrt();
    (0.5 - (outside + dx.max(dy).min(0.) - radius)).clamp(0., 1.)
}

/// 把按 1/8 缩小的那块壁纸放大回窗口大小（0xRRGGBB）。
fn sample(p: &backdrop::Frame, x: i32, y: i32, w: i32, h: i32) -> u32 {
    let fx = ((x as f32 + 0.5) * p.w as f32 / w as f32 - 0.5).clamp(0., p.w as f32 - 1.);
    let fy = ((y as f32 + 0.5) * p.h as f32 / h as f32 - 0.5).clamp(0., p.h as f32 - 1.);
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(p.w - 1), (y0 + 1).min(p.h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let at = |i: usize, j: usize, c: usize| p.bgra[(j * p.w + i) * 4 + (2 - c)] as f32;
    let mut out = [0u32; 3];
    for c in 0..3 {
        let top = at(x0, y0, c) * (1. - tx) + at(x1, y0, c) * tx;
        let bottom = at(x0, y1, c) * (1. - tx) + at(x1, y1, c) * tx;
        out[c] = (top * (1. - ty) + bottom * ty).round() as u32;
    }
    out[0] << 16 | out[1] << 8 | out[2]
}

// 窗口是分层的：整幅画面按预乘透明度交给系统，衬底里的玻璃才透得出来。
// 文字先画成单色蒙版，再按覆盖率上色，边缘就不会带出任何底色。
// 分层窗口只有一个 alpha 通道。白色字形的三个覆盖率合为一个，避免彩色亚像素边缘。
fn coverage(pixel: u32) -> u32 {
    (((pixel >> 16) & 255) + 2 * ((pixel >> 8) & 255) + (pixel & 255) + 2) / 4
}

unsafe fn paint(hwnd: HWND, st: *mut Toolbar) {
    let (w, h) = ((*st).w, (*st).h);
    if w <= 0 || h <= 0 {
        return;
    }
    let t = theme::get();
    let screen = GetDC(None);
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = null_mut();
    let bmp = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, None, 0);
    let mem = CreateCompatibleDC(screen);
    if bmp.is_ok() && !mem.0.is_null() && !bits.is_null() {
        let old = SelectObject(mem, HGDIOBJ(bmp.as_ref().unwrap().0));
        let black = CreateSolidBrush(COLORREF(0));
        FillRect(
            mem,
            &RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            },
            black,
        );
        let _ = DeleteObject(HGDIOBJ(black.0));
        SetBkMode(mem, TRANSPARENT);
        let symbols = win::make_face_at("Segoe Fluent Icons", 12, false, win::dpi());
        let labels = win::make_font(10, true);
        let old_font = SelectObject(mem, HGDIOBJ(win::font_bold().0));
        SetTextColor(mem, COLORREF(0xffffff));
        for it in (*st).items.iter() {
            let main = it.cmd == CMD_SHOW;
            let mut r = RECT {
                left: it.x,
                top: win::s(5),
                right: it.x + it.w,
                bottom: h - win::s(5),
            };
            let symbol = matches!(it.cmd, CMD_MORE | CMD_RAW_COPY | CMD_RAW_PASTE);
            let use_icons = !symbols.0.is_null();
            if main && use_icons {
                SelectObject(mem, HGDIOBJ(symbols.0));
                let mut icon_box = r;
                icon_box.left += win::s(7);
                icon_box.right = icon_box.left + win::s(18);
                DrawTextW(
                    mem,
                    &mut [0xf2b7u16],
                    &mut icon_box,
                    DT_SINGLELINE | DT_NOPREFIX | DT_CENTER | DT_VCENTER,
                );
                r.left += win::s(23);
                r.right -= win::s(4);
            }
            let face = if symbol && use_icons {
                symbols
            } else if !labels.0.is_null() {
                labels
            } else {
                win::font_bold()
            };
            SelectObject(mem, HGDIOBJ(face.0));
            let label = if use_icons {
                it.text
            } else {
                match it.cmd {
                    CMD_RAW_COPY => "复制",
                    CMD_RAW_PASTE => "粘贴",
                    CMD_MORE if (*st).expanded => "‹",
                    CMD_MORE => "⋯",
                    _ => it.text,
                }
            };
            let mut text: Vec<u16> = label.encode_utf16().collect();
            DrawTextW(
                mem,
                &mut text,
                &mut r,
                DT_SINGLELINE | DT_NOPREFIX | DT_CENTER | DT_VCENTER,
            );
        }
        let _ = GdiFlush();
        let mask: Vec<u32> =
            std::slice::from_raw_parts(bits.cast::<u32>(), (w * h) as usize).to_vec();
        let mut out = vec![0u32; (w * h) as usize];
        // 胶囊体：壁纸风格自己铺模糊过的壁纸，再染上设置窗口那一层底色；毛玻璃时衬底里
        // 是实时模糊，这里和设置窗口一样染上底色和面纱。不然模糊过的背景和原背景几乎
        // 一样，胶囊就看不出来。
        let radius = h as f32 / 2.;
        let under = t.under();
        let scrim = t.toolbar_scrim();
        let (veil_top, veil_bottom) = t.veil();
        let (paint_top, paint_bottom) = t.painted();
        for y in 0..h {
            let k = if h > 1 { y as f32 / (h - 1) as f32 } else { 0. };
            let veil = mix(veil_top, veil_bottom, k);
            let paint = mix(paint_top, paint_bottom, k);
            for x in 0..w {
                let c = cover(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    0.,
                    0.,
                    w as f32,
                    h as f32,
                    radius,
                );
                if c <= 0. {
                    continue;
                }
                let body = match &(*st).picture {
                    // 壁纸风格：模糊过的壁纸上再染设置窗口那一层底色。
                    Some(p) => over(
                        premul(sample(p, x, y, w, h), (c * 255.).round() as u32),
                        premul((paint >> 8) & 0xffffff, ((paint & 255) as f32 * c).round() as u32),
                    ),
                    None if (*st).glass => over(
                        premul((under >> 8) & 0xffffff, ((under & 255) as f32 * c).round() as u32),
                        premul((veil >> 8) & 0xffffff, ((veil & 255) as f32 * c).round() as u32),
                    ),
                    None => premul(t.chrome, (c * 255.).round() as u32),
                };
                let protected = over(body, premul(scrim >> 8, (c * (scrim & 255) as f32).round() as u32));
                out[(y * w + x) as usize] = protected;
            }
        }
        for (i, it) in (*st).items.iter().enumerate() {
            let hover = i as i32 == (*st).hover;
            let (left, right) = (it.x, it.x + it.w);
            let (top, bottom) = (win::s(5), h - win::s(5));
            if hover {
                // 胶囊体自己是一层模糊过的背景：悬停再叠一层半透明的提亮。
                let lift = t.overlay();
                let (fill, alpha) = if t.strong {
                    (t.text, 255u32)
                } else {
                    (lift >> 8, lift & 255)
                };
                let radius = (bottom - top) as f32 / 2.;
                for y in top..bottom {
                    for x in left..right {
                        let c = cover(
                            x as f32 + 0.5,
                            y as f32 + 0.5,
                            left as f32,
                            top as f32,
                            right as f32,
                            bottom as f32,
                            radius,
                        );
                        if c > 0. {
                            let at = (y * w + x) as usize;
                            out[at] = over(out[at], premul(fill, (c * alpha as f32).round() as u32));
                        }
                    }
                }
            }
            let ink = t.toolbar_ink(hover);
            for y in 0..h {
                for x in left..right {
                    let at = (y * w + x) as usize;
                    let a = coverage(mask[at]);
                    if a > 0 { out[at] = over(out[at], premul(ink, a)); }
                }
            }
        }
        // 整体按不透明度缩放：画面是预乘 alpha，RGB 和 A 要一起乘。
        let k = (*st).fade as u32;
        if k < 255 {
            let f = |v: u32| (v * k + 127) / 255;
            for px in out.iter_mut() {
                *px = (f(*px >> 24) << 24)
                    | (f((*px >> 16) & 255) << 16)
                    | (f((*px >> 8) & 255) << 8)
                    | f(*px & 255);
            }
        }
        std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize).copy_from_slice(&out);
        let _ = GdiFlush();
        let size = SIZE { cx: w, cy: h };
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            screen,
            None,
            Some(&size),
            mem,
            Some(&origin),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        // 必须先换出当前字体，DeleteObject 才能回收仍选在 DC 上的 GDI 对象。
        SelectObject(mem, old_font);
        if !labels.0.is_null() { let _ = DeleteObject(HGDIOBJ(labels.0)); }
        if !symbols.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(symbols.0));
        }
        SelectObject(mem, old);
    }
    if let Ok(b) = bmp {
        let _ = DeleteObject(HGDIOBJ(b.0));
    }
    if !mem.0.is_null() {
        let _ = DeleteDC(mem);
    }
    ReleaseDC(None, screen);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glyphs_use_neutral_ink_even_on_hover() {
        let mut t = theme::get();
        t.strong = false;
        for dark in [false, true] {
            t.dark = dark;
            for accent in [0xff0000, 0xffffff, 0x35cd92] {
                t.accent = accent;
                assert_eq!(t.toolbar_ink(true), if dark { 0xffffff } else { 0x111216 });
                assert_eq!(t.toolbar_ink(false), t.toolbar_ink(true));
            }
        }
        t.strong = true;
        assert_eq!(t.toolbar_ink(true), t.surface);
        assert_eq!(t.toolbar_ink(false), t.text);
        assert_eq!([coverage(0), coverage(0x808080), coverage(0xffffff)], [0, 128, 255]);
    }
    #[test]
    fn toolbar_does_not_move_when_expanded() {
        let width = |more| items(more).iter().map(|it| it.1 + 2).sum::<i32>();
        assert_eq!(width(false), width(true));
        assert_eq!(items(false)[1].2, CMD_RAW_COPY);
        assert_eq!(items(true)[1].2, CMD_REPLACE);
    }
}

/// 在光标附近显示工具条。
pub fn show_at(pt: POINT) {
    let h = hwnd();
    let st = win::state_ptr::<Toolbar>(h);
    if st.is_null() {
        return;
    }
    let (ox, oy) = {
        let g = app::shared();
        (g.cfg.selection.offset_x, g.cfg.selection.offset_y)
    };
    unsafe {
        (*st).expanded = false;
        (*st).hover = -1;
        (*st).fade = 255;
        build(st);
    }
    let (w, hgt) = unsafe { ((*st).w, (*st).h) };
    let rc = RECT {
        left: pt.x + win::s(ox),
        top: pt.y + win::s(oy),
        right: pt.x + win::s(ox) + w,
        bottom: pt.y + win::s(oy) + hgt,
    };
    let rc = win::clamp_to_work(rc, pt);
    win::place(h, rc.left, rc.top, w, hgt, true);
    // 衬底：毛玻璃时它还负责模糊，壁纸和纯色时只画高光和投影。
    let t = theme::get();
    let radius = ((hgt / 2) as f64 / win::scale()).round() as i32;
    let live = !t.solid
        && t.material == theme::Material::Glass
        && translate::composed()
        && backdrop::attach(h, radius, true);
    if !live {
        backdrop::attach(h, radius, false);
    }
    unsafe {
        // 仅有投影的衬底不等于实时玻璃；失败时与其他窗口一样先退回壁纸。
        (*st).glass = live;
        (*st).picture = if !live && !t.solid {
            backdrop::painted(h, t)
        } else {
            None
        };
        backdrop::fade(h, 255);
        paint(h, st);
        SetTimer(h, TIMER_HIDE, 8000, None);
    }
    hook::set_toolbar(true, rc);
}

pub fn hide() {
    let h = hwnd();
    if h.0.is_null() || !win::visible(h) {
        return;
    }
    win::hide(h);
    backdrop::detach(h);
    unsafe {
        let _ = KillTimer(h, TIMER_HIDE);
    }
    hook::set_toolbar(false, RECT::default());
}

/// 按鼠标离工具条的距离调整不透明度；0 表示已经淡到看不见，直接收起。
/// 鼠标移回来时钩子会按距离重新算档位，这里照着重画。
pub fn set_fade(level: u8) {
    let h = hwnd();
    let st = win::state_ptr::<Toolbar>(h);
    if st.is_null() || !win::visible(h) {
        return;
    }
    unsafe {
        if level == 0 {
            hide();
            return;
        }
        if (*st).fade == level {
            return;
        }
        (*st).fade = level;
        backdrop::fade(h, level);
        paint(h, st);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(l.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, w, l);
    }
    if msg == WM_NCDESTROY {
        backdrop::destroy(hwnd);
        win::take_state::<Toolbar>(hwnd);
        return LRESULT(0);
    }
    let st = win::state_ptr::<Toolbar>(hwnd);
    if st.is_null() {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    match msg {
        WM_CREATE => {
            build(st);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            paint(hwnd, st);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (l.0 & 0xFFFF) as i16 as i32;
            let i = hit(st, x);
            if i != (*st).hover {
                (*st).hover = i;
                paint(hwnd, st);
            }
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tme);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            (*st).hover = -1;
            paint(hwnd, st);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (l.0 & 0xFFFF) as i16 as i32;
            let i = hit(st, x);
            let cmd = if i >= 0 {
                (&(*st).items)[i as usize].cmd
            } else {
                CMD_CLOSE
            };
            if cmd == CMD_MORE {
                (*st).expanded = !(*st).expanded;
                build(st);
                (*st).hover = -1;
                paint(hwnd, st);
                SetTimer(hwnd, TIMER_HIDE, 8000, None);
                return LRESULT(0);
            }
            hide();
            if cmd != CMD_CLOSE {
                app::toolbar_action(cmd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => LRESULT(0),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            hide();
            LRESULT(0)
        }
        // 位置或层叠顺序变了：衬底要跟着贴在工具条下面。
        WM_WINDOWPOSCHANGED | WM_SHOWWINDOW => {
            if !backdrop::sync(hwnd) {
                (*st).glass = false;
                (*st).picture = None;
                paint(hwnd, st);
            }
            DefWindowProcW(hwnd, msg, w, l)
        }
        WM_DESTROY => {
            backdrop::destroy(hwnd);
            DefWindowProcW(hwnd, msg, w, l)
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}
