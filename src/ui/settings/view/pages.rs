use super::*;
use crate::{
    config::{self, ACCENTS},
    util::data_dir,
};

fn body() -> Div {
    col().gap(px(21.))
}
fn tip(text: &str) -> Div {
    secondary().px(px(5.)).child(text.to_owned())
}
fn empty(message: &str) -> Div {
    row()
        .h(px(76.))
        .justify_center()
        .child(secondary().child(message.to_owned()))
}
impl Settings {
    pub(super) fn general(&mut self, cx: &mut Context<Self>) -> Div {
        let start = self
            .panel()
            .child(self.switch(
                Flag::Autostart,
                "开机自动启动",
                "登录 Windows 后静默运行，不打开主窗口。",
                cx,
            ))
            .child(line())
            .child(self.switch(
                Flag::Keep,
                "保留上次原文",
                "再次打开输入翻译时，恢复上次输入的内容。",
                cx,
            ))
            .child(line())
            .child(self.switch(
                Flag::Copy,
                "自动复制译文",
                "把第一个成功的翻译结果复制到剪贴板。",
                cx,
            ));
        let history = self
            .panel()
            .child(self.switch(
                Flag::History,
                "记录翻译历史",
                "原文和译文仅保存在本机。关闭后不再添加新记录。",
                cx,
            ))
            .child(line())
            .child(setting(
                "历史条数上限",
                "达到上限后，自动移除最早的记录。",
                row()
                    .gap(px(8.))
                    .child(self.input(HISTORY, 92., cx))
                    .child(secondary().child("条")),
            ));
        let storage = self.panel().child(
            col()
                .py(px(15.))
                .gap(px(7.))
                .child("本地数据目录")
                .child(secondary().child(data_dir().display().to_string()))
                .child(secondary().child(
                    "历史记录、术语库和日志保存在这里；配置文件始终留在默认目录。",
                ))
                .child(
                    row()
                        .gap(px(8.))
                        .pt(px(4.))
                        .child(self.button(
                            Act::PickDataDir,
                            "\u{e8b7}",
                            "更改…",
                            Style::Neutral,
                            cx,
                        ))
                        .child(self.button(
                            Act::ResetDataDir,
                            "\u{e777}",
                            "恢复默认",
                            Style::Quiet,
                            cx,
                        )),
                ),
        );
        body()
            .child(section("启动与翻译", start))
            .child(section("历史记录", history))
            .child(section("数据目录", storage))
    }
    pub(super) fn look(&self, cx: &mut Context<Self>) -> Div {
        let active = self.display_look();
        let a = active.as_ref();
        let themes = self.segments(
            Look::Theme(0).index(a),
            &THEME_LABELS,
            |i| Act::Look(Look::Theme(i)),
            cx,
        );
        let backgrounds = self.segments(
            Look::Background(0).index(a),
            &BACKGROUND_LABELS,
            |i| Act::Look(Look::Background(i)),
            cx,
        );
        let chosen = Look::Accent(0).index(a);
        let t = get();
        let mut swatches = row().w_full().justify_between().gap(px(4.));
        for i in 0..ACCENTS.len() {
            swatches = swatches.child(self.swatch(i, i == chosen, cx));
        }
        let current = theme::swatch(&a.accent);
        let glass = self.panel()
            .child(setting("主题", "浅色、深色，或跟随 Windows。", themes))
            .child(line())
            .child(setting("背景风格", "实时模糊、桌面壁纸或不透明背景。", backgrounds))
            .child(line())
            .child(setting("透明度", if t.solid { "当前背景不透明" } else { "背景和卡片同步变透" },
                self.level(Adjustment::Transparency, a, !t.solid, cx)))
            .child(line())
            .child(setting("显色浓度", if t.strong { "高对比度已接管配色" } else { "只调背景着色" },
                self.level(Adjustment::Intensity, a, !t.strong, cx)))
            .child(line())
            .child(row().py(px(8.)).gap(px(8.))
                .child(space().child(secondary().child("默认透明度 85%，显色浓度 20%。")))
                .child(self.button(Act::ResetLevels, "", "重置两项", Style::Quiet, cx)));
        let mut colors = col().py(px(14.)).gap(px(9.))
            .child(swatches).child(line())
            .child(row().gap(px(10.))
                .child(div().child("自定义颜色"))
                .child(row().size(px(20.)).rounded(px(6.)).bg(rgb(current)).border_1().border_color(hair(t)))
                .child(space().child(secondary().child(format!("#{current:06X}"))))
                .child(self.button(Act::PickColor, "\u{e790}", "系统取色器",
                    if t.strong { Style::Disabled } else { Style::Neutral }, cx)));
        for (which, channel) in [(Adjustment::Red, "R"), (Adjustment::Green, "G"), (Adjustment::Blue, "B")] {
            colors = colors.child(row().gap(px(14.))
                .child(space().font_weight(FontWeight::SEMIBOLD).child(channel))
                .child(self.level(which, a, !t.strong, cx)));
        }
        body().child(section("主题与材质", glass)).child(section("主题色", self.panel().child(colors)))
            .child(tip("拖动时实时预览，松开后保存。用 − / + 微调，或按 Esc 取消本次拖动。"))
    }
    pub(super) fn keys(&self, cx: &mut Context<Self>) -> Div {
        let mut card = self.panel();
        for (i, name) in app::HOTKEY_NAMES.iter().enumerate() {
            let actual = &self.effective[i];
            let state = if actual.is_empty() {
                "未注册，组合可能已被占用".to_string()
            } else {
                if *actual == self.draft.text[KEY + i] {
                    String::from("已生效")
                } else {
                    format!("当前生效：{actual}")
                }
            };
            if i > 0 {
                card = card.child(line());
            }
            card = card.child(setting(name, &state, self.input(KEY + i, 190., cx)));
        }
        body().child(section("全局快捷键",card))
            .child(tip("可输入 Alt+D、Ctrl+Shift+D 或 F8 等组合。若快捷键被占用，轻译会在这里显示实际生效的组合。"))
            .child(tip("输入后按回车或离开输入框即保存　·　Ctrl+Tab 切换页面　·　Tab 移动焦点"))
    }
    pub(super) fn selection(&mut self, cx: &mut Context<Self>) -> Div {
        let rules = self
            .panel()
            .child(self.switch(
                Flag::Assistant,
                "启用划词助手",
                "在其他应用中拖选文字后，在鼠标附近显示工具条。",
                cx,
            ))
            .child(line())
            .child(self.switch(Flag::DoubleClick, "双击选词时也显示工具条", "", cx))
            .child(line())
            .child(self.switch(
                Flag::Clipboard,
                "允许通过剪贴板读取选区",
                "仅在主动调用且无法直接读取时模拟复制，随后还原剪贴板。",
                cx,
            ));
        let layout = self
            .panel()
            .child(setting(
                "工具条偏移",
                "相对于鼠标位置，单位为像素。",
                row()
                    .gap(px(8.))
                    .child(secondary().child("X"))
                    .child(self.input(X, 73., cx))
                    .child(secondary().ml(px(4.)).child("Y"))
                    .child(self.input(Y, 73., cx)),
            ))
            .child(line())
            .child(setting(
                "最大字符数",
                "超过上限时，替换和输入框转译将取消，不会只替换一部分。",
                self.input(LIMIT, 100., cx),
            ));
        body().child(section("触发方式",rules)).child(section("位置与范围",layout))
            .child(tip("自动检测不会上传选区。点击“翻译”或使用翻译快捷键才会发起请求；普通复制和粘贴不会翻译。"))
    }
    pub(super) fn translation(&mut self, cx: &mut Context<Self>) -> Div {
        let lang = self
            .panel()
            .child(setting("默认源语言", "", self.picker(Picker::From, cx)))
            .child(line())
            .child(setting("默认目标语言", "", self.picker(Picker::To, cx)))
            .child(line())
            .child(setting(
                "备用目标语言",
                "原文与目标语言相同时，改译为此语言。",
                self.picker(Picker::Fallback, cx),
            ));
        let text = self
            .panel()
            .child(self.switch(
                Flag::Unwrap,
                "智能合并换行",
                "合并排版产生的断行，不改动输入框中的原文。",
                cx,
            ))
            .child(line())
            .child(self.switch(Flag::Snake, "拆分下划线命名  ·  snake_case", "", cx))
            .child(line())
            .child(self.switch(Flag::Camel, "拆分小驼峰命名  ·  camelCase", "", cx))
            .child(line())
            .child(self.switch(Flag::Pascal, "拆分大驼峰命名  ·  PascalCase", "", cx))
            .child(line())
            .child(self.switch(Flag::Kebab, "拆分连字符命名  ·  kebab-case", "", cx));
        body()
            .child(section("语言", lang))
            .child(section("原文预处理", text))
    }
    pub(super) fn services(&self, cx: &mut Context<Self>) -> Div {
        let t = get();
        let list = &self.draft.cfg.services;
        let enabled = list.iter().filter(|s| s.enabled).count();
        let top = row()
            .gap(px(9.))
            .child(
                space()
                    .text_color(rgb(if enabled == 0 { t.error } else { t.secondary }))
                    .text_size(px(13.))
                    .child(if enabled == 0 {
                        "尚未启用翻译服务".into()
                    } else {
                        format!("已启用 {enabled} 个服务")
                    }),
            )
            .child(self.button(Act::AddService, "\u{e710}", "添加服务", Style::Neutral, cx));
        let mut card = self.panel();
        if list.is_empty() {
            card = card.child(empty("添加服务后即可开始翻译"));
        }
        for (i, s) in list.iter().enumerate() {
            let glyph = if s.kind == config::KIND_OPENAI {
                "\u{e943}"
            } else {
                "\u{e753}"
            };
            let info = row()
                .gap(px(11.))
                .child(
                    row()
                        .size(px(34.))
                        .justify_center()
                        .rounded(px(12.))
                        .bg(rgb(t.hover))
                        .text_color(rgb(t.icons.accent))
                        .child(icon(glyph, 17.)),
                )
                .child(
                    col()
                        .flex_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(s.name.clone()),
                        )
                        .child(secondary().truncate().child(config::kind_label(&s.kind))),
                )
                .child(
                    self.control(Act::Enable(i), true, cx)
                        .h(px(34.))
                        .gap(px(8.))
                        .px(px(5.))
                        .child(secondary().child(if s.enabled { "已启用" } else { "未启用" }))
                        .child(toggle(s.enabled)),
                );
            let buttons = row()
                .gap(px(2.))
                .child(self.button(Act::EditService(i), "\u{e70f}", "编辑", Style::Quiet, cx))
                .child(self.button(
                    Act::Test(i),
                    "\u{e945}",
                    if self.testing == Some(i) {
                        "测试中"
                    } else {
                        "测试"
                    },
                    if self.testing.is_some() {
                        Style::Disabled
                    } else {
                        Style::Quiet
                    },
                    cx,
                ))
                .child(space())
                .child(self.button(
                    Act::Move(i, true),
                    "\u{e74a}",
                    "上移",
                    if i == 0 {
                        Style::Disabled
                    } else {
                        Style::Quiet
                    },
                    cx,
                ))
                .child(self.button(
                    Act::Move(i, false),
                    "\u{e74b}",
                    "下移",
                    if i + 1 == list.len() {
                        Style::Disabled
                    } else {
                        Style::Quiet
                    },
                    cx,
                ))
                .child(self.button(Act::Delete(i), "\u{e74d}", "移除", Style::Danger, cx));
            if i > 0 {
                card = card.child(line());
            }
            card = card.child(
                col()
                    .pt(px(13.))
                    .pb(px(8.))
                    .gap(px(7.))
                    .child(info)
                    .child(buttons),
            );
        }
        let mut page = body().gap(px(12.)).child(top);
        if let Some((ok, text)) = &self.test_note {
            page = page.child(
                secondary()
                    .px(px(4.))
                    .text_color(rgb(if *ok { t.text } else { t.error }))
                    .child(text.clone()),
            );
        }
        page.child(card).child(tip("每次翻译会同时请求所有已启用的服务。公共接口可能限流，请勿发送敏感内容。添加、排序和启停服务后立即生效。"))
    }
    pub(super) fn terms(&mut self, cx: &mut Context<Self>) -> Div {
        let first = self
            .panel()
            .child(self.switch(
                Flag::Glossary,
                "启用术语库",
                "按语言方向匹配术语，翻译前先替换原文中的匹配项。",
                cx,
            ))
            .child(line())
            .child(setting("语言方向", "", self.picker(Picker::Direction, cx)))
            .child(
                row()
                    .gap(px(10.))
                    .pb(px(15.))
                    .items_end()
                    .child(
                        col()
                            .flex_1()
                            .gap(px(5.))
                            .child(secondary().child("原文"))
                            .child(row().child(self.input(SOURCE, 0., cx))),
                    )
                    .child(
                        col()
                            .flex_1()
                            .gap(px(5.))
                            .child(secondary().child("译文"))
                            .child(row().child(self.input(TARGET, 0., cx))),
                    )
                    .child(self.button(Act::AddTerm, "\u{e710}", "添加", Style::Primary, cx)),
            );
        let total = self.terms.len();
        let start = self.terms_page * PER_PAGE;
        let heading = row()
            .gap(px(6.))
            .child(
                space()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("已保存的术语  ·  {total}")),
            )
            .child(self.button(Act::Import, "\u{e896}", "导入 CSV", Style::Neutral, cx))
            .child(self.button(Act::Export, "\u{e898}", "导出 CSV", Style::Neutral, cx));
        let mut card = self.panel();
        if total == 0 {
            card = card.child(empty("还没有术语，可在上方添加或从 CSV 导入。"));
        }
        for (i, term) in self
            .terms
            .iter()
            .enumerate()
            .rev()
            .skip(start)
            .take(PER_PAGE)
        {
            if i + start + 1 != total {
                card = card.child(line());
            }
            let dir = glossary::direction_label(&term.from, &term.to);
            let note = if term.enabled {
                dir
            } else {
                format!("{dir} · 已停用")
            };
            card = card.child(
                row()
                    .min_h(px(65.))
                    .gap(px(10.))
                    .child(
                        col()
                            .flex_1()
                            .gap(px(2.))
                            .child(
                                row()
                                    .gap(px(9.))
                                    .child(space().truncate().child(one_line(&term.source, 80)))
                                    .child(icon("\u{e72a}", 12.).text_color(rgb(get().icons.muted)))
                                    .child(space().truncate().child(one_line(&term.target, 80))),
                            )
                            .child(secondary().truncate().child(note)),
                    )
                    .child(self.button(Act::RemoveTerm(i), "\u{e74d}", "删除", Style::Danger, cx)),
            );
        }
        let mut page = body().gap(px(14.)).child(first).child(heading);
        if total > PER_PAGE {
            let n = self.terms_page;
            let last = last_page(total);
            page = page.child(
                row()
                    .justify_center()
                    .gap(px(12.))
                    .child(self.button(
                        Act::TermPage(n.saturating_sub(1)),
                        "\u{e76b}",
                        "上一页",
                        if n == 0 {
                            Style::Disabled
                        } else {
                            Style::Quiet
                        },
                        cx,
                    ))
                    .child(secondary().child(format!("{} / {}", n + 1, last + 1)))
                    .child(self.button(
                        Act::TermPage(n + 1),
                        "\u{e76c}",
                        "下一页",
                        if n == last {
                            Style::Disabled
                        } else {
                            Style::Quiet
                        },
                        cx,
                    )),
            );
        }
        page.child(card).child(tip("术语的增删和导入会立即保存。同方向、同原文的术语会更新译文。CSV 列顺序：source, target, from, to, enabled。"))
    }
    pub(super) fn network(&self, cx: &mut Context<Self>) -> Div {
        let time = self.panel().child(setting(
            "请求超时",
            "允许的等待时间为 3 至 120 秒。",
            row()
                .gap(px(9.))
                .child(self.input(TIMEOUT, 82., cx))
                .child(secondary().child("秒")),
        ));
        let current = PROXY_MODES
            .iter()
            .position(|m| *m == self.draft.cfg.proxy.mode)
            .unwrap_or_default();
        let choices = self.segments(current, &PROXY_LABELS, Act::Proxy, cx);
        let mut proxy = self.panel().child(setting("连接方式", "", choices));
        if self.draft.cfg.proxy.mode == "custom" {
            proxy = proxy.child(line()).child(
                col()
                    .gap(px(7.))
                    .py(px(14.))
                    .child("代理地址")
                    .child(row().child(self.input(PROXY, 0., cx)))
                    .child(secondary().child("例如 http://127.0.0.1:7890")),
            );
        }
        body()
            .child(section("网络请求", time))
            .child(section("代理", proxy))
    }
    pub(super) fn about(&self, cx: &mut Context<Self>) -> Div {
        let intro = self.panel().child(
            row()
                .gap(px(15.))
                .py(px(19.))
                .child(self.mark(48.))
                .child(
                    col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("轻译"),
                        )
                        .child(
                            secondary().child(concat!("Windows  ·  v", env!("CARGO_PKG_VERSION"))),
                        ),
                )
                .child(space())
                .child(self.button(Act::Quit, "\u{e7e8}", "退出轻译", Style::Danger, cx)),
        );
        let mut keys = self.panel();
        for (i, (what, key)) in [
            ("翻译原文", "Ctrl + Enter"),
            ("置顶或取消置顶", "Ctrl + Shift + P"),
            ("复制译文", "Ctrl + Shift + C"),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                keys = keys.child(line());
            }
            keys = keys.child(setting(what, "", secondary().child(key)));
        }
        let info=self.panel().child(col().py(px(15.)).gap(px(7.)).child("本地数据目录").child(secondary().child(data_dir().display().to_string()))
            .child(secondary().child("服务密钥由 Windows DPAPI 保护。历史记录和术语保存在本机，发起翻译时原文会发送给已启用的服务。")));
        // 项目地址：GitHub 图标加地址，点击用系统默认浏览器打开。
        let mut repo = self
            .control(Act::OpenRepo, true, cx)
            .gap(px(8.))
            .px(px(10.))
            .h(px(32.));
        if let Some((_, mark)) = &self.repo_icon {
            repo = repo.child(gpui::img(mark.clone()).size(px(16.)));
        }
        let repo = repo.child(
            div()
                .text_size(px(13.))
                .child(super::super::REPO_URL.trim_start_matches("https://")),
        );
        body()
            .child(intro)
            .child(section("翻译窗口快捷键", keys))
            .child(section("数据与隐私", info))
            .child(repo)
    }
}
