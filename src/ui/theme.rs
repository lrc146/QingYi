//! The palette is in sRGB (RRGGBB); convert to COLORREF only at the GDI boundary.
use crate::config::Appearance;
use std::sync::RwLock;
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::HWND,
    Graphics::{Dwm::*, Gdi::*},
    System::Registry::*,
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;
/// How strongly a painted backdrop is coloured. Smooth tints its own glass
/// with 0.62 by default; this sits just below it so the wallpaper still reads.
const STRENGTH: f32 = 0.55;
/// How strongly that blur is veiled. It has to stay light enough for the blur
/// underneath to show, and strong enough for the accent to read on it at all.
const VEIL: f32 = 0.24;
/// 实时玻璃按最亮、最暗桌面留出文字对比度，仍让模糊背景透出。
const DARK_UNDER: f32 = 0.75;
const LIGHT_UNDER: f32 = 0.80;
// 最不利的实时玻璃端点也用于与色相无关的文字校正。
const DARK_TOP: f32 = 42.;
const DARK_BASE: f32 = 28.;
const LIGHT_BOTTOM: f32 = 202.;
const LIGHT_BASE: f32 = 222.;

/// 上半程只提高玻璃透出量，不改变文字的不透明度。浮点值均表示覆盖率。
struct GlassLevels {
    toolbar_scrim: u32,
    under: f32,
    panel: f32,
    paint: f32,
    paint_panel: f32,
}
impl GlassLevels {
    fn new(dark: bool, material: Material, percent: u8) -> Self {
        let clear = percent.min(100) as f32 / 100.;
        let boost = (clear * 2. - 1.).max(0.);
        let ramp = |mid: f32, end: f32| mid + (end - mid) * boost;
        let (normal, peak) = if dark { (DARK_UNDER, 0.50) } else { (LIGHT_UNDER, 0.47) };
        // 取旧版满档真实的 8 位透过率。窗口与卡片经过同一层 veil，比例中可约去。
        let panel_cap = |old: f32, new: f32| {
            1. - (255 - alpha(old)) as f32 / (255 - alpha(new)) as f32
        };
        let live_cap = panel_cap(1. - (1. - normal) * 1.55, peak);
        let paint_cap = panel_cap(1. - (1. - STRENGTH) * 2., 0.04);
        let low = (clear * 2.).min(1.);
        let panel = if dark { 0.70 } else { 0.72 };
        // 旧版实时玻璃降级时沿用实时面板。保留下半程，从中点开始向壁纸上限过渡。
        let painted = match (material, dark) {
            (Material::Glass, _) => panel,
            (_, true) => 0.62,
            (_, false) => 0.64,
        };
        Self {
            toolbar_scrim: if dark {
                alpha(ramp(0x55 as f32 / 255., 0.45))
            } else {
                WHITE << 8 | alpha(ramp(0x40 as f32 / 255., 0.52))
            },
            under: ramp(1. - (1. - normal) * low, peak),
            panel: ramp(panel, live_cap),
            paint: ramp(1. - (1. - STRENGTH) * low, 0.04),
            paint_panel: ramp(painted, paint_cap),
        }
    }
}

fn chan(c: u32, shift: u32) -> u32 {
    (c >> shift) & 255
}
/// Alpha-blend `fg` (0xRRGGBBAA) over an opaque `bg`.
fn over(fg: u32, bg: u32) -> u32 {
    let a = fg & 255;
    let ch = |s: u32| (chan(fg, s + 8) * a + chan(bg, s) * (255 - a) + 127) / 255;
    ch(16) << 16 | ch(8) << 8 | ch(0)
}
fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let f = |s: u32| {
        let (x, y) = (chan(a, s) as f32, chan(b, s) as f32);
        (x + (y - x) * t).round().clamp(0., 255.) as u32
    };
    f(16) << 16 | f(8) << 8 | f(0)
}
/// The same blend for a translucent colour (0xRRGGBBAA): only its colour
/// channels move, and the alpha byte stays as it is.
fn mix_tint(a: u32, b: u32, t: f32) -> u32 {
    (mix_rgb(a >> 8, b, t) << 8) | (a & 0xff)
}
fn alpha(v: f32) -> u32 {
    (v.clamp(0., 1.) * 255.).round() as u32
}
fn luminance(c: u32) -> f64 {
    let f = |s: u32| {
        let n = chan(c, s) as f64 / 255.;
        if n <= 0.04045 {
            n / 12.92
        } else {
            ((n + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
}
fn ratio(a: u32, b: u32) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}
/// The lowest contrast of `c` against any of the backgrounds.
fn least(c: u32, bgs: &[u32]) -> f64 {
    bgs.iter().map(|b| ratio(c, *b)).fold(f64::MAX, f64::min)
}
/// Nudge `c` towards `toward` until it is readable on every background.
fn fit(mut c: u32, bgs: &[u32], min: f64, toward: u32) -> u32 {
    for _ in 0..120 {
        if least(c, bgs) >= min {
            break;
        }
        let next = mix_rgb(c, toward, 0.03);
        // 8 位舍入可能让 3% 的步进停在离黑/白还有 16 级的位置。
        c = if next == c { mix_rgb(c, toward, 0.5) } else { next };
    }
    c
}
fn parse_hex(s: &str) -> Option<u32> {
    let h = s.trim().strip_prefix('#')?;
    (h.len() == 6)
        .then(|| u32::from_str_radix(h, 16).ok())
        .flatten()
}
/// Hue, saturation and lightness of a colour; the hue of a grey is 0.
fn to_hsl(c: u32) -> (f32, f32, f32) {
    let (r, g, b) = (
        chan(c, 16) as f32 / 255.,
        chan(c, 8) as f32 / 255.,
        chan(c, 0) as f32 / 255.,
    );
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.;
    let d = max - min;
    if d <= 0. {
        return (0., 0., l);
    }
    let s = d / (1. - (2. * l - 1.).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    (h / 6., s, l)
}
fn hsl(h: f32, s: f32, l: f32) -> u32 {
    let c = (1. - (2. * l - 1.).abs()) * s;
    let h = h.rem_euclid(1.) * 6.;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = l - c / 2.;
    let to = |v: f32| ((v + m).clamp(0., 1.) * 255.).round() as u32;
    to(r) << 16 | to(g) << 8 | to(b)
}

/// 按色相生成低彩度底色。固定明度近似值与最大通道差，避免同一组参数
/// 换成黄绿色后整片发白、换成蓝紫色后又显得过暗。
fn tone(hue: f32, level: f32, spread: f32) -> u32 {
    let pure = hsl(hue, 1., 0.5);
    let unit = |s| chan(pure, s) as f32 / 255.;
    let grey = 0.2126 * unit(16) + 0.7152 * unit(8) + 0.0722 * unit(0);
    // 低浓度时先量化色差，再统一平移三通道，避免各自舍入扭曲色相。
    let spread = spread.round();
    let start = (level - grey * spread).round();
    let channel = |s| (start + (unit(s) * spread).round()).clamp(0., 255.) as u32;
    channel(16) << 16 | channel(8) << 8 | channel(0)
}

/// What a window shows behind its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    /// What is behind the window, blurred.
    Glass,
    /// The desktop wallpaper, blurred once.
    Wallpaper,
    /// An opaque colour.
    Solid,
}

/// 所有字形取同一套 0% 衬底的颜色，不继承实时文字的亮度校正。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconInks {
    pub normal: u32,
    pub muted: u32,
    pub error: u32,
    pub accent: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub icons: IconInks,
    edge_highlight: u32,
    pub dark: bool,
    pub strong: bool,
    pub solid: bool,
    pub material: Material,
    pub surface: u32,
    pub chrome: u32,
    pub text: u32,
    pub secondary: u32,
    pub line: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub hover: u32,
    pub error: u32,
    fill: u32,
    fill_hover: u32,
    row: u32,
    /// Glass tint, top and bottom, for the window, the groups and the rail.
    tint: (u32, u32),
    panel_tint: u32,
    rail_tint: u32,
    /// The tint of a window that paints its own blurred backdrop: the backdrop
    /// is kept inside `span`, so the tint may be far lighter.
    painted_tint: (u32, u32),
    /// The tint of a window that sits on the acrylic of a window below it. The
    /// material below already carries the inks, so this is only a veil.
    veil_tint: (u32, u32),
    /// Groups and the rail on top of either of the two.
    frosted_panel: u32,
    painted_panel: u32,
    frosted_rail: u32,
    /// The tint on the blur below the settings window.
    under_tint: (u32, u32),
    toolbar_scrim: u32,
    /// The luminance a painted backdrop may reach under `painted_tint`.
    span: (f64, f64),
}
impl Theme {
    /// The neutral look. The hue of the accent colours the solid canvas and a
    /// painted backdrop; `recolor` derives everything else from the accent.
    fn base(dark: bool, strong: bool, reduce: bool, hue: f32, material: Material, transparency: u8, intensity: u8) -> Self {
        // 调节色差而非整体亮度；透明度只改变衬底，不降低文字和按钮的不透明度。
        let strength = intensity.min(100) as f32 / 50.;
        let tone = |h, level, spread: f32| tone(h, level, spread * strength);
        let glass = GlassLevels::new(dark, material, transparency);
        let (mut surface, mut chrome, text, secondary, mut line, accent, on_accent, mut hover, error, fill, fill_hover, mut row) =
            match (dark, strong) {
                (false, false) => (
                    0xfefeff, 0xf0f1f6, 0x191923, 0x494b60, 0xdcdde7, 0x4935a2, 0xffffff, 0xeef0f5,
                    0x981e31, 0x6852cf, 0x5941bd, 0xe8eaf1,
                ),
                (true, false) => (
                    0x262635, 0x181824, 0xf8f8fd, 0xc5c6d9, 0x444558, 0xc7beff, 0x191638, 0x33343f,
                    0xffa4b0, 0xa99aff, 0xbfb5ff, 0x3b3c48,
                ),
                (false, true) => (
                    0xffffff, 0xffffff, 0x000000, 0x1d2026, 0x454545, 0x003584, 0xffffff, 0xdaeaff,
                    0x810010, 0x003584, 0x003584, 0x003584,
                ),
                (true, true) => (
                    0x000000, 0x000000, 0xffffff, 0xe5e5e5, 0xababab, 0xa8d8ff, 0x000000, 0x243349,
                    0xffbabe, 0xa8d8ff, 0xa8d8ff, 0xa8d8ff,
                ),
            };
        if !strong {
            // 画布只留极淡的强调色倾向：色相跟着强调色走，饱和度压到八位色深
            // 刚好还分得出色相为止，不再是一整块强调色。
            (surface, chrome) = if dark {
                (tone(hue, 46., 13.), tone(hue, 29., 15.))
            } else {
                (tone(hue, 246., 7.), tone(hue, 230., 20.))
            };
            line = if dark { tone(hue, 76., 13.) } else { tone(hue, 216., 12.) };
            // 悬停和选中行只用中性台阶，强调色不铺成色块。两档拉得开：悬停一档就
            // 看得出来，选中再压一档。
            (hover, row) = if dark {
                (mix_rgb(surface, WHITE, 0.10), mix_rgb(surface, WHITE, 0.17))
            } else {
                (mix_rgb(surface, BLACK, 0.085), mix_rgb(surface, BLACK, 0.14))
            };
        }
        let solid = strong || reduce || material == Material::Solid;
        let material = if solid { Material::Solid } else { material };
        // The tint of a window whose backdrop is only whatever DWM leaves
        // behind it: strong enough to carry every ink over any wallpaper.
        let (tint, panel_tint, rail_tint) = if solid {
            let c = (chrome << 8) | 255;
            let s = (surface << 8) | 255;
            ((c, c), s, s)
        } else if dark {
            ((0x161524ca, 0x111321d2), 0x303043ae, 0x35344c34)
        } else {
            ((0xf3f2fbd5, 0xe9ecf7de), 0xffffffac, 0xffffff49)
        };
        // 同一色相贯穿壁纸、实时玻璃、导航和分组。主背景显色，卡片只染一层薄雾。
        let (painted_tint, veil_tint, frosted_panel, frosted_rail, under_tint) = if solid {
            (tint, tint, panel_tint, rail_tint, tint)
        } else {
            let tint = |level, spread, opacity| tone(hue, level, spread) << 8 | alpha(opacity);
            let (top, bottom, panel, rail, under) = if dark {
                (
                    tone(hue, DARK_TOP, 24.), tone(hue, 20., 10.),
                    tint(64., 14., glass.panel),
                    tint(24., 16., 0.34),
                    (tint(DARK_BASE, 18., glass.under), tint(22., 5., glass.under)),
                )
            } else {
                (
                    tone(hue, 209., 38.), tone(hue, LIGHT_BOTTOM, 14.),
                    tint(250., 5., glass.panel),
                    tint(202., 26., 0.26),
                    (tint(LIGHT_BASE, 30., glass.under), tint(LIGHT_BASE, 5., glass.under)),
                )
            };
            let layers = |opacity| (top << 8 | alpha(opacity), bottom << 8 | alpha(opacity));
            (layers(glass.paint), layers(VEIL), panel, rail, under)
        };
        let mut t = Self {
            icons: IconInks { normal: text, muted: secondary, error, accent },
            // 保留浅色卡片边线的原有过渡，投影不参与这段计算。
            edge_highlight: if dark || solid { 0 } else {
                (26 * u32::from(75u8.saturating_sub(transparency).min(25)) + 12) / 25
            },
            dark,
            strong,
            solid,
            material,
            surface,
            chrome,
            text,
            secondary,
            line,
            accent,
            on_accent,
            hover,
            error,
            fill,
            fill_hover,
            row,
            tint,
            panel_tint,
            rail_tint,
            painted_tint,
            veil_tint,
            frosted_panel,
            painted_panel: if solid { frosted_panel } else { (frosted_panel & !255) | alpha(glass.paint_panel) },
            frosted_rail,
            under_tint,
            toolbar_scrim: if solid { 0 } else { glass.toolbar_scrim },
            span: (0., 1.),
        };
        if material == Material::Glass {
            // tone 的加权灰度与色相无关。用最不利的黑/白桌面和渐变端点，
            // 再留出色域裁剪与 8 位混色余量，换色不再改变文字数值。
            let under = alpha(glass.under) as f32 / 255.;
            let veil = alpha(VEIL) as f32 / 255.;
            let level = if dark {
                (255. - (255. - DARK_BASE) * under) * (1. - veil) + DARK_TOP * veil + 3.
            } else {
                LIGHT_BASE * under * (1. - veil) + LIGHT_BOTTOM * veil - 3.
            };
            let bgs = [level.round() as u32 * 0x010101];
            let toward = if dark { WHITE } else { BLACK };
            t.text = fit(t.text, &bgs, 4.5, toward);
            t.secondary = fit(t.secondary, &bgs, 4.5, toward);
            t.error = fit(t.error, &bgs, 4.5, toward);
        }
        t.span = t.backdrop_span();
        t
    }
    fn palette(dark: bool, strong: bool, reduce: bool, look: &Appearance) -> Self {
        let chosen = match look.accent.as_str() {
            "" => None,
            "windows" => windows_accent(),
            hex => parse_hex(hex),
        };
        let built_in = default_accent(dark);
        let (hue, saturation, _) = to_hsl(chosen.unwrap_or(built_in));
        // 黑白灰不借用默认紫色；接近灰色时连续减淡，拖动 RGB 不跳色。
        let intensity = (look.intensity.min(100) as f32 * (saturation / 0.08).min(1.)).round() as u8;
        let material = match look.background.as_str() {
            "wallpaper" => Material::Wallpaper,
            "solid" => Material::Solid,
            _ => Material::Glass,
        };
        let resolve = |percent| {
            let mut t = Self::base(dark, strong, reduce, hue, material, percent, intensity);
            if let Some(base) = chosen {
                t.recolor(base);
            } else if !t.solid {
                let toward = if dark { WHITE } else { BLACK };
                if material == Material::Glass {
                    t.accent = fit(t.accent, &t.glass_backdrops(), 4.5, toward);
                }
                t.accent = fit(t.accent, &t.painted_backdrops(), 4.5, toward);
            }
            t.icons = IconInks { normal: t.text, muted: t.secondary, error: t.error, accent: t.accent };
            t
        };
        let mut t = resolve(look.transparency);
        if !t.solid && look.transparency != 0 {
            let zero = resolve(0);
            t.icons = zero.icons;
            // 小面积渐变也从原始控件配色起步，避免高透明度下趋近灰白。
            t.fill = zero.fill;
            t.fill_hover = zero.fill_hover;
        }
        t
    }
    /// Every backdrop the DWM-tinted glass can show: the window, a group on
    /// top of it and the rail, each over the darkest and the brightest
    /// possible wallpaper.
    fn raw_backdrops(&self) -> Vec<u32> {
        let (top, bottom) = self.tint;
        let mut bgs = Vec::with_capacity(12);
        for layer in [top, bottom] {
            for backdrop in [BLACK, WHITE] {
                let frost = over(layer, backdrop);
                bgs.push(frost);
                bgs.push(over(self.panel_tint, frost));
                bgs.push(over(self.rail_tint, frost));
            }
        }
        bgs
    }
    /// The same for a painted backdrop, over the extremes it is clamped to.
    /// Saturated backdrops land on a slightly different luminance than neutral
    /// ones, so they are sampled too.
    fn painted_backdrops(&self) -> Vec<u32> {
        let mut bgs = Vec::with_capacity(36);
        for backdrop in [BLACK, WHITE, 0x808080, 0xff0000, 0x00ff00, 0x0000ff] {
            let settled = self.settle(backdrop);
            for layer in [self.painted_tint.0, self.painted_tint.1] {
                let frost = over(layer, settled);
                bgs.push(frost);
                bgs.push(over(self.painted_panel, frost));
                bgs.push(over(self.frosted_rail, frost));
            }
        }
        bgs
    }
    /// 实时玻璃不能预先压亮度，因此用黑、白两个极限和中灰检验合成结果。
    fn glass_backdrops(&self) -> Vec<u32> {
        let mut bgs = Vec::with_capacity(18);
        for behind in [BLACK, 0x808080, WHITE] {
            for (under, layer) in self.glass_layers() {
                let acrylic = over(under, behind);
                let frost = over(layer, acrylic);
                bgs.push(frost);
                bgs.push(over(self.frosted_panel, frost));
                bgs.push(over(self.frosted_rail, frost));
            }
        }
        bgs
    }
    /// The luminance a painted backdrop may reach under the painted tint:
    /// every ink has to stay readable on it, whatever the wallpaper shows.
    pub fn backdrop_span(&self) -> (f64, f64) {
        let mut span = (0.0_f64, 1.0_f64);
        for ink in [self.text, self.secondary, self.error] {
            let l = luminance(ink);
            if self.dark {
                span.1 = span.1.min((l + 0.05) / 4.5 - 0.05);
            } else {
                span.0 = span.0.max(4.5 * (l + 0.05) - 0.05);
            }
        }
        // Headroom for the rounding of 8-bit blends.
        (span.0 * 1.04 + 0.004, span.1 * 0.96 - 0.004)
    }
    /// Pull a backdrop colour (0xRRGGBB) towards black or white until the
    /// frosted tint over it keeps every ink readable.
    pub fn settle(self, backdrop: u32) -> u32 {
        if self.solid {
            return backdrop;
        }
        let (floor, ceil) = self.span;
        let anchor = if self.dark { BLACK } else { WHITE };
        let fits = |c: u32| {
            let (a, b) = (over(self.painted_tint.0, c), over(self.painted_tint.1, c));
            if self.dark {
                luminance(a) <= ceil && luminance(b) <= ceil
            } else {
                luminance(a) >= floor && luminance(b) >= floor
            }
        };
        if fits(backdrop) {
            return backdrop;
        }
        // The blend is monotonic in t, so bisect for the smallest change.
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        for _ in 0..12 {
            let mid = (low + high) / 2.;
            if fits(mix_rgb(backdrop, anchor, mid)) {
                high = mid;
            } else {
                low = mid;
            }
        }
        mix_rgb(backdrop, anchor, high)
    }
    /// Derive every accent-dependent colour from one chosen colour, keeping
    /// text readable on the surfaces, the glass and the filled controls.
    fn recolor(&mut self, base: u32) {
        let need = if self.strong { 7. } else { 4.5 };
        let toward = if self.dark { WHITE } else { BLACK };
        if !self.strong {
            // 悬停、选中行文字保持中性，主题色用于图标、轨道和指示条。
            let (top, bottom, panel, rail) =
                (self.tint.0, self.tint.1, self.panel_tint, self.rail_tint);
            let inks = [self.text, self.secondary, self.error];
            // The glass keeps a hint of the accent, but never at the cost of the
            // neutral inks: back the tint off until they all read on it.
            for step in 0..=10 {
                let k = (10 - step) as f32 / 10.;
                self.tint = (
                    mix_tint(top, base, 0.06 * k),
                    mix_tint(bottom, base, 0.09 * k),
                );
                self.panel_tint = mix_tint(panel, base, 0.05 * k);
                self.rail_tint = mix_tint(rail, base, 0.07 * k);
                let bgs = self.raw_backdrops();
                if step == 10 || inks.iter().all(|c| least(*c, &bgs) >= need) {
                    break;
                }
            }
        }
        let mut bgs = vec![self.surface, self.chrome, self.hover, self.row];
        bgs.extend(self.raw_backdrops());
        let accent = fit(base, &bgs, need, toward);
        // `settle` clamps a painted backdrop to a span worked out from the
        // other inks, and lands a hair above it for every backdrop in its own
        // way. The accent has to clear that with a margin of its own.
        let accent = fit(accent, &self.painted_backdrops(), need * 1.05, toward);
        let accent = if self.material == Material::Glass {
            fit(accent, &self.glass_backdrops(), need, toward)
        } else {
            accent
        };
        // The hover fill moves away from the backdrop, like the default does.
        let hover_fill = mix_rgb(accent, toward, 0.10);
        let ink = if self.strong { BLACK } else { 0x191638 };
        let on_accent = if ratio(hover_fill, ink) >= ratio(hover_fill, WHITE) {
            ink
        } else {
            WHITE
        };
        let opposite = if on_accent == WHITE { BLACK } else { WHITE };
        self.accent = fit(accent, &[on_accent], need, opposite);
        self.on_accent = on_accent;
        self.fill = self.accent;
        self.fill_hover = if self.strong {
            self.accent
        } else {
            fit(hover_fill, &[on_accent], 4.5, opposite)
        };
        if self.strong {
            self.row = self.accent;
        }
    }
    /// 仅自动主题读取系统深浅偏好，手选方案优先于系统及预览参数。
    fn resolve_dark(mode: &str, system_dark: impl FnOnce() -> bool) -> bool {
        match mode {
            "light" => false,
            "dark" => true,
            _ => system_dark(),
        }
    }
    fn system() -> Self {
        unsafe {
            let mut hc = HIGHCONTRASTW {
                cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
                ..Default::default()
            };
            let high = SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                hc.cbSize,
                Some((&mut hc as *mut HIGHCONTRASTW).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
                && hc.dwFlags.0 & 1 != 0;
            if high {
                let sys = |id| bgr(GetSysColor(id));
                let bg = sys(COLOR_WINDOW);
                let fg = sys(COLOR_WINDOWTEXT);
                let accent = sys(COLOR_HIGHLIGHT);
                let opaque = (bg << 8) | 255;
                return Self {
                    icons: IconInks { normal: fg, muted: fg, error: fg, accent },
                    edge_highlight: 0,
                    dark: bg < fg,
                    strong: true,
                    solid: true,
                    material: Material::Solid,
                    surface: bg,
                    chrome: bg,
                    text: fg,
                    secondary: fg,
                    line: fg,
                    accent,
                    on_accent: sys(COLOR_HIGHLIGHTTEXT),
                    hover: bg,
                    error: fg,
                    fill: accent,
                    fill_hover: accent,
                    row: accent,
                    tint: (opaque, opaque),
                    panel_tint: opaque,
                    rail_tint: opaque,
                    painted_tint: (opaque, opaque),
                    veil_tint: (opaque, opaque),
                    frosted_panel: opaque,
                    painted_panel: opaque,
                    frosted_rail: opaque,
                    under_tint: (opaque, opaque),
                    toolbar_scrim: 0,
                    span: (0., 1.),
                };
            }
            let look = appearance();
            let arg = |s: &str| std::env::args().any(|v| v == s);
            let dark = Self::resolve_dark(&look.theme, || {
                arg("--dark") || (!arg("--light") && setting(w!("AppsUseLightTheme"), 1) == 0)
            });
            let reduce = arg("--opaque") || setting(w!("EnableTransparency"), 1) == 0;
            Self::palette(dark, arg("--contrast"), reduce, &look)
        }
    }
    /// Windows 11 desktop acrylic. Unsupported systems keep a fully opaque canvas.
    pub fn glass(self, h: HWND) -> bool {
        unsafe {
            let attr =
                |key, value: i32| DwmSetWindowAttribute(h, key, (&value as *const i32).cast(), 4);
            let _ = attr(DWMWA_USE_IMMERSIVE_DARK_MODE, self.dark as i32);
            let _ = attr(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
            let enabled = !self.solid && DwmIsCompositionEnabled().is_ok_and(|v| v.as_bool());
            let mode = if enabled {
                DWMSBT_TRANSIENTWINDOW
            } else {
                DWMSBT_NONE
            };
            let applied = attr(DWMWA_SYSTEMBACKDROP_TYPE, mode.0).is_ok() && enabled;
            let m = if applied { -1 } else { 0 };
            let margins = windows::Win32::UI::Controls::MARGINS {
                cxLeftWidth: m,
                cxRightWidth: m,
                cyTopHeight: m,
                cyBottomHeight: m,
            };
            let extended = DwmExtendFrameIntoClientArea(h, &margins).is_ok();
            applied && extended
        }
    }
    /// The settings window paints its own blurred backdrop, so it asks DWM for
    /// nothing but the dark frame and for no border line around it.
    pub fn window(self, h: HWND) {
        unsafe {
            let attr = |key: DWMWINDOWATTRIBUTE, value: i32| {
                let _ = DwmSetWindowAttribute(h, key, (&value as *const i32).cast(), 4);
            };
            attr(DWMWA_USE_IMMERSIVE_DARK_MODE, self.dark as i32);
            // DWMWCP_DONOTROUND: the window region already carries the 28 pixel
            // corners, and DWM's own rounding can only cut into them.
            attr(DWMWA_WINDOW_CORNER_PREFERENCE, 1);
            // DWMWA_BORDER_COLOR with DWMWA_COLOR_NONE: no grey frame line.
            attr(DWMWINDOWATTRIBUTE(34), -2);
        }
    }
    pub fn frost(self, glass: bool) -> (u32, u32) {
        if self.solid || !glass {
            let c = (self.chrome << 8) | 255;
            (c, c)
        } else {
            self.tint
        }
    }
    /// A second material for groups on top of the acrylic window. This tint
    /// must also be readable on the brightest/darkest possible wallpaper.
    pub fn panel(self, glass: bool) -> u32 {
        if self.solid || !glass {
            (self.surface << 8) | 255
        } else {
            self.panel_tint
        }
    }
    /// 窗口图已经过 settle：只有影响这一步的参数相同才可复用。
    pub fn same_wallpaper_as(self, previous: &Self) -> bool {
        self.dark == previous.dark && self.painted_tint == previous.painted_tint && self.span == previous.span
    }
    pub fn painted(self) -> (u32, u32) {
        self.painted_tint
    }
    pub fn veil(self) -> (u32, u32) {
        self.veil_tint
    }
    /// 紧凑工具条只用上端色；大窗口底层与面纱同向渐变，不增加绘制层或覆盖率。
    pub fn under(self) -> u32 {
        self.under_tint.0
    }
    fn glass_layers(self) -> [(u32, u32); 2] {
        [(self.under_tint.0, self.veil_tint.0), (self.under_tint.1, self.veil_tint.1)]
    }
    pub fn under_gradient(self) -> gpui::Background {
        let (top, bottom) = self.under_tint;
        gpui::linear_gradient(180., gpui::linear_color_stop(gpui::rgba(top), 0.),
            gpui::linear_color_stop(gpui::rgba(bottom), 1.))
    }
    /// 按实际衬底选色，包括实时玻璃失败后退回壁纸的情况。
    pub fn frosted_panel(self, painted: bool) -> u32 {
        if painted { self.painted_panel } else { self.frosted_panel }
    }
    /// 左侧入口、当前导航项和右侧分组使用同一张材质表。
    pub fn card(self, glass: bool, painted: bool) -> u32 {
        if glass { self.frosted_panel(painted) } else { self.panel(false) }
    }
    pub fn frosted_rail(self) -> u32 {
        self.frosted_rail
    }
    /// 窗口边缘的高光：上面亮、下面暗（0xRRGGBBAA）。由衬底窗口的合成器画。
    pub fn rim(self) -> (u32, u32) {
        if self.strong {
            let c = (self.line << 8) | 255;
            return (c, c);
        }
        if self.dark {
            (0xffffff4d, 0xffffff14)
        } else {
            (0xffffffd0, 0xffffff3a)
        }
    }
    /// 装饰渐变沿同一色相改变明度。极黑/极白反向取第二端，避免两端重合。
    fn gradient_stops(self) -> (u32, u32) {
        let start = self.primary();
        if self.strong { return (start, start); }
        let away = if self.dark { WHITE } else { BLACK };
        let end = mix_rgb(start, away, 0.32);
        let end = if ratio(start, end) < 1.15 {
            mix_rgb(start, away ^ WHITE, 0.20)
        } else { end };
        (start, fit(end, &[self.on_accent], 4.5, away))
    }
    pub fn gradient(self, angle: f32) -> gpui::Background {
        let (a, b) = self.gradient_stops();
        gpui::linear_gradient(angle, gpui::linear_color_stop(gpui::rgb(a), 0.),
            gpui::linear_color_stop(gpui::rgb(b), 1.))
    }
    pub fn primary(self) -> u32 {
        self.fill
    }
    pub fn primary_hover(self) -> u32 {
        self.fill_hover
    }
    pub fn rail(self, glass: bool) -> u32 {
        if self.solid || !glass {
            mix_rgb(self.chrome, self.surface, 0.32) << 8 | 255
        } else {
            self.rail_tint
        }
    }
    pub fn active_row(self) -> u32 {
        self.row
    }
    /// 悬停：控件自己的不透明底色上再压一档（0xRRGGBBAA，不透明）。
    pub fn lifted(self, base: u32) -> u32 {
        let step = if self.strong {
            0.30
        } else if self.dark {
            0.10
        } else {
            0.085
        };
        let anchor = if self.dark { WHITE } else { BLACK };
        (mix_rgb(base, anchor, step) << 8) | 255
    }
    /// 悬停：没有底色、直接压在玻璃上时，用同比例的半透明叠色（0xRRGGBBAA）。
    pub fn overlay(self) -> u32 {
        if self.strong {
            return (self.hover << 8) | 255;
        }
        let anchor = if self.dark { WHITE } else { BLACK };
        let step = if self.dark { 0.10 } else { 0.085 };
        (anchor << 8) | alpha(step)
    }
    /// 分隔线、开关轨道和面板边缘只带一丝同色倾向。
    pub fn hairline(self) -> u32 {
        if self.strong { return self.line << 8 | 255; }
        if self.dark { return 0xffffff19; }
        mix_rgb(self.chrome, BLACK, 0.68) << 8 | 0x1f
    }
    /// 小字号工具条比大窗口多一层中性保护色，避免透明度调高后悬停字变淡。
    pub fn toolbar_scrim(self) -> u32 {
        self.toolbar_scrim
    }
    pub fn toolbar_ink(self, hover: bool) -> u32 {
        if self.strong { if hover { self.surface } else { self.text } }
        else if self.dark { WHITE } else { 0x111216 }
    }
    pub fn switch_track(self) -> u32 {
        mix_rgb(self.chrome, self.text, if self.dark { 0.26 } else { 0.18 })
    }
    pub fn has_panel_shadow(self, glass: bool) -> bool {
        glass && !self.dark && !self.solid
    }
    pub fn panel_edge(self, glass: bool) -> u32 {
        if self.strong { self.line << 8 | 255 }
        else if self.dark { 0xffffff24 }
        else if glass {
            // 50% 到 75% 之间，白色高光平滑过渡到中性细线。
            let k = self.edge_highlight as f32 / 26.;
            let a = 33. * (1. - k) + 184. * k;
            (mix_rgb(0x30343c, WHITE, 184. * k / a) << 8) | a.round() as u32
        }
        else { self.secondary << 8 | 0x20 }
    }
    pub fn close_colors(self) -> (u32, u32) {
        if self.strong { (self.accent, self.on_accent) }
        else if self.dark { (0xb42338, WHITE) }
        else { (self.error, WHITE) }
    }
    pub fn frame(self, h: HWND) {
        unsafe {
            let attr = |key, value: i32| {
                let _ = DwmSetWindowAttribute(h, key, (&value as *const i32).cast(), 4);
            };
            attr(DWMWA_USE_IMMERSIVE_DARK_MODE, self.dark as i32);
            attr(DWMWA_WINDOW_CORNER_PREFERENCE, 2);
            // Request Mica only for the native frame. Text always sits on a solid surface.
            attr(DWMWA_SYSTEMBACKDROP_TYPE, if self.solid { 1 } else { 2 });
        }
    }
}
/// 浅色玻璃始终使用基础柔影，色调取固定图标色，透明度滑杆不改变投影。
pub fn panel_shadow(t: Theme) -> gpui::BoxShadow {
    use gpui::{point, px, rgba};
    gpui::BoxShadow {
        color: rgba(mix_rgb(t.icons.accent, 0x30343c, 0.72) << 8 | 0x1a).into(),
        offset: point(px(0.), px(3.)),
        blur_radius: px(10.),
        spread_radius: px(-1.),
    }
}
/// The accent Windows paints its own controls with (0xAABBGGRR in the registry).
fn windows_accent() -> Option<u32> {
    let v = unsafe {
        reg_dword(
            w!("Software\\Microsoft\\Windows\\DWM"),
            w!("AccentColor"),
            0,
        )
    };
    (v != 0).then(|| chan(v, 0) << 16 | chan(v, 8) << 8 | chan(v, 16))
}
unsafe fn reg_dword(subkey: PCWSTR, name: PCWSTR, default: u32) -> u32 {
    let mut v = default;
    let mut size = 4;
    let ok = RegGetValueW(
        HKEY_CURRENT_USER,
        subkey,
        name,
        RRF_RT_REG_DWORD,
        None,
        Some((&mut v as *mut u32).cast()),
        Some(&mut size),
    );
    if ok.0 == 0 {
        v
    } else {
        default
    }
}
unsafe fn setting(name: PCWSTR, default: u32) -> u32 {
    reg_dword(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        name,
        default,
    )
}
pub fn bgr(c: u32) -> u32 {
    (c & 0xff) << 16 | (c & 0xff00) | (c >> 16) & 0xff
}
/// The accent of the built-in look, which "automatic" stands for.
pub fn default_accent(dark: bool) -> u32 {
    if dark {
        0xc7beff
    } else {
        0x4935a2
    }
}
/// The text colour that reads on a filled colour.
pub fn ink_on(c: u32) -> u32 {
    if ratio(c, 0x191638) >= ratio(c, WHITE) {
        0x191638
    } else {
        WHITE
    }
}
/// The colour a choice stands for on the appearance page.
pub fn swatch(name: &str) -> u32 {
    swatch_for(name, get().dark)
}
fn swatch_for(name: &str, dark: bool) -> u32 {
    let fallback = default_accent(dark);
    match name {
        "" => fallback,
        "windows" => windows_accent().unwrap_or(fallback),
        hex => parse_hex(hex).unwrap_or(fallback),
    }
}
static CURRENT: RwLock<Option<Theme>> = RwLock::new(None);
static LOOK: RwLock<Option<Appearance>> = RwLock::new(None);
/// The look chosen in the settings; unknown values fall back to the defaults.
pub fn set_appearance(a: Appearance) {
    *LOOK.write().unwrap() = Some(a.sanitized());
}
fn appearance() -> Appearance {
    LOOK.read().unwrap().clone().unwrap_or_default()
}
pub fn reload() {
    let new = Theme::system();
    *CURRENT.write().unwrap() = Some(new);
}
// 只覆盖 GPUI 线程绘制时的调色板，不写 LOOK/CURRENT，也不触发系统材质重建。
thread_local! {
    static PREVIEW: std::cell::Cell<Option<Theme>> = const { std::cell::Cell::new(None) };
}
pub fn preview(look: &Appearance) -> bool {
    let base = committed();
    if base.strong { return false; }
    let next = Theme::palette(base.dark, false, base.solid, look);
    PREVIEW.replace(Some(next)).unwrap_or(base) != next
}
pub fn clear_preview() -> bool { PREVIEW.take().is_some() }
pub fn get() -> Theme { PREVIEW.get().unwrap_or_else(committed) }
pub(super) fn committed() -> Theme {
    if let Some(v) = *CURRENT.read().unwrap() {
        return v;
    }
    reload();
    CURRENT.read().unwrap().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ACCENTS;

    /// Every offered accent plus a few extremes no palette should break on.
    fn looks() -> Vec<Appearance> {
        let mut v: Vec<Appearance> = ACCENTS
            .iter()
            .map(|a| Appearance {
                accent: a.to_string(),
                ..Default::default()
            })
            .collect();
        v.extend(
            ["#808080", "#000000", "#ffffff", "#00ffff", "#ff00ff", "#123456"]
                .iter()
                .map(|a| Appearance {
                    accent: a.to_string(),
                    ..Default::default()
                }),
        );
        v
    }
    fn inks(t: &Theme) -> [u32; 4] {
        [t.text, t.secondary, t.error, t.accent]
    }
    /// The distance between two hues on the circle.
    fn hue_gap(a: f32, b: f32) -> f32 {
        (a - b).abs().min(1. - (a - b).abs())
    }

    #[test]
    fn the_midpoint_keeps_its_colours() {
        for dark in [false, true] {
            let t = Theme::palette(dark, false, false, &Appearance {
                transparency: 50, intensity: 50, ..Default::default()
            });
            assert_eq!(t.accent, default_accent(dark));
            assert_eq!(t.primary(), if dark { 0xa99aff } else { 0x6852cf });
            assert_eq!(t.primary_hover(), if dark { 0xbfb5ff } else { 0x5941bd });
            // 选中行和悬停都是中性台阶，不再是强调色的色块。
            assert_eq!(
                t.active_row(),
                if dark { mix_rgb(t.surface, WHITE, 0.17) } else { mix_rgb(t.surface, BLACK, 0.14) }
            );
            // The glass other windows share is untouched.
            assert_eq!(t.frost(true), if dark { (0x161524ca, 0x111321d2) } else { (0xf3f2fbd5, 0xe9ecf7de) });
            assert_eq!(t.panel(true), if dark { 0x303043ae } else { 0xffffffac });
            assert_eq!(t.rail(true), if dark { 0x35344c34 } else { 0xffffff49 });
            assert_eq!(t.material, Material::Glass);
            assert!(!t.solid);
            // 壁纸与实时玻璃使用同色相的渐变，但覆盖率不同。
            let (top, bottom) = t.painted();
            for (paint, veil) in [(top, t.veil().0), (bottom, t.veil().1)] {
                assert_eq!(paint >> 8, veil >> 8);
                assert_eq!(paint & 255, alpha(STRENGTH));
                assert_eq!(veil & 255, alpha(VEIL));
                assert!(hue_gap(to_hsl(paint >> 8).0, to_hsl(t.accent).0) < 0.025);
            }
            assert!(luminance(top >> 8) > luminance(bottom >> 8));
        }
    }
    #[test]
    fn glass_contrast_on_light_and_dark_backdrops() {
        for look in looks() {
            for dark in [true, false] {
                for strong in [true, false] {
                    for opaque in [true, false] {
                        let t = Theme::palette(dark, strong, opaque, &look);
                        for enabled in [true, false] {
                            let (a, b) = t.frost(enabled);
                            let mut min = 21.0_f64;
                            for color in [a, b] {
                                let alpha = color & 255;
                                if !enabled || strong || opaque {
                                    assert_eq!(alpha, 255);
                                }
                                for behind in [BLACK, WHITE] {
                                    let mixed = over(color, behind);
                                    for ink in inks(&t) {
                                        min = min.min(ratio(ink, mixed));
                                    }
                                }
                            }
                            assert!(
                                min >= 4.5,
                                "accent={} dark={dark} strong={strong} opaque={opaque} contrast={min:.2}",
                                look.accent
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn live_glass_keeps_every_ink_readable_on_black_grey_and_white() {
        for look in looks() {
            for dark in [true, false] {
                let t = Theme::palette(dark, false, false, &look);
                assert_eq!(t.material, Material::Glass);
                let mut worst = (21.0_f64, 0u32, 0u32);
                for group in t.glass_backdrops() {
                    for ink in inks(&t) {
                        let r = ratio(ink, group);
                        if r < worst.0 {
                            worst = (r, ink, group);
                        }
                    }
                }
                assert!(
                    worst.0 >= 4.5,
                    "accent={} dark={dark} contrast={:.2} ink={:06x} on={:06x}",
                    look.accent,
                    worst.0,
                    worst.1,
                    worst.2
                );
            }
        }
    }
    #[test]
    fn a_painted_backdrop_keeps_every_ink_readable() {
        // 显式壁纸与实时合成失败时的壁纸回退使用不同的面板覆盖率。
        for look in looks().into_iter().flat_map(|look| {
            [Appearance { background: "wallpaper".into(), ..look.clone() }, look]
        }) {
            for dark in [true, false] {
                let t = Theme::palette(dark, false, false, &look);
                assert!(!t.solid);
                let (floor, ceil) = t.backdrop_span();
                assert!(floor < ceil, "accent={} span={floor:.3}..{ceil:.3}", look.accent);
                let mut worst = (21.0_f64, 0u32, 0u32, 0u32);
                for behind in [BLACK, WHITE, 0x808080, 0xff0000, 0x00ff00, 0x0000ff] {
                    let settled = t.settle(behind);
                    for layer in [t.painted().0, t.painted().1] {
                        let frost = over(layer, settled);
                        for group in [frost, over(t.frosted_panel(true), frost), over(t.frosted_rail(), frost)] {
                            for ink in inks(&t) {
                                let r = ratio(ink, group);
                                if r < worst.0 {
                                    worst = (r, ink, group, behind);
                                }
                            }
                        }
                    }
                }
                assert!(
                    worst.0 >= 4.5,
                    "accent={} dark={dark} contrast={:.2} ink={:06x} on={:06x} behind={:06x}",
                    look.accent,
                    worst.0,
                    worst.1,
                    worst.2,
                    worst.3
                );
                // A backdrop that already fits is left alone.
                assert_eq!(t.settle(if dark { BLACK } else { WHITE }), if dark { BLACK } else { WHITE });
            }
        }
    }
    #[test]
    fn the_accent_colours_every_background() {
        for dark in [true, false] {
            let built_in = Theme::palette(dark, false, false, &Appearance::default());
            for name in ACCENTS.iter().filter(|a| !a.is_empty() && **a != "windows") {
                let look = Appearance {
                    accent: name.to_string(),
                    ..Default::default()
                };
                let glass = Theme::palette(dark, false, false, &look);
                assert_ne!(glass.painted(), built_in.painted(), "{name} left the glass alone");
                assert_ne!(glass.veil(), built_in.veil(), "{name} left the glass alone");
                let wallpaper = Theme::palette(
                    dark,
                    false,
                    false,
                    &Appearance {
                        background: "wallpaper".into(),
                        ..look.clone()
                    },
                );
                assert_eq!(wallpaper.material, Material::Wallpaper);
                assert_eq!(wallpaper.painted(), glass.painted());
                let solid = Theme::palette(
                    dark,
                    false,
                    false,
                    &Appearance {
                        background: "solid".into(),
                        ..look.clone()
                    },
                );
                assert!(solid.solid);
                assert_eq!(solid.material, Material::Solid);
                assert_ne!(solid.chrome, built_in.chrome, "{name} left the solid canvas alone");
                // The canvas and the glass keep the hue the accent was chosen for.
                // 八位色深下，极淡的浅色只剩五六个色阶，色相本身就有几度量化误差。
                let (want, saturation, _) = to_hsl(parse_hex(name).unwrap());
                assert!(saturation > 0.1);
                let slack = if dark { 0.02 } else { 0.08 };
                assert!(hue_gap(to_hsl(solid.surface).0, want) < slack, "{name} lost its hue");
                assert!(hue_gap(to_hsl(glass.veil().0 >> 8).0, want) < slack, "{name} lost its hue");
                assert!(
                    hue_gap(to_hsl(wallpaper.painted().0 >> 8).0, want) < slack,
                    "{name} lost its hue"
                );
            }
        }
    }
    #[test]
    fn the_accent_stays_off_the_large_surfaces() {
        for look in looks() {
            for dark in [false, true] {
                let t = Theme::palette(dark, false, false, &look);
                // 画布、悬停和选中行只是极淡的倾向：色阶差很小，色相还在。
                for c in [t.surface, t.chrome, t.hover, t.active_row()] {
                    let spread = chan(c, 16).max(chan(c, 8)).max(chan(c, 0))
                        - chan(c, 16).min(chan(c, 8)).min(chan(c, 0));
                    assert!(spread <= 26, "accent={} {:06x} spread={spread}", look.accent, c);
                }
            }
        }
    }
    #[test]
    fn a_grey_accent_produces_a_neutral_gradient() {
        for dark in [false, true] {
            for grey in ["#808080", "#000000", "#ffffff"] {
                let t = Theme::palette(
                    dark,
                    false,
                    false,
                    &Appearance {
                        accent: grey.into(),
                        ..Default::default()
                    },
                );
                assert_ne!(t.painted().0, t.painted().1);
                for c in [t.chrome, t.painted().0 >> 8, t.painted().1 >> 8, t.icons.accent] {
                    assert_eq!(to_hsl(c).1, 0., "{grey}");
                }
            }
        }
    }
    fn composite_ends(t: Theme, behind: u32) -> [u32; 2] {
        if t.material == Material::Glass {
            t.glass_layers().map(|(under, veil)| over(veil, over(under, behind)))
        } else {
            [t.painted().0, t.painted().1].map(|layer| over(layer, t.settle(behind)))
        }
    }
    #[test]
    fn midpoint_light_panels_stand_out_on_white() {
        for mut look in looks() {
            look.transparency = 50;
            look.intensity = 50;
            for material in ["glass", "wallpaper"] {
                look.background = material.into();
                let t = Theme::palette(false, false, false, &look);
                for base in composite_ends(t, WHITE) {
                    let panel = over(t.frosted_panel(material == "wallpaper"), base);
                    let rail = over(t.frosted_rail(), base);
                    assert!(luminance(rail) < luminance(base) && luminance(base) < luminance(panel));
                    assert!(ratio(panel, base) >= 1.10, "{material} {panel:06x} on {base:06x}");
                    assert!((1..255).contains(&(t.frosted_panel(material == "wallpaper") & 255)));
                    for ink in inks(&t) {
                        assert!(least(ink, &[base, panel, rail]) >= 4.5);
                    }
                }
            }
        }
    }
    #[test]
    fn settings_panel_is_readable_and_respects_opacity() {
        for look in looks() {
            for dark in [false, true] {
                for strong in [false, true] {
                    for opaque in [false, true] {
                        let t = Theme::palette(dark, strong, opaque, &look);
                        let mut min = 21f64;
                        for glass in [false, true] {
                            let panel = t.panel(glass);
                            assert_eq!(panel & 255 == 255, !glass || t.solid);
                            let (a, b) = t.frost(glass);
                            for backdrop in [0, 0xffffff] {
                                for layer in [a, b] {
                                    let bg = over(panel, over(layer, backdrop));
                                    for ink in inks(&t) {
                                        min = min.min(ratio(ink, bg));
                                    }
                                }
                            }
                        }
                        assert!(
                            min >= 4.5,
                            "accent={} dark={dark} strong={strong} opaque={opaque} contrast={min:.2}",
                            look.accent
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn controls_meet_contrast_and_solid_mode_has_no_translucent_rail() {
        for look in looks() {
            for dark in [false, true] {
                for high in [false, true] {
                    let t = Theme::palette(dark, high, false, &look);
                    for fill in [t.primary(), t.primary_hover()] {
                        assert!(
                            ratio(fill, t.on_accent) >= 4.5,
                            "accent={} fill={fill:06x} on={:06x}",
                            look.accent,
                            t.on_accent
                        );
                    }
                    let ink = if high { t.on_accent } else { t.accent };
                    assert!(ratio(t.active_row(), ink) >= 4.5, "accent={}", look.accent);
                    assert_eq!(t.rail(false) & 255, 255);
                    assert_eq!(t.rail(true) & 255 == 255, high);
                    assert_eq!(Theme::palette(dark, high, true, &look).rail(true) & 255, 255);
                }
            }
        }
    }
    #[test]
    fn readability() {
        for look in looks() {
            for dark in [false, true] {
                for strong in [false, true] {
                    for opaque in [false, true] {
                        let t = Theme::palette(dark, strong, opaque, &look);
                        assert_eq!(t.solid, strong || opaque);
                        let mut min = ratio(t.accent, t.on_accent);
                        for bg in [t.chrome, t.surface, t.hover] {
                            for fg in inks(&t) {
                                min = min.min(ratio(fg, bg));
                            }
                        }
                        assert!(
                            min >= if strong { 7. } else { 4.5 },
                            "accent={} dark={dark} strong={strong} opaque={opaque} minimum={min:.2}",
                            look.accent
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn hover_reads_on_every_control_and_stays_a_step_below_the_selected_row() {
        for dark in [false, true] {
            for strong in [false, true] {
                let t = Theme::palette(dark, strong, false, &Appearance::default());
                let mut bases = vec![t.surface, t.chrome, t.active_row()];
                if strong {
                    bases.push(t.accent);
                }
                for base in bases {
                    let lifted = t.lifted(base) >> 8;
                    assert!(
                        ratio(lifted, base) >= 1.10,
                        "dark={dark} strong={strong} base={base:06x} hover={lifted:06x}"
                    );
                }
                if !strong {
                    assert!(
                        ratio(t.active_row(), t.hover) >= 1.10,
                        "dark={dark} hover and the selected row are too close"
                    );
                }
            }
        }
    }
    #[test]
    fn a_chosen_accent_keeps_its_hue_and_never_falls_back_to_the_default() {
        for look in looks() {
            for dark in [false, true] {
                let t = Theme::palette(dark, false, false, &look);
                if look.accent.is_empty() || look.accent == "windows" {
                    continue;
                }
                assert_ne!(t.accent, default_accent(dark), "accent={}", look.accent);
                let chosen = parse_hex(&look.accent).unwrap();
                let (r, g, b) = (chan(t.icons.accent, 16), chan(t.icons.accent, 8), chan(t.icons.accent, 0));
                let (cr, cg, cb) = (chan(chosen, 16), chan(chosen, 8), chan(chosen, 0));
                // Fitting only moves the colour one way, so a grey choice stays
                // grey and a coloured one keeps its channel order.
                let moved = |x: u32, y: u32| if dark { x >= y } else { x <= y };
                assert!(
                    moved(r, cr) && moved(g, cg) && moved(b, cb),
                    "accent={} moved the wrong way",
                    look.accent
                );
                assert_eq!(r == g && g == b, cr == cg && cg == cb, "accent={}", look.accent);
                // The offered colours keep a visible saturation; the extremes
                // outside the palette may have to give most of it up.
                let spread = r.max(g).max(b) - r.min(g).min(b);
                if ACCENTS.contains(&look.accent.as_str()) {
                    assert!(spread > 24, "accent={} lost its colour", look.accent);
                }
            }
        }
    }
    #[test]
    fn midpoint_tints_every_material_without_losing_contrast() {
        use crate::config::BACKGROUNDS;
        for dark in [false, true] {
            for material in BACKGROUNDS {
                for name in ACCENTS {
                    let look = Appearance {
                        accent: name.into(), background: material.into(), transparency: 50, intensity: 50,
                        ..Default::default()
                    };
                    let t = Theme::palette(dark, false, false, &look);
                    let target = to_hsl(swatch_for(name, dark)).0;
                    let neutral = if dark { BLACK } else { WHITE };
                    let (base, panel, rail) = match t.material {
                        Material::Solid => (t.chrome, t.panel(false) >> 8, t.rail(false) >> 8),
                        material => {
                            let base = if material == Material::Glass {
                                over(t.veil().0, over(t.under(), neutral))
                            } else {
                                over(t.painted().0, t.settle(neutral))
                            };
                            (base, over(t.frosted_panel(material == Material::Wallpaper), base), over(t.frosted_rail(), base))
                        }
                    };
                    let label = format!("{material} dark={dark} accent={name}");
                    if to_hsl(swatch_for(name, dark)).1 >= 0.08 {
                        for surface in [base, panel, rail, t.surface, t.line] {
                            assert!(hue_gap(to_hsl(surface).0, target) < 0.045,
                                "{label}: lost hue on {surface:06x}");
                        }
                    }
                    assert!(ratio(base, panel) >= 1.10, "{label}: {base:06x} vs {panel:06x}");
                    let (close, icon) = t.close_colors();
                    assert!(ratio(close, icon) >= 4.5, "{label}: close button");
                    for ink in inks(&t) {
                        assert!(least(ink, &[base, panel, rail, t.surface, t.chrome]) >= 4.5,
                            "{label}: ink {ink:06x}");
                    }
                }
            }
        }
    }
    #[test]
    fn transparency_off_and_high_contrast_are_opaque_for_every_look() {
        for dark in [false, true] {
            for material in crate::config::BACKGROUNDS {
                for name in ACCENTS {
                    let look = Appearance {
                        accent: name.into(), background: material.into(), ..Default::default()
                    };
                    for strong in [false, true] {
                        let t = Theme::palette(dark, strong, !strong, &look);
                        assert_eq!(t.material, Material::Solid);
                        for c in [t.under(), t.veil().0, t.veil().1, t.painted().0, t.painted().1,
                                  t.frosted_panel(false), t.frosted_panel(true), t.frosted_rail(), t.rail(false), t.panel(false)] {
                            assert_eq!(c & 255, 255);
                        }
                        if strong {
                            assert_eq!(t.close_colors(), (t.accent, t.on_accent));
                            assert_eq!(t.surface, if dark { BLACK } else { WHITE });
                            assert_eq!(t.chrome, t.surface);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn automatic_theme_tracks_system_and_manual_choices_stay_fixed() {
        for system in [false, true] {
            for mode in crate::config::THEME_MODES {
                let dark = Theme::resolve_dark(mode, || system);
                assert_eq!(dark, mode == "dark" || (mode == "auto" && system));
            }
        }
    }
    #[test]
    fn wallpaper_cache_reuses_matching_tints_only() {
        let select = |dark, name: &str| Theme::palette(dark, false, false, &Appearance {
            background: "wallpaper".into(), accent: name.into(), ..Default::default()
        });
        let blue = select(false, "#7aa2f7");
        assert!(blue.same_wallpaper_as(&select(false, "#7aa2f7")));
        assert!(!blue.same_wallpaper_as(&select(true, "#7aa2f7")));
        assert!(!blue.same_wallpaper_as(&select(false, "#fb923c")));
    }
    #[test]
    fn levels_preserve_contrast_for_presets_and_custom_colours() {
        for dark in [false, true] {
            for background in crate::config::BACKGROUNDS {
                for base in looks() {
                    for transparency in 0..=100 {
                        for intensity in [0, 20, 50, 100] {
                            let look = Appearance { transparency, intensity, background: background.into(), ..base.clone() };
                            let t = Theme::palette(dark, false, false, &look);
                            let mut bgs = vec![t.surface, t.chrome, t.hover];
                            if !t.solid { bgs.extend(t.painted_backdrops()); }
                            if t.material == Material::Glass { bgs.extend(t.glass_backdrops()); }
                            for ink in inks(&t) {
                                let worst = least(ink, &bgs);
                                assert!(worst >= 4.5, "{look:?} dark={dark} ink={ink:06x} contrast={worst:.3}");
                            }
                            if intensity == 0 {
                                assert_eq!(chan(t.chrome, 16), chan(t.chrome, 0));
                                assert_eq!(chan(t.chrome, 8), chan(t.chrome, 0));
                            }
                            if transparency == 0 || t.solid {
                                assert_eq!(t.under() & 255, 255);
                                assert_eq!(t.painted().0 & 255, 255);
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn toolbar_labels_keep_contrast_throughout_the_slider() {
        for dark in [false, true] {
            for background in crate::config::BACKGROUNDS {
                for (base, transparency) in looks().into_iter().flat_map(|base| {
                    (0..=100).map(move |percent| (base.clone(), percent))
                }) {
                    let look = Appearance { transparency, intensity: 100, background: background.into(), ..base };
                    let t = Theme::palette(dark, false, false, &look);
                    let mut bgs = vec![t.chrome];
                    if !t.solid { bgs.extend(t.painted_backdrops().into_iter().step_by(3)); }
                    if t.material == Material::Glass { bgs.extend(t.glass_backdrops().into_iter().step_by(3)); }
                    for bg in bgs {
                        let base = over(t.toolbar_scrim(), bg);
                        for hover in [false, true] {
                            let body = if hover { over(t.overlay(), base) } else { base };
                            let contrast = ratio(t.toolbar_ink(hover), body);
                            assert!(contrast >= 7., "{look:?} dark={dark} hover={hover} bg={bg:06x} contrast={contrast:.2}");
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn panel_peak_matches_the_previous_window_after_all_layers() {
        let transmission = |c: u32| (255 - (c & 255)) as f32 / 255.;
        for dark in [false, true] {
            let normal = if dark { 0.75 } else { 0.80 };
            let old = transmission(alpha(1. - (1. - normal) * 1.55)) * transmission(alpha(0.24));
            let wallpaper = transmission(alpha(1. - (1. - 0.55) * 2.));
            for background in ["glass", "wallpaper"] {
                let mut previous = [0.; 4];
                for transparency in 0..=100 {
                    let look = Appearance { transparency, background: background.into(), ..Default::default() };
                    let t = Theme::palette(dark, false, false, &look);
                    let main = transmission(t.under()) * transmission(t.veil().0);
                    let panel = main * transmission(t.frosted_panel(false));
                    let paint = transmission(t.painted().0);
                    let card = paint * transmission(t.frosted_panel(true));
                    let current = [main, panel, paint, card];
                    for (a, b) in previous.into_iter().zip(current) { assert!(a <= b); }
                    previous = current;
                    if transparency == 50 {
                        assert_eq!(t.under() & 255, alpha(normal));
                        assert_eq!(t.frosted_panel(false) & 255, alpha(if dark { 0.70 } else { 0.72 }));
                        let painted = match (background, dark) {
                            ("glass", _) => if dark { 0.70 } else { 0.72 },
                            (_, true) => 0.62,
                            (_, false) => 0.64,
                        };
                        assert_eq!(t.frosted_panel(true) & 255, alpha(painted));
                        assert_eq!(t.has_panel_shadow(true), !dark);
                    }
                    if transparency == 100 {
                        assert!(main > old + 0.08 && paint > wallpaper + 0.05);
                        assert!((panel - old).abs() <= 0.001 && (card - wallpaper).abs() <= 0.002);
                        assert_eq!(t.has_panel_shadow(true), !dark);
                    }
                }
            }
        }
    }
    #[test]
    fn full_glass_preserves_ink_contrast_across_the_hue_wheel() {
        for dark in [false, true] {
            for degree in 0..360 {
                let look = Appearance {
                    accent: format!("#{:06x}", hsl(degree as f32 / 360., 1., 0.5)),
                    transparency: 100, intensity: 100, ..Default::default()
                };
                let t = Theme::palette(dark, false, false, &look);
                let mut bgs = t.glass_backdrops();
                bgs.extend(t.painted_backdrops());
                for ink in inks(&t) {
                    let worst = least(ink, &bgs);
                    assert!(worst >= 4.5, "{degree}° dark={dark} ink={ink:06x} contrast={worst:.3}");
                }
            }
        }
    }
    #[test]
    fn card_fill_tracks_the_actual_backdrop_in_both_columns() {
        for dark in [false, true] {
            for background in crate::config::BACKGROUNDS {
                for transparency in [0, 50, 100] {
                    let look = Appearance { background: background.into(), transparency, ..Default::default() };
                    let t = Theme::palette(dark, false, false, &look);
                    for painted in [false, true] {
                        assert_eq!(t.card(false, painted), (t.surface << 8) | 255);
                        assert_eq!(t.card(true, painted), t.frosted_panel(painted));
                    }
                }
            }
        }
    }
    #[test]
    fn temporary_palette_is_scoped_to_preview_and_restores_the_committed_one() {
        let before = committed();
        let original = appearance();
        for i in 0..=100 {
            let look = Appearance { intensity: i, transparency: 100 - i, accent: "#5b792d".into(), ..original.clone() };
            preview(&look);
            assert_eq!(committed(), before);
            assert_eq!(appearance(), original);
            if !before.strong { assert_eq!(get(), Theme::palette(before.dark, false, before.solid, &look)); }
        }
        assert_eq!(clear_preview(), !before.strong);
        assert_eq!(get(), before);
        assert!(!clear_preview());
    }
    #[test]
    fn icon_inks_match_zero_and_text_is_independent_of_theme_colour() {
        for dark in [false, true] {
            for material in crate::config::BACKGROUNDS {
                for mut look in looks() {
                    look.background = material.into();
                    for intensity in [0, 20, 100] {
                        look.intensity = intensity;
                        look.transparency = 0;
                        let zero = Theme::palette(dark, false, false, &look);
                        assert_eq!(zero.icons, IconInks { normal: zero.text, muted: zero.secondary,
                            error: zero.error, accent: zero.accent });
                        for transparency in 1..=100 {
                            look.transparency = transparency;
                            let t = Theme::palette(dark, false, false, &look);
                            assert_eq!(t.gradient_stops(), zero.gradient_stops());
                            let reference = Theme::palette(dark, false, false, &Appearance {
                                accent: String::new(), ..look.clone()
                            });
                            assert_eq!(t.icons, zero.icons, "{look:?}");
                            assert_eq!([t.text, t.secondary, t.error],
                                [reference.text, reference.secondary, reference.error], "{look:?}");
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn new_defaults_keep_the_gradient_visible_edge_and_base_shadow() {
        for dark in [false, true] {
            for background in ["glass", "wallpaper"] {
                for mut look in looks() {
                    look.background = background.into();
                    assert_eq!((look.transparency, look.intensity), (85, 20));
                    let t = Theme::palette(dark, false, false, &look);
                    assert_eq!(t.has_panel_shadow(true), !dark);
                    let painted = background == "wallpaper";
                    let backdrop = if dark { BLACK } else { WHITE };
                    let ends = composite_ends(t, backdrop);
                    assert_ne!(ends[0], ends[1], "{look:?} dark={dark}");
                    assert_eq!(t.under_tint.0 & 255, t.under_tint.1 & 255);
                    for base in ends {
                        let panel = over(t.card(true, painted), base);
                        let edge = over(t.panel_edge(true), panel);
                        assert!(ratio(edge, base) >= 1.10 || ratio(panel, base) >= 1.10,
                            "{look:?} dark={dark} base={base:06x} panel={panel:06x} edge={edge:06x}");
                        for ink in inks(&t) { assert!(least(ink, &[panel, base]) >= 4.5); }
                    }
                    let (a, b) = t.gradient_stops();
                    assert_ne!(a, b, "{look:?}");
                    assert!(least(t.on_accent, &[a, b]) >= 4.5);
                }
            }
        }
    }
    #[test]
    fn glass_card_shadow_keeps_its_original_strength_at_every_transparency() {
        use gpui::{point, px};
        for background in crate::config::BACKGROUNDS {
            for mut look in looks() {
                look.background = background.into();
                look.transparency = 0;
                let base = panel_shadow(Theme::palette(false, false, false, &look));
                assert!((base.color.a - 26. / 255.).abs() < 1e-6);
                assert_eq!(base.offset, point(px(0.), px(3.)));
                assert_eq!(base.blur_radius, px(10.));
                assert_eq!(base.spread_radius, px(-1.));
                for transparency in 0..=100 {
                    look.transparency = transparency;
                    let t = Theme::palette(false, false, false, &look);
                    assert!(!t.has_panel_shadow(false));
                    assert_eq!(t.has_panel_shadow(true), background != "solid");
                    assert_eq!(panel_shadow(t), base, "{look:?}");
                    for (dark, strong, reduce) in [(true, false, false), (false, true, false), (false, false, true)] {
                        assert!(!Theme::palette(dark, strong, reduce, &look).has_panel_shadow(true));
                    }
                }
            }
        }
    }
    #[test]
    fn sliders_change_separate_properties() {
        let palette = |transparency, intensity| Theme::palette(false, false, false, &Appearance {
            transparency, intensity, accent: "#1166bb".into(), ..Default::default()
        });
        let a = palette(0, 50);
        let b = palette(100, 50);
        let c = palette(100, 100);
        assert_eq!(a.under() >> 8, b.under() >> 8);
        assert!((a.under() & 255) > (b.under() & 255));
        assert_eq!(b.under() & 255, c.under() & 255);
        assert_ne!(b.under() >> 8, c.under() >> 8);
        assert!(!a.same_wallpaper_as(&b));
        assert!(!b.same_wallpaper_as(&c));
    }
    #[test]
    fn unknown_appearance_values_fall_back_to_the_defaults() {
        let odd = Appearance {
            theme: "sepia".into(),
            background: "plasma".into(),
            accent: "#12345".into(),
            ..Default::default()
        };
        assert_eq!(odd.sanitized(), Appearance::default());
        let half = Appearance {
            theme: "dark".into(),
            background: "wallpaper".into(),
            accent: "#7aa2f7".into(),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(half.theme, "dark");
        assert_eq!(half.background, "wallpaper");
        assert_eq!(half.accent, "#7aa2f7");
    }
}
