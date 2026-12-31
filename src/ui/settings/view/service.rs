//! A single native-feeling settings sheet: keyboard and pointer interaction
//! stays here, with a fixed header and actions even on short monitors.
use super::*;
use crate::{config, ui::service_dlg::PROVIDERS};
use EditorAct as E;

impl Settings {
    fn service_field(&self, id: usize, title: &'static str, cx: &mut Context<Self>) -> Div {
        row()
            .gap(px(10.))
            .items_start()
            .child(
                div()
                    .flex_none()
                    .w(px(78.))
                    .pt(px(6.))
                    .text_size(px(13.5))
                    .child(title),
            )
            .child(self.input(id, 0., cx))
    }
    pub(super) fn service_sheet(&self, height: f32, cx: &mut Context<Self>) -> Div {
        let t = get();
        let form = self.form.as_ref().expect("active service sheet");
        let editing = form.index.is_some();
        let ai = form.kind == config::KIND_OPENAI;
        let contact = form.kind == config::KIND_MYMEMORY;
        let testing = form.testing.is_some();
        let header = row()
            .h(px(70.))
            .pl(px(24.))
            .pr(px(15.))
            .gap(px(11.))
            .child(
                row()
                    .size(px(36.))
                    .justify_center()
                    .rounded(px(13.))
                    .bg(rgb(t.active_row()))
                    .text_color(rgb(if t.strong { t.on_accent } else { t.icons.accent }))
                    .child(icon(if editing { "\u{e70f}" } else { "\u{e753}" }, 18.)),
            )
            .child(
                space()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if editing {
                        "编辑翻译服务"
                    } else {
                        "添加翻译服务"
                    }),
            )
            .child(
                self.control(Act::Editor(E::Enabled), true, cx)
                    .h(px(34.))
                    .px(px(7.))
                    .gap(px(8.))
                    .child(secondary().child(if form.enabled {
                        "已启用"
                    } else {
                        "未启用"
                    }))
                    .child(toggle(form.enabled)),
            )
            .child(div().h(px(17.)).w(px(1.)).bg(hair(t)))
            .child(self.button(Act::Editor(E::Close), "\u{e8bb}", "", Style::Quiet, cx));
        let mut tabs = row()
            .h(px(42.))
            .rounded(px(14.))
            .p(px(4.))
            .gap(px(3.))
            .bg(rgb(t.chrome));
        for (i, &(kind, caption)) in PROVIDERS.iter().enumerate() {
            let selected = form.kind == kind;
            let act = Act::Editor(E::Provider(i));
            let tab = self
                .control(act, true, cx)
                .flex_1()
                .h_full()
                .justify_center()
                .rounded(px(10.))
                .text_size(px(13.))
                .whitespace_nowrap()
                .text_color(rgb(t.secondary))
                .when(selected, |v| {
                    v.font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if t.strong { t.on_accent } else { t.text }))
                        .bg(rgb(if t.strong { t.accent } else { t.surface }))
                        .when(!t.strong, |d| d.shadow_sm())
                        .hover(move |b| {
                            b.bg(rgba(t.lifted(if t.strong { t.accent } else { t.surface })))
                        })
                })
                .child(caption);
            tabs = tabs.child(tab);
        }
        let mut fields = col()
            .gap(px(14.))
            .child(self.service_field(SVC_NAME, "服务名称", cx));
        if ai {
            fields = fields
                .child(self.service_field(SVC_URL, "接口地址", cx))
                .child(self.service_field(SVC_KEY, "API Key", cx))
                .child(self.service_field(SVC_MODEL, "模型名称", cx))
                .child(self.service_field(SVC_PROMPT, "提示词", cx));
        } else if contact {
            fields = fields.child(self.service_field(SVC_EMAIL, "联系邮箱", cx));
        }
        let body = div()
            .id("service-fields")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.sheet_scroll)
            .child(
                col()
                    .px(px(24.))
                    .pt(px(4.))
                    .pb(px(6.))
                    .gap(px(20.))
                    .child(tabs)
                    .child(fields),
            );
        let (glyph, color, message) = if testing {
            ("\u{e895}", t.secondary, "正在用示例文本测试连接…".into())
        } else if let Some((ok, message)) = &form.note {
            (
                if *ok { "\u{e73e}" } else { "\u{e7ba}" },
                if *ok { t.text } else { t.error },
                message.clone(),
            )
        } else if ai {
            (
                "\u{e72e}",
                t.secondary,
                "API Key 由 Windows 加密后保存在本机。".into(),
            )
        } else if contact {
            (
                "\u{e946}",
                t.secondary,
                "邮箱可留空。填写后，翻译请求会将其发送给 MyMemory。".into(),
            )
        } else {
            (
                "\u{e946}",
                t.secondary,
                "公共接口无需密钥，使用时可能受请求频率限制。".into(),
            )
        };
        let status = row()
            .h(px(43.))
            .px(px(25.))
            .gap(px(7.))
            .text_color(rgb(color))
            .text_size(px(12.5))
            .child(icon(glyph, 14.).text_color(rgb(match &form.note {
                Some((true, _)) if !testing => t.icons.accent,
                Some((false, _)) if !testing => t.icons.error,
                _ => t.icons.muted,
            })))
            .child(space().child(message));
        let actions = row()
            .h(px(66.))
            .px(px(24.))
            .gap(px(9.))
            .border_t_1()
            .border_color(hair(t))
            .child(self.button(
                Act::Editor(E::Test),
                "\u{e945}",
                if testing {
                    "测试中…"
                } else {
                    "测试连接"
                },
                if testing {
                    Style::Disabled
                } else {
                    Style::Neutral
                },
                cx,
            ))
            .child(space())
            .child(
                self.button(Act::Editor(E::Cancel), "", "取消", Style::Quiet, cx)
                    .min_w(px(68.)),
            )
            .child(self.button(
                Act::Editor(E::Submit),
                "",
                if editing {
                    "确认修改"
                } else {
                    "添加服务"
                },
                Style::Primary,
                cx,
            ));
        let full_height: f32 = if ai {
            526.
        } else if contact {
            342.
        } else {
            294.
        };
        let bg = if t.solid { t.chrome } else { t.surface };
        let sheet = col()
            .w(px(560.))
            .h(px(full_height.min(height - 36.)))
            .rounded(px(22.))
            .bg(rgb(bg))
            .border_1()
            .border_color(if t.strong {
                rgb(t.line)
            } else if t.dark {
                rgba(0xffffff29)
            } else {
                rgba(0xffffffde)
            })
            .when(!t.strong, |d| d.shadow_xl())
            .child(header)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .child(body)
                    .child(scroller(&self.sheet_scroll)),
            )
            .child(status)
            .child(actions);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(if t.strong {
                rgb(t.chrome)
            } else if t.dark {
                rgba(0x00000098)
            } else {
                rgba(t.text << 8 | 0x56)
            })
            .child(sheet)
    }
}
