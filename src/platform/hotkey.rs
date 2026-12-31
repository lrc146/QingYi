//! 全局热键：解析、格式化、注册。
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

fn key_code(lower: &str) -> Option<u32> {
    if lower.len() == 1 {
        let c = lower.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_uppercase() as u32);
        }
        return None;
    }
    if let Some(n) = lower.strip_prefix('f') {
        if let Ok(n) = n.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x6F + n);
            }
        }
    }
    if let Some(n) = lower.strip_prefix("num") {
        if let Ok(n) = n.parse::<u32>() {
            if n <= 9 {
                return Some(0x60 + n);
            }
        }
    }
    let v = match lower {
        "space" => 0x20,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "esc" | "escape" => 0x1B,
        "back" | "backspace" => 0x08,
        "insert" => 0x2D,
        "delete" | "del" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        _ => return None,
    };
    Some(v)
}

/// 解析形如 "Alt+Shift+D" 的热键文本。
pub fn parse(s: &str) -> Option<Hotkey> {
    let mut mods = 0u32;
    let mut vk = None;
    for part in s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "alt" => mods |= MOD_ALT.0,
            "shift" => mods |= MOD_SHIFT.0,
            "win" | "super" => mods |= MOD_WIN.0,
            _ => {
                if vk.is_some() {
                    return None;
                }
                vk = Some(key_code(&lower)?);
            }
        }
    }
    vk.map(|vk| Hotkey { mods, vk })
}

pub fn format(h: &Hotkey) -> String {
    let mut parts: Vec<String> = Vec::new();
    if h.mods & MOD_CONTROL.0 != 0 {
        parts.push("Ctrl".into());
    }
    if h.mods & MOD_ALT.0 != 0 {
        parts.push("Alt".into());
    }
    if h.mods & MOD_SHIFT.0 != 0 {
        parts.push("Shift".into());
    }
    if h.mods & MOD_WIN.0 != 0 {
        parts.push("Win".into());
    }
    let key = if (0x30..=0x39).contains(&h.vk) || (0x41..=0x5A).contains(&h.vk) {
        char::from_u32(h.vk).map(|c| c.to_string()).unwrap_or_default()
    } else if (0x70..=0x87).contains(&h.vk) {
        format!("F{}", h.vk - 0x6F)
    } else if (0x60..=0x69).contains(&h.vk) {
        format!("Num{}", h.vk - 0x60)
    } else {
        match h.vk {
            0x20 => "Space".into(),
            0x09 => "Tab".into(),
            0x0D => "Enter".into(),
            0x1B => "Esc".into(),
            0x08 => "Back".into(),
            0x2D => "Insert".into(),
            0x2E => "Delete".into(),
            0x24 => "Home".into(),
            0x23 => "End".into(),
            0x21 => "PageUp".into(),
            0x22 => "PageDown".into(),
            0x25 => "Left".into(),
            0x26 => "Up".into(),
            0x27 => "Right".into(),
            0x28 => "Down".into(),
            _ => format!("0x{:02X}", h.vk),
        }
    };
    parts.push(key);
    parts.join("+")
}

pub fn register(hwnd: HWND, id: i32, h: &Hotkey) -> bool {
    unsafe { RegisterHotKey(hwnd, id, HOT_KEY_MODIFIERS(h.mods | MOD_NOREPEAT.0), h.vk).is_ok() }
}

pub fn unregister(hwnd: HWND, id: i32) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, id);
    }
}

/// 首选组合被占用时依次尝试的备选组合（依次追加 Ctrl、Shift、Win 等修饰键）。
pub fn candidates(base: &Hotkey) -> Vec<Hotkey> {
    let c = MOD_CONTROL.0;
    let s = MOD_SHIFT.0;
    let a = MOD_ALT.0;
    let w = MOD_WIN.0;
    let mut out = vec![*base];
    let mut seen = vec![base.mods];
    for extra in [c, s, c | s, w, w | c, w | s, c | a, w | a] {
        let m = base.mods | extra;
        if !seen.contains(&m) {
            seen.push(m);
            out.push(Hotkey { mods: m, vk: base.vk });
        }
    }
    out
}
