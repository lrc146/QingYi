//! Win32 interop retained for native text fields, file selection and system prompts.
use crate::platform::win;
use crate::util::WStr;
use std::mem::size_of;
use std::path::PathBuf;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LRESULT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
    SHGetPathFromIDListW,
};

use super::theme::{bgr, get};
// DC_BRUSH is owned by Windows. Its colour is local to the device context.
unsafe fn brush(dc: HDC, c: u32) -> LRESULT {
    SetDCBrushColor(dc, COLORREF(bgr(c)));
    LRESULT(GetStockObject(DC_BRUSH).0 as isize)
}
/// 输入框的底色和文字色。`hint` 为真（获得焦点或鼠标悬停）时用提示色：
/// GPUI 画的框和原生输入框要始终是同一个颜色。
pub fn field_color(dc: HDC, hint: bool) -> LRESULT {
    unsafe {
        let t = get();
        let bg = if hint { t.lifted(t.surface) >> 8 } else { t.surface };
        SetTextColor(dc, COLORREF(bgr(t.text)));
        SetBkColor(dc, COLORREF(bgr(bg)));
        brush(dc, bg)
    }
}
pub fn init_controls() {
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES
                | ICC_STANDARD_CLASSES
                | ICC_TAB_CLASSES
                | ICC_BAR_CLASSES
                | ICC_USEREX_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }
}

/// 打开或保存文件对话框，返回选中的路径。filter 形如 "CSV 文件 (*.csv)\0*.csv\0"，需要自己带结尾的 NUL。
pub fn pick_file(
    owner: HWND,
    save: bool,
    title: &str,
    filter: &str,
    default_name: &str,
) -> Option<PathBuf> {
    let mut f: Vec<u16> = filter.encode_utf16().collect();
    f.push(0);
    f.push(0);
    let title_w = WStr::new(title);
    let def_ext = WStr::new("csv");
    let mut buf: Vec<u16> = vec![0u16; 1024];
    if !default_name.is_empty() {
        let name: Vec<u16> = default_name.encode_utf16().take(buf.len() - 1).collect();
        buf[..name.len()].copy_from_slice(&name);
    }
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(f.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: title_w.as_ptr(),
        lpstrDefExt: def_ext.as_ptr(),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        }
    }
    .as_bool();
    if !ok {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..len]);
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// 选择一个文件夹，返回完整路径。
pub fn pick_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    let title_w = WStr::new(title);
    let mut display = [0u16; 260];
    let mut bi: BROWSEINFOW = unsafe { std::mem::zeroed() };
    bi.hwndOwner = owner;
    bi.pszDisplayName = PWSTR(display.as_mut_ptr());
    bi.lpszTitle = title_w.as_ptr();
    bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
    // 外壳对话框要 COM；主线程已经初始化过，这里只是把计数加一，不解除。
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let pidl = unsafe { SHBrowseForFolderW(&mut bi) };
    if pidl.is_null() {
        return None;
    }
    // windows 0.58 的签名固定要 `&mut [u16; 260]`（MAX_PATH），超长路径它自己会返回失败。
    let mut buf = [0u16; 260];
    let ok = unsafe { SHGetPathFromIDListW(pidl, &mut buf) }.as_bool();
    unsafe { CoTaskMemFree(Some(pidl as *const _)) };
    if !ok {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..len]);
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

pub fn confirm(owner: HWND, text: &str) -> bool {
    win::message_box(owner, text, "轻译", MB_YESNO | MB_ICONQUESTION).0 == IDYES.0
}

pub fn alert(owner: HWND, text: &str) {
    win::message_box(owner, text, "轻译", MB_OK | MB_ICONWARNING);
}
