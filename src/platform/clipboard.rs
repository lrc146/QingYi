//! 剪贴板读写、快照与恢复。
use crate::platform::input;
use crate::util::{from_wide, WStr};
use std::ffi::c_void;
use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{
    CopyEnhMetaFileW, CopyMetaFileW, DeleteEnhMetaFile, DeleteMetaFile, DeleteObject,
    HENHMETAFILE, HGDIOBJ,
};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::Sleep;
use windows::Win32::UI::WindowsAndMessaging::{CopyImage, IMAGE_BITMAP, LR_COPYRETURNORG};

// 这几个格式的剪贴板数据不是可移动内存块，而是 GDI 对象，得单独复制。
// 取值与 `System::Ole` 里的 CF_* 一致（那边是 CLIPBOARD_FORMAT）。
const FMT_BITMAP: u32 = 2;
const FMT_METAFILEPICT: u32 = 3;
const FMT_PALETTE: u32 = 9;
const FMT_ENHMETAFILE: u32 = 14;
// 显示用的镜像格式：CF_DSPBITMAP、CF_DSPMETAFILEPICT、CF_DSPENHMETAFILE。
const FMT_DSPBITMAP: u32 = 130;
const FMT_DSPMETAFILEPICT: u32 = 131;
const FMT_DSPENHMETAFILE: u32 = 142;

fn open() -> bool {
    for _ in 0..8 {
        if unsafe { OpenClipboard(None::<&HWND>) }.is_ok() {
            return true;
        }
        unsafe {
            Sleep(15);
        }
    }
    false
}

pub fn get_text() -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
            return None;
        }
        if !open() {
            return None;
        }
        let mut out = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g);
            if !p.is_null() {
                let n = GlobalSize(g);
                let w: &[u16] = std::slice::from_raw_parts(p as *const u16, n / 2);
                out = Some(from_wide(w));
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

pub fn set_text(s: &str) -> bool {
    let w = WStr::new(s);
    let bytes = w.0.len() * 2;
    unsafe {
        if !open() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut ok = false;
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.max(2)) {
            let p = GlobalLock(g);
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.0.as_ptr() as *const u8, p as *mut u8, bytes);
                let _ = GlobalUnlock(g);
                ok = SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(g.0)).is_ok();
                if !ok {
                    let _ = GlobalFree(g);
                }
            } else {
                let _ = GlobalFree(g);
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

/// 快照里的一项：按数据的样子分类，恢复时才知道怎么放回去。
enum Item {
    /// 可移动内存块：格式号和原始字节。
    Mem(u32, Vec<u8>),
    /// 位图：已经复制了一份，句柄归快照所有。
    Bitmap(u32, HANDLE),
    /// 增强型图元文件：已经复制了一份。
    EnhMeta(u32, HANDLE),
    /// CF_METAFILEPICT：结构体加上复制出来的图元文件。
    Pict(u32, METAFILEPICT),
}

pub struct Snapshot {
    items: Vec<Item>,
}

unsafe fn as_mem(f: u32, h: HANDLE) -> Option<Item> {
    let g = HGLOBAL(h.0);
    let p = GlobalLock(g);
    if p.is_null() {
        return None;
    }
    let n = GlobalSize(g);
    let data = std::slice::from_raw_parts(p as *const u8, n).to_vec();
    let _ = GlobalUnlock(g);
    Some(Item::Mem(f, data))
}

unsafe fn as_bitmap(f: u32, h: HANDLE) -> Option<Item> {
    CopyImage(h, IMAGE_BITMAP, 0, 0, LR_COPYRETURNORG)
        .ok()
        .map(|c| Item::Bitmap(f, c))
}

unsafe fn as_enhmeta(f: u32, h: HANDLE) -> Option<Item> {
    let copy = CopyEnhMetaFileW(HENHMETAFILE(h.0), PCWSTR::null());
    (!copy.0.is_null()).then(|| Item::EnhMeta(f, HANDLE(copy.0)))
}

unsafe fn as_pict(f: u32, h: HANDLE) -> Option<Item> {
    let g = HGLOBAL(h.0);
    let p = GlobalLock(g);
    if p.is_null() {
        return None;
    }
    let mut mp = *(p as *const METAFILEPICT);
    let _ = GlobalUnlock(g);
    mp.hMF = CopyMetaFileW(mp.hMF, PCWSTR::null());
    (!mp.hMF.0.is_null()).then_some(Item::Pict(f, mp))
}

/// 复制一份某个格式的剪贴板数据；复制不了就返回 None，调用方据此放弃整个快照。
unsafe fn copy_format(f: u32, h: HANDLE) -> Option<Item> {
    match f {
        FMT_BITMAP | FMT_DSPBITMAP => as_bitmap(f, h),
        FMT_ENHMETAFILE | FMT_DSPENHMETAFILE => as_enhmeta(f, h),
        FMT_METAFILEPICT | FMT_DSPMETAFILEPICT => as_pict(f, h),
        // 调色板没有可靠的复制方式，宁可不碰用户的剪贴板。
        FMT_PALETTE => None,
        _ => match as_mem(f, h) {
            Some(item) => Some(item),
            // 锁不出来：有些应用把位图或图元文件挂在私有格式上，逐个试一下。
            None => as_bitmap(f, h).or_else(|| as_enhmeta(f, h)),
        },
    }
}

/// 放弃一项：已经复制出来的 GDI 对象要自己释放。
unsafe fn free(item: Item) {
    match item {
        Item::Mem(..) => {}
        Item::Bitmap(_, h) => {
            let _ = DeleteObject(HGDIOBJ(h.0));
        }
        Item::EnhMeta(_, h) => {
            let _ = DeleteEnhMetaFile(HENHMETAFILE(h.0));
        }
        Item::Pict(_, mp) => {
            let _ = DeleteMetaFile(mp.hMF);
        }
    }
}

/// 快照当前剪贴板。私有格式按可移动内存块复制，位图和图元文件单独复制；
/// 遇到复制不了的格式（调色板、锁不出来又不是位图/图元文件的句柄）就整体放弃，
/// 不碰用户的剪贴板。
pub fn snapshot() -> Option<Snapshot> {
    unsafe {
        if !open() {
            crate::qlog!("剪贴板快照：打不开剪贴板");
            return None;
        }
        let mut items = Vec::new();
        let mut ok = true;
        let mut f = EnumClipboardFormats(0);
        while f != 0 {
            match GetClipboardData(f) {
                // 剪贴板所有者渲染不出这个格式，本来就取不到，不算丢数据。
                Ok(h) if !h.0.is_null() => match copy_format(f, h) {
                    Some(item) => items.push(item),
                    None => {
                        crate::qlog!("剪贴板快照：格式 {} 复制不了，放弃快照", f);
                        ok = false;
                        break;
                    }
                },
                _ => {}
            }
            f = EnumClipboardFormats(f);
        }
        let _ = CloseClipboard();
        if ok {
            crate::qlog!("剪贴板快照：{} 个格式", items.len());
            Some(Snapshot { items })
        } else {
            for item in items {
                free(item);
            }
            None
        }
    }
}

pub fn restore(snap: Snapshot) {
    unsafe {
        if !open() {
            for item in snap.items {
                free(item);
            }
            crate::qlog!("剪贴板恢复：打不开剪贴板，原内容没能放回去");
            return;
        }
        let _ = EmptyClipboard();
        for item in snap.items {
            match item {
                Item::Mem(f, data) => {
                    let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)) else {
                        continue;
                    };
                    let p = GlobalLock(g);
                    if p.is_null() {
                        let _ = GlobalFree(g);
                        continue;
                    }
                    std::ptr::copy_nonoverlapping(data.as_ptr() as *const u8, p as *mut u8, data.len());
                    let _ = GlobalUnlock(g);
                    if SetClipboardData(f, HANDLE(g.0)).is_err() {
                        let _ = GlobalFree(g);
                    }
                }
                Item::Bitmap(f, h) => {
                    if SetClipboardData(f, h).is_err() {
                        let _ = DeleteObject(HGDIOBJ(h.0));
                    }
                }
                Item::EnhMeta(f, h) => {
                    if SetClipboardData(f, h).is_err() {
                        let _ = DeleteEnhMetaFile(HENHMETAFILE(h.0));
                    }
                }
                Item::Pict(f, mp) => {
                    let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, size_of::<METAFILEPICT>()) else {
                        let _ = DeleteMetaFile(mp.hMF);
                        continue;
                    };
                    let p = GlobalLock(g);
                    if p.is_null() {
                        let _ = GlobalFree(g);
                        let _ = DeleteMetaFile(mp.hMF);
                        continue;
                    }
                    std::ptr::write(p as *mut METAFILEPICT, mp);
                    let _ = GlobalUnlock(g);
                    if SetClipboardData(f, HANDLE(g.0)).is_err() {
                        let _ = GlobalFree(g);
                        let _ = DeleteMetaFile(mp.hMF);
                    }
                }
            }
        }
        let _ = CloseClipboard();
    }
}

/// 模拟复制读取选区，读完后把剪贴板还原成原来的内容。
/// select_all 为 true 时先全选（用于“输入框快捷转译”）。
pub fn copy_selection(select_all: bool) -> Option<String> {
    let before = unsafe { GetClipboardSequenceNumber() };
    let snap = snapshot()?;
    if select_all {
        input::select_all();
        unsafe {
            Sleep(40);
        }
    }
    if !input::ctrl_c() {
        // 修饰键一直没松开，注入的组合键会被目标当成别的命令，直接放弃。
        crate::qlog!("复制选区：修饰键一直没松开，没有注入按键");
        restore(snap);
        return None;
    }
    // PDF 阅读器这类应用把选区渲染到剪贴板比较慢；序列号变了但文本还没到就继续等。
    let mut text = None;
    let mut changed = false;
    for _ in 0..60 {
        unsafe {
            Sleep(10);
        }
        if unsafe { GetClipboardSequenceNumber() } != before {
            changed = true;
            if let Some(t) = get_text().filter(|t| !t.trim().is_empty()) {
                text = Some(t);
                break;
            }
        }
    }
    restore(snap);
    crate::qlog!(
        "复制选区：序列号{}，{}",
        if changed { "变了" } else { "没变" },
        match &text {
            Some(t) => format!("读到 {} 个字符", t.chars().count()),
            None => "没读到文字".to_string(),
        }
    );
    text
}

#[allow(dead_code)]
fn _unused(_: *mut c_void) {}
