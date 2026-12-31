//! Page-local history state. No HWND, nested message loop or implicit request.
use crate::{app, history::Snapshot, platform::clipboard};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryAct {
    Reset,
    Page(usize),
    Expand(u64),
    Copy(u64, Option<usize>),
    Translate(u64),
    Delete(u64),
    Clear,
    Cancel,
    Confirm,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Delete(u64),
    Clear(u64),
}

#[derive(Default)]
pub struct Records {
    pub query: String,
    pub data: Snapshot,
    pub expanded: std::collections::HashSet<u64>,
    last_click: Option<u64>,
    pub pending: Option<Pending>,
}
impl Records {
    // A completion can replace the row under the pointer between mouse downs.
    // Never interpret two clicks on different records as a network request.
    pub fn row_click(&mut self, id: u64, double: bool) -> HistoryAct {
        if double && self.last_click.take() == Some(id) {
            return HistoryAct::Translate(id);
        }
        self.last_click = Some(id);
        HistoryAct::Expand(id)
    }
    pub fn toggle(&mut self, id: u64) {
        // Do not collapse earlier rows and move the header being double-clicked.
        if !self.expanded.remove(&id) && self.data.get(id).is_some() {
            self.expanded.insert(id);
        }
    }
    pub fn refresh(&mut self) {
        let data = app::shared().history.snapshot(&self.query, self.data.page);
        self.expanded.retain(|&id| data.get(id).is_some());
        self.last_click = None;
        if data.revision != self.data.revision {
            self.pending = None;
        }
        self.data = data;
    }
    pub fn filter(&mut self, value: String) {
        self.query = value;
        self.page(0);
    }
    pub fn page(&mut self, page: usize) {
        self.expanded.clear();
        self.pending = None;
        self.data.page = page;
        self.refresh();
    }
    pub fn copy(&self, id: u64, result: Option<usize>) -> Result<&'static str, &'static str> {
        let e = self.data.get(id).ok_or("记录已更新，请重试")?;
        let (text, note) = match result {
            None => (&e.source, "已复制原文"),
            Some(index) => (
                &e.results.get(index).ok_or("未找到对应的译文")?.1,
                "已复制译文",
            ),
        };
        if text.trim().is_empty() {
            return Err("没有可复制的内容");
        }
        if clipboard::set_text(text) {
            Ok(note)
        } else {
            Err("无法写入剪贴板")
        }
    }
    pub fn confirm(&mut self) -> Result<&'static str, &'static str> {
        let result = match self.pending.take() {
            Some(Pending::Delete(id)) => app::shared().history.remove(id).map(|_| "已删除这条记录"),
            Some(Pending::Clear(revision)) => app::shared()
                .history
                .clear(revision)
                .map(|_| "已清空历史记录"),
            None => return Err("记录已更新，请重新确认"),
        };
        self.refresh();
        if result.is_ok() && self.data.total == 0 {
            self.query.clear();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn double_click_only_replays_the_same_record() {
        let mut rows = Records::default();
        assert_eq!(rows.row_click(10, false), HistoryAct::Expand(10));
        assert_eq!(rows.row_click(20, true), HistoryAct::Expand(20));
        assert_eq!(rows.row_click(10, false), HistoryAct::Expand(10));
        assert_eq!(rows.row_click(10, true), HistoryAct::Translate(10));
        assert_eq!(rows.row_click(10, true), HistoryAct::Expand(10));
    }
}
