//! 模拟键盘输入（发送 Ctrl+C / Ctrl+V 等组合键）。
use crate::platform::{clipboard, win};
use windows::Win32::System::Threading::Sleep;
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn modifiers_down() -> bool {
    unsafe {
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .iter()
            .any(|k| (GetAsyncKeyState(k.0 as i32) as u16) & 0x8000 != 0)
    }
}

/// 等修饰键松开，全部松开返回 true；超过 600 毫秒还按着返回 false。
fn wait_modifiers_up() -> bool {
    let mut waited = 0u32;
    while modifiers_down() {
        if waited >= 600 {
            return false;
        }
        unsafe {
            Sleep(15);
        }
        waited += 15;
    }
    true
}

fn send_combo(mods: &[VIRTUAL_KEY], k: VIRTUAL_KEY) {
    let mut v: Vec<INPUT> = Vec::with_capacity(mods.len() * 2 + 2);
    for m in mods {
        v.push(key(*m, false));
    }
    v.push(key(k, false));
    v.push(key(k, true));
    for m in mods.iter().rev() {
        v.push(key(*m, true));
    }
    unsafe {
        SendInput(&v, std::mem::size_of::<INPUT>() as i32);
        Sleep(25);
    }
}

/// 依次按下修饰键和主键，再反向松开。
/// 快捷键触发时用户通常还按着 Ctrl/Alt/Shift，这时注入的 Ctrl+C 会被目标当成 Ctrl+Alt+Shift+C，
/// 所以先等修饰键松开；一直不松开就不注入任何按键，返回 false。
pub fn combo(mods: &[VIRTUAL_KEY], k: VIRTUAL_KEY) -> bool {
    if !wait_modifiers_up() {
        return false;
    }
    send_combo(mods, k);
    true
}

pub fn ctrl_a() -> bool {
    combo(&[VK_CONTROL], VK_A)
}

/// 选中前台窗口焦点控件里的全部文本。
/// 原生 EDIT 控件不响应 Ctrl+A，所以对编辑类控件直接发 EM_SETSEL，并确认选区确实建立；
/// 其他控件（浏览器输入框、Word 等）仍然用 Ctrl+A。
pub fn select_all() {
    let focus = win::focus_of(unsafe { GetForegroundWindow() });
    if focus != 0 {
        let h = win::from_raw(focus);
        if win::is_edit_class(h) && win::send_timeout(h, EM_SETSEL, 0, -1, 150).is_some() {
            // EM_GETSEL 的返回值是 起始位置 | 结束位置 << 16。
            if let Some(sel) = win::send_timeout(h, EM_GETSEL, 0, 0, 150) {
                let start = (sel & 0xFFFF) as u32;
                let end = ((sel >> 16) & 0xFFFF) as u32;
                if start != end {
                    return;
                }
            }
        }
    }
    let _ = ctrl_a();
}

pub fn ctrl_c() -> bool {
    combo(&[VK_CONTROL], VK_C)
}

#[allow(dead_code)]
pub fn ctrl_v() -> bool {
    combo(&[VK_CONTROL], VK_V)
}

/// 粘贴结果。
pub enum Paste {
    /// 已经粘贴到目标窗口。
    Done,
    /// 写入剪贴板失败。
    Clipboard,
    /// 目标窗口没能切到前台；为避免贴错窗口已取消。
    Focus,
    /// 焦点已经移到同一窗口里的另一个控件；为避免覆盖别的内容已取消。
    Moved,
    /// 修饰键一直没有松开，注入会变成别的组合键，已取消。
    Keys,
    /// 目标窗口已经不存在。
    Gone,
}

/// 把文本放进剪贴板，激活目标窗口并粘贴。
/// 只有确认目标窗口确实在前台、且焦点仍在发起时的那个控件上时才发送 Ctrl+V，
/// 否则会覆盖用户当前窗口或别的输入框里的内容。focus 传 0 表示发起时没能读到焦点。
pub fn paste_to(target: isize, text: &str, focus: isize) -> Paste {
    let h = win::from_raw(target);
    if target == 0 || !win::exists(h) {
        return Paste::Gone;
    }
    if !clipboard::set_text(text) {
        return Paste::Clipboard;
    }
    // 先等修饰键松开，再在注入前重新确认前台和焦点：等待期间用户可能已经切走或换了输入框。
    if !wait_modifiers_up() {
        return Paste::Keys;
    }
    if !win::activate(h) || !win::is_foreground(h) {
        return Paste::Focus;
    }
    if focus != 0 && win::focus_of(h) != focus {
        return Paste::Moved;
    }
    send_combo(&[VK_CONTROL], VK_V);
    Paste::Done
}
