use crate::config::Translation;
use crate::glossary::Term;

pub fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6)
}

fn starts_bullet(line: &str) -> bool {
    let l = line.trim_start();
    if l.starts_with("- ") || l.starts_with("* ") || l.starts_with("+ ") || l.starts_with("• ") {
        return true;
    }
    let digits = l.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 3 {
        let rest = &l[digits..];
        if rest.starts_with(". ") || rest.starts_with(") ") || rest.starts_with("、") {
            return true;
        }
    }
    false
}

fn flush_para(lines: &[&str], out: &mut String) {
    let lines: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            let prev = lines[i - 1];
            let pl = prev.chars().last().unwrap_or(' ');
            let fc = line.chars().next().unwrap_or(' ');
            if starts_bullet(line) || pl == ':' || pl == '：' {
                out.push('\n');
            } else if pl == '-' && fc.is_lowercase() {
                out.pop();
            } else if !is_cjk(pl) && !is_cjk(fc) {
                out.push(' ');
            }
        }
        out.push_str(line);
    }
}

/// 合并由自动换行产生的换行，保留段落分隔、项目符号和冒号后的换行。
pub fn smart_unwrap(s: &str) -> String {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(s.len());
    let mut para: Vec<&str> = Vec::new();
    let mut first = true;
    for line in s.split('\n') {
        if line.trim().is_empty() {
            if !para.is_empty() {
                if !first {
                    out.push_str("\n\n");
                }
                flush_para(&para, &mut out);
                para.clear();
                first = false;
            }
        } else {
            para.push(line);
        }
    }
    if !para.is_empty() {
        if !first {
            out.push_str("\n\n");
        }
        flush_para(&para, &mut out);
    }
    out.trim().to_string()
}

fn replace_between_alnum(s: &str, sep: char) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for i in 0..chars.len() {
        let c = chars[i];
        if c == sep
            && i > 0
            && i + 1 < chars.len()
            && chars[i - 1].is_alphanumeric()
            && chars[i + 1].is_alphanumeric()
        {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn split_camel(s: &str, acronym: bool) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 8);
    for i in 0..chars.len() {
        let c = chars[i];
        if i > 0 && c.is_uppercase() {
            let p = chars[i - 1];
            let next_lower = chars.get(i + 1).map(|n| n.is_lowercase()).unwrap_or(false);
            if p.is_lowercase() || p.is_ascii_digit() || (acronym && p.is_uppercase() && next_lower) {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out
}

pub fn split_identifiers(s: &str, snake: bool, camel: bool, pascal: bool, kebab: bool) -> String {
    let mut out = s.to_string();
    if snake {
        out = replace_between_alnum(&out, '_');
    }
    if kebab {
        out = replace_between_alnum(&out, '-');
    }
    if camel || pascal {
        out = split_camel(&out, pascal);
    }
    out
}

fn lower_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn find_ci(hay: &str, needle: &str) -> Option<(usize, usize)> {
    let n: Vec<char> = needle.chars().map(lower_char).collect();
    if n.is_empty() {
        return None;
    }
    let h: Vec<(usize, char)> = hay.char_indices().collect();
    if h.len() < n.len() {
        return None;
    }
    'outer: for i in 0..=(h.len() - n.len()) {
        for j in 0..n.len() {
            if lower_char(h[i + j].1) != n[j] {
                continue 'outer;
            }
        }
        let end = if i + n.len() < h.len() { h[i + n.len()].0 } else { hay.len() };
        return Some((h[i].0, end));
    }
    None
}

/// 译文里仍保留原词时，按术语库替换为首选译法。
pub fn apply_glossary(text: &str, terms: &[Term], from: Option<&str>, to: &str) -> String {
    let mut out = text.to_string();
    for t in terms {
        if !t.enabled || t.to != to || t.source.trim().is_empty() {
            continue;
        }
        if !t.from.is_empty() {
            match from {
                Some(f) if f == t.from => {}
                None => {}
                _ => continue,
            }
        }
        let mut pos = 0usize;
        while pos < out.len() {
            match find_ci(&out[pos..], &t.source) {
                Some((s, e)) => {
                    let abs_s = pos + s;
                    let abs_e = pos + e;
                    out.replace_range(abs_s..abs_e, &t.target);
                    pos = abs_s + t.target.len();
                }
                None => break,
            }
        }
    }
    out
}

/// 按上限切块，优先在换行、句末标点和空格处断开；拼接后与原文一致。
pub fn chunk(s: &str, limit: usize, by_bytes: bool) -> Vec<String> {
    let limit = limit.max(4);
    let measure = |part: &str| if by_bytes { part.len() } else { part.chars().count() };
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut last_break: Option<usize> = None;
    let mut units = 0usize;
    for (i, c) in s.char_indices() {
        let clen = if by_bytes { c.len_utf8() } else { 1 };
        let end = i + clen;
        if units + clen > limit && end > start {
            let cut = match last_break {
                Some(b) if b > start => b,
                _ => i,
            };
            out.push(s[start..cut].to_string());
            start = cut;
            units = measure(&s[start..end]);
            last_break = None;
            continue;
        }
        units += clen;
        if c == '\n' || c == ' ' || "。！？；.!?;".contains(c) {
            last_break = Some(end);
        }
    }
    if start < s.len() {
        out.push(s[start..].to_string());
    }
    out
}

pub fn preprocess(raw: &str, t: &Translation) -> String {
    let s = raw.trim();
    let s = split_identifiers(s, t.split_snake, t.split_camel, t.split_pascal, t.split_kebab);
    if t.smart_unwrap {
        smart_unwrap(&s)
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwrap_joins_lines() {
        assert_eq!(smart_unwrap("hello\nworld"), "hello world");
    }

    #[test]
    fn unwrap_keeps_paragraphs() {
        assert_eq!(smart_unwrap("a\nb\n\nc\nd"), "a b\n\nc d");
    }

    #[test]
    fn unwrap_hyphen() {
        assert_eq!(smart_unwrap("trans-\nlation"), "translation");
    }

    #[test]
    fn unwrap_cjk_no_space() {
        assert_eq!(smart_unwrap("你好\n世界"), "你好世界");
    }

    #[test]
    fn unwrap_bullets() {
        assert_eq!(smart_unwrap("intro:\n- one\n- two"), "intro:\n- one\n- two");
    }

    #[test]
    fn identifiers() {
        assert_eq!(split_identifiers("foo_bar bazQux", true, true, false, false), "foo bar baz Qux");
        assert_eq!(split_identifiers("HTTPServer", false, false, true, false), "HTTP Server");
        assert_eq!(split_identifiers("a-b", false, false, false, true), "a b");
    }

    #[test]
    fn chunking() {
        let s = "aaa bbb ccc ddd";
        let c = chunk(s, 7, false);
        assert!(c.iter().all(|x| x.chars().count() <= 7));
        assert_eq!(c.concat(), s);
        let long = "句子。".repeat(400);
        let c = chunk(&long, 100, true);
        assert!(c.iter().all(|x| x.len() <= 100));
        assert_eq!(c.concat(), long);
    }

    #[test]
    fn glossary_replace() {
        let terms = vec![Term {
            source: "Banana".into(),
            target: "香蕉".into(),
            from: "en".into(),
            to: "zh-Hans".into(),
            enabled: true,
        }];
        assert_eq!(apply_glossary("我喜欢 Banana。", &terms, Some("en"), "zh-Hans"), "我喜欢 香蕉。");
        assert_eq!(apply_glossary("我喜欢 Banana。", &terms, Some("ja"), "zh-Hans"), "我喜欢 Banana。");
    }

    #[test]
    fn glossary_no_loop() {
        let terms = vec![Term {
            source: "foo".into(),
            target: "foo bar".into(),
            from: String::new(),
            to: "zh-Hans".into(),
            enabled: true,
        }];
        assert_eq!(apply_glossary("foo baz foo", &terms, None, "zh-Hans"), "foo bar baz foo bar");
    }
}
