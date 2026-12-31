//! 开机自启动：写入当前用户的 Run 注册表项。
use crate::util::WStr;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE: &str = "QingYi";

fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --silent", exe.display()))
}

pub fn set(enabled: bool) {
    unsafe {
        let sub = WStr::new(RUN_KEY);
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut key) != ERROR_SUCCESS {
            return;
        }
        let name = WStr::new(VALUE);
        if enabled {
            if let Some(cmd) = command() {
                let w = WStr::new(&cmd);
                let bytes: Vec<u8> = w.0.iter().flat_map(|c| c.to_le_bytes()).collect();
                let _ = RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, Some(&bytes));
            }
        } else {
            let _ = RegDeleteValueW(key, name.as_ptr());
        }
        let _ = RegCloseKey(key);
    }
}

pub fn is_enabled() -> bool {
    unsafe {
        let sub = WStr::new(RUN_KEY);
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let name = WStr::new(VALUE);
        let mut size = 0u32;
        let ok = RegQueryValueExW(key, name.as_ptr(), None, None, None, Some(&mut size)) == ERROR_SUCCESS && size > 0;
        let _ = RegCloseKey(key);
        ok
    }
}
