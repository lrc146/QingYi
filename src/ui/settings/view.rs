//! The rail stays on the backdrop; the content groups sit one tint above it.
//! Fixed title and footer, independently scrollable navigation and page content.
mod history;
mod pages;
mod service;
use super::*;
use crate::{
    config::ACCENTS,
    ui::{
        theme::{self, get, Theme},
        translate::{field, icon},
    },
};
use gpui::{
    canvas, div, fill, point, prelude::*, rgb, rgba, ClickEvent, Div, FontWeight, Stateful,
    WindowControlArea,
};

fn row() -> Div {
    div().flex().items_center().flex_none()
}
fn col() -> Div {
    div().flex().flex_col().flex_none().min_w(px(0.))
}
fn space() -> Div {
    div().flex_1().min_w(px(0.))
}
fn secondary() -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(19.))
        .text_color(rgb(get().secondary))
}
fn hair(t: Theme) -> gpui::Rgba {
    rgba(t.hairline())
}
fn line() -> Div {
    div().w_full().flex_none().h(px(1.)).bg(hair(get()))
}
/// 玻璃面板的水平内边距和圆角；面板里的行按这两个数对齐。
const PANEL_PAD: f32 = 18.;
const PANEL_RADIUS: f32 = 18.;
/// GitHub 标志的路径数据（Simple Icons，CC0）。
const GITHUB_MARK: &str = "M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12";
fn label(title: impl Into<String>, note: impl Into<String>) -> Div {
    let note = note.into();
    col()
        .flex_1()
        .gap(px(2.))
        .child(div().line_height(px(21.)).child(title.into()))
        .when(!note.is_empty(), |d| d.child(secondary().child(note)))
}
fn section(name: impl Into<String>, body: Div) -> Div {
    col()
        .gap(px(8.))
        .child(
            div()
                .ml(px(2.))
                .text_size(px(13.5))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(get().secondary))
                .child(name.into()),
        )
        .child(body)
}
fn setting(label_text: &str, description: &str, control: impl IntoElement) -> Div {
    row()
        .min_h(px(if description.is_empty() { 52. } else { 64. }))
        .py(px(9.))
        .gap(px(14.))
        .child(label(label_text, description))
        .child(control)
}
fn toggle(on: bool) -> Div {
    let t = get();
    row()
        .w(px(39.))
        .h(px(22.))
        .p(px(3.))
        .rounded(px(11.))
        .bg(rgb(if t.strong { t.surface } else { t.switch_track() }))
        .when(on, |d| d.bg(t.gradient(105.)))
        .when(t.strong, |d| d.border_1().border_color(rgb(t.text)))
        .when(on, |d| d.justify_end())
        .child(
            div()
                .size(px(if t.strong { 14. } else { 16. }))
                .rounded_full()
                .bg(rgb(if on {
                    t.on_accent
                } else if t.strong {
                    t.text
                } else {
                    0xffffff
                }))
                .when(!t.strong, |d| d.shadow_sm()),
        )
}
impl Settings {
    fn prepare_mark(&mut self, w: &mut Window, t: Theme) {
        if self.brand.as_ref().is_some_and(|(accent, _)| *accent == t.icons.accent) && !t.strong { return; }
        if let Some((_, old)) = self.brand.take() { let _ = w.drop_image(old); }
        if t.strong { return; }
        // 品牌图跟随强调色：左上角提亮、右下角压暗，笔画用能在底色上读清的墨色。
        let mix = |a: u32, b: u32, k: f32| {
            let chan = |s: u32| {
                let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32);
                (x + (y - x) * k).round() as u32
            };
            chan(16) << 16 | chan(8) << 8 | chan(0)
        };
        let top = mix(t.icons.accent, 0xffffff, 0.16);
        let bottom = mix(t.icons.accent, 0x000000, 0.16);
        let ink = theme::ink_on(t.icons.accent);
        let pixels = crate::app_icon::mark_pixels(96, top, bottom, ink);
        self.brand = (backdrop::Frame { w: 96, h: 96, bgra: pixels }).render().map(|img| (t.icons.accent, img));
    }
    fn mark(&self, edge: f32) -> Div {
        let t = get();
        let base = row().size(px(edge)).justify_center();
        if let Some((_, source)) = &self.brand {
            base.child(gpui::img(source.clone()).size(px(edge)))
        } else {
            base.rounded(px(edge * 0.25)).bg(rgb(t.icons.accent)).text_color(rgb(t.on_accent))
                .text_size(px(edge * 0.56)).line_height(px(edge)).child("译")
        }
    }
    /// 关于页的 GitHub 图标：按当前图标色生成一份内嵌 SVG，颜色变了才重建。
    fn prepare_repo_icon(&mut self, t: Theme) {
        if self.repo_icon.as_ref().is_some_and(|(color, _)| *color == t.icons.normal) {
            return;
        }
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#{:06x}" d="{GITHUB_MARK}"/></svg>"##,
            t.icons.normal
        );
        self.repo_icon = Some((
            t.icons.normal,
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes())),
        ));
    }
}
fn scroller(scroll: &ScrollHandle) -> impl IntoElement {
    let scroll = scroll.clone();
    canvas(
        |_, _, _| {},
        move |b, _, w, _| {
            let max = f32::from(scroll.max_offset().height);
            if max <= 1. {
                return;
            }
            let extent = f32::from(b.size.height).max(1.);
            let size_y = (extent * extent / (extent + max)).max(24.).min(extent);
            let y = (-f32::from(scroll.offset().y) / max).clamp(0., 1.) * (extent - size_y);
            let r = Bounds::new(
                point(b.origin.x, b.origin.y + px(y)),
                size(b.size.width, px(size_y)),
            );
            let t = get();
            let color = if t.strong {
                rgb(t.text)
            } else {
                rgba((t.secondary << 8) | 100)
            };
            w.paint_quad(fill(r, color).corner_radii(px(2.)));
        },
    )
    .absolute()
    .top(px(4.))
    .bottom(px(4.))
    .right(px(4.))
    .w(px(4.))
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Primary,
    Quiet,
    Neutral,
    Danger,
    Disabled,
}
impl Settings {
    fn panel(&self) -> Div {
        let t = get();
        col()
            .px(px(PANEL_PAD))
            .rounded(px(PANEL_RADIUS))
            .bg(rgba(t.card(self.glass, self.painted)))
            .border_1()
            .border_color(rgba(t.panel_edge(self.glass)))
            .when(t.has_panel_shadow(self.glass), |d| d.shadow(vec![theme::panel_shadow(t)]))
    }
    // A transparent layout marker gives Tab navigation an accurate rectangle
    // even for controls nested inside a section or outside the viewport.
    fn control(&self, a: Act, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = get();
        let rect = Rc::new(Cell::new(Bounds::default()));
        if enabled {
            self.order.borrow_mut().push((a, rect.clone()));
        }
        let focus = self.keyboard == Some(a) && enabled;
        div()
            .id(gpui::SharedString::from(format!("setting-{a:?}")))
            .relative()
            .flex()
            .items_center()
            .flex_none()
            .border_1()
            .border_color(if focus {
                rgb(t.accent)
            } else if t.strong {
                rgb(t.line)
            } else {
                rgba(0)
            })
            .rounded(px(12.))
            .child(
                canvas(move |bounds, _, _| rect.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .when(enabled, |d| {
                d.cursor_pointer()
                    // 没有自己的底色：直接压在玻璃上，用半透明叠色。
                    .hover(move |b| b.bg(rgba(t.overlay())))
                    .active(move |b| b.bg(rgb(t.chrome)))
                    .on_click(cx.listener(move |v, event: &ClickEvent, w, cx| {
                        let action = match a {
                            Act::Record(HistoryAct::Expand(id)) => {
                                Act::Record(v.records.row_click(id, event.click_count() == 2))
                            }
                            _ => a,
                        };
                        v.act(action, w, cx);
                    }))
            })
            .when(!enabled && !t.strong, |d| d.opacity(0.5))
    }
    fn button(
        &self,
        a: Act,
        glyph: &'static str,
        text: &'static str,
        style: Style,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = get();
        let primary = style == Style::Primary;
        let fg = match style {
            Style::Danger => t.error,
            Style::Disabled => t.secondary,
            _ => t.text,
        };
        self.control(a, style != Style::Disabled, cx)
            .justify_center()
            .h(px(if primary { 34. } else { 32. }))
            .gap(px(6.))
            .px(px(if text.is_empty() {
                7.
            } else if primary {
                14.
            } else {
                10.
            }))
            .text_size(px(13.))
            .whitespace_nowrap()
            .text_color(rgb(fg))
            .when(primary, |b| b.font_weight(FontWeight::SEMIBOLD))
            // 按钮一律用中性底：文字不随主题色变化。
            .when(
                matches!(style, Style::Primary | Style::Neutral | Style::Disabled),
                |b| {
                    b.bg(rgb(t.surface))
                        .when(self.keyboard != Some(a), |v| v.border_color(hair(t)))
                        .when(style != Style::Disabled, |v| {
                            v.hover(move |b| b.bg(rgba(t.lifted(t.surface))))
                        })
                },
            )
            .when(!glyph.is_empty(), |b| b.child(icon(glyph, 14.).text_color(rgb(match style {
                Style::Danger => t.icons.error,
                Style::Disabled => t.icons.muted,
                _ => t.icons.normal,
            }))))
            .when(!text.is_empty(), |b| b.child(text))
    }
    /// A row of mutually exclusive choices; the chosen one sits on the surface.
    fn segments(
        &self,
        selected: usize,
        labels: &[&'static str],
        make: impl Fn(usize) -> Act,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = get();
        let mut group = row()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(14.))
            .bg(rgb(t.chrome));
        for (i, name) in labels.iter().enumerate() {
            let on = i == selected;
            let chosen = if t.strong { t.accent } else { t.surface };
            group = group.child(
                self.control(make(i), true, cx)
                    .px(px(11.))
                    .h(px(30.))
                    .rounded(px(11.))
                    .text_size(px(13.))
                    .whitespace_nowrap()
                    .when(on, |d| {
                        d.bg(rgb(chosen))
                            .text_color(rgb(if t.strong { t.on_accent } else { t.text }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(!t.strong, |d| d.shadow_sm())
                            .hover(move |b| b.bg(rgba(t.lifted(chosen))))
                    })
                    .child(*name),
            );
        }
        group
    }
    fn swatch(&self, i: usize, chosen: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = get();
        let color = theme::swatch(ACCENTS[i]);
        let act = Act::Look(Look::Accent(i));
        self.control(act, !t.strong, cx)
            .size(px(36.)).rounded_full().justify_center()
            .when(chosen, |d| d.border_2().border_color(rgb(t.icons.accent)))
            .when(self.keyboard == Some(act), |d| d.border_2().border_color(rgb(t.text)))
            .child(row().size(px(26.)).rounded_full().justify_center().bg(rgb(color))
                .border_1().border_color(hair(t)).text_color(rgb(theme::ink_on(color)))
                .when(chosen, |d| d.child(icon("\u{e73e}", 13.))))
    }
    // 按下时锁定轨道几何。GPUI 在 Windows 上捕获鼠标；跨出轨道也继续预览和结算。
    fn slider_events(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui::{DispatchPhase, MouseButton, MouseMoveEvent, MouseUpEvent};
        let moving = cx.listener(|v, e: &MouseMoveEvent, w, cx| {
            let Some(mut drag) = v.dragging else { return };
            if e.pressed_button != Some(MouseButton::Left) {
                v.cancel_drag();
                cx.notify();
                return;
            }
            let value = drag.which.from_pointer(e.position.x, drag.bounds);
            if value != drag.value {
                drag.value = value;
                v.preview_drag(drag, w, cx);
            }
        });
        let finish = cx.listener(|v, e: &MouseUpEvent, w, cx| {
            if let Some(drag) = v.dragging {
                let value = drag.which.from_pointer(e.position.x, drag.bounds);
                v.set_level(drag.which, value, w, cx);
                cx.stop_propagation();
            }
        });
        canvas(|_, _, _| {}, move |_, _, w, _| {
            w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                if phase == DispatchPhase::Capture { moving(e, w, cx); }
            });
            w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left { finish(e, w, cx); }
            });
        }).absolute().inset_0().size_full()
    }
    fn level(&self, which: Adjustment, look: &Appearance, enabled: bool, cx: &mut Context<Self>) -> Div {
        use gpui::{MouseButton, MouseDownEvent};
        let t = get();
        let value = which.value(look);
        let channel = which.shift();
        let span = if channel.is_some() { 256. } else { 160. };
        let pos = f32::from(value) * span / f32::from(which.max());
        let rect = Rc::new(Cell::new(Bounds::default()));
        let bounds = rect.clone();
        let bar = div().absolute().top(px(12.)).left(px(8.)).w(px(span)).h(px(6.)).rounded_full();
        let bar = if let Some(shift) = channel.filter(|_| !t.strong) {
            let low = theme::swatch(&look.accent) & !(255 << shift);
            let high = low | (255 << shift);
            bar.bg(gpui::linear_gradient(90., gpui::linear_color_stop(rgb(low), 0.),
                gpui::linear_color_stop(rgb(high), 1.))).border_1().border_color(hair(t))
        } else {
            bar.bg(rgb(t.switch_track())).child(div().w(px(pos)).h_full().rounded_full().bg(t.gradient(90.)))
        };
        let track = div().relative().w(px(span + 16.)).h(px(30.)).flex_none()
            .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0().size_full())
            .child(bar)
            .child(div().absolute().top(px(7.)).left(px(pos)).size(px(16.)).rounded_full()
                .bg(rgb(t.surface)).border_2().border_color(rgb(t.accent)).shadow_sm())
            .when(enabled, |d| d.cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    let bounds = rect.get();
                    let value = which.from_pointer(e.position.x, bounds);
                    v.preview_drag(Drag { which, value, bounds }, w, cx);
                    cx.stop_propagation();
                })));
        let text = if channel.is_some() { value.to_string() } else { format!("{value}%") };
        row().gap(px(4.))
            .child(self.control(Act::Step(which, false), enabled && value > 0, cx).size(px(28.)).justify_center().child("−"))
            .child(track)
            .child(self.control(Act::Step(which, true), enabled && value < which.max(), cx).size(px(28.)).justify_center().child("+"))
            .child(div().w(px(44.)).text_right().text_size(px(13.)).child(text))
            .when(!enabled && !t.strong, |d| d.opacity(0.52))
    }
    fn switch(
        &mut self,
        flag: Flag,
        title: &str,
        note: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = *flag.value(&mut self.draft.cfg);
        self.control(Act::Toggle(flag), true, cx)
            // 提示（悬停的灰底和键盘焦点的外圈）顶到玻璃两端，圆角跟玻璃一致；
            // 内容仍从玻璃的内边距开始，所以内边距要扣掉自己那条 1 像素的边框。
            .mx(px(-PANEL_PAD))
            .px(px(PANEL_PAD - 1.))
            .rounded(px(PANEL_RADIUS))
            .py(px(8.))
            .gap(px(16.))
            .min_h(px(if note.is_empty() { 50. } else { 64. }))
            .child(label(title, note))
            .child(toggle(on))
    }
    fn input(&self, i: usize, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = get();
        let active = self.fields.focused() == Some(i);
        let hovered = native::hovered() == Some(i);
        let invalid =
            self.invalid == Some(i) || self.form.as_ref().is_some_and(|f| f.invalid == Some(i));
        let ink = if invalid {
            t.error
        } else if active || self.keyboard == Some(Act::Edit(i)) {
            t.accent
        } else {
            t.line
        };
        // 焦点提示：外圈是强调色，圈内整个是提示色。原生输入框的底色由 field_color 跟着焦点
        // 和悬停走（native::hovered），所以悬停和按下都不改底色——框和文字框在任何状态下
        // 都是同一个颜色。
        let fill = if active || hovered {
            rgba(t.lifted(t.surface))
        } else {
            rgb(t.surface)
        };
        self.control(Act::Edit(i), true, cx)
            .flex_col()
            .items_center()
            .cursor_text()
            .h(px(if i == SVC_PROMPT { 74. } else { 34. }))
            .px(px(9.))
            .pt(px(6.))
            .pb(px(5.))
            .when(width > 0., |b| b.w(px(width)))
            .when(width <= 0., |b| b.flex_1().min_w(px(0.)))
            .bg(fill)
            .border_color(rgb(ink))
            .hover(move |d| d.bg(fill).border_color(rgb(t.accent)))
            .active(move |d| d.bg(fill))
            .on_hover(cx.listener(move |v, inside: &bool, _, cx| {
                if native::set_hover(i, *inside, &v.fields.edits) {
                    cx.notify();
                }
            }))
            .when(i == SEARCH, |d| {
                d.pl(px(32.)).child(
                    icon("\u{e721}", 14.)
                        .absolute()
                        .left(px(10.))
                        .top(px(8.))
                        .text_color(rgb(t.icons.muted)),
                )
            })
            .child(field(self.fields.edits[i]))
    }
    fn picker(&self, p: Picker, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = get();
        let i = p.index(&self.draft.cfg, self.direction);
        let title = p.options().get(i).map(|v| v.0).unwrap_or("选择语言");
        self.control(Act::Choose(p), true, cx)
            .h(px(34.))
            .w(px(if p == Picker::Direction { 212. } else { 164. }))
            .px(px(11.))
            .gap(px(10.))
            .bg(rgb(t.surface))
            .when(self.keyboard != Some(Act::Choose(p)), |d| {
                d.border_color(rgb(t.line))
            })
            .hover(move |d| d.bg(rgba(t.lifted(t.surface))))
            .child(space().truncate().child(title))
            .child(icon("\u{e70d}", 10.).text_color(rgb(t.icons.muted)))
    }
    fn sidebar_card(&self, d: Stateful<Div>, action: Act) -> Stateful<Div> {
        let t = get();
        let fill = t.card(self.glass, self.painted);
        d.bg(rgba(fill))
            .when(self.keyboard != Some(action), |d| d.border_color(rgba(t.panel_edge(self.glass))))
            .when(t.has_panel_shadow(self.glass), |d| d.shadow(vec![theme::panel_shadow(t)]))
            .hover(move |d| d.bg(rgba(fill)).border_color(rgb(t.accent)))
    }
    fn nav_item(&self, page: Page, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = get();
        let active = page == self.page;
        let (a, glyph, name) = (Act::Nav(page), page.icon(), page.title());
        let color = if active && t.strong { t.on_accent } else { t.text };
        let symbol = if !active { t.icons.normal } else if t.strong { t.on_accent } else { t.icons.accent };
        self.control(a, true, cx)
            .h(px(40.))
            .rounded(px(12.))
            .gap(px(10.))
            .pr(px(12.))
            .text_color(rgb(color))
            .text_size(px(14.))
            .when(active, |b| {
                let b = b.font_weight(FontWeight::SEMIBOLD);
                if t.strong {
                    b.bg(rgb(t.accent)).hover(move |d| d.bg(rgb(t.accent)))
                } else {
                    self.sidebar_card(b, a)
                }
            })
            .child(div().w(px(3.)).h(px(17.)).rounded_full().when(active, |d| {
                if t.strong { d.bg(rgb(t.on_accent)) } else { d.bg(t.gradient(180.)) }
            }))
            .child(row().justify_center().w(px(20.)).child(icon(glyph, 16.).text_color(rgb(symbol))))
            .child(space().truncate().child(name))
    }
    fn sidebar(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let t = get();
        let logo = row()
            .h(px(if compact { 59. } else { 70. }))
            .px(px(10.))
            .gap(px(11.))
            .window_control_area(WindowControlArea::Drag)
            .child(self.mark(35.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(19.))
                    .child("轻译"),
            )
            .when(!compact, |d| {
                d.child(
                    secondary()
                        .mt(px(4.))
                        .text_size(px(11.))
                        .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                )
            });
        let shortcut = self.effective[1].clone();
        let stacked = !shortcut.is_empty() && (compact || shortcut.len() > 11);
        let hotkey = div()
            .font_family("Segoe UI")
            .text_size(px(11.5))
            .line_height(px(16.))
            .truncate()
            .child(shortcut.clone());
        let title = div()
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child("输入翻译");
        let run = self
            .control(Act::Input, true, cx)
            .h(px(if stacked { 51. } else { 40. }))
            .px(px(11.))
            .gap(px(9.))
            .rounded(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .map(|d| self.sidebar_card(d, Act::Input))
            .child(
                row()
                    .w(px(19.))
                    .justify_center()
                    .child(icon("\u{e70f}", 16.).text_color(rgb(t.icons.accent))),
            )
            .child(if stacked {
                col().flex_1().child(title).child(hotkey)
            } else {
                row()
                    .min_w(px(0.))
                    .flex_1()
                    .child(title)
                    .child(space())
                    .child(hotkey)
            });
        let group = |name: &'static str| {
            secondary()
                .flex_none()
                .pl(px(14.))
                .pt(px(14.))
                .pb(px(3.))
                .text_size(px(12.))
                .child(name)
        };
        let nav = div()
            .id("main-navigation")
            .track_scroll(&self.nav_scroll)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .gap(px(3.))
            .pb(px(6.))
            .child(group("偏好设置"))
            .child(self.nav_item(Page::General, cx))
            .child(self.nav_item(Page::Look, cx))
            .child(self.nav_item(Page::Keys, cx))
            .child(self.nav_item(Page::Selection, cx))
            .child(group("翻译"))
            .child(self.nav_item(Page::Translation, cx))
            .child(self.nav_item(Page::Services, cx))
            .child(self.nav_item(Page::Terms, cx))
            .child(self.nav_item(Page::History, cx))
            .child(div().my(px(6.)).mx(px(10.)).child(line()))
            .child(self.nav_item(Page::Network, cx));
        col()
            .h_full()
            .w(px(rail_width(compact)))
            // 玻璃卡片必须直接落在与右侧相同的主背景上，避免多叠一层侧栏色。
            .when(!self.glass, |d| d.bg(rgba(t.rail(false))))
            .px(px(12.))
            .pb(px(10.))
            .border_r_1()
            .border_color(hair(t))
            .child(logo)
            .child(run)
            .child(div().h(px(6.)).flex_none())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .relative()
                    .child(nav)
                    .child(scroller(&self.nav_scroll)),
            )
            .child(div().my(px(7.)).mx(px(10.)).child(line()))
            .child(self.nav_item(Page::About, cx))
    }
    fn header(&self, maximized: bool, inset: f32, cx: &mut Context<Self>) -> Div {
        let t = get();
        let caption = |id: &'static str, area: WindowControlArea, code: &'static str| {
            let close = area == WindowControlArea::Close;
            let mut mark = icon(code, 11.).text_color(rgb(t.icons.normal));
            if close && self.close_hovered {
                // 悬停样式里的 text_color 到不了字形：文字颜色在排版阶段就烘进了 run，
                // 而排版阶段还没有命中框、不套用 hover。只能靠状态在基础样式里改色。
                mark = mark.text_color(rgb(t.close_colors().1));
            }
            div()
                .id(id)
                .window_control_area(area)
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .h(px(32.))
                .w(px(40.))
                .rounded(px(10.))
                .hover(move |b| {
                    if close {
                        b.bg(rgb(t.close_colors().0))
                    } else {
                        // 标题栏直接压在窗口的毛玻璃上：用半透明叠色，底下的背景再亮也看得出来。
                        b.bg(rgba(t.overlay()))
                    }
                })
                .child(mark)
        };
        row()
            .h(px(60.))
            .pr(px(8.))
            .child(
                div()
                    .h_full()
                    .flex_1()
                    .flex()
                    .items_center()
                    .pl(px(inset + 2.))
                    .window_control_area(WindowControlArea::Drag)
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.page.title()),
            )
            .child(caption("min", WindowControlArea::Min, "\u{e921}"))
            .child(caption(
                "max",
                WindowControlArea::Max,
                if maximized { "\u{e923}" } else { "\u{e922}" },
            ))
            .child(
                caption("close", WindowControlArea::Close, "\u{e8bb}").on_hover(cx.listener(
                    |v, inside: &bool, _, cx| {
                        v.close_hovered = *inside;
                        cx.notify();
                    },
                )),
            )
    }
    fn footer(&self, inset: f32, cx: &mut Context<Self>) -> Div {
        let t = get();
        let dirty = self.dirty();
        let (error, text) = if self.dragging.is_some() {
            (false, "实时预览中，松开保存 · Esc 取消".to_owned())
        } else { self.notice.clone().unwrap_or_else(|| {
            (
                false,
                if dirty {
                    "已自动保存"
                } else {
                    "关闭后轻译仍在托盘运行"
                }
                .into(),
            )
        }) };
        let icon_code = if error {
            "\u{e7ba}"
        } else if dirty {
            "\u{e70f}"
        } else if self.notice.is_some() {
            "\u{e73e}"
        } else {
            "\u{e946}"
        };
        row()
            .min_h(px(58.))
            .py(px(10.))
            .px(px(inset))
            .gap(px(8.))
            .border_t_1()
            .border_color(hair(t))
            .child(
                row()
                    .min_w(px(0.))
                    .flex_1()
                    .gap(px(7.))
                    .text_size(px(12.))
                    .text_color(rgb(if error { t.error } else { t.secondary }))
                    .child(icon(icon_code, 13.).text_color(rgb(if error { t.icons.error } else { t.icons.muted })))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .line_height(px(18.))
                            .child(text),
                    ),
            )
            .when(dirty, |d| {
                d.child(self.button(Act::Revert, "\u{e7a7}", "撤销本次", Style::Neutral, cx))
            })
    }
}
const CONTENT_MAX: f32 = 828.;
fn rail_width(compact: bool) -> f32 {
    if compact {
        172.
    } else {
        210.
    }
}
fn page_inset(width: f32, compact: bool) -> f32 {
    ((width - rail_width(compact) - CONTENT_MAX) / 2.).max(if compact { 18. } else { 24. })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn appearance_controls_fit_the_narrowest_panel() {
        let inner = 688. - rail_width(true) - 2. * page_inset(688., true) - 2. * (PANEL_PAD + 1.);
        assert!(36. * ACCENTS.len() as f32 + 4. * (ACCENTS.len() - 1) as f32 <= inner);
        assert!(28. * 2. + 272. + 3. * 4. + 44. + 14. + 28. <= inner);
    }
    #[test]
    fn layout_keeps_header_and_footer_aligned_with_settings() {
        for width in [688., 804., 805., 900., 1440., 2560.] {
            let compact = width < 805.;
            let available = width - rail_width(compact) - 2. * page_inset(width, compact);
            assert!((480. ..=CONTENT_MAX).contains(&available));
        }
    }
}
impl Render for Settings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = get();
        self.prepare_mark(w, t);
        self.prepare_repo_icon(t);
        // 在含有壁纸的首帧中预约交接。快速切回玻璃时旧回调不能关掉新模糊层。
        if self.backdrop.as_mut().is_some_and(|pic| std::mem::take(&mut pic.handoff)) {
            cx.on_next_frame(w, |v, _, _| {
                if backdrop::can_finish_handoff(v.painted, theme::get().material) {
                    backdrop::attach(v.h, native::CORNER, false);
                }
            });
        }
        let (top, bottom) = if self.painted {
            t.painted()
        } else if self.glass {
            t.veil()
        } else {
            t.frost(false)
        };
        self.order.borrow_mut().clear();
        let width = f32::from(w.viewport_size().width);
        let compact = width < 805.;
        let inset = page_inset(width, compact);
        // 窗口把整个矩形铺满，高光由衬底画在窗口外面那一圈。
        let radius = if w.is_maximized() { 0. } else { native::CORNER as f32 };
        let rail = self
            .sidebar(compact, cx)
            .rounded_tl(px(radius))
            .rounded_bl(px(radius));
        let tools = (self.page == Page::History).then(|| self.history_tools(inset, cx));
        let page = match self.page {
            Page::General => self.general(cx),
            Page::Look => self.look(cx),
            Page::Keys => self.keys(cx),
            Page::Translation => self.translation(cx),
            Page::Selection => self.selection(cx),
            Page::Services => self.services(cx),
            Page::Terms => self.terms(cx),
            Page::History => self.history(cx),
            Page::Network => self.network(cx),
            Page::About => self.about(cx),
        };
        let content = div()
            .id(("preferences", self.page as usize))
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(inset))
            .pt(px(7.))
            .pb(px(22.))
            .child(page.w_full().max_w(px(CONTENT_MAX)));
        let right = div()
            .flex()
            .flex_col()
            .h_full()
            .flex_1()
            .min_w(px(0.))
            .child(self.header(w.is_maximized(), inset, cx))
            .children(tools)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .child(content)
                    .child(scroller(&self.scroll)),
            )
            .child(if self.page == Page::History && !self.dirty() {
                self.history_footer(inset)
            } else {
                self.footer(inset, cx)
            });
        let sheet = if self.editing_service() {
            // The background remains visible but cannot receive Tab or pointer actions.
            self.order.borrow_mut().clear();
            Some(self.service_sheet(f32::from(w.viewport_size().height), cx))
        } else {
            None
        };
        div()
            .relative()
            .size_full()
            .when(self.page == Page::Look, |d| d.child(self.slider_events(cx)))
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .text_color(rgb(t.text))
                    .font_family("Microsoft YaHei UI")
                    .text_size(px(14.))
                    .line_height(px(21.))
                    .children(self.backdrop.as_mut().map(|wallpaper| {
                        gpui::img(wallpaper.display(self.h, t, w))
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(gpui::ObjectFit::Fill)
                            .rounded(px(radius))
                    }))
                    .children((self.glass && !self.painted).then(|| {
                        // The blur below carries no tint of its own, so the accent tints
                        // it here, under the veil.
                        div().absolute().inset_0().rounded(px(radius)).bg(t.under_gradient())
                    }))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(radius))
                            .bg(gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(rgba(top), 0.),
                                gpui::linear_color_stop(rgba(bottom), 1.),
                            )),
                    )
                    .child(rail)
                    .child(right)
                    .children(sheet),
            )
    }
}
