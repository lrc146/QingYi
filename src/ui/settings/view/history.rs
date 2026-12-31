//! History is a real navigation page. The search field and destructive-action
//! confirmation remain visible while the records scroll, even in a short window.
use super::*;
use crate::{history::Entry, lang, util::local_time};
use HistoryAct as H;

fn day_label(date: &str, today: &str) -> String {
    if date == today {
        return "今天".into();
    }
    if date.is_empty() {
        return "更早的记录".into();
    }
    let parts: Vec<_> = date.split('-').collect();
    if let [y, m, d] = parts.as_slice() {
        if let (Ok(m), Ok(d)) = (m.parse::<u8>(), d.parse::<u8>()) {
            return format!("{y} 年 {m} 月 {d} 日");
        }
    }
    date.to_string()
}
fn caption(text: &str) -> Div {
    secondary().text_size(px(12.)).child(text.to_owned())
}
impl Settings {
    pub(super) fn history_tools(&self, inset: f32, cx: &mut Context<Self>) -> Div {
        let data = &self.records.data;
        let querying = !self.records.query.is_empty();
        let mut bar = row()
            .gap(px(8.))
            .child(self.input(SEARCH, 0., cx))
            .when(querying, |bar| {
                bar.child(self.button(Act::Record(H::Reset), "\u{e8bb}", "", Style::Quiet, cx))
            })
            .child(
                secondary()
                    .ml(px(5.))
                    .whitespace_nowrap()
                    .child(if querying {
                        format!("找到 {} 条", data.matched)
                    } else {
                        format!("共 {} 条", data.total)
                    }),
            );
        if data.total > 0 {
            bar = bar.child(self.button(
                Act::Record(H::Clear),
                "\u{e74d}",
                "清空全部",
                Style::Danger,
                cx,
            ));
        }
        let mut tools = col().px(px(inset)).pb(px(9.)).gap(px(8.)).child(bar);
        if let Some(pending) = self.records.pending {
            let (question, verb) = match pending {
                Pending::Clear(_) => (
                    format!("清空全部 {} 条记录？此操作无法撤销。", data.total),
                    "确认清空",
                ),
                Pending::Delete(id) => {
                    let preview = data
                        .get(id)
                        .map(|e| one_line(&e.source, 24))
                        .unwrap_or_default();
                    (format!("删除“{preview}”这条记录？"), "确认删除")
                }
            };
            tools = tools.child(
                row()
                    .gap(px(6.))
                    .py(px(5.))
                    .px(px(10.))
                    .rounded(px(14.))
                    .bg(rgba(if self.glass {
                        get().frosted_panel(self.painted)
                    } else {
                        get().panel(false)
                    }))
                    .child(
                        space()
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .child(question),
                    )
                    .child(self.button(Act::Record(H::Cancel), "", "取消", Style::Neutral, cx))
                    .child(self.button(Act::Record(H::Confirm), "", verb, Style::Danger, cx)),
            );
        } else if data.last() > 0 {
            let page = data.page;
            tools = tools.child(
                row()
                    .gap(px(7.))
                    .child(space())
                    .child(self.button(
                        Act::Record(H::Page(page.saturating_sub(1))),
                        "\u{e76b}",
                        "上一页",
                        if page == 0 {
                            Style::Disabled
                        } else {
                            Style::Quiet
                        },
                        cx,
                    ))
                    .child(secondary().child(format!("{} / {}", page + 1, data.last() + 1)))
                    .child(self.button(
                        Act::Record(H::Page(page + 1)),
                        "\u{e76c}",
                        "下一页",
                        if page == data.last() {
                            Style::Disabled
                        } else {
                            Style::Quiet
                        },
                        cx,
                    )),
            );
        }
        tools
    }
    pub(super) fn history_footer(&self, inset: f32) -> Div {
        let t = get();
        let (error, text) = self.notice.clone().unwrap_or_else(|| {
            (
                false,
                if self.records.data.total > 0 {
                    "单击展开详情，双击重新翻译"
                } else {
                    "历史记录仅保存在本机"
                }
                .to_string(),
            )
        });
        let glyph = if error {
            "\u{e7ba}"
        } else if self.notice.is_some() {
            "\u{e73e}"
        } else {
            "\u{e946}"
        };
        row()
            .h(px(49.))
            .px(px(inset))
            .gap(px(7.))
            .border_t_1()
            .border_color(hair(t))
            .text_size(px(12.))
            .text_color(rgb(if error { t.error } else { t.secondary }))
            .child(icon(glyph, 13.).text_color(rgb(if error { t.icons.error } else { t.icons.muted })))
            .child(space().truncate().child(text))
            .child("Ctrl + F  搜索")
    }
    pub(super) fn history(&self, cx: &mut Context<Self>) -> Div {
        let data = &self.records.data;
        let t = get();
        if data.rows.is_empty() {
            let (glyph, title, note) = if data.total > 0 {
                (
                    "\u{e721}",
                    "没有匹配的记录",
                    "试试其他关键词，或清除搜索内容。",
                )
            } else if !app::shared().cfg.translation.history {
                (
                    "\u{e81c}",
                    "未开启历史记录",
                    "在“常规设置”中开启“记录翻译历史”后，新翻译会显示在这里。",
                )
            } else {
                (
                    "\u{e81c}",
                    "暂无翻译记录",
                    "完成翻译后，原文和译文会按时间显示在这里。",
                )
            };
            return col()
                .min_h(px(202.))
                .justify_center()
                .items_center()
                .gap(px(7.))
                .child(icon(glyph, 32.).mb(px(6.)).text_color(rgb(t.icons.muted)))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(secondary().child(note));
        }
        let now = local_time();
        let today = now.split_whitespace().next().unwrap_or("");
        let mut body = col().gap(px(19.));
        for group in data
            .rows
            .chunk_by(|a, b| a.time.split_whitespace().next() == b.time.split_whitespace().next())
        {
            let day = group[0].time.split_whitespace().next().unwrap_or("");
            let mut list = self.panel().px(px(13.));
            for (n, entry) in group.iter().enumerate() {
                if n > 0 {
                    list = list.child(line());
                }
                list = list.child(self.history_row(entry, cx));
            }
            body = body.child(section(day_label(day, today), list));
        }
        body
    }
    fn history_row(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let t = get();
        let id = e.id;
        let expanded = self.records.expanded.contains(&id);
        let first = e.first_result();
        let clock = e
            .time
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.get(..5))
            .unwrap_or("");
        let preview = first
            .map(|i| one_line(&e.results[i].1, 100))
            .unwrap_or_else(|| "没有成功的译文".into());
        let text = col()
            .flex_1()
            .gap(px(3.))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(one_line(&e.source, 100)),
            )
            .child(secondary().text_size(px(13.)).truncate().child(preview));
        let summary = self
            .control(Act::Record(H::Expand(id)), true, cx)
            .flex_1()
            .min_w(px(0.))
            .min_h(px(64.))
            .px(px(9.))
            .gap(px(12.))
            .child(
                col()
                    .w(px(47.))
                    .gap(px(3.))
                    .child(
                        div()
                            .font_family("Segoe UI")
                            .text_size(px(13.))
                            .text_color(rgb(t.secondary))
                            .child(clock.to_string()),
                    )
                    .child(caption(&e.kind).truncate()),
            )
            .child(text)
            .child(
                icon(if expanded { "\u{e70e}" } else { "\u{e70d}" }, 11.)
                    .text_color(rgb(t.icons.muted)),
            );
        let mut head = row().gap(px(6.)).child(summary);
        if let Some(i) = first {
            head = head.child(self.button(
                Act::Record(H::Copy(id, Some(i))),
                "\u{e8c8}",
                "复制译文",
                Style::Quiet,
                cx,
            ));
        }
        let mut item = col().py(px(5.)).child(head);
        if !expanded {
            return item;
        }
        let direction = format!("{} → {}", lang::label(&e.from), lang::label(&e.to));
        let mut detail = col()
            .mx(px(10.))
            .pb(px(7.))
            .gap(px(5.))
            .child(line())
            .child(
                row()
                    .pt(px(4.))
                    .child(secondary().child(format!("原文  ·  {direction}")))
                    .child(space())
                    .child(self.button(
                        Act::Record(H::Copy(id, None)),
                        "\u{e8c8}",
                        "复制原文",
                        Style::Quiet,
                        cx,
                    )),
            )
            .child(div().w_full().line_height(px(23.)).child(e.source.clone()));
        for (i, (service, output)) in e.results.iter().enumerate() {
            let valid = !output.trim().is_empty();
            let name = if service.is_empty() {
                "译文"
            } else {
                service.as_str()
            };
            let mut meta = row().min_h(px(28.)).pt(px(4.)).child(
                space()
                    .text_size(px(13.))
                    .text_color(rgb(t.text))
                    .truncate()
                    .child(name.to_string()),
            );
            if valid && Some(i) != first {
                meta = meta.child(self.button(
                    Act::Record(H::Copy(id, Some(i))),
                    "\u{e8c8}",
                    "复制译文",
                    Style::Quiet,
                    cx,
                ));
            }
            detail = detail.child(meta).child(if valid {
                div().w_full().line_height(px(23.)).child(output.clone())
            } else {
                secondary().child("此服务未返回译文")
            });
        }
        detail = detail.child(
            row()
                .pt(px(8.))
                .gap(px(8.))
                .child(self.button(
                    Act::Record(H::Translate(id)),
                    "\u{f2b7}",
                    "重新翻译",
                    Style::Neutral,
                    cx,
                ))
                .child(space())
                .child(self.button(
                    Act::Record(H::Delete(id)),
                    "\u{e74d}",
                    "删除",
                    Style::Danger,
                    cx,
                )),
        );
        item = item.child(detail);
        item
    }
}
