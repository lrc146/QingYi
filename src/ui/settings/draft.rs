//! Values typed into EDITs may be temporarily incomplete. Keep them off the live
//! configuration until the entire form passes validation, including hidden pages.
use crate::{
    app,
    config::{Appearance, Config, ACCENTS, BACKGROUNDS, THEME_MODES},
    platform::hotkey,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    General,
    Look,
    Keys,
    Selection,
    Translation,
    Services,
    Terms,
    History,
    Network,
    About,
}
impl Page {
    pub const ALL: [Self; 10] = [
        Self::General,
        Self::Look,
        Self::Keys,
        Self::Selection,
        Self::Translation,
        Self::Services,
        Self::Terms,
        Self::History,
        Self::Network,
        Self::About,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::General => "常规设置",
            Self::Look => "外观设置",
            Self::Keys => "快捷键",
            Self::Selection => "划词助手",
            Self::Translation => "翻译偏好",
            Self::Services => "翻译服务",
            Self::Terms => "术语库",
            Self::History => "历史记录",
            Self::Network => "网络设置",
            Self::About => "关于轻译",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::General => "\u{e713}",
            Self::Look => "\u{e771}",
            Self::Keys => "\u{e765}",
            Self::Selection => "\u{e8b0}",
            Self::Translation => "\u{f2b7}",
            Self::Services => "\u{e753}",
            Self::Terms => "\u{e82d}",
            Self::History => "\u{e81c}",
            Self::Network => "\u{e774}",
            Self::About => "\u{e946}",
        }
    }
    pub fn next(self, backwards: bool) -> Self {
        let len = Self::ALL.len();
        let i = Self::ALL
            .iter()
            .position(|&p| p == self)
            .unwrap_or_default();
        Self::ALL[(i + if backwards { len - 1 } else { 1 }) % len]
    }
}

pub const HISTORY: usize = 0;
pub const TIMEOUT: usize = 1;
pub const PROXY: usize = 2;
pub const X: usize = 3;
pub const Y: usize = 4;
pub const LIMIT: usize = 5;
pub const KEY: usize = 6;
pub const SOURCE: usize = KEY + 6;
pub const TARGET: usize = SOURCE + 1;
// These temporary fields never participate in the settings dirty flag.
pub const SEARCH: usize = TARGET + 1;
pub const SVC_NAME: usize = SEARCH + 1;
pub const SVC_URL: usize = SVC_NAME + 1;
pub const SVC_KEY: usize = SVC_URL + 1;
pub const SVC_MODEL: usize = SVC_KEY + 1;
pub const SVC_PROMPT: usize = SVC_MODEL + 1;
pub const SVC_EMAIL: usize = SVC_PROMPT + 1;
pub const FIELDS: usize = SVC_EMAIL + 1;
pub fn page_of(i: usize) -> Page {
    match i {
        HISTORY => Page::General,
        TIMEOUT | PROXY => Page::Network,
        X | Y | LIMIT => Page::Selection,
        SOURCE | TARGET => Page::Terms,
        SEARCH => Page::History,
        SVC_NAME..=SVC_EMAIL => Page::Services,
        _ => Page::Keys,
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Flag {
    Autostart,
    Copy,
    Keep,
    History,
    Glossary,
    Unwrap,
    Snake,
    Camel,
    Pascal,
    Kebab,
    Assistant,
    DoubleClick,
    Clipboard,
}
impl Flag {
    pub fn value<'a>(self, c: &'a mut Config) -> &'a mut bool {
        match self {
            Self::Autostart => &mut c.general.autostart,
            Self::Copy => &mut c.translation.auto_copy,
            Self::Keep => &mut c.translation.keep_last_source,
            Self::History => &mut c.translation.history,
            Self::Glossary => &mut c.translation.glossary,
            Self::Unwrap => &mut c.translation.smart_unwrap,
            Self::Snake => &mut c.translation.split_snake,
            Self::Camel => &mut c.translation.split_camel,
            Self::Pascal => &mut c.translation.split_pascal,
            Self::Kebab => &mut c.translation.split_kebab,
            Self::Assistant => &mut c.selection.enabled,
            Self::DoubleClick => &mut c.selection.double_click,
            Self::Clipboard => &mut c.selection.clipboard_fallback,
        }
    }
}

pub const THEME_LABELS: [&str; 3] = ["浅色", "深色", "跟随系统"];
pub const BACKGROUND_LABELS: [&str; 3] = ["毛玻璃", "壁纸", "纯色"];
/// One choice on the appearance page. Every change is previewed at once.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Look {
    Theme(usize),
    Background(usize),
    Accent(usize),
}
impl Look {
    pub fn set(self, a: &mut Appearance) {
        match self {
            Self::Theme(i) => a.theme = THEME_MODES.get(i).copied().unwrap_or("auto").into(),
            Self::Background(i) => {
                a.background = BACKGROUNDS.get(i).copied().unwrap_or("glass").into()
            }
            Self::Accent(i) => a.accent = ACCENTS.get(i).copied().unwrap_or("").into(),
        }
    }
    /// Which choice is in effect; an unknown stored value shows the default.
    pub fn index(self, a: &Appearance) -> usize {
        match self {
            Self::Theme(_) => THEME_MODES
                .iter()
                .position(|m| *m == a.theme)
                .unwrap_or(THEME_MODES.len() - 1),
            Self::Background(_) => BACKGROUNDS
                .iter()
                .position(|m| *m == a.background)
                .unwrap_or_default(),
            Self::Accent(_) => ACCENTS
                .iter()
                .position(|m| *m == a.accent)
                .unwrap_or_else(|| if Appearance::is_rgb(&a.accent) { ACCENTS.len() } else { 0 }),
        }
    }
}

pub const PROXY_MODES: [&str; 3] = ["system", "direct", "custom"];
pub const PROXY_LABELS: [&str; 3] = ["跟随系统", "不使用代理", "自定义"];
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Picker {
    From,
    To,
    Fallback,
    Direction,
}
impl Picker {
    pub fn options(self) -> Vec<(&'static str, &'static str)> {
        if self == Self::Direction {
            return crate::glossary::DIRECTIONS
                .iter()
                .map(|d| (d.0, d.0))
                .collect();
        }
        let mut options = Vec::new();
        if self == Self::From {
            options.push(("自动检测", "auto"));
        }
        options.extend(crate::lang::LANGS.iter().map(|l| (l.name, l.code)));
        options
    }
    pub fn index(self, cfg: &Config, direction: usize) -> usize {
        let t = &cfg.translation;
        let value = match self {
            Self::From => &t.default_source,
            Self::To => &t.default_target,
            Self::Fallback => &t.fallback_target,
            Self::Direction => return direction,
        };
        self.options()
            .iter()
            .position(|(_, c)| *c == value)
            .unwrap_or_default()
    }
    pub fn set(self, cfg: &mut Config, direction: &mut usize, index: usize) {
        let Some(&(_, value)) = self.options().get(index) else {
            return;
        };
        let t = &mut cfg.translation;
        match self {
            Self::From => t.default_source = value.into(),
            Self::To => t.default_target = value.into(),
            Self::Fallback => t.fallback_target = value.into(),
            Self::Direction => *direction = index,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub cfg: Config,
    pub text: [String; SOURCE],
}
#[derive(Debug, PartialEq, Eq)]
pub struct Invalid(pub usize, pub String);
impl Draft {
    pub fn new(cfg: Config) -> Self {
        let mut text: [String; SOURCE] = std::array::from_fn(|_| String::new());
        text[HISTORY] = cfg.translation.history_limit.to_string();
        text[TIMEOUT] = cfg.translation.timeout_secs.to_string();
        text[PROXY] = cfg.proxy.url.clone();
        text[X] = cfg.selection.offset_x.to_string();
        text[Y] = cfg.selection.offset_y.to_string();
        text[LIMIT] = cfg.selection.max_chars.to_string();
        for (i, value) in cfg.hotkeys.list().iter().enumerate() {
            text[KEY + i] = value.to_string();
        }
        Self { cfg, text }
    }
    pub fn sync_assistant(&mut self, saved: &mut Self, on: bool) {
        // The selection switch is also writable via the tray and global shortcut.
        // Never replace other pending changes with a complete external snapshot.
        if self.cfg.selection.enabled == saved.cfg.selection.enabled {
            self.cfg.selection.enabled = on;
        }
        saved.cfg.selection.enabled = on;
    }
    pub fn validate(&self) -> Result<Config, Invalid> {
        let mut cfg = self.cfg.clone();
        cfg.appearance = cfg.appearance.sanitized();
        let number = |i: usize, min: i32, max: i32, name: &str| {
            self.text[i]
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|v| (min..=max).contains(v))
                .ok_or_else(|| Invalid(i, format!("{name}应为 {min} 到 {max} 之间的整数")))
        };
        cfg.translation.history_limit = number(HISTORY, 10, 100000, "历史条数")? as usize;
        cfg.translation.timeout_secs = number(TIMEOUT, 3, 120, "超时秒数")? as u32;
        cfg.proxy.url = self.text[PROXY].trim().into();
        if cfg.proxy.mode == "custom" {
            let url = &cfg.proxy.url;
            let host = url
                .strip_prefix("http://")
                .or_else(|| url.strip_prefix("https://"));
            if !host.is_some_and(|h| {
                !h.is_empty() && !h.starts_with('/') && !h.contains(char::is_whitespace)
            }) {
                return Err(Invalid(
                    PROXY,
                    "请填写有效的 http:// 或 https:// 代理地址".into(),
                ));
            }
        }
        cfg.selection.offset_x = number(X, -2000, 2000, "水平偏移")?;
        cfg.selection.offset_y = number(Y, -2000, 2000, "垂直偏移")?;
        cfg.selection.max_chars = number(LIMIT, 50, 100000, "最大字符数")? as usize;
        let mut seen = Vec::new();
        for (i, name) in app::HOTKEY_NAMES.iter().enumerate() {
            let key = hotkey::parse(&self.text[KEY + i])
                .ok_or_else(|| Invalid(KEY + i, format!("无法识别“{name}”的快捷键")))?;
            if seen.contains(&key) {
                return Err(Invalid(KEY + i, format!("“{name}”与其他快捷键重复")));
            }
            seen.push(key);
            cfg.hotkeys.set(i, hotkey::format(&key));
        }
        Ok(cfg)
    }
}

pub const PER_PAGE: usize = 12;
pub fn last_page(len: usize) -> usize {
    len.saturating_sub(1) / PER_PAGE
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_round_trip_all_defaults() {
        let cfg = Config::default();
        assert_eq!(Draft::new(cfg.clone()).validate().unwrap(), cfg);
    }
    #[test]
    fn validates_ranges_and_points_to_the_correct_page() {
        for (i, low, high, page) in [
            (HISTORY, 10, 100000, Page::General),
            (TIMEOUT, 3, 120, Page::Network),
            (X, -2000, 2000, Page::Selection),
            (Y, -2000, 2000, Page::Selection),
            (LIMIT, 50, 100000, Page::Selection),
        ] {
            let mut d = Draft::new(Config::default());
            for n in [low, high] {
                d.text[i] = n.to_string();
                assert!(d.validate().is_ok());
            }
            for n in [low - 1, high + 1] {
                d.text[i] = n.to_string();
                let bad = d.validate().unwrap_err();
                assert_eq!(bad.0, i);
                assert_eq!(page_of(bad.0), page);
            }
        }
    }
    #[test]
    fn hotkeys_reject_collisions_and_normalize() {
        let mut d = Draft::new(Config::default());
        d.text[KEY + 1] = " d + alt ".into();
        assert_eq!(d.validate().unwrap_err().0, KEY + 1);
        d.text[KEY + 1] = "shift + f9 + control".into();
        assert_eq!(d.validate().unwrap().hotkeys.input, "Ctrl+Shift+F9");
        d.text[KEY] = "alt+".into();
        assert_eq!(d.validate().unwrap_err().0, KEY);
    }
    #[test]
    fn proxy_only_validated_when_enabled() {
        let mut d = Draft::new(Config::default());
        d.text[PROXY] = "http://".into();
        assert!(d.validate().is_ok());
        d.cfg.proxy.mode = "custom".into();
        assert_eq!(d.validate().unwrap_err().0, PROXY);
        d.text[PROXY] = " https://localhost:8888 ".into();
        assert_eq!(d.validate().unwrap().proxy.url, "https://localhost:8888");
    }
    #[test]
    fn external_assistant_changes_do_not_clobber_unsaved_edits() {
        let mut saved = Draft::new(Config::default());
        let mut d = saved.clone();
        d.text[HISTORY] = "88".into();
        d.cfg.services.reverse();
        d.sync_assistant(&mut saved, false);
        let current = d.validate().unwrap();
        assert!(!current.selection.enabled);
        assert_eq!(current.translation.history_limit, 88);
        assert_eq!(current.services[0].id, "google");
        assert!(!saved.cfg.selection.enabled);
        assert_eq!(saved.cfg.translation.history_limit, 500);
        d.cfg.selection.enabled = true;
        d.sync_assistant(&mut saved, false);
        assert!(d.cfg.selection.enabled);
    }
    #[test]
    fn appearance_choices_cover_every_offered_value() {
        assert_eq!(THEME_LABELS.len(), THEME_MODES.len());
        assert_eq!(BACKGROUND_LABELS.len(), BACKGROUNDS.len());
        assert_eq!(ACCENTS.len(), 10);
        let mut a = Appearance::default();
        for (i, value) in THEME_MODES.iter().enumerate() {
            Look::Theme(i).set(&mut a);
            assert_eq!(a.theme, *value);
            assert_eq!(Look::Theme(0).index(&a), i);
        }
        for (i, value) in BACKGROUNDS.iter().enumerate() {
            Look::Background(i).set(&mut a);
            assert_eq!(a.background, *value);
            assert_eq!(Look::Background(0).index(&a), i);
        }
        for (i, value) in ACCENTS.iter().enumerate() {
            Look::Accent(i).set(&mut a);
            assert_eq!(a.accent, *value);
            assert_eq!(Look::Accent(0).index(&a), i);
        }
        // An index beyond the offered ones lands on the default.
        Look::Theme(99).set(&mut a);
        Look::Background(99).set(&mut a);
        Look::Accent(99).set(&mut a);
        assert_eq!(a, Appearance::default());
        assert_eq!(Look::Theme(0).index(&Appearance { theme: "sepia".into(), ..Default::default() }), 2);
        assert_eq!(Look::Accent(0).index(&Appearance { accent: "#12345".into(), ..Default::default() }), 0);
    }
    #[test]
    fn custom_rgb_and_levels_survive_saving_and_older_settings() {
        let old: Appearance = serde_json::from_str(r##"{"accent":"#09AfCc"}"##).unwrap();
        let mut cfg = Config::default();
        assert_eq!((old.transparency, old.intensity), (85, 20));
        let saved: Appearance = serde_json::from_str(r#"{"transparency":50,"intensity":50}"#).unwrap();
        assert_eq!((saved.transparency, saved.intensity), (50, 50));
        cfg.appearance = Appearance { transparency: 82, intensity: 15, ..old };
        let a = Draft::new(cfg).validate().unwrap().appearance;
        assert_eq!(a.accent, "#09afcc");
        assert_eq!(Look::Accent(0).index(&a), ACCENTS.len());
        let data = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Appearance>(&data).unwrap(), a);
        assert_eq!(a.sanitized(), a);
        let bad = Appearance { transparency: 220, intensity: 132, accent: "#+00000".into(), ..a };
        assert_eq!((bad.sanitized().transparency, bad.sanitized().intensity), (100, 100));
        assert!(bad.sanitized().accent.is_empty());
    }
    #[test]
    fn saving_normalizes_an_unknown_appearance() {
        let mut cfg = Config::default();
        cfg.appearance.theme = "sepia".into();
        cfg.appearance.accent = "#7aa2f7".into();
        let saved = Draft::new(cfg).validate().unwrap().appearance;
        assert_eq!(saved.theme, "auto");
        assert_eq!(saved.accent, "#7aa2f7");
    }
    #[test]
    fn only_source_offers_auto_detection() {
        let mut c = Config::default();
        let mut dir = 0;
        for p in [
            Picker::From,
            Picker::To,
            Picker::Fallback,
            Picker::Direction,
        ] {
            assert_eq!(
                p.options().iter().any(|(_, c)| *c == "auto"),
                p == Picker::From
            );
            for i in 0..p.options().len() {
                p.set(&mut c, &mut dir, i);
                assert_eq!(p.index(&c, dir), i);
            }
        }
    }
    #[test]
    fn navigation_and_terms_wrap_safely() {
        assert_eq!(Page::General.next(false), Page::Look);
        assert_eq!(Page::Look.next(true), Page::General);
        assert_eq!(Page::Terms.next(false), Page::History);
        assert_eq!(Page::History.next(false), Page::Network);
        assert_eq!(page_of(SEARCH), Page::History);
        assert_eq!(page_of(SVC_PROMPT), Page::Services);
        for p in Page::ALL {
            assert_eq!(p.next(true).next(false), p);
        }
        assert_eq!(last_page(0), 0);
        assert_eq!(last_page(PER_PAGE), 0);
        assert_eq!(last_page(PER_PAGE + 1), 1);
    }
}
