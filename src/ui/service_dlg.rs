//! State for the settings sheet. Only its native EDITs hold the transient text;
//! neither GPUI element ids nor async notifications contain credentials.
use super::settings::draft::*;
use crate::config::{self, Service};

pub const PROVIDERS: [(&str, &str); 4] = [
    (config::KIND_OPENAI, "OpenAI 兼容"),
    (config::KIND_EDGE, "微软翻译"),
    (config::KIND_GOOGLE, "Google 翻译"),
    (config::KIND_MYMEMORY, "MyMemory"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditorAct {
    Provider(usize),
    Enabled,
    Test,
    Submit,
    Cancel,
    Close,
}

pub struct ServiceForm {
    pub index: Option<usize>,
    pub kind: &'static str,
    pub enabled: bool,
    pub invalid: Option<usize>,
    pub testing: Option<u64>,
    pub note: Option<(bool, String)>,
}
impl ServiceForm {
    pub fn new(index: Option<usize>, service: &Service) -> Self {
        let kind = PROVIDERS
            .iter()
            .find(|p| p.0 == service.kind)
            .unwrap_or(&PROVIDERS[0])
            .0;
        Self {
            index,
            kind,
            enabled: service.enabled,
            invalid: None,
            testing: None,
            note: None,
        }
    }
    pub fn changed(&mut self) {
        self.invalid = None;
        self.testing = None;
        self.note = None;
    }
    pub fn receive(&mut self, id: u64, ok: bool, message: String) {
        if self.testing == Some(id) {
            self.testing = None;
            self.note = Some((ok, message));
        }
    }
    // Only consume inputs visible for this provider. Switching tabs and back
    // retains typed values, but a hidden, newly typed key is never committed.
    pub fn collect(
        &self,
        mut service: Service,
        text: impl Fn(usize) -> String,
    ) -> Result<Service, (usize, &'static str)> {
        service.kind = self.kind.into();
        service.enabled = self.enabled;
        service.name = text(SVC_NAME).trim().into();
        if service.name.is_empty() {
            return Err((SVC_NAME, "请填写服务名称"));
        }
        if self.kind == config::KIND_OPENAI {
            service.base_url = text(SVC_URL).trim().into();
            let authority = ["https://", "http://"]
                .iter()
                .find_map(|scheme| service.base_url.strip_prefix(scheme))
                .and_then(|s| s.split(['/', '?', '#']).next())
                .unwrap_or_default();
            if authority.is_empty()
                || authority.starts_with(':')
                || authority.contains('@')
                || service.base_url.chars().any(char::is_whitespace)
            {
                return Err((SVC_URL, "请填写有效的接口地址，以 https:// 或 http:// 开头"));
            }
            let key = text(SVC_KEY).trim().to_owned();
            if key.is_empty() {
                return Err((SVC_KEY, "请填写 API Key"));
            }
            if key != service.api_key {
                service.api_key_enc.clear();
            }
            service.api_key = key;
            service.model = text(SVC_MODEL).trim().into();
            if service.model.is_empty() {
                return Err((SVC_MODEL, "请填写模型名称"));
            }
            let prompt = text(SVC_PROMPT);
            if prompt != crate::util::crlf(&service.prompt) {
                service.prompt = prompt;
            }
        } else if self.kind == config::KIND_MYMEMORY {
            service.contact = text(SVC_EMAIL).trim().into();
            if !service.contact.is_empty()
                && (service.contact.chars().any(char::is_whitespace)
                    || !service
                        .contact
                        .split_once('@')
                        .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@')))
            {
                return Err((SVC_EMAIL, "请填写有效的联系邮箱，或留空"));
            }
        }
        Ok(service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example(i: usize) -> String {
        match i {
            SVC_NAME => "  示例  ",
            SVC_URL => "https://example.org/v1",
            SVC_KEY => "test-only",
            SVC_MODEL => "model",
            SVC_PROMPT => "line 1\r\n{target}",
            _ => "",
        }
        .into()
    }
    #[test]
    fn public_services_never_read_inactive_credentials() {
        let mut form = ServiceForm::new(None, &Service::default());
        for kind in [
            config::KIND_EDGE,
            config::KIND_GOOGLE,
            config::KIND_MYMEMORY,
        ] {
            form.kind = kind;
            let s = form
                .collect(Service::default(), |i| {
                    assert!(i == SVC_NAME || (i == SVC_EMAIL && kind == config::KIND_MYMEMORY));
                    example(i)
                })
                .unwrap();
            assert!(s.api_key.is_empty() && s.name == "示例");
        }
        let invalid = form.collect(Service::default(), |i| {
            if i == SVC_EMAIL {
                "@".into()
            } else {
                example(i)
            }
        });
        assert_eq!(invalid.err().unwrap().0, SVC_EMAIL);
    }
    #[test]
    fn validates_visible_fields_and_keeps_unchanged_ciphertext() {
        let mut s = Service {
            id: "saved".into(),
            api_key: example(SVC_KEY),
            api_key_enc: "protected".into(),
            prompt: "line 1\n{target}".into(),
            ..Default::default()
        };
        let form = ServiceForm::new(Some(1), &s);
        for field in [SVC_NAME, SVC_URL, SVC_KEY, SVC_MODEL] {
            let err = form.collect(s.clone(), |i| {
                if i == field {
                    String::new()
                } else {
                    example(i)
                }
            });
            assert_eq!(err.err().unwrap().0, field);
        }
        s = form.collect(s, example).unwrap();
        assert!(s.api_key_enc == "protected" && s.id == "saved" && s.prompt == "line 1\n{target}");
        let edited = form
            .collect(s, |i| {
                if i == SVC_KEY {
                    "replacement".into()
                } else {
                    example(i)
                }
            })
            .unwrap();
        assert!(edited.api_key_enc.is_empty());
        assert!(!serde_json::to_string(&edited)
            .unwrap()
            .contains("replacement"));
    }
    #[test]
    fn ignores_completed_probes_for_a_different_draft() {
        let mut form = ServiceForm::new(None, &Service::default());
        form.testing = Some(4);
        form.changed();
        form.receive(4, false, "old".into());
        assert!(form.note.is_none());
        form.testing = Some(5);
        form.receive(4, true, "old".into());
        assert!(form.note.is_none() && form.testing == Some(5));
        form.receive(5, true, "new".into());
        assert_eq!(form.note, Some((true, "new".into())));
    }
}
