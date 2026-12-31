use crate::platform::dpapi;
use crate::util::{app_dir, base64_decode, base64_encode, write_atomic};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const KIND_EDGE: &str = "edge";
pub const KIND_GOOGLE: &str = "google";
pub const KIND_MYMEMORY: &str = "mymemory";
pub const KIND_OPENAI: &str = "openai";

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        KIND_EDGE => "微软翻译（公共接口）",
        KIND_GOOGLE => "Google 翻译（公共接口）",
        KIND_MYMEMORY => "MyMemory（官方免费接口）",
        KIND_OPENAI => "OpenAI 兼容接口（自带 Key）",
        _ => "未知类型",
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub base_url: String,
    /// 明文密钥只存在内存里，落盘时写入加密后的 api_key_enc。
    #[serde(skip_serializing)]
    pub api_key: String,
    pub api_key_enc: String,
    pub model: String,
    pub prompt: String,
    pub contact: String,
}

impl Default for Service {
    fn default() -> Self {
        Service {
            id: String::new(),
            name: String::new(),
            kind: KIND_OPENAI.to_string(),
            enabled: true,
            base_url: String::new(),
            api_key: String::new(),
            api_key_enc: String::new(),
            model: String::new(),
            prompt: String::new(),
            contact: String::new(),
        }
    }
}

/// 强调色的预设值：空串表示自动（默认紫色），`windows` 跟随系统，其余为 `#rrggbb`。
pub const ACCENTS: [&str; 10] = [
    "",
    "windows",
    "#7aa2f7",
    "#a78bfa",
    "#f472b6",
    "#fb7185",
    "#fb923c",
    "#facc15",
    "#4ade80",
    "#2dd4bf",
];
pub const THEME_MODES: [&str; 3] = ["light", "dark", "auto"];
pub const BACKGROUNDS: [&str; 3] = ["glass", "wallpaper", "solid"];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Appearance {
    /// `light`、`dark` 或 `auto`（跟随系统）。
    pub theme: String,
    /// `glass`（实时模糊窗口后方内容）、`wallpaper`（模糊后的桌面壁纸）或 `solid`（纯色）。
    pub background: String,
    /// 预设或自定义 #rrggbb。
    pub accent: String,
    /// 相对通透度与背景色浓度，0..=100，50 是玻璃曲线的中点。
    pub transparency: u8,
    pub intensity: u8,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            theme: "auto".into(),
            background: "glass".into(),
            accent: String::new(),
            transparency: 85,
            intensity: 20,
        }
    }
}

impl Appearance {
    pub fn is_rgb(s: &str) -> bool {
        s.len() == 7 && s.starts_with('#') && s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
    }
    /// 把配置文件里无法识别的取值换回默认值，避免手改配置后界面异常。
    pub fn sanitized(&self) -> Self {
        let pick = |value: &str, allowed: &[&str], fallback: &str| {
            if allowed.contains(&value) {
                value.to_string()
            } else {
                fallback.to_string()
            }
        };
        Appearance {
            theme: pick(&self.theme, &THEME_MODES, "auto"),
            background: pick(&self.background, &BACKGROUNDS, "glass"),
            accent: if Self::is_rgb(&self.accent) { self.accent.to_ascii_lowercase() }
                else { pick(&self.accent, &ACCENTS, "") },
            transparency: self.transparency.min(100),
            intensity: self.intensity.min(100),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct General {
    pub autostart: bool,
    /// 自定义数据目录（历史记录、术语库和日志）；空串表示默认目录。
    pub data_dir: String,
}

impl Default for General {
    fn default() -> Self {
        General { autostart: false, data_dir: String::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Hotkeys {
    pub selection: String,
    pub input: String,
    pub copy: String,
    pub replace: String,
    pub input_box: String,
    pub toggle_assistant: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            selection: "Alt+D".into(),
            input: "Alt+X".into(),
            copy: "Alt+Shift+D".into(),
            replace: "Alt+Shift+R".into(),
            input_box: "Alt+Shift+X".into(),
            toggle_assistant: "Alt+Shift+A".into(),
        }
    }
}

impl Hotkeys {
    pub fn list(&self) -> [&str; 6] {
        [
            &self.selection,
            &self.input,
            &self.copy,
            &self.replace,
            &self.input_box,
            &self.toggle_assistant,
        ]
    }

    pub fn set(&mut self, i: usize, v: String) {
        match i {
            0 => self.selection = v,
            1 => self.input = v,
            2 => self.copy = v,
            3 => self.replace = v,
            4 => self.input_box = v,
            _ => self.toggle_assistant = v,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Selection {
    pub enabled: bool,
    pub double_click: bool,
    pub clipboard_fallback: bool,
    pub offset_x: i32,
    pub offset_y: i32,
    pub max_chars: usize,
}

impl Default for Selection {
    fn default() -> Self {
        Selection {
            enabled: true,
            double_click: true,
            clipboard_fallback: true,
            offset_x: 12,
            offset_y: 12,
            max_chars: 5000,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Translation {
    pub default_source: String,
    pub default_target: String,
    pub fallback_target: String,
    pub smart_unwrap: bool,
    pub split_snake: bool,
    pub split_camel: bool,
    pub split_pascal: bool,
    pub split_kebab: bool,
    pub auto_copy: bool,
    pub keep_last_source: bool,
    pub history: bool,
    pub history_limit: usize,
    pub timeout_secs: u32,
    pub glossary: bool,
}

impl Default for Translation {
    fn default() -> Self {
        Translation {
            default_source: "auto".into(),
            default_target: "zh-Hans".into(),
            fallback_target: "en".into(),
            smart_unwrap: false,
            split_snake: false,
            split_camel: false,
            split_pascal: false,
            split_kebab: false,
            auto_copy: false,
            keep_last_source: true,
            history: true,
            history_limit: 500,
            timeout_secs: 20,
            glossary: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Proxy {
    pub mode: String,
    pub url: String,
}

impl Default for Proxy {
    fn default() -> Self {
        Proxy { mode: "system".into(), url: String::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub appearance: Appearance,
    pub hotkeys: Hotkeys,
    pub selection: Selection,
    pub translation: Translation,
    pub proxy: Proxy,
    pub services: Vec<Service>,
}

pub fn builtin_service(id: &str, name: &str, kind: &str, enabled: bool) -> Service {
    Service {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
        enabled,
        ..Service::default()
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            general: General::default(),
            appearance: Appearance::default(),
            hotkeys: Hotkeys::default(),
            selection: Selection::default(),
            translation: Translation::default(),
            proxy: Proxy::default(),
            services: vec![
                builtin_service("edge", "微软翻译", KIND_EDGE, true),
                builtin_service("mymemory", "MyMemory", KIND_MYMEMORY, false),
                builtin_service("google", "Google 翻译", KIND_GOOGLE, false),
            ],
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        app_dir().join("config.json")
    }

    pub fn load() -> Config {
        let mut c: Config = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        for s in &mut c.services {
            if !s.api_key_enc.is_empty() {
                if let Some(raw) = base64_decode(&s.api_key_enc) {
                    if let Some(plain) = dpapi::unprotect(&raw) {
                        s.api_key = String::from_utf8_lossy(&plain).to_string();
                    }
                }
            }
        }
        c
    }

    pub fn save(&self) -> Result<(), String> {
        let mut c = self.clone();
        for s in &mut c.services {
            // 读取旧凭据失败时保留原密文；不能因一次无关设置修改而清空它。
            if !s.api_key.is_empty() {
                let protected = dpapi::protect(s.api_key.as_bytes())
                    .ok_or_else(|| "系统无法保护服务密钥，设置未保存".to_string())?;
                s.api_key_enc = base64_encode(&protected);
            }
        }
        let data = serde_json::to_vec_pretty(&c).map_err(|_| "配置编码失败".to_string())?;
        write_atomic(&Self::path(), &data).map_err(|_| "无法保存设置，请检查数据目录的写入权限".into())
    }

    pub fn enabled_services(&self) -> Vec<Service> {
        self.services.iter().filter(|s| s.enabled).cloned().collect()
    }
}
