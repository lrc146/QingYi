//! The sheet belongs to the non-modal settings window. An external History
//! request may temporarily hide it; its text is kept until Submit or Cancel.
use super::*;
use crate::{engine::Outcome, ui::service_dlg::PROVIDERS, util::crlf};

// A server can echo arbitrary headers in an error body. Only show a status
// code we parsed ourselves, never the raw response to a credentials test.
pub(super) fn probe_message(out: &Outcome) -> String {
    if out.ok {
        return format!("连接成功，耗时 {} ms", out.ms);
    }
    let code = out
        .error
        .as_deref()
        .and_then(|s| s.strip_prefix("HTTP "))
        .and_then(|s| s.split_once('：'))
        .and_then(|(code, _)| code.parse::<u16>().ok());
    match code {
        Some(401 | 403) => "未获授权，请检查 API Key 和接口权限".into(),
        Some(404) => "未找到接口，请检查地址和模型名称".into(),
        Some(429) => "请求受限，请检查服务额度或稍后再试".into(),
        Some(code @ 400..=599) => format!("请求失败（HTTP {code}），请检查服务配置"),
        _ => "测试失败，请检查网络连接和服务配置".into(),
    }
}
fn add_service(list: &mut Vec<Service>, mut service: Service, seed: u64) {
    let mut suffix = list.len();
    loop {
        service.id = format!("svc{seed}-{suffix}");
        if !list.iter().any(|other| other.id == service.id) {
            break;
        }
        suffix += 1;
    }
    list.push(service);
}
impl Settings {
    pub(super) fn editing_service(&self) -> bool {
        self.page == Page::Services && self.form.is_some()
    }
    pub(super) fn open_editor(
        &mut self,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::Services || self.form.is_some() {
            return;
        }
        let default = Service {
            name: "新服务".into(),
            ..Default::default()
        };
        let s = match index {
            Some(i) => {
                let Some(s) = self.draft.cfg.services.get(i) else {
                    return;
                };
                s
            }
            None => &default,
        };
        if self.fields.edits[SVC_NAME..=SVC_EMAIL]
            .iter()
            .any(|&edit| !win::exists(edit))
        {
            self.error("无法创建服务输入框，请重新打开轻译");
            return;
        }
        self.fields.hide();
        for (id, text) in [
            (SVC_NAME, &s.name),
            (SVC_URL, &s.base_url),
            (SVC_KEY, &s.api_key),
            (SVC_MODEL, &s.model),
            (SVC_PROMPT, &crlf(&s.prompt)),
            (SVC_EMAIL, &s.contact),
        ] {
            win::set_text(self.fields.edits[id], text);
        }
        self.form = Some(ServiceForm::new(index, s));
        self.sheet_scroll = ScrollHandle::new();
        self.focus_item(Act::Edit(SVC_NAME), w, cx);
    }
    pub(super) fn close_editor(&mut self) {
        if self.form.take().is_none() {
            return;
        }
        self.keyboard = None;
        if self.page == Page::Services {
            win::focus(self.h);
        }
        for &edit in &self.fields.edits[SVC_NAME..=SVC_EMAIL] {
            win::hide(edit);
            win::set_text(edit, "");
        }
    }
    pub(super) fn editor_action(&mut self, a: EditorAct, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_service() {
            return;
        }
        let Some(form) = self.form.as_mut() else {
            return;
        };
        match a {
            EditorAct::Cancel | EditorAct::Close => self.close_editor(),
            EditorAct::Enabled => form.enabled = !form.enabled,
            EditorAct::Provider(i) => {
                let Some(&(kind, _)) = PROVIDERS.get(i) else {
                    return;
                };
                if kind != form.kind {
                    form.kind = kind;
                    form.changed();
                    // A removed GPUI canvas no longer receives a prepaint pass;
                    // hide its child HWND here rather than leaving it floating.
                    for &h in &self.fields.edits[SVC_URL..=SVC_EMAIL] {
                        win::hide(h);
                    }
                    self.sheet_scroll.set_offset(Default::default());
                }
            }
            EditorAct::Test | EditorAct::Submit => {
                let test = a == EditorAct::Test;
                if test && form.testing.is_some() {
                    return;
                }
                let index = form.index;
                let original = match index {
                    Some(i) => {
                        let Some(s) = self.draft.cfg.services.get(i) else {
                            return;
                        };
                        s.clone()
                    }
                    None => Service::default(),
                };
                let service = match form.collect(original, |i| win::get_text(self.fields.edits[i]))
                {
                    Ok(service) => service,
                    Err((field, message)) => {
                        form.changed();
                        form.invalid = Some(field);
                        form.note = Some((false, message.into()));
                        self.focus_item(Act::Edit(field), w, cx);
                        return;
                    }
                };
                if test {
                    form.changed();
                    self.probe_id = self.probe_id.wrapping_add(1);
                    let id = self.probe_id;
                    form.testing = Some(id);
                    app::probe_service(service, move |out| {
                        emit(Signal::EditorTested(id, out.ok, probe_message(&out)))
                    });
                } else {
                    if let Some(i) = index {
                        self.draft.cfg.services[i] = service;
                    } else {
                        add_service(&mut self.draft.cfg.services, service, unix_now());
                        self.scroll.scroll_to_bottom();
                    }
                    self.close_editor();
                    self.reset_test();
                    self.edited();
                    self.commit(w, cx, false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_ids_survive_fast_add_remove_add() {
        let mut list = vec![];
        add_service(&mut list, Service::default(), 10);
        add_service(&mut list, Service::default(), 10);
        list.remove(0);
        add_service(&mut list, Service::default(), 10);
        assert_ne!(list[0].id, list[1].id);
    }
}
