use crate::config::Proxy;
use crate::util::{from_wide, WStr};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp as wh;

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36 Edg/120.0.0.0";

pub struct HttpResponse {
    pub status: u32,
    pub body: Vec<u8>,
}

pub struct HttpCtx {
    pub proxy: Proxy,
    pub timeout_secs: u32,
}

struct Raw {
    status: u32,
    body: Vec<u8>,
    location: Option<String>,
}

/// 一个 WinHTTP 会话。同一时刻只给一个请求使用，用完归还池子。
struct Session(*mut c_void);

// 会话句柄不会同时被两个线程使用（见 acquire_session），跨线程传递是安全的。
unsafe impl Send for Session {}
unsafe impl Sync for Session {}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = wh::WinHttpCloseHandle(self.0);
        }
    }
}

struct Pooled {
    key: String,
    session: Arc<Session>,
    busy: bool,
}

/// 会话池：按代理设置复用 WinHTTP 会话。
/// 每次请求都新建会话的话，句柄、线程和连接数会跟着请求数一起往上涨。
static POOL: Mutex<Vec<Pooled>> = Mutex::new(Vec::new());

fn proxy_key(ctx: &HttpCtx) -> String {
    format!("{}|{}", ctx.proxy.mode, ctx.proxy.url.trim())
}

fn open_session(ctx: &HttpCtx) -> Result<*mut c_void, String> {
    let custom = ctx.proxy.mode == "custom" && !ctx.proxy.url.trim().is_empty();
    let proxy_w = if custom { Some(WStr::new(&proxy_name(&ctx.proxy.url))) } else { None };
    let proxy_ptr: Option<PCWSTR> = proxy_w.as_ref().map(|w| w.as_ptr());
    let access = if custom {
        wh::WINHTTP_ACCESS_TYPE_NAMED_PROXY
    } else if ctx.proxy.mode == "direct" {
        wh::WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        wh::WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };
    let agent = WStr::new(UA);
    let handle = unsafe { wh::WinHttpOpen(agent.as_ptr(), access, proxy_ptr.as_ref(), None::<&PCWSTR>, 0) };
    if handle.is_null() {
        return Err(format!("无法初始化网络会话（错误码 {}）", unsafe { GetLastError().0 }));
    }
    Ok(handle)
}

/// 取一个空闲会话，没有就新建。返回的会话在归还之前不会被其他请求拿到。
fn acquire_session(ctx: &HttpCtx) -> Result<Arc<Session>, String> {
    let key = proxy_key(ctx);
    let mut g = POOL.lock().unwrap_or_else(|e| e.into_inner());
    // 代理设置变了：空闲的旧会话直接关掉；正在用的由请求自己持有，用完自动关闭。
    g.retain(|p| p.busy || p.key == key);
    if let Some(p) = g.iter_mut().find(|p| !p.busy && p.key == key) {
        p.busy = true;
        return Ok(p.session.clone());
    }
    let session = Arc::new(Session(open_session(ctx)?));
    g.push(Pooled { key, session: session.clone(), busy: true });
    Ok(session)
}

fn release_session(session: &Arc<Session>) {
    let mut g = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = g.iter_mut().find(|p| Arc::ptr_eq(&p.session, session)) {
        p.busy = false;
    }
}

struct Handles {
    /// 持有会话的引用：请求结束前会话不会被关闭。
    session: Arc<Session>,
    connect: *mut c_void,
    request: *mut c_void,
}

impl Drop for Handles {
    fn drop(&mut self) {
        unsafe {
            for h in [self.request, self.connect] {
                if !h.is_null() {
                    let _ = wh::WinHttpCloseHandle(h);
                }
            }
        }
        release_session(&self.session);
    }
}

fn split_url(url: &str) -> Result<(bool, String, u16, String), String> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("仅支持 http/https 地址".into());
    };
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let default_port = if https { 443 } else { 80 };
    let (host, port) = match hostport.rfind(':') {
        Some(i) => (&hostport[..i], hostport[i + 1..].parse::<u16>().unwrap_or(default_port)),
        None => (hostport, default_port),
    };
    if host.is_empty() {
        return Err("地址缺少主机名".into());
    }
    Ok((https, host.to_string(), port, path.to_string()))
}

fn proxy_name(url: &str) -> String {
    let s = url.trim();
    let s = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://")).unwrap_or(s);
    s.trim_end_matches('/').to_string()
}

fn origin(url: &str) -> Option<(bool, String, u16)> {
    split_url(url).ok().map(|(https, host, port, _)| (https, host.to_ascii_lowercase(), port))
}

/// 跟随重定向时只保留同一来源的凭据，并拒绝从 HTTPS 降级到 HTTP。
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    ctx: &HttpCtx,
) -> Result<HttpResponse, String> {
    let mut sink = |_: &[u8]| {};
    request_with(method, url, headers, body, ctx, &mut sink)
}

/// 和 `request` 一样，但响应体边收边交给 `on_chunk`：流式输出不必等整段收完。
pub fn request_stream(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    ctx: &HttpCtx,
    on_chunk: &mut dyn FnMut(&[u8]),
) -> Result<HttpResponse, String> {
    request_with(method, url, headers, body, ctx, on_chunk)
}

fn request_with(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    ctx: &HttpCtx,
    on_chunk: &mut dyn FnMut(&[u8]),
) -> Result<HttpResponse, String> {
    let mut current = url.to_string();
    let mut cur_origin = origin(&current);
    let mut hdrs: Vec<(&str, &str)> = headers.to_vec();
    for _ in 0..4 {
        let r = send_once(method, &current, &hdrs, body, ctx, &mut *on_chunk)?;
        if (300..400).contains(&r.status) {
            if let Some(loc) = r.location {
                if loc.starts_with("http") {
                    let next_origin = origin(&loc);
                    if let (Some(a), Some(b)) = (&cur_origin, &next_origin) {
                        if a.0 && !b.0 {
                            return Err("拒绝从 HTTPS 重定向到 HTTP".into());
                        }
                    }
                    if next_origin != cur_origin {
                        hdrs.retain(|(k, _)| {
                            !k.eq_ignore_ascii_case("authorization") && !k.eq_ignore_ascii_case("cookie")
                        });
                    }
                    cur_origin = next_origin;
                    current = loc;
                    continue;
                }
            }
        }
        return Ok(HttpResponse { status: r.status, body: r.body });
    }
    Err("重定向次数过多".into())
}

fn send_once(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    ctx: &HttpCtx,
    on_chunk: &mut dyn FnMut(&[u8]),
) -> Result<Raw, String> {
    let (https, host, port, path) = split_url(url)?;
    let session = acquire_session(ctx)?;
    unsafe {
        let mut h = Handles { session, connect: std::ptr::null_mut(), request: std::ptr::null_mut() };
        let host_w = WStr::new(&host);
        h.connect = wh::WinHttpConnect(h.session.0, host_w.as_ptr(), port, 0);
        if h.connect.is_null() {
            return Err(format!("无法连接 {}（错误码 {}）", host, GetLastError().0));
        }
        let verb = WStr::new(method);
        let obj = WStr::new(&path);
        let flags = if https { wh::WINHTTP_FLAG_SECURE } else { wh::WINHTTP_OPEN_REQUEST_FLAGS(0) };
        h.request = wh::WinHttpOpenRequest(
            h.connect,
            verb.as_ptr(),
            obj.as_ptr(),
            None::<&PCWSTR>,
            None::<&PCWSTR>,
            std::ptr::null(),
            flags,
        );
        if h.request.is_null() {
            return Err(format!("无法创建请求（错误码 {}）", GetLastError().0));
        }
        let t = ctx.timeout_secs.max(3) as i32;
        let _ = wh::WinHttpSetTimeouts(h.request, 10_000, 10_000, 30_000, t * 1000);

        let mut hdr = String::new();
        for (k, v) in headers {
            hdr.push_str(k);
            hdr.push_str(": ");
            hdr.push_str(v);
            hdr.push_str("\r\n");
        }
        if !hdr.is_empty() {
            // 长度由切片给出，所以不能把结尾的 NUL 算进去，否则 WinHTTP 会返回参数错误。
            let hdr_w = WStr::new(&hdr);
            let units = &hdr_w.0[..hdr_w.0.len() - 1];
            wh::WinHttpAddRequestHeaders(
                h.request,
                units,
                wh::WINHTTP_ADDREQ_FLAG_ADD | wh::WINHTTP_ADDREQ_FLAG_REPLACE,
            )
            .map_err(|e| format!("设置请求头失败：{}", e))?;
        }

        let (ptr, len) = match body {
            Some(b) => (Some(b.as_ptr() as *const c_void), b.len() as u32),
            None => (None, 0),
        };
        wh::WinHttpSendRequest(h.request, None, ptr, len, len, 0)
            .map_err(|e| format!("发送请求失败：{}", e))?;
        wh::WinHttpReceiveResponse(h.request, std::ptr::null_mut())
            .map_err(|e| format!("接收响应失败：{}", e))?;

        let mut status: u32 = 0;
        let mut slen: u32 = 4;
        let mut sidx: u32 = 0;
        wh::WinHttpQueryHeaders(
            h.request,
            wh::WINHTTP_QUERY_STATUS_CODE | wh::WINHTTP_QUERY_FLAG_NUMBER,
            None::<&PCWSTR>,
            Some(&mut status as *mut u32 as *mut c_void),
            &mut slen,
            &mut sidx,
        )
        .map_err(|e| format!("读取状态码失败：{}", e))?;

        let mut loc_buf = vec![0u16; 4096];
        let mut loc_len = loc_buf.len() as u32;
        let mut loc_idx: u32 = 0;
        let location = if wh::WinHttpQueryHeaders(
            h.request,
            wh::WINHTTP_QUERY_LOCATION,
            None::<&PCWSTR>,
            Some(loc_buf.as_mut_ptr() as *mut c_void),
            &mut loc_len,
            &mut loc_idx,
        )
        .is_ok()
        {
            Some(from_wide(&loc_buf))
        } else {
            None
        };

        // 重定向的响应体用不上，直接丢掉。
        if (300..400).contains(&status) && location.is_some() {
            return Ok(Raw { status, body: Vec::new(), location });
        }
        let mut out: Vec<u8> = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if wh::WinHttpQueryDataAvailable(h.request, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if wh::WinHttpReadData(h.request, buf.as_mut_ptr() as *mut c_void, avail, &mut read).is_err() {
                break;
            }
            let piece = &buf[..read as usize];
            out.extend_from_slice(piece);
            on_chunk(piece);
        }
        Ok(Raw { status, body: out, location })
    }
}
