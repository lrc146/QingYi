//! 应用入口与全局状态：主窗口、任务调度、热键、托盘、划词流程。
use crate::config::{Config, Service};
use crate::engine::{self, Outcome};
use crate::glossary::{Glossary, Term};
use crate::history::History;
use crate::lang;
use crate::platform::{autostart, clipboard, hook, hotkey, icon, input, tray, uia, win};
use crate::text;
use crate::ui;
use crate::util::{self, one_line};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{
    GetLastError, BOOL, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_JOB: u32 = WM_APP + 10;
pub const WM_JOB_DONE: u32 = WM_APP + 11;
pub const WM_SHOW: u32 = WM_APP + 13;
pub const WM_TOAST: u32 = WM_APP + 14;

const TIMER_TOOLBAR: usize = 1;
const HOTKEY_IDS: [i32; 6] = [1, 2, 3, 4, 5, 6];
pub const HOTKEY_NAMES: [&str; 6] = [
    "划词翻译",
    "输入翻译",
    "划词翻译并复制",
    "划词翻译并替换",
    "输入框快捷转译",
    "显示或隐藏划词助手",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobKind {
    Show,
    Input,
    Replay,
    Copy,
    Replace,
    InputBox,
    Test,
}

impl JobKind {
    fn shows_window(self) -> bool {
        matches!(self, Self::Show | Self::Input | Self::Replay)
    }
    pub fn name(self) -> &'static str {
        match self {
            JobKind::Show => "划词",
            JobKind::Input => "输入",
            JobKind::Replay => "重译",
            JobKind::Copy => "复制",
            JobKind::Replace => "替换",
            JobKind::InputBox => "转译",
            JobKind::Test => "测试",
        }
    }
}

/// 一个服务的实时进度：流式译文边收边写回这里，收完再填耗时、检测语种和错误。
#[derive(Clone)]
pub struct Slot {
    pub name: String,
    pub text: String,
    pub ok: bool,
    pub done: bool,
    pub ms: u64,
    pub detected: Option<String>,
    pub error: Option<String>,
}

impl Slot {
    fn new(svc: &Service) -> Slot {
        Slot {
            name: svc.name.clone(),
            text: String::new(),
            ok: false,
            done: false,
            ms: 0,
            detected: None,
            error: None,
        }
    }
    /// 收尾：成功的译文以最终结果为准（术语替换在最后一步做），失败时丢掉半截文本。
    fn finish(&mut self, o: Outcome) {
        self.done = true;
        self.ok = o.ok;
        self.ms = o.ms;
        self.detected = o.detected;
        self.error = o.error;
        self.text = if o.ok { o.text } else { String::new() };
    }
}

struct Job {
    kind: JobKind,
    source: String,
    from: String,
    to: String,
    slots: Vec<Slot>,
    pending: usize,
    total: usize,
    target: isize,
    /// 替换类任务发起时的焦点控件；粘贴前要确认焦点还在它上面。
    focus: isize,
}

#[derive(Clone)]
pub struct JobView {
    pub id: u64,
    pub kind: JobKind,
    pub source: String,
    pub from: String,
    pub to: String,
    pub slots: Vec<Slot>,
    pub pending: usize,
    pub total: usize,
}

pub struct Shared {
    pub cfg: Config,
    pub history: History,
    pub glossary: Glossary,
    jobs: HashMap<u64, Job>,
    next_job: u64,
    latest_visible: u64,
    pub effective: [String; 6],
    toast: Option<(String, String, i32)>,
    toolbar_target: isize,
    pub modal: bool,
    probe: Option<Probe>,
    epoch: usize,
    toolbar_focus: isize,
    /// 工具条弹出时选区结束的位置；点按钮时按这个位置去找选区。
    toolbar_pt: POINT,
}

static STATE: OnceLock<Mutex<Shared>> = OnceLock::new();
static TASKBAR_MSG: AtomicU32 = AtomicU32::new(0);
static CLEANED: AtomicBool = AtomicBool::new(false);

/// 全局状态。调用方只在读取或修改字段的短时间内持有它，不要跨越界面调用。
pub fn shared() -> MutexGuard<'static, Shared> {
    STATE
        .get_or_init(|| {
            let cfg = Config::load();
            util::apply_data_dir(Some(&cfg.general.data_dir));
            let history = History::load(cfg.translation.history_limit);
            Mutex::new(Shared {
                cfg,
                history,
                glossary: Glossary::load(),
                jobs: HashMap::new(),
                next_job: 1,
                latest_visible: 0,
                effective: std::array::from_fn(|_| String::new()),
                toast: None,
                toolbar_target: 0,
                modal: false,
                probe: None,
                epoch: 0,
                toolbar_focus: 0,
                toolbar_pt: POINT { x: 0, y: 0 },
            })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn post(msg: u32, w: usize) {
    let h = win::hwnd();
    if !h.0.is_null() {
        unsafe {
            let _ = PostMessageW(h, msg, WPARAM(w), LPARAM(0));
        }
    }
}

pub fn config_snapshot() -> Config {
    shared().cfg.clone()
}

pub fn effective_hotkeys() -> [String; 6] {
    shared().effective.clone()
}

/// 弹出右下角提示。kind 为 0 是普通提示，非 0 是错误提示。
pub fn notify(title: &str, text: &str, kind: i32) {
    {
        let mut g = shared();
        g.toast = Some((title.to_string(), text.to_string(), kind));
    }
    post(WM_TOAST, 0);
}

fn apply_hotkeys(list: &[String; 6]) -> [String; 6] {
    let hwnd = win::hwnd();
    // Release the whole previous set first so two bindings can trade places.
    for id in HOTKEY_IDS {
        hotkey::unregister(hwnd, id);
    }
    let out = assign_hotkeys(list, |i, key| hotkey::register(hwnd, HOTKEY_IDS[i], key));
    for (i, hotkey) in out.iter().enumerate() {
        if hotkey.is_empty() {
            crate::qlog!("热键注册失败：{}（{}）", HOTKEY_NAMES[i], list[i]);
        }
    }
    out
}

// An occupied Alt+D must not take Alt+Shift+D away from Translate & Copy.
// Give every explicit binding first refusal before probing any alternatives.
fn assign_hotkeys(
    list: &[String; 6],
    mut register: impl FnMut(usize, &hotkey::Hotkey) -> bool,
) -> [String; 6] {
    let keys = list.each_ref().map(|s| hotkey::parse(s));
    let mut out = std::array::from_fn(|_| String::new());
    for (i, key) in keys.iter().enumerate() {
        if let Some(k) = key {
            if register(i, k) {
                out[i] = hotkey::format(k);
            }
        }
    }
    for (i, key) in keys.iter().enumerate() {
        if out[i].is_empty() {
            if let Some(base) = key {
                for k in hotkey::candidates(base).into_iter().skip(1) {
                    if !keys.contains(&Some(k)) && register(i, &k) {
                        out[i] = hotkey::format(&k);
                        break;
                    }
                }
            }
        }
    }
    out
}

/// 热键和鼠标钩子只在进程内生效；普通启动不重写系统的登录启动项。
fn apply_settings() {
    let (list, sel, dbl) = {
        let g = shared();
        (
            g.cfg.hotkeys.list().map(|s| s.to_string()),
            g.cfg.selection.enabled,
            g.cfg.selection.double_click,
        )
    };
    hook::set_double_click(dbl);
    hook::set_enabled(sel);
    cancel_probe();
    let eff = apply_hotkeys(&list);
    shared().effective = eff;
}

pub fn save_config(cfg: Config) -> Result<(), String> {
    if util::preview() && cfg.general.autostart {
        return Err("预览模式不修改开机启动项，请关闭开机自动启动。".into());
    }
    cfg.save()?;
    let (auto, previous, look, current, only_appearance) = {
        let mut g = shared();
        let previous = g.cfg.general.autostart;
        let look = g.cfg.appearance.clone();
        let only_appearance = g.cfg.general == cfg.general && g.cfg.hotkeys == cfg.hotkeys
            && g.cfg.selection == cfg.selection && g.cfg.translation == cfg.translation
            && g.cfg.services == cfg.services && g.cfg.proxy == cfg.proxy;
        if !only_appearance { g.history.set_limit(cfg.translation.history_limit); }
        g.cfg = cfg;
        (
            g.cfg.general.autostart,
            previous,
            look,
            g.cfg.appearance.clone(),
            only_appearance,
        )
    };
    if previous != auto && !util::preview() {
        autostart::set(auto);
    }
    // 单纯调色不重挂快捷键、不打断划词；保存成功后只发送一次换肤事件。
    if !only_appearance { apply_settings(); }
    if look != current {
        ui::theme::set_appearance(current);
        retheme();
    }
    Ok(())
}

/// 把旧目录里还没有复制过去的数据文件复制到新目录；目标已有同名文件时保留目标的文件。
/// 返回（复制的文件数，目标已有而保留的文件数）。
fn copy_data(from: &Path, to: &Path) -> Result<(usize, usize), String> {
    let (mut copied, mut kept) = (0, 0);
    for name in ["history.jsonl", "glossary.json"] {
        let src = from.join(name);
        let dst = to.join(name);
        if src == dst || !src.exists() {
            continue;
        }
        if dst.exists() {
            kept += 1;
            continue;
        }
        std::fs::copy(&src, &dst).map_err(|_| format!("无法复制 {name}，数据目录未切换"))?;
        copied += 1;
    }
    Ok((copied, kept))
}

/// 切换数据目录（历史记录、术语库和日志）。立即生效并写进配置；配置文件始终留在默认目录。
/// `custom` 为空表示恢复默认目录。
pub fn set_data_dir(custom: Option<String>) -> Result<String, String> {
    let custom = custom
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let target = match &custom {
        Some(s) => {
            let p = PathBuf::from(s);
            if !p.is_absolute() {
                return Err("请选择完整的文件夹路径".into());
            }
            p
        }
        None => util::app_dir(),
    };
    let previous = util::data_dir();
    if previous == target {
        return Ok("数据目录没有变化".into());
    }
    std::fs::create_dir_all(&target).map_err(|_| "无法创建该文件夹".to_string())?;
    // 先确认写得进去，别把数据挪到一个用不了的地方。
    let probe = target.join(".qingyi-write-test");
    std::fs::write(&probe, b"").map_err(|_| "该文件夹不可写，请换一个位置".to_string())?;
    let _ = std::fs::remove_file(&probe);
    let (copied, kept) = copy_data(&previous, &target)?;
    let mut cfg = shared().cfg.clone();
    cfg.general.data_dir = custom.clone().unwrap_or_default();
    save_config(cfg)?;
    util::set_data_dir(Some(target.clone()));
    {
        let mut g = shared();
        let limit = g.cfg.translation.history_limit;
        g.history = History::load(limit);
        g.glossary = Glossary::load();
    }
    ui::settings::history_changed();
    let shown = target.display();
    Ok(match (copied, kept) {
        (0, 0) => format!("数据目录已切换到 {shown}"),
        (c, 0) => format!("数据目录已切换到 {shown}，复制了 {c} 个数据文件"),
        (c, k) => format!("数据目录已切换到 {shown}，复制了 {c} 个数据文件，保留了 {k} 个已有文件"),
    })
}

/// 重新读取外观并让所有窗口换肤。
pub fn retheme() {
    ui::theme::reload();
    ui::toolbar::hide();
    ui::translate::retheme();
    ui::toast::retheme();
}

/// 发起一次翻译：每个启用的服务各开一个线程，结果通过消息回到主线程。
pub fn start_job(
    kind: JobKind,
    raw: &str,
    from: &str,
    to: &str,
    target: isize,
    focus: isize,
) -> u64 {
    let (services, proxy, timeout, terms, id, processed, from_opt, to) = {
        let mut g = shared();
        let processed = text::preprocess(raw, &g.cfg.translation);
        let from_opt = if from == "auto" || from.is_empty() {
            None
        } else {
            Some(from.to_string())
        };
        let mut to = to.to_string();
        // 原文语种与目标语言相同时改用备用目标语言（例如中文译成中文时改译为英语）。
        if to == from || (from_opt.is_none() && lang::guess(&processed) == Some(to.as_str())) {
            if g.cfg.translation.fallback_target != to {
                to = g.cfg.translation.fallback_target.clone();
            }
        }
        let terms = if g.cfg.translation.glossary {
            g.glossary.applicable(from_opt.as_deref(), &to)
        } else {
            Vec::new()
        };
        let services = g.cfg.enabled_services();
        let proxy = g.cfg.proxy.clone();
        let timeout = g.cfg.translation.timeout_secs;
        let id = g.next_job;
        g.next_job += 1;
        let slots: Vec<Slot> = services.iter().map(Slot::new).collect();
        let total = slots.len();
        g.jobs.insert(
            id,
            Job {
                kind,
                source: raw.to_string(),
                from: from.to_string(),
                to: to.clone(),
                slots,
                pending: total,
                total,
                target,
                focus,
            },
        );
        if kind.shows_window() {
            g.latest_visible = id;
        }
        (services, proxy, timeout, terms, id, processed, from_opt, to)
    };

    // 先让界面把每个服务的框画出来，再让各线程往里填字。
    post(WM_JOB, id as usize);
    if services.is_empty() {
        post(WM_JOB_DONE, id as usize);
        return id;
    }
    let src = Arc::new(processed);
    let terms = Arc::new(terms);
    for (index, svc) in services.into_iter().enumerate() {
        let (src, terms, proxy, from_opt, to) = (
            src.clone(),
            terms.clone(),
            proxy.clone(),
            from_opt.clone(),
            to.clone(),
        );
        std::thread::spawn(move || {
            // 流式文本边收边写回任务，界面最多每 60 毫秒刷新一次。
            let mut next_post = Instant::now();
            let mut on_text = |text: &str| {
                let now = Instant::now();
                let due = now >= next_post;
                {
                    let mut g = shared();
                    if let Some(slot) = g.jobs.get_mut(&id).and_then(|j| j.slots.get_mut(index)) {
                        slot.text = text.to_string();
                    }
                }
                if due {
                    post(WM_JOB, id as usize);
                    next_post = now + Duration::from_millis(60);
                }
            };
            let o = engine::run_stream(
                &svc,
                &src,
                from_opt.as_deref(),
                &to,
                &proxy,
                timeout,
                &terms,
                &mut on_text,
            );
            let done = {
                let mut g = shared();
                match g.jobs.get_mut(&id) {
                    Some(j) => {
                        if let Some(slot) = j.slots.get_mut(index) {
                            slot.finish(o);
                        }
                        j.pending -= 1;
                        j.pending == 0
                    }
                    None => false,
                }
            };
            post(WM_JOB, id as usize);
            if done {
                post(WM_JOB_DONE, id as usize);
            }
        });
    }
    id
}

fn view_of(id: u64, j: &Job) -> JobView {
    JobView {
        id,
        kind: j.kind,
        source: j.source.clone(),
        from: j.from.clone(),
        to: j.to.clone(),
        slots: j.slots.clone(),
        pending: j.pending,
        total: j.total,
    }
}

/// 通过唯一任务号获取进度，不依赖前台窗口。
pub fn current_view(id: u64) -> Option<JobView> {
    let g = shared();
    g.jobs.get(&id).map(|j| view_of(id, j))
}

pub fn should_auto_copy(id: u64) -> bool {
    let g = shared();
    g.cfg.translation.auto_copy && g.latest_visible == id
}

fn first_error(v: &JobView) -> String {
    v.slots
        .iter()
        .find(|s| s.done && !s.ok)
        .and_then(|s| s.error.clone())
        .unwrap_or_else(|| "没有启用的翻译服务，请到设置里开启".to_string())
}

fn job_done(id: u64) {
    let (job, keep_history) = {
        let mut g = shared();
        let job = g.jobs.remove(&id);
        let keep = g.cfg.translation.history;
        (job, keep)
    };
    let Some(job) = job else { return };
    let view = view_of(id, &job);
    if keep_history && job.kind != JobKind::Test {
        let results: Vec<(String, String)> = job
            .slots
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    if s.ok { s.text.clone() } else { String::new() },
                )
            })
            .collect();
        shared()
            .history
            .append(job.kind.name(), &job.from, &job.to, &job.source, results);
        ui::settings::history_changed();
    }
    let first = job
        .slots
        .iter()
        .find(|s| s.done && s.ok)
        .map(|s| s.text.clone());
    match job.kind {
        JobKind::Show | JobKind::Input | JobKind::Replay => {
            ui::translate::update(view);
        }
        JobKind::Copy => match first {
            Some(t) if clipboard::set_text(&t) => notify("已复制译文", &one_line(&t, 60), 0),
            Some(_) => notify("复制失败", "无法写入剪贴板", 1),
            None => notify("翻译失败", &one_line(&first_error(&view), 80), 1),
        },
        JobKind::Replace | JobKind::InputBox => match first {
            Some(t) => match input::paste_to(job.target, &t, job.focus) {
                input::Paste::Done => notify("已替换为译文", &one_line(&t, 60), 0),
                input::Paste::Clipboard => notify("替换失败", "无法写入剪贴板", 1),
                input::Paste::Focus => notify(
                    "已取消替换",
                    "目标窗口没有切到前台，原文未被改动；译文已复制到剪贴板",
                    1,
                ),
                input::Paste::Moved => notify(
                    "已取消替换",
                    "焦点已移到别的输入框，原文未被改动；译文已复制到剪贴板",
                    1,
                ),
                input::Paste::Keys => notify(
                    "已取消替换",
                    "修饰键一直没有松开，为避免误粘贴已取消；译文已复制到剪贴板",
                    1,
                ),
                input::Paste::Gone => notify("替换失败", "目标窗口已经关闭", 1),
            },
            None => notify("翻译失败", &one_line(&first_error(&view), 80), 1),
        },
        JobKind::Test => {}
    }
}

/// 替换类操作在发起时记下焦点控件：读选区、等修饰键和翻译期间用户都可能换到别的输入框，
/// 粘贴前要确认焦点还在这个控件上。
fn capture_focus(kind: JobKind, target: isize) -> isize {
    if matches!(kind, JobKind::Replace | JobKind::InputBox) && target != 0 {
        win::focus_of(win::from_raw(target))
    } else {
        0
    }
}

fn start_selection(kind: JobKind, text: String, target: isize, focus: isize) {
    let (from, to) = {
        let g = shared();
        (
            g.cfg.translation.default_source.clone(),
            g.cfg.translation.default_target.clone(),
        )
    };
    ui::toolbar::hide();
    let id = start_job(kind, &text, &from, &to, target, focus);
    if kind == JobKind::Show {
        ui::translate::show_with(&text, &from, &to, id);
    }
}

enum SelFail {
    Empty,
    TooLong,
    Password,
}

/// UIA 可能很慢，甚至卡在提供程序里：读取放到独立线程里等，超时就不再等它。
fn uia_read(q: uia::Query, ms: u64) -> uia::Read {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(uia::selection(&q));
    });
    rx.recv_timeout(Duration::from_millis(ms))
        .unwrap_or(uia::Read::None)
}

/// 焦点是不是密码框：密码不发给翻译服务，也不注入按键去复制它。
fn focus_is_password() -> bool {
    let h = win::from_raw(win::focus_of(unsafe { GetForegroundWindow() }));
    !h.0.is_null()
        && win::is_edit_class(h)
        && unsafe { GetWindowLongW(h, GWL_STYLE) } & ES_PASSWORD != 0
}

fn read_selection(kind: JobKind, q: uia::Query) -> Result<String, SelFail> {
    if focus_is_password() {
        return Err(SelFail::Password);
    }
    let (fallback, max_chars) = {
        let g = shared();
        (
            g.cfg.selection.clipboard_fallback,
            g.cfg.selection.max_chars,
        )
    };
    let text = if kind == JobKind::InputBox {
        clipboard::copy_selection(true)
    } else {
        match uia_read(q, 700) {
            uia::Read::Text(t) => {
                crate::qlog!("读取选区：UIA 读到 {} 个字符", t.chars().count());
                Some(t)
            }
            uia::Read::None if fallback => {
                let t = clipboard::copy_selection(false);
                crate::qlog!(
                    "读取选区：UIA 没有结论，剪贴板{}",
                    if t.is_some() { "读到了文字" } else { "也没读到" }
                );
                t
            }
            uia::Read::None => None,
            uia::Read::Blocked => return Err(SelFail::Password),
        }
    };
    let Some(t) = text else {
        return Err(SelFail::Empty);
    };
    if t.chars().count() <= max_chars {
        return Ok(t);
    }
    // 替换类操作会覆盖原文，超长时直接取消，避免只替换一部分。
    if matches!(kind, JobKind::Replace | JobKind::InputBox) {
        return Err(SelFail::TooLong);
    }
    Ok(t.chars().take(max_chars).collect())
}

/// 快捷键触发的划词流程：读取选区后翻译。
pub fn selection_job(kind: JobKind) {
    cancel_probe();
    let fg = unsafe { GetForegroundWindow() };
    let target = win::raw(fg);
    if matches!(kind, JobKind::Replace | JobKind::InputBox) && win::own_window(fg) {
        notify(
            "无法替换",
            "当前是轻译自己的窗口，请在其他应用的输入框里使用",
            1,
        );
        return;
    }
    let focus = capture_focus(kind, target);
    // 快捷键没有记录选区结束的位置，用当前鼠标位置；鼠标不在目标窗口上就不用它。
    let q = uia::Query {
        point: Some(win::cursor_pos()).filter(|pt| win::point_in_root(*pt, fg)),
        window: Some(target),
    };
    match read_selection(kind, q) {
        Ok(t) => start_selection(kind, t, target, focus),
        Err(SelFail::TooLong) => notify(
            "选中的文字太长",
            "超过字符上限，为避免丢失原文已取消替换",
            1,
        ),
        Err(SelFail::Empty) => notify("没有选中文字", "请先选中要翻译的文字，再使用快捷键", 1),
        Err(SelFail::Password) => notify("无法读取", "密码框里的内容不会被读取或翻译", 1),
    }
}

/// 工具条按钮触发的划词流程。
pub fn toolbar_action(cmd: i32) {
    // Plain clipboard actions never enter a translation job or send text to a service.
    if matches!(cmd, ui::toolbar::CMD_RAW_COPY | ui::toolbar::CMD_RAW_PASTE) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        };
        let (target, focus) = {
            let g = shared();
            (g.toolbar_target, g.toolbar_focus)
        };
        let h = win::from_raw(target);
        if target == 0
            || !win::is_foreground(h)
            || win::own_window(h)
            || win::focus_of(h) != focus
            || [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
                .iter()
                .any(|k| unsafe { GetAsyncKeyState(k.0 as i32) < 0 })
        {
            notify("操作已取消", "请松开修饰键并重新选择原文", 1);
            return;
        }
        if cmd == ui::toolbar::CMD_RAW_COPY {
            let _ = input::ctrl_c();
        } else {
            let _ = input::ctrl_v();
        }
        return;
    }
    let kind = match cmd {
        ui::toolbar::CMD_SHOW => JobKind::Show,
        ui::toolbar::CMD_COPY => JobKind::Copy,
        ui::toolbar::CMD_REPLACE => JobKind::Replace,
        _ => return,
    };
    let (target, focus, pt) = {
        let g = shared();
        (g.toolbar_target, g.toolbar_focus, g.toolbar_pt)
    };
    let h = win::from_raw(target);
    let why = if !win::exists(h) {
        "目标窗口已经不存在"
    } else if !win::is_foreground(h) {
        "目标窗口不在前台"
    } else if win::own_window(h) {
        "目标变成了轻译自己的窗口"
    } else if win::focus_of(h) != focus {
        "焦点换到了别的控件"
    } else {
        ""
    };
    if !why.is_empty() {
        crate::qlog!("工具条操作取消：{}", why);
        notify("选区已改变", "请重新选择文字", 1);
        return;
    }
    let q = uia::Query { point: Some(pt), window: Some(target) };
    match read_selection(kind, q) {
        Ok(t) => start_selection(kind, t, target, focus),
        Err(SelFail::TooLong) => notify(
            "选中的文字太长",
            "超过字符上限，为避免丢失原文已取消替换",
            1,
        ),
        Err(SelFail::Empty) => notify("没有选中文字", "工具条只对选中的文字生效", 1),
        Err(SelFail::Password) => notify("无法读取", "密码框里的内容不会被读取或翻译", 1),
    }
}

pub fn open_input_translate() {
    ui::translate::show_input();
}

const WM_PANEL: u32 = WM_APP + 16;
pub fn open_settings() {
    post(WM_PANEL, 1);
}

pub fn open_history() {
    post(WM_PANEL, 2);
}

pub fn load_into_translate(source: &str, from: &str, to: &str) {
    let id = start_job(JobKind::Replay, source, from, to, 0, 0);
    ui::translate::show_with(source, from, to, id);
}

pub fn toggle_assistant() {
    let mut cfg = config_snapshot();
    let on = !cfg.selection.enabled;
    cfg.selection.enabled = on;
    if let Err(e) = save_config(cfg) {
        notify("未能切换划词助手", &e, 1);
        return;
    }
    ui::settings::assistant_changed(on);
    if on {
        notify("划词助手已启用", "拖选文字后自动显示工具条", 0);
    } else {
        notify("划词助手已禁用", "不再自动显示工具条，仍可用划词快捷键", 0);
    }
}

/// 主窗和服务编辑框各自接收完成通知，避免两次异步测试互相覆盖。
pub fn probe_service(svc: Service, done: impl FnOnce(Outcome) + Send + 'static) {
    let (proxy, timeout) = {
        let g = shared();
        (g.cfg.proxy.clone(), g.cfg.translation.timeout_secs.min(15))
    };
    std::thread::spawn(move || {
        let o = engine::run(
            &svc,
            "Hello, world. This is a connectivity test.",
            Some("en"),
            "zh-Hans",
            &proxy,
            timeout,
            &[],
        );
        done(o);
    });
}

pub fn glossary_terms() -> Vec<Term> {
    shared().glossary.terms.clone()
}

pub fn glossary_add(source: &str, target: &str, from: &str, to: &str) -> bool {
    shared().glossary.add(source, target, from, to)
}

pub fn glossary_remove(idx: usize) {
    shared().glossary.remove(idx);
}

pub fn glossary_import(path: &Path) -> Result<usize, String> {
    shared().glossary.import_csv(path)
}

pub fn glossary_export(path: &Path) -> Result<usize, String> {
    shared().glossary.export_csv(path)
}

pub fn quit() {
    let h = win::hwnd();
    if !h.0.is_null() {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn add_tray() {
    tray::add(
        win::hwnd(),
        icon::make(win::s(16)),
        if util::preview() {
            "轻译 · 预览"
        } else {
            "轻译"
        },
    );
}

fn cleanup() {
    if CLEANED.swap(true, Ordering::SeqCst) {
        return;
    }
    hook::uninstall();
    tray::remove(win::hwnd());
    for id in HOTKEY_IDS {
        hotkey::unregister(win::hwnd(), id);
    }
}

fn on_tray(msg: u32) {
    if shared().modal {
        return;
    }
    match msg {
        WM_LBUTTONUP => open_settings(),
        WM_RBUTTONUP => {
            let enabled = shared().cfg.selection.enabled;
            let items = [
                ("打开轻译设置", 1u32, false),
                ("", 0, false),
                ("输入翻译…", 2, false),
                ("历史记录", 3, false),
                ("划词助手", 4, enabled),
                ("", 0, false),
                ("退出", 9, false),
            ];
            match tray::menu(win::hwnd(), &items) {
                1 => open_settings(),
                2 => open_input_translate(),
                3 => open_history(),
                4 => toggle_assistant(),
                9 => ui::settings::request_quit(),
                _ => {}
            }
        }
        _ => {}
    }
}

fn hotkey_action(i: usize) {
    match i {
        0 => selection_job(JobKind::Show),
        1 => open_input_translate(),
        2 => selection_job(JobKind::Copy),
        3 => selection_job(JobKind::Replace),
        4 => selection_job(JobKind::InputBox),
        5 => toggle_assistant(),
        _ => {}
    }
}

const WM_PROBED: u32 = WM_APP + 15;
#[derive(Clone, Copy)]
struct Probe {
    pt: POINT,
    target: isize,
    focus: isize,
    epoch: usize,
}

fn cancel_probe() {
    unsafe {
        let _ = KillTimer(win::hwnd(), TIMER_TOOLBAR);
    }
    {
        let mut g = shared();
        g.epoch = g.epoch.wrapping_add(1);
        g.probe = None;
    }
    ui::toolbar::hide();
}
fn schedule_probe(packed: usize) {
    cancel_probe();
    let pt = POINT {
        x: (packed >> 32) as i32,
        y: packed as i32,
    };
    let h = unsafe { GetForegroundWindow() };
    let why = if !hook::enabled() {
        "划词助手已关闭"
    } else if !win::exists(h) {
        "没有前台窗口"
    } else if win::own_window(h) {
        "前台是轻译自己的窗口"
    } else if win::own_window(unsafe { WindowFromPoint(pt) }) {
        "鼠标位置是轻译自己的窗口"
    } else {
        ""
    };
    if !why.is_empty() {
        crate::qlog!("探测取消：{}", why);
        return;
    }
    let focus = win::focus_of(h);
    if focus != 0
        && win::is_edit_class(win::from_raw(focus))
        && unsafe { GetWindowLongW(win::from_raw(focus), GWL_STYLE) } & ES_PASSWORD != 0
    {
        crate::qlog!("探测取消：焦点是密码框");
        return;
    }
    let mut g = shared();
    if g.modal {
        crate::qlog!("探测取消：有弹窗");
        return;
    }
    g.probe = Some(Probe {
        pt,
        target: win::raw(h),
        focus,
        epoch: g.epoch,
    });
    drop(g);
    unsafe {
        SetTimer(win::hwnd(), TIMER_TOOLBAR, 95, None);
    }
}
fn valid(p: Probe) -> bool {
    let h = win::from_raw(p.target);
    hook::enabled()
        && win::is_foreground(h)
        && win::focus_of(h) == p.focus
        && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } >= 0
}

fn still_valid(p: Probe) -> bool {
    shared().epoch == p.epoch && valid(p)
}

/// 光标是不是系统的 I 形。
fn ibeam() -> bool {
    unsafe {
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        GetCursorInfo(&mut info).is_ok()
            && LoadCursorW(None::<&windows::Win32::Foundation::HINSTANCE>, IDC_IBEAM)
                .is_ok_and(|c| c == info.hCursor)
    }
}

/// 光标是不是自绘的：不是箭头、手型、等待这类明显的系统光标。
/// PDF 阅读器基本都用自绘光标，只认系统 I 形会漏掉它们。
fn custom_cursor() -> bool {
    const PLAIN: [windows::core::PCWSTR; 13] = [
        IDC_ARROW,
        IDC_WAIT,
        IDC_APPSTARTING,
        IDC_HELP,
        IDC_CROSS,
        IDC_UPARROW,
        IDC_NO,
        IDC_SIZEALL,
        IDC_SIZENESW,
        IDC_SIZENS,
        IDC_SIZENWSE,
        IDC_SIZEWE,
        IDC_HAND,
    ];
    unsafe {
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut info).is_err() {
            return false;
        }
        let cur = info.hCursor;
        !PLAIN.iter().any(|id| {
            LoadCursorW(None::<&windows::Win32::Foundation::HINSTANCE>, *id).is_ok_and(|c| c == cur)
        })
    }
}

/// UIA 说没有选区时，也可能只是它没找到（PDF 阅读器里常见）：
/// 光标是 I 形就弹；鼠标下面是文档/文本控件且光标是自绘的，也弹（需开剪贴板回退）。
fn plausible(r: uia::Report) -> bool {
    shared().cfg.selection.clipboard_fallback && (ibeam() || (r.texty && custom_cursor()))
}

/// 探测选区：原生 EDIT 用 EM_GETSEL，其余走 UIA。探测阶段绝不注入按键。
/// UIA 提供程序把选区交出来可能比较慢，所以隔一会儿再试。
fn detect(p: Probe) -> bool {
    let field = win::from_raw(p.focus);
    if win::class_name(field).eq_ignore_ascii_case("edit") {
        return match win::send_timeout(field, windows::Win32::UI::Controls::EM_GETSEL, 0, 0, 100) {
            Some(x) => x == -1 || (x & 0xffff) != ((x >> 16) & 0xffff),
            // 控件卡住读不到选区时，退回看光标形状。
            None => shared().cfg.selection.clipboard_fallback && ibeam(),
        };
    }
    let q = uia::Query { point: Some(p.pt), window: Some(p.target) };
    let started = Instant::now();
    let mut report = uia::detect(&q);
    let mut retries = 0;
    // 第一遍就确定要弹（UIA 没结论，但光标和控件说明是在选文字）时，重试改变不了结果：
    // 省下两遍完整探测和中间两段等待，PDF 阅读器里工具条才不会慢半拍。
    if !matches!(report.found, uia::Found::Yes | uia::Found::Password) && !plausible(report) {
        for _ in 0..2 {
            // 鼠标下面是文本控件，或者光标像在选文字，才值得再等一次。
            if !report.texty && !ibeam() {
                break;
            }
            if !still_valid(p) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(120));
            if !still_valid(p) {
                return false;
            }
            report = uia::detect(&q);
            retries += 1;
            if matches!(report.found, uia::Found::Yes | uia::Found::Password) {
                break;
            }
        }
    }
    let show = match report.found {
        uia::Found::Yes => true,
        uia::Found::Password => false,
        _ => plausible(report),
    };
    crate::qlog!(
        "探测选区：{:?} 文本区={} 重试={} 耗时={}ms 弹工具条={}",
        report.found,
        report.texty,
        retries,
        started.elapsed().as_millis(),
        show
    );
    show
}
fn on_timer(id: usize) {
    if id != TIMER_TOOLBAR {
        return;
    }
    unsafe {
        let _ = KillTimer(win::hwnd(), id);
    }
    let Some(p) = shared().probe else {
        crate::qlog!("探测取消：没有待探测的选区");
        return;
    };
    if !valid(p) {
        crate::qlog!("探测取消：目标窗口、焦点或鼠标状态变了");
        return;
    }
    // Never inject keys to detect a selection. Slow UIA providers run off the hook thread.
    static WORK: OnceLock<std::sync::mpsc::Sender<Probe>> = OnceLock::new();
    let tx = WORK.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Probe>();
        std::thread::spawn(move || {
            while let Ok(p) = rx.recv() {
                if !still_valid(p) {
                    continue;
                }
                if detect(p) {
                    post(WM_PROBED, p.epoch);
                }
            }
        });
        tx
    });
    let _ = tx.send(p);
}
fn finish_probe(epoch: usize) {
    let Some(p) = shared().probe.filter(|p| p.epoch == epoch) else {
        return;
    };
    if !valid(p) || shared().modal {
        return;
    }
    {
        let mut g = shared();
        g.toolbar_target = p.target;
        g.toolbar_focus = p.focus;
        g.toolbar_pt = p.pt;
        g.probe = None;
    }
    crate::qlog!("工具条显示：目标={} 焦点={}", p.target, p.focus);
    ui::toolbar::show_at(p.pt);
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED | WM_DWMCOLORIZATIONCOLORCHANGED => {
            retheme();
            DefWindowProcW(hwnd, msg, w, l)
        }
        WM_PANEL => {
            if !shared().modal {
                if w.0 == 1 {
                    ui::settings::open()
                } else {
                    ui::settings::open_history()
                }
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            let id = w.0 as i32;
            if !shared().modal {
                if let Some(i) = HOTKEY_IDS.iter().position(|x| *x == id) {
                    hotkey_action(i);
                }
            }
            LRESULT(0)
        }
        tray::WM_TRAY => {
            on_tray(l.0 as u32);
            LRESULT(0)
        }
        WM_JOB => {
            if let Some(v) = current_view(w.0 as u64) {
                if v.pending > 0 && v.kind.shows_window() {
                    ui::translate::update(v);
                }
            }
            LRESULT(0)
        }
        WM_JOB_DONE => {
            job_done(w.0 as u64);
            LRESULT(0)
        }
        WM_SHOW => {
            open_settings();
            LRESULT(0)
        }
        WM_PROBED => {
            finish_probe(w.0);
            LRESULT(0)
        }
        hook::WM_SELECTION_END => {
            schedule_probe(w.0);
            LRESULT(0)
        }
        hook::WM_TOOLBAR_HIDE => {
            cancel_probe();
            LRESULT(0)
        }
        hook::WM_TOOLBAR_FADE => {
            ui::toolbar::set_fade(w.0 as u8);
            LRESULT(0)
        }
        WM_TOAST => {
            let t = shared().toast.take();
            if let Some((title, text, kind)) = t {
                ui::toast::show(&title, &text, kind);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            on_timer(w.0);
            LRESULT(0)
        }
        WM_DESTROY => {
            cleanup();
            PostQuitMessage(0);
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_MSG.load(Ordering::SeqCst) => {
            add_tray();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

/// 命令行自检：直接调用启用的翻译服务并把结果写到文件，便于在没有界面的情况下验证。
fn selftest(text: &str, to: &str, out: Option<String>) -> i32 {
    let cfg = Config::load();
    util::apply_data_dir(Some(&cfg.general.data_dir));
    let services = cfg.enabled_services();
    let mut report = String::new();
    report.push_str(&format!(
        "时间: {}
原文: {}
目标语言: {}

",
        util::local_time(),
        text,
        to
    ));
    let mut ok = false;
    for svc in &services {
        let o = engine::run(svc, text, None, to, &cfg.proxy, 20, &[]);
        report.push_str(&format!(
            "[{}] 成功={} 耗时={}ms 检测={:?}
",
            o.name, o.ok, o.ms, o.detected
        ));
        if o.ok {
            ok = true;
            report.push_str(&format!(
                "{}

",
                o.text
            ));
        } else {
            report.push_str(&format!(
                "错误: {}

",
                o.error.unwrap_or_default()
            ));
        }
    }
    if services.is_empty() {
        report.push_str(
            "没有启用任何翻译服务
",
        );
    }
    let path = out
        .map(PathBuf::from)
        .unwrap_or_else(|| util::data_dir().join("selftest.txt"));
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, &report);
    if ok {
        0
    } else {
        1
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Startup {
    Settings,
    Background,
    RaiseSettings,
    Ignore,
}
fn startup(silent: bool, already_running: bool) -> Startup {
    match (silent, already_running) {
        (false, false) => Startup::Settings,
        (true, false) => Startup::Background,
        (false, true) => Startup::RaiseSettings,
        (true, true) => Startup::Ignore,
    }
}

pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| {
        args.iter()
            .position(|a| a == f)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if has("--selftest") {
        let text = value("--text")
            .unwrap_or_else(|| "Hello world, this is a lightweight translation test.".to_string());
        let to = value("--to").unwrap_or_else(|| "zh-Hans".to_string());
        return selftest(&text, &to, value("--out"));
    }
    let silent = has("--silent");
    if has("--debug") {
        // 日志要落到自定义目录，所以先按配置把数据目录定下来。
        util::apply_data_dir(Some(&Config::load().general.data_dir));
        util::set_log_file(util::data_dir().join("qingyi.log"));
    }
    // 第二次普通启动只激活原主窗；开机静默启动即使重复也不抢焦点。
    let (mutex, host) = if util::preview() {
        (w!("QingYiPreviewInstance"), "QingYiPreviewMain")
    } else {
        (w!("QingYiSingleInstance"), "QingYiMain")
    };
    let _instance = unsafe { CreateMutexW(None, BOOL(1), mutex) };
    let mode = startup(
        silent,
        _instance.is_ok() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS,
    );
    match mode {
        Startup::Ignore => return 0,
        Startup::RaiseSettings => {
            unsafe {
                let id = util::WStr::new(host);
                if let Ok(w) = FindWindowW(id.as_ptr(), id.as_ptr()) {
                    let mut pid = 0;
                    GetWindowThreadProcessId(w, Some(&mut pid));
                    if pid != 0 {
                        let _ = AllowSetForegroundWindow(pid);
                    }
                    let _ = PostMessageW(w, WM_SHOW, WPARAM(0), LPARAM(0));
                }
            }
            return 0;
        }
        _ => {}
    }
    win::init();
    ui::settings::prepare();
    ui::theme::set_appearance(shared().cfg.appearance.clone());
    ui::theme::reload();
    ui::common::init_controls();
    win::register_class(host, Some(main_proc), None, None);
    let hwnd = win::create(
        WINDOW_EX_STYLE(0),
        host,
        host,
        WINDOW_STYLE(WS_POPUP.0),
        0,
        0,
        0,
        0,
        None,
        0,
        None,
    );
    win::set_hwnd(hwnd);
    TASKBAR_MSG.store(tray::taskbar_created(), Ordering::SeqCst);
    add_tray();
    let inbox = ui::translate::channel();
    ui::toolbar::create();
    ui::toast::create();
    if !hook::install(hwnd) {
        crate::qlog!("鼠标钩子安装失败，划词助手不可用");
    }
    apply_settings();
    if mode == Startup::Settings {
        ui::settings::open();
    }
    let changed: Vec<String> = {
        let g = shared();
        let list = g.cfg.hotkeys.list();
        (0..6)
            .filter(|i| !g.effective[*i].is_empty() && g.effective[*i] != list[*i])
            .map(|i| format!("{} → {}", HOTKEY_NAMES[i], g.effective[i]))
            .collect()
    };
    if !changed.is_empty() && !silent {
        notify("部分热键被占用，已自动改用", &changed.join("；"), 0);
    }
    ui::translate::run(inbox);
    cleanup();
    0
}

#[cfg(test)]
mod entry_tests {
    use super::*;
    #[test]
    fn fallback_does_not_steal_a_later_preferred_shortcut() {
        let keys = [
            "Alt+D",
            "Alt+X",
            "Alt+Shift+D",
            "Alt+Shift+R",
            "Alt+Shift+X",
            "Alt+Shift+A",
        ]
        .map(str::to_owned);
        let mut taken = vec!["Alt+D".to_owned(), "Ctrl+Alt+D".to_owned()];
        let actual = assign_hotkeys(&keys, |_, k| {
            let name = hotkey::format(k);
            if taken.contains(&name) {
                return false;
            }
            taken.push(name);
            true
        });
        assert_eq!(actual[2], "Alt+Shift+D");
        assert_eq!(actual[0], "Ctrl+Alt+Shift+D");
        assert_eq!(actual[1..], keys[1..]);
    }
    #[test]
    fn a_finished_slot_keeps_the_final_text_and_drops_a_failed_stream() {
        let blank = || Slot {
            name: "测试".into(),
            text: "半截".into(),
            ok: false,
            done: false,
            ms: 0,
            detected: None,
            error: None,
        };
        let mut good = blank();
        good.finish(Outcome {
            service_id: "x".into(),
            name: "测试".into(),
            ok: true,
            text: "完整译文".into(),
            detected: Some("en".into()),
            ms: 12,
            error: None,
        });
        assert!(good.done && good.ok);
        assert_eq!(good.text, "完整译文");
        assert_eq!(good.ms, 12);
        let mut bad = blank();
        bad.finish(Outcome::fail("x", "测试", "超时"));
        assert!(bad.done && !bad.ok && bad.text.is_empty());
        assert_eq!(bad.error.as_deref(), Some("超时"));
    }
    #[test]
    fn normal_launch_and_relaunch_target_settings_only() {
        assert_eq!(startup(false, false), Startup::Settings);
        assert_eq!(startup(false, true), Startup::RaiseSettings);
    }
    #[test]
    fn silent_launch_never_raises_a_window() {
        assert_eq!(startup(true, false), Startup::Background);
        assert_eq!(startup(true, true), Startup::Ignore);
    }
    #[test]
    fn data_dir_change_copies_missing_files_and_keeps_existing_ones() {
        let root = std::env::temp_dir().join(format!("qingyi-data-dir-{}", util::unix_now()));
        let from = root.join("from");
        let to = root.join("to");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("history.jsonl"), b"history").unwrap();
        std::fs::write(from.join("glossary.json"), b"old").unwrap();
        std::fs::write(to.join("glossary.json"), b"kept").unwrap();
        assert_eq!(copy_data(&from, &to).unwrap(), (1, 1));
        assert_eq!(std::fs::read(to.join("history.jsonl")).unwrap(), b"history".to_vec());
        assert_eq!(std::fs::read(to.join("glossary.json")).unwrap(), b"kept".to_vec());
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn configs_without_a_data_dir_still_load() {
        let cfg: Config = serde_json::from_str(r#"{"general":{"autostart":true}}"#).unwrap();
        assert!(cfg.general.autostart);
        assert!(cfg.general.data_dir.is_empty());
    }
}
