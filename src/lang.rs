pub struct Lang {
    pub code: &'static str,
    pub name: &'static str,
    pub google: &'static str,
    pub mymemory: &'static str,
}

pub const LANGS: &[Lang] = &[
    Lang { code: "zh-Hans", name: "简体中文", google: "zh-CN", mymemory: "zh-CN" },
    Lang { code: "zh-Hant", name: "繁体中文", google: "zh-TW", mymemory: "zh-TW" },
    Lang { code: "en", name: "英语", google: "en", mymemory: "en" },
    Lang { code: "ja", name: "日语", google: "ja", mymemory: "ja" },
    Lang { code: "ko", name: "韩语", google: "ko", mymemory: "ko" },
    Lang { code: "fr", name: "法语", google: "fr", mymemory: "fr" },
    Lang { code: "de", name: "德语", google: "de", mymemory: "de" },
    Lang { code: "es", name: "西班牙语", google: "es", mymemory: "es" },
    Lang { code: "ru", name: "俄语", google: "ru", mymemory: "ru" },
    Lang { code: "pt", name: "葡萄牙语", google: "pt", mymemory: "pt" },
    Lang { code: "it", name: "意大利语", google: "it", mymemory: "it" },
    Lang { code: "ar", name: "阿拉伯语", google: "ar", mymemory: "ar" },
    Lang { code: "th", name: "泰语", google: "th", mymemory: "th" },
    Lang { code: "vi", name: "越南语", google: "vi", mymemory: "vi" },
    Lang { code: "id", name: "印尼语", google: "id", mymemory: "id" },
    Lang { code: "nl", name: "荷兰语", google: "nl", mymemory: "nl" },
    Lang { code: "pl", name: "波兰语", google: "pl", mymemory: "pl" },
    Lang { code: "tr", name: "土耳其语", google: "tr", mymemory: "tr" },
    Lang { code: "uk", name: "乌克兰语", google: "uk", mymemory: "uk" },
    Lang { code: "hi", name: "印地语", google: "hi", mymemory: "hi" },
];

pub fn name_of(code: &str) -> &str {
    LANGS.iter().find(|l| l.code == code).map(|l| l.name).unwrap_or(code)
}

pub fn google_code(code: &str) -> &str {
    LANGS.iter().find(|l| l.code == code).map(|l| l.google).unwrap_or(code)
}

pub fn mymemory_code(code: &str) -> &str {
    LANGS.iter().find(|l| l.code == code).map(|l| l.mymemory).unwrap_or(code)
}

pub fn label(code: &str) -> String {
    if code.is_empty() || code == "auto" {
        "自动检测".to_string()
    } else {
        name_of(code).to_string()
    }
}

/// 按字符集粗略判断语种，用于“源语言与目标语言相同时改用备用目标语言”。
/// 无法判断（例如拉丁字母）时返回 None。
pub fn guess(text: &str) -> Option<&'static str> {
    let (mut cjk, mut kana, mut hangul, mut cyrillic, mut total) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for c in text.chars() {
        if !c.is_alphabetic() {
            continue;
        }
        total += 1;
        let u = c as u32;
        if (0x3040..=0x30FF).contains(&u) {
            kana += 1;
        } else if (0xAC00..=0xD7AF).contains(&u) || (0x1100..=0x11FF).contains(&u) {
            hangul += 1;
        } else if (0x0400..=0x04FF).contains(&u) {
            cyrillic += 1;
        } else if (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u) {
            cjk += 1;
        }
    }
    if total == 0 {
        return None;
    }
    let ratio = |n: usize| n as f64 / total as f64;
    if ratio(kana) > 0.15 {
        Some("ja")
    } else if ratio(hangul) > 0.15 {
        Some("ko")
    } else if ratio(cyrillic) > 0.3 {
        Some("ru")
    } else if ratio(cjk) > 0.3 {
        Some("zh-Hans")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guess_languages() {
        assert_eq!(guess("你好，世界"), Some("zh-Hans"));
        assert_eq!(guess("こんにちは世界です"), Some("ja"));
        assert_eq!(guess("안녕하세요"), Some("ko"));
        assert_eq!(guess("Привет мир"), Some("ru"));
        assert_eq!(guess("Hello world"), None);
        assert_eq!(guess("123 !@#"), None);
    }

    #[test]
    fn labels() {
        assert_eq!(label("auto"), "自动检测");
        assert_eq!(label("en"), "英语");
        assert_eq!(label("xx"), "xx");
        assert_eq!(google_code("zh-Hans"), "zh-CN");
    }
}
