use crate::util::{data_dir, local_time, unix_now, write_atomic};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    // Never persist an index. The same text can be translated twice in one second,
    // and a background completion can evict the first item while a row is open.
    #[serde(skip)]
    pub id: u64,
    pub ts: u64,
    pub time: String,
    pub kind: String,
    pub from: String,
    pub to: String,
    pub source: String,
    pub results: Vec<(String, String)>,
}
impl Entry {
    pub fn first_result(&self) -> Option<usize> {
        self.results
            .iter()
            .position(|(_, text)| !text.trim().is_empty())
    }
    fn matches(&self, needle: &str) -> bool {
        let contains = |s: &str| s.contains(needle) || s.to_lowercase().contains(needle);
        contains(&self.source) || self.results.iter().any(|(_, text)| contains(text))
    }
}

pub const PAGE_SIZE: usize = 12;
#[derive(Default)]
pub struct Snapshot {
    pub rows: Vec<Arc<Entry>>,
    pub total: usize,
    pub matched: usize,
    pub page: usize,
    pub revision: u64,
}
impl Snapshot {
    pub fn last(&self) -> usize {
        self.matched.saturating_sub(1) / PAGE_SIZE
    }
    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.rows
            .iter()
            .find(|entry| entry.id == id)
            .map(Arc::as_ref)
    }
}

pub struct History {
    path: PathBuf,
    entries: Vec<Arc<Entry>>,
    limit: usize,
    lines: usize,
    revision: u64,
}

impl History {
    pub fn load(limit: usize) -> History {
        let path = data_dir().join("history.jsonl");
        let mut h = History {
            path,
            entries: Vec::new(),
            limit: limit.max(10),
            lines: 0,
            revision: 0,
        };
        if let Ok(text) = fs::read_to_string(&h.path) {
            for line in text.lines() {
                h.lines += 1;
                if let Ok(e) = serde_json::from_str::<Entry>(line) {
                    h.insert(e);
                }
            }
        }
        h.trim();
        if h.lines > h.limit * 2 {
            let _ = h.rewrite();
        }
        h
    }
    fn insert(&mut self, mut entry: Entry) {
        self.revision += 1;
        entry.id = self.revision;
        self.entries.push(Arc::new(entry));
    }
    fn trim(&mut self) -> bool {
        let excess = self.entries.len().saturating_sub(self.limit);
        if excess > 0 {
            self.entries.drain(..excess);
        }
        excess > 0
    }
    pub fn append(
        &mut self,
        kind: &str,
        from: &str,
        to: &str,
        source: &str,
        results: Vec<(String, String)>,
    ) {
        let e = Entry {
            id: 0,
            ts: unix_now(),
            time: local_time(),
            kind: kind.into(),
            from: from.into(),
            to: to.into(),
            source: source.into(),
            results,
        };
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            if let Ok(line) = serde_json::to_string(&e) {
                if writeln!(f, "{line}").is_ok() {
                    self.lines += 1;
                }
            }
        }
        self.insert(e);
        self.trim();
        if self.lines > self.limit * 2 {
            let _ = self.rewrite();
        }
    }
    // The common unfiltered path is O(page size), independent of the retention limit.
    // Filtered pages only copy references, never the full original/translation text.
    pub fn snapshot(&self, query: &str, page: usize) -> Snapshot {
        let needle = query.trim().to_lowercase();
        let filtered: Vec<_> = if needle.is_empty() {
            Vec::new()
        } else {
            self.entries
                .iter()
                .rev()
                .filter(|e| e.matches(&needle))
                .collect()
        };
        let total = self.entries.len();
        let matched = if needle.is_empty() {
            total
        } else {
            filtered.len()
        };
        let page = page.min(matched.saturating_sub(1) / PAGE_SIZE);
        let start = page * PAGE_SIZE;
        let rows = if needle.is_empty() {
            self.entries
                .iter()
                .rev()
                .skip(start)
                .take(PAGE_SIZE)
                .cloned()
                .collect()
        } else {
            filtered
                .into_iter()
                .skip(start)
                .take(PAGE_SIZE)
                .cloned()
                .collect()
        };
        Snapshot {
            rows,
            total,
            matched,
            page,
            revision: self.revision,
        }
    }
    fn rewrite(&mut self) -> std::io::Result<()> {
        let mut buf = Vec::new();
        for e in &self.entries {
            serde_json::to_writer(&mut buf, e.as_ref()).map_err(std::io::Error::other)?;
            buf.push(b'\n');
        }
        write_atomic(&self.path, &buf)?;
        self.lines = self.entries.len();
        Ok(())
    }
    pub fn clear(&mut self, expected: u64) -> Result<(), &'static str> {
        if self.revision != expected {
            return Err("历史记录已更新，请重新确认清空");
        }
        write_atomic(&self.path, b"").map_err(|_| "无法写入本地文件，历史记录未清空")?;
        self.entries.clear();
        self.revision += 1;
        self.lines = 0;
        Ok(())
    }
    pub fn remove(&mut self, id: u64) -> Result<(), &'static str> {
        let index = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or("这条记录已不在历史中")?;
        let old = self.entries.remove(index);
        if self.rewrite().is_err() {
            self.entries.insert(index, old);
            return Err("无法写入本地文件，记录未删除");
        }
        self.revision += 1;
        Ok(())
    }
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.max(10);
        if self.trim() {
            self.revision += 1;
            let _ = self.rewrite();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(n: usize) -> History {
        let mut h = History {
            path: PathBuf::new(),
            entries: vec![],
            limit: n,
            lines: 0,
            revision: 0,
        };
        for i in 0..n {
            h.insert(Entry {
                id: 0,
                ts: 12,
                time: "2026-12-30 08:18:00".into(),
                kind: "输入".into(),
                from: "auto".into(),
                to: "en".into(),
                source: format!("例句 {i}"),
                results: vec![
                    ("服务一".into(), "".into()),
                    ("服务二".into(), format!("Sample {i}")),
                ],
            });
        }
        h
    }
    #[test]
    fn search_all_translations_and_clamp_newest_first_pages() {
        let h = sample(14);
        let all = h.snapshot("", 0);
        assert_eq!(all.rows.len(), PAGE_SIZE);
        assert_eq!(all.rows[0].source, "例句 13");
        assert_eq!(all.rows[0].first_result(), Some(1));
        assert_eq!(h.snapshot("   ", usize::MAX).rows.len(), 2);
        assert_eq!(h.snapshot("例句 13", 0).matched, 1);
        assert_eq!(h.snapshot(" saMPle 1 ", 3).matched, 5);
        let empty = h.snapshot("不存在", 99);
        assert_eq!((empty.page, empty.last(), empty.rows.len()), (0, 0, 0));
    }
    #[test]
    fn stale_history_actions_cannot_remove_a_different_record() {
        let mut h = sample(2);
        let before = h.snapshot("", 0);
        h.insert((*before.rows[0]).clone());
        h.trim();
        assert!(h.remove(before.rows[1].id).is_err());
        assert!(h.clear(before.revision).is_err());
        let after = h.snapshot("", 0);
        assert_eq!(after.rows[1].id, before.rows[0].id);
        assert_ne!(after.rows[0].id, before.rows[0].id);
    }
    #[test]
    fn session_ids_never_change_history_jsonl_format() {
        let h = sample(1);
        let text = serde_json::to_string(h.entries[0].as_ref()).unwrap();
        assert!(!text.contains("\"id\""));
        let item: Entry = serde_json::from_str(&text).unwrap();
        assert_eq!(item.id, 0);
        assert_eq!(item.source, "例句 0");
    }
}
