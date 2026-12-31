//! 通过 UI Automation 读取选中的文本。
//!
//! 只看焦点控件是不够的：PDF 阅读器、浏览器内嵌文档这类应用里，键盘焦点常常停在
//! 工具栏、面板或文档容器上，选区却挂在别的元素里。所以候选元素按
//! 「焦点 → 鼠标位置的元素 → 目标窗口 → 各自的祖先」收集，链上没有结论时再有限地
//! 扫一层子树，谁先给出非空选区就用谁。
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::*;

/// 往上找几层祖先：选区常常挂在文档容器上，而不是鼠标点中的那个元素。
const ANCESTORS: usize = 8;
/// 扫子树时最多看多少个元素：探测要快，读取可以慢一点。
const SCAN_PROBE: usize = 48;
const SCAN_READ: usize = 160;
const SCAN_DEPTH: usize = 8;
/// `GetText(-1)` 在个别提供程序上会报错，退回这个上限。
const MAX_TEXT: i32 = 200_000;

/// 探测结论。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    /// 明确读到了选区。
    Yes,
    /// 有候选元素支持文本模式，但都没有选区。
    No,
    /// 没有候选元素支持文本模式，判断不了。
    Unknown,
    /// 焦点在密码框上，不该探测。
    Password,
}

/// 探测报告。
#[derive(Clone, Copy, Debug)]
pub struct Report {
    pub found: Found,
    /// 焦点或鼠标位置所在的元素像不像文本区域（文档、文本、编辑控件）。
    pub texty: bool,
}

/// 读取结果。
#[derive(Clone, Debug)]
pub enum Read {
    Text(String),
    None,
    /// 焦点在密码框上：不读，也不该用剪贴板去复制它。
    Blocked,
}

/// 一次查询的线索。
#[derive(Clone, Copy, Default)]
pub struct Query {
    /// 选区结束时鼠标的位置（屏幕坐标）；没有就只看焦点。
    pub point: Option<POINT>,
    /// 目标窗口；鼠标位置被自己的窗口盖住时用它兜底。
    pub window: Option<isize>,
}

pub struct Uia {
    auto: IUIAutomation,
}

/// 一次查询里拿到的元素。
struct Roots {
    cands: Vec<IUIAutomationElement>,
    /// 鼠标位置的元素；被自己的窗口盖住时是 None。
    point: Option<IUIAutomationElement>,
    window: Option<IUIAutomationElement>,
}

impl Uia {
    pub fn new() -> Option<Uia> {
        unsafe {
            // 已经在主线程初始化过 COM 时会返回 RPC_E_CHANGED_MODE，可以忽略。
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let auto: IUIAutomation = CoCreateInstance(
                &CUIAutomation,
                None::<&windows::core::IUnknown>,
                CLSCTX_INPROC_SERVER,
            )
            .ok()?;
            Some(Uia { auto })
        }
    }

    fn own(&self, el: &IUIAutomationElement) -> bool {
        unsafe { el.CurrentProcessId().is_ok_and(|p| p as u32 == GetCurrentProcessId()) }
    }

    fn same(&self, a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
        unsafe { self.auto.CompareElements(a, b).is_ok_and(|v| v.as_bool()) }
    }

    fn password(&self, el: &IUIAutomationElement) -> bool {
        unsafe { el.CurrentIsPassword().is_ok_and(|v| v.as_bool()) }
    }

    fn focused_password(&self) -> bool {
        unsafe { self.auto.GetFocusedElement() }.is_ok_and(|el| self.password(&el))
    }

    /// 元素的诊断信息：控件类型、类名、有没有文本模式、选区区间数。不含任何文本内容。
    fn describe(&self, el: &IUIAutomationElement) -> String {
        unsafe {
            let ct = el.CurrentControlType().map(|t| t.0).unwrap_or(-1);
            let cls = el.CurrentClassName().map(|b| b.to_string()).unwrap_or_default();
            let tp: Option<IUIAutomationTextPattern> =
                el.GetCurrentPatternAs(UIA_TextPatternId).ok();
            let ranges = tp
                .as_ref()
                .and_then(|p| p.GetSelection().ok())
                .and_then(|a| a.Length().ok());
            format!(
                "类型={} 类名={} 文本模式={} 选区区间={:?}",
                ct,
                cls,
                tp.is_some(),
                ranges
            )
        }
    }

    fn label(&self, el: &Option<IUIAutomationElement>) -> String {
        match el {
            Some(e) => self.describe(e),
            None => "无".to_string(),
        }
    }

    /// 元素里选中的文本：返回（是否支持文本模式，非空选区）。
    fn read(&self, el: &IUIAutomationElement) -> (bool, Option<String>) {
        let tp: Option<IUIAutomationTextPattern> =
            unsafe { el.GetCurrentPatternAs(UIA_TextPatternId).ok() };
        let Some(tp) = tp else {
            return (false, None);
        };
        unsafe {
            let Ok(arr) = tp.GetSelection() else {
                return (true, None);
            };
            let Ok(n) = arr.Length() else {
                return (true, None);
            };
            let mut out = String::new();
            for i in 0..n {
                // 单个区间读失败不影响其它区间。
                let Ok(r) = arr.GetElement(i) else { continue };
                let b = match r.GetText(-1) {
                    Ok(b) => b,
                    Err(_) => match r.GetText(MAX_TEXT) {
                        Ok(b) => b,
                        Err(_) => continue,
                    },
                };
                out.push_str(&b.to_string());
            }
            let t = out.trim();
            (true, (!t.is_empty()).then(|| t.to_string()))
        }
    }

    fn push(&self, out: &mut Vec<IUIAutomationElement>, el: IUIAutomationElement) -> bool {
        if out.iter().any(|x| self.same(x, &el)) {
            return false;
        }
        out.push(el);
        true
    }

    /// 元素自己和它的几层祖先；自己的窗口不收集，已经收集过的分支整条链都收集过了。
    fn push_chain(&self, out: &mut Vec<IUIAutomationElement>, start: Option<IUIAutomationElement>) {
        let Some(mut cur) = start else { return };
        let Ok(walker) = (unsafe { self.auto.ControlViewWalker() }) else {
            return;
        };
        for _ in 0..=ANCESTORS {
            if self.own(&cur) || !self.push(out, cur.clone()) {
                break;
            }
            let Ok(parent) = (unsafe { walker.GetParentElement(&cur) }) else {
                break;
            };
            cur = parent;
        }
    }

    /// 从 root 往下有限地扫一层子树，只收支持文本模式的元素。
    fn scan(&self, out: &mut Vec<IUIAutomationElement>, root: &IUIAutomationElement, budget: usize) {
        let Ok(walker) = (unsafe { self.auto.ControlViewWalker() }) else {
            return;
        };
        let mut queue: VecDeque<(IUIAutomationElement, usize)> = VecDeque::new();
        queue.push_back((root.clone(), 0));
        let mut seen = 0usize;
        let mut found = 0usize;
        while let Some((el, depth)) = queue.pop_front() {
            if seen >= budget {
                break;
            }
            seen += 1;
            if self.own(&el) {
                continue;
            }
            let tp: Option<IUIAutomationTextPattern> =
                unsafe { el.GetCurrentPatternAs(UIA_TextPatternId).ok() };
            if tp.is_some() {
                found += 1;
                self.push(out, el.clone());
            }
            if depth >= SCAN_DEPTH {
                continue;
            }
            let mut child = unsafe { walker.GetFirstChildElement(&el) }.ok();
            while let Some(c) = child {
                if queue.len() >= budget * 4 {
                    break;
                }
                queue.push_back((c.clone(), depth + 1));
                child = unsafe { walker.GetNextSiblingElement(&c) }.ok();
            }
        }
        crate::qlog!("UIA 子树扫描：看了 {} 个元素，{} 个支持文本模式", seen, found);
    }

    /// 候选元素：焦点、鼠标位置、目标窗口，各带几层祖先。
    fn gather(&self, q: &Query) -> Roots {
        let mut cands = Vec::new();
        // 元素描述要跨进程多问几趟，只在开了日志时才做。
        let log = crate::util::log_enabled();
        let focused = unsafe { self.auto.GetFocusedElement() }.ok();
        if log {
            crate::qlog!("UIA 焦点元素：{}", self.label(&focused));
        }
        self.push_chain(&mut cands, focused);
        let point = q
            .point
            .and_then(|pt| unsafe { self.auto.ElementFromPoint(pt) }.ok())
            .filter(|el| !self.own(el));
        if log {
            crate::qlog!("UIA 鼠标元素：{}", self.label(&point));
        }
        self.push_chain(&mut cands, point.clone());
        let window = q
            .window
            .and_then(|h| unsafe { self.auto.ElementFromHandle(HWND(h as *mut c_void)) }.ok())
            .filter(|el| !self.own(el));
        if log {
            crate::qlog!("UIA 窗口元素：{}", self.label(&window));
        }
        self.push_chain(&mut cands, window.clone());
        Roots { cands, point, window }
    }

    /// 依次读候选元素：返回（有没有元素支持文本模式，第一个非空选区）。
    fn first_text(&self, els: &[IUIAutomationElement]) -> (bool, Option<String>) {
        let mut pattern = false;
        let mut with_pattern = 0usize;
        for (i, el) in els.iter().enumerate() {
            let (has, text) = self.read(el);
            pattern |= has;
            if has {
                with_pattern += 1;
            }
            if text.is_some() {
                crate::qlog!(
                    "UIA 候选 #{}（共 {} 个，{} 个支持文本模式）给出了选区",
                    i,
                    els.len(),
                    with_pattern
                );
                return (pattern, text);
            }
        }
        crate::qlog!(
            "UIA 候选 {} 个，{} 个支持文本模式，都没有选区",
            els.len(),
            with_pattern
        );
        (pattern, None)
    }

    pub fn detect(&self, q: &Query) -> Report {
        if self.focused_password() {
            return Report { found: Found::Password, texty: false };
        }
        let started = std::time::Instant::now();
        let roots = self.gather(q);
        let gathered = started.elapsed();
        let (mut pattern, mut text) = self.first_text(&roots.cands);
        let read_chain = started.elapsed();
        if text.is_none() {
            // 链上没有结论，再有限地扫一层子树。
            if let Some(root) = roots.point.as_ref().or(roots.window.as_ref()) {
                let mut more = Vec::new();
                self.scan(&mut more, root, SCAN_PROBE);
                let (p, t) = self.first_text(&more);
                pattern |= p;
                text = t;
            }
        }
        let scanned = started.elapsed();
        let texty = roots.cands.iter().any(|el| {
            unsafe { el.CurrentControlType() }.is_ok_and(|t| {
                t == UIA_DocumentControlTypeId
                    || t == UIA_TextControlTypeId
                    || t == UIA_EditControlTypeId
            })
        });
        if crate::util::log_enabled() {
            crate::qlog!(
                "UIA 探测耗时：收集={}ms 链上读取={}ms 子树={}ms 文本区={}ms",
                gathered.as_millis(),
                (read_chain - gathered).as_millis(),
                (scanned - read_chain).as_millis(),
                (started.elapsed() - scanned).as_millis()
            );
        }
        Report {
            found: match text {
                Some(_) => Found::Yes,
                None if pattern => Found::No,
                None => Found::Unknown,
            },
            texty,
        }
    }

    pub fn selection(&self, q: &Query) -> Read {
        if self.focused_password() {
            return Read::Blocked;
        }
        let roots = self.gather(q);
        if let (_, Some(t)) = self.first_text(&roots.cands) {
            return Read::Text(t);
        }
        // 鼠标位置的元素被自己的窗口盖住时，只能从目标窗口往下找。
        if let Some(root) = roots.point.as_ref().or(roots.window.as_ref()) {
            let mut more = Vec::new();
            self.scan(&mut more, root, SCAN_READ);
            if let (_, Some(t)) = self.first_text(&more) {
                return Read::Text(t);
            }
        }
        Read::None
    }
}

thread_local! {
    static UIA: RefCell<Option<Uia>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&Uia) -> Option<T>) -> Option<T> {
    UIA.with(|cell| {
        let mut g = cell.borrow_mut();
        if g.is_none() {
            *g = Uia::new();
        }
        g.as_ref().and_then(f)
    })
}

/// 探测焦点和鼠标位置附近有没有选区。
pub fn detect(q: &Query) -> Report {
    with(|u| Some(u.detect(q))).unwrap_or(Report { found: Found::Unknown, texty: false })
}

/// 读取选中的文本。
pub fn selection(q: &Query) -> Read {
    with(|u| Some(u.selection(q))).unwrap_or(Read::None)
}
