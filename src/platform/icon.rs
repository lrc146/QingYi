//! Use the same versioned, multi-resolution resource for Explorer, tray and windows.
use super::win;
use std::{collections::HashMap, sync::Mutex};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
};

// Process lifetime, with a distinct icon for each physical pixel size. LR_SHARED
// can return an already loaded icon even when a different size was requested.
static CACHE: Mutex<Option<HashMap<i32, isize>>> = Mutex::new(None);
pub fn make(size: i32) -> HICON {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let raw = g
        .get_or_insert_with(HashMap::new)
        .entry(size)
        .or_insert_with(|| unsafe {
            LoadImageW(
                win::instance(),
                PCWSTR(1usize as *const u16),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
            .map(|h| h.0 as isize)
            .unwrap_or_default()
        });
    HICON(*raw as *mut _)
}
pub fn apply(h: HWND) {
    unsafe {
        let dpi = GetDpiForWindow(h).max(1);
        for (kind, edge) in [(ICON_SMALL, 16), (ICON_BIG, 32)] {
            let icon = make(((dpi * edge + 48) / 96) as i32);
            if !icon.0.is_null() {
                SendMessageW(
                    h,
                    WM_SETICON,
                    WPARAM(kind as usize),
                    LPARAM(icon.0 as isize),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn shell_icon_contains_all_dpi_sizes_and_alpha() {
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/qingyi.ico"));
        assert_eq!(&bytes[..6], &[0, 0, 1, 0, 9, 0]);
        for (i, n) in [16, 20, 24, 32, 40, 48, 64, 128, 256]
            .into_iter()
            .enumerate()
        {
            let entry = 6 + 16 * i;
            assert_eq!(bytes[entry], n as u8);
            assert_eq!(bytes[entry + 1], n as u8);
            let at =
                |index| u32::from_le_bytes(bytes[index..index + 4].try_into().unwrap()) as usize;
            let pos = at(entry + 12);
            assert_eq!(at(pos + 4), n);
            assert_eq!(at(pos + 8), n * 2);
            assert_eq!(at(entry + 8), 40 + 4 * n * n + n.div_ceil(32) * 4 * n);
            let rgba = &bytes[pos + 40..pos + 40 + n * n * 4];
            assert_eq!(rgba[3], 0);
            assert_eq!(rgba[(n * n / 2 + n / 2) * 4 + 3], 255);
            assert!(rgba
                .chunks_exact(4)
                .any(|p| p[0] > 240 && p[1] > 240 && p[2] > 240 && p[3] == 255));
        }
    }
}
