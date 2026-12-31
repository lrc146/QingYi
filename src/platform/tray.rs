//! 系统托盘图标与菜单。
use crate::util::WStr;
use std::mem::size_of;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const TRAY_ID: u32 = 1;
pub const WM_TRAY: u32 = WM_APP + 1;

fn fill<const N: usize>(dst: &mut [u16; N], s: &str) {
    let w = WStr::new(s);
    let n = w.0.len().min(N - 1);
    dst[..n].copy_from_slice(&w.0[..n]);
}

fn data(hwnd: HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    fill(&mut d.szTip, tip);
    d
}

pub fn add(hwnd: HWND, icon: HICON, tip: &str) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &data(hwnd, icon, tip));
    }
}

pub fn remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd, HICON::default(), ""));
    }
}

/// 在光标处弹出菜单并返回被点击的命令编号（0 表示没有选择）。
/// 每一项是（文字、命令编号、是否勾选）。
pub fn menu(hwnd: HWND, items: &[(&str, u32, bool)]) -> u32 {
    unsafe {
        let m = CreatePopupMenu().unwrap_or_default();
        if m.0.is_null() {
            return 0;
        }
        for (text, id, checked) in items {
            if text.is_empty() {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None::<&windows::core::PCWSTR>);
                continue;
            }
            let w = WStr::new(text);
            let flags = MF_STRING | if *checked { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(m, flags, *id as usize, w.as_ptr());
        }
        let pt = crate::platform::win::cursor_pos();
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None);
        let _ = DestroyMenu(m);
        cmd.0 as u32
    }
}

pub fn taskbar_created() -> u32 {
    unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) }
}
