use crate::util::{data_dir, write_atomic};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Term {
    pub source: String,
    pub target: String,
    /// 留空表示任意源语言。
    pub from: String,
    pub to: String,
    pub enabled: bool,
}

/// 术语库界面可选的语言方向：标签、源语言、目标语言。
pub const DIRECTIONS: &[(&str, &str, &str)] = &[
    ("任意源语言 → 简体中文", "", "zh-Hans"),
    ("英语 → 简体中文", "en", "zh-Hans"),
    ("简体中文 → 英语", "zh-Hans", "en"),
    ("日语 → 简体中文", "ja", "zh-Hans"),
    ("简体中文 → 日语", "zh-Hans", "ja"),
    ("韩语 → 简体中文", "ko", "zh-Hans"),
    ("法语 → 简体中文", "fr", "zh-Hans"),
    ("德语 → 简体中文", "de", "zh-Hans"),
];

pub fn direction_label(from: &str, to: &str) -> String {
    if to.is_empty() {
        return "任意方向".to_string();
    }
    match DIRECTIONS.iter().find(|d| d.1 == from && d.2 == to) {
        Some(d) => d.0.to_string(),
        None => format!("{} → {}", crate::lang::label(from), crate::lang::label(to)),
    }
}

#[derive(Clone)]
pub struct Glossary {
    path: PathBuf,
    pub terms: Vec<Term>,
}

impl Glossary {
    pub fn load() -> Glossary {
        let path = data_dir().join("glossary.json");
        let terms = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<Term>>(&s).ok())
            .unwrap_or_default();
        Glossary { path, terms }
    }

    pub fn save(&self) {
        if let Ok(data) = serde_json::to_vec_pretty(&self.terms) {
            if let Err(e) = write_atomic(&self.path, &data) {
                crate::qlog!("保存术语库失败: {}", e);
            }
        }
    }

    pub fn add(&mut self, source: &str, target: &str, from: &str, to: &str) -> bool {
        let source = source.trim();
        let target = target.trim();
        if source.is_empty() || target.is_empty() {
            return false;
        }
        if let Some(t) = self.terms.iter_mut().find(|t| t.source.eq_ignore_ascii_case(source) && t.from == from && t.to == to) {
            t.target = target.to_string();
            t.enabled = true;
        } else {
            self.terms.push(Term {
                source: source.to_string(),
                target: target.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                enabled: true,
            });
        }
        self.save();
        true
    }

    pub fn remove(&mut self, idx: usize) {
        if idx < self.terms.len() {
            self.terms.remove(idx);
            self.save();
        }
    }

    pub fn applicable(&self, from: Option<&str>, to: &str) -> Vec<Term> {
        self.terms
            .iter()
            .filter(|t| {
                t.enabled
                    && t.to == to
                    && (t.from.is_empty() || from.is_none() || from == Some(t.from.as_str()))
            })
            .cloned()
            .collect()
    }

    pub fn import_csv(&mut self, path: &Path) -> Result<usize, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("读取失败：{}", e))?;
        // Excel 导出的 CSV 常带 UTF-8 BOM，不去掉的话第一行的表头会被当成一条术语。
        let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        let mut n = 0usize;
        for (i, line) in text.lines().enumerate() {
            let f = split_csv(line);
            if f.len() < 2 || f[0].trim().is_empty() || f[1].trim().is_empty() {
                continue;
            }
            if i == 0 && f[0].trim().eq_ignore_ascii_case("source") {
                continue;
            }
            let src = f[0].trim();
            let dst = f[1].trim();
            let from = f.get(2).map(|s| s.trim()).unwrap_or("");
            let to = f.get(3).map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("zh-Hans");
            if !self.add(src, dst, from, to) {
                continue;
            }
            // 第 5 列是启用状态，导出文件里的 false 要原样带回来。
            let enabled = f
                .get(4)
                .map(|s| s.trim())
                .map(|s| !matches!(s.to_ascii_lowercase().as_str(), "false" | "0" | "no" | "off"))
                .unwrap_or(true);
            if let Some(t) = self.terms.iter_mut().find(|t| t.source.eq_ignore_ascii_case(src) && t.from == from && t.to == to) {
                t.enabled = enabled;
            }
            n += 1;
        }
        if n > 0 {
            self.save();
        }
        Ok(n)
    }

    pub fn export_csv(&self, path: &Path) -> Result<usize, String> {
        // 带 UTF-8 BOM，Excel 打开中文才不会乱码；导入时会自动去掉。
        let mut out = String::from("\u{feff}source,target,from,to,enabled\n");
        for t in &self.terms {
            out.push_str(&format!(
                "{},{},{},{},{}\n",
                csv_field(&t.source),
                csv_field(&t.target),
                csv_field(&t.from),
                csv_field(&t.to),
                t.enabled
            ));
        }
        std::fs::write(path, out).map_err(|e| format!("写入失败：{}", e))?;
        Ok(self.terms.len())
    }
}

fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}
