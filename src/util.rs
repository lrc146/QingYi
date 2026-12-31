use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// 以 NUL 结尾的 UTF-16 字符串，供 Win32 宽字符 API 使用。
pub struct WStr(pub Vec<u16>);

impl WStr {
    pub fn new(s: &str) -> Self {
        WStr(s.encode_utf16().chain(std::iter::once(0)).collect())
    }
    pub fn from_units(units: Vec<u16>) -> Self {
        WStr(units)
    }
    pub fn as_ptr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

static LOG_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn set_log_file(p: PathBuf) {
    if let Ok(mut g) = LOG_FILE.lock() {
        *g = Some(p);
    }
}

pub fn log_line(s: &str) {
    let path = match LOG_FILE.lock() {
        Ok(g) => g.clone(),
        Err(_) => return,
    };
    if let Some(p) = path {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
            let _ = writeln!(f, "[{}] {}", local_time(), s);
        }
    }
}

/// 日志没开时别去算昂贵的诊断信息：元素描述要跨进程问好几趟。
pub fn log_enabled() -> bool {
    LOG_FILE.lock().map(|g| g.is_some()).unwrap_or(false)
}

#[macro_export]
macro_rules! qlog {
    ($($arg:tt)*) => {
        $crate::util::log_line(&format!($($arg)*))
    };
}

// Opt-in UI acceptance runs must never open the live profile or change Run.
// Only the first argument can select it (not e.g. the value of --text).
pub fn preview() -> bool {
    static PREVIEW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PREVIEW.get_or_init(|| std::env::args_os().nth(1).is_some_and(|arg| arg == "--preview"))
}

pub fn app_dir() -> PathBuf {
    if preview() {
        return std::env::current_exe().expect("preview executable path")
            .with_file_name("preview-data");
    }
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("QingYi")
}

static DATA_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// 自定义数据目录；没设置时用默认目录。历史记录、术语库和日志都放在这里，
/// 配置文件始终留在默认目录。
pub fn set_data_dir(p: Option<PathBuf>) {
    if let Ok(mut g) = DATA_DIR.lock() {
        *g = p;
    }
}

/// 配置里的自定义目录：空串和相对路径都忽略，手改配置写错时不会把数据写到奇怪的地方。
fn custom_dir(custom: Option<&str>) -> Option<PathBuf> {
    custom
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub fn apply_data_dir(custom: Option<&str>) {
    set_data_dir(custom_dir(custom));
}

/// 数据目录：历史记录、术语库和日志都在这里。目录不存在时顺手建出来。
pub fn data_dir() -> PathBuf {
    let custom = DATA_DIR.lock().ok().and_then(|g| g.clone());
    let dir = custom.unwrap_or_else(app_dir);
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn local_time() -> String {
    unsafe {
        let st: SYSTEMTIME = GetLocalTime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

/// 静态文本控件需要 CRLF 换行。
pub fn crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
}

pub fn one_line(s: &str, max: usize) -> String {
    let t: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > max {
        t.chars().take(max).collect::<String>() + "…"
    } else {
        t
    }
}

pub fn url_encode(s: &str) -> String {
    let mut o = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(*b as char),
            _ => o.push_str(&format!("%{:02X}", b)),
        }
    }
    o
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut o = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        o.push(B64[(n >> 18) as usize & 63] as char);
        o.push(B64[(n >> 12) as usize & 63] as char);
        o.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    o
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    let mut out = Vec::new();
    for c in s.bytes() {
        if c == b'=' || c == b'\n' || c == b'\r' {
            continue;
        }
        let v = B64.iter().position(|&x| x == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_data_dir_ignores_blank_and_relative_paths() {
        assert_eq!(custom_dir(None), None);
        assert_eq!(custom_dir(Some("   ")), None);
        assert_eq!(custom_dir(Some("relative\\dir")), None);
        assert_eq!(
            custom_dir(Some(" C:\\ProgramData\\QingYi ")),
            Some(PathBuf::from("C:\\ProgramData\\QingYi"))
        );
    }
}
