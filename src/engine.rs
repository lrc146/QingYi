use crate::config::{Proxy, Service, KIND_EDGE, KIND_GOOGLE, KIND_MYMEMORY, KIND_OPENAI};
use crate::glossary::Term;
use crate::http::{self, HttpCtx};
use crate::lang;
use crate::text;
use crate::util::url_encode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Outcome {
    pub service_id: String,
    pub name: String,
    pub ok: bool,
    pub text: String,
    pub detected: Option<String>,
    pub ms: u64,
    pub error: Option<String>,
}

impl Outcome {
    pub fn fail(id: &str, name: &str, err: impl Into<String>) -> Outcome {
        Outcome {
            service_id: id.to_string(),
            name: name.to_string(),
            ok: false,
            text: String::new(),
            detected: None,
            ms: 0,
            error: Some(err.into()),
        }
    }
}

struct Translated {
    text: String,
    detected: Option<String>,
}

fn http_error(status: u32, body: &[u8]) -> String {
    let snippet: String = String::from_utf8_lossy(body).chars().take(160).collect();
    format!("HTTP {}：{}", status, snippet.trim())
}

fn parse_json(body: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(body).map_err(|_| "响应不是有效的 JSON".to_string())
}

fn edge(
    src: &str,
    from: Option<&str>,
    to: &str,
    ctx: &HttpCtx,
    on_text: &mut dyn FnMut(&str),
) -> Result<Translated, String> {
    let mut out = String::new();
    let mut detected = None;
    for part in text::chunk(src, 4000, false) {
        let mut url = format!(
            "https://edge.microsoft.com/translate/translatetext?to={}&isEnterpriseClient=false",
            to
        );
        if let Some(f) = from {
            url.push_str("&from=");
            url.push_str(f);
        }
        let body = serde_json::to_string(&vec![part.as_str()]).map_err(|e| e.to_string())?;
        let resp = http::request(
            "POST",
            &url,
            &[("Content-Type", "application/json; charset=UTF-8")],
            Some(body.as_bytes()),
            ctx,
        )?;
        if resp.status != 200 {
            return Err(http_error(resp.status, &resp.body));
        }
        let v = parse_json(&resp.body)?;
        let first = v.as_array().and_then(|a| a.first()).ok_or("响应格式异常")?;
        let t = first
            .get("translations")
            .and_then(|t| t.as_array())
            .and_then(|a| a.first())
            .and_then(|x| x.get("text"))
            .and_then(|x| x.as_str())
            .ok_or("响应中没有译文")?;
        out.push_str(t);
        on_text(&out);
        if detected.is_none() {
            detected = first
                .get("detectedLanguage")
                .and_then(|d| d.get("language"))
                .and_then(|l| l.as_str())
                .map(|s| s.to_string());
        }
    }
    Ok(Translated { text: out, detected })
}

fn google(
    src: &str,
    from: Option<&str>,
    to: &str,
    ctx: &HttpCtx,
    on_text: &mut dyn FnMut(&str),
) -> Result<Translated, String> {
    let mut out = String::new();
    let mut detected = None;
    for part in text::chunk(src, 4000, false) {
        let url = format!(
            "https://translate.googleapis.com/translate_a/single?client=gtx&sl={}&tl={}&dt=t&q={}",
            from.unwrap_or("auto"),
            lang::google_code(to),
            url_encode(&part)
        );
        let resp = http::request("GET", &url, &[], None, ctx)?;
        if resp.status != 200 {
            return Err(http_error(resp.status, &resp.body));
        }
        let v = parse_json(&resp.body)?;
        let arr = v.get(0).and_then(|x| x.as_array()).ok_or("响应格式异常")?;
        for item in arr {
            if let Some(s) = item.get(0).and_then(|x| x.as_str()) {
                out.push_str(s);
            }
        }
        on_text(&out);
        if detected.is_none() {
            detected = v.get(2).and_then(|x| x.as_str()).map(|s| s.to_string());
        }
    }
    if out.is_empty() {
        return Err("响应中没有译文".into());
    }
    Ok(Translated { text: out, detected })
}

fn mymemory(
    svc: &Service,
    src: &str,
    from: Option<&str>,
    to: &str,
    ctx: &HttpCtx,
    on_text: &mut dyn FnMut(&str),
) -> Result<Translated, String> {
    let mut out = String::new();
    for part in text::chunk(src, 450, true) {
        let pair = format!("{}|{}", from.unwrap_or("autodetect"), lang::mymemory_code(to));
        let mut url = format!(
            "https://api.mymemory.translated.net/get?q={}&langpair={}",
            url_encode(&part),
            url_encode(&pair)
        );
        if !svc.contact.trim().is_empty() {
            url.push_str("&de=");
            url.push_str(&url_encode(svc.contact.trim()));
        }
        let resp = http::request("GET", &url, &[], None, ctx)?;
        if resp.status != 200 {
            return Err(http_error(resp.status, &resp.body));
        }
        let v = parse_json(&resp.body)?;
        let status = v
            .get("responseStatus")
            .and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        let t = v
            .get("responseData")
            .and_then(|d| d.get("translatedText"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if status != 200 || t.is_empty() {
            let detail = v.get("responseDetails").and_then(|x| x.as_str()).unwrap_or("");
            return Err(format!("MyMemory 返回 {}：{}", status, detail));
        }
        if t.starts_with("MYMEMORY WARNING") {
            return Err("已超出 MyMemory 免费额度".into());
        }
        out.push_str(t);
        on_text(&out);
    }
    Ok(Translated { text: out, detected: None })
}

fn strip_think(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    match lower.find("</think>") {
        Some(i) => s[i + 8..].trim().to_string(),
        None => s.trim().to_string(),
    }
}

/// 解析一行 SSE：把 `choices[0].delta.content` 追加到 `out`，接口在流里报错时记进 `err`。
/// 只在凑齐一整行之后才解码，多字节字符跨块也不会被切坏。
fn sse_delta(line: &[u8], out: &mut String, err: &mut Option<String>) {
    let text = String::from_utf8_lossy(line);
    let Some(payload) = text.trim().strip_prefix("data:") else {
        return;
    };
    let payload = payload.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(payload) else {
        return;
    };
    if let Some(m) = v
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        if err.is_none() {
            *err = Some(m.to_string());
        }
        return;
    }
    let choice = v
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first());
    let piece = choice
        .and_then(|c| c.get("delta").and_then(|d| d.get("content")))
        .and_then(|c| c.as_str())
        .or_else(|| choice.and_then(|c| c.get("text")).and_then(|t| t.as_str()));
    if let Some(s) = piece {
        out.push_str(s);
    }
}

fn openai(
    svc: &Service,
    src: &str,
    to: &str,
    ctx: &HttpCtx,
    terms: &[Term],
    on_text: &mut dyn FnMut(&str),
) -> Result<Translated, String> {
    let base = svc.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("未填写接口地址".into());
    }
    if svc.api_key.trim().is_empty() {
        return Err("未填写 API Key".into());
    }
    if svc.model.trim().is_empty() {
        return Err("未填写模型名称".into());
    }
    let url = if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{}/chat/completions", base)
    };
    let target = lang::name_of(to);
    let mut sys = if svc.prompt.trim().is_empty() {
        format!(
            "You are a professional translator. Translate the user's text into {}. Output only the translation, without any explanation. Preserve the original formatting, line breaks and markdown.",
            target
        )
    } else {
        svc.prompt.replace("{target}", target)
    };
    let hints: Vec<String> = terms
        .iter()
        .filter(|t| t.enabled && t.to == to)
        .take(50)
        .map(|t| format!("{} => {}", t.source, t.target))
        .collect();
    if !hints.is_empty() {
        sys.push_str("\nUse these preferred translations when applicable:\n");
        sys.push_str(&hints.join("\n"));
    }
    let auth = format!("Bearer {}", svc.api_key.trim());
    let headers = [
        ("Content-Type", "application/json"),
        ("Authorization", auth.as_str()),
    ];
    let body = |stream: bool| {
        serde_json::to_vec(&json!({
            "model": svc.model.trim(),
            "messages": [
                { "role": "system", "content": sys.as_str() },
                { "role": "user", "content": src }
            ],
            "temperature": 0.2,
            "stream": stream
        }))
        .map_err(|e| e.to_string())
    };
    // 边收边解析：凑齐一整行再解码，多字节字符跨块也不会被切坏。
    let mut out = String::new();
    let mut stream_err: Option<String> = None;
    let mut resp = {
        let mut pending: Vec<u8> = Vec::new();
        let mut on_chunk = |piece: &[u8]| {
            pending.extend_from_slice(piece);
            while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = pending.drain(..=i).collect();
                sse_delta(&line[..line.len() - 1], &mut out, &mut stream_err);
            }
            if !out.is_empty() {
                on_text(&strip_think(&out));
            }
        };
        let r = http::request_stream("POST", &url, &headers, Some(&body(true)?), ctx, &mut on_chunk)?;
        if !pending.is_empty() {
            sse_delta(&pending, &mut out, &mut stream_err);
        }
        r
    };
    // 个别兼容接口不接受 stream 字段：报参数错误时退回一次性返回。
    if out.is_empty() && matches!(resp.status, 400 | 422) {
        resp = http::request_stream(
            "POST",
            &url,
            &headers,
            Some(&body(false)?),
            ctx,
            &mut |_: &[u8]| {},
        )?;
    }
    if resp.status != 200 {
        let v = parse_json(&resp.body).unwrap_or(Value::Null);
        if let Some(m) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
            return Err(format!("HTTP {}：{}", resp.status, m));
        }
        return Err(http_error(resp.status, &resp.body));
    }
    if let Some(e) = stream_err {
        return Err(e);
    }
    if out.is_empty() {
        // 接口没有按流式返回：整段 JSON 里取译文。
        let v = parse_json(&resp.body)?;
        let choice = v
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first());
        let content = choice
            .and_then(|c| {
                c.get("message")
                    .and_then(|m| m.get("content"))
                    .or_else(|| c.get("text"))
            })
            .and_then(|c| c.as_str())
            .ok_or("响应中没有译文")?;
        out.push_str(content);
    }
    let t = strip_think(&out);
    if t.is_empty() {
        return Err("模型返回了空译文".into());
    }
    Ok(Translated { text: t, detected: None })
}

/// 调用一个翻译服务，边收边把已经得到的译文交给 `on_text`；任何失败都转成 Outcome，不向外抛错。
pub fn run_stream(
    svc: &Service,
    src: &str,
    from: Option<&str>,
    to: &str,
    proxy: &Proxy,
    timeout_secs: u32,
    terms: &[Term],
    on_text: &mut dyn FnMut(&str),
) -> Outcome {
    let started = Instant::now();
    let ctx = HttpCtx { proxy: proxy.clone(), timeout_secs };
    let res = match svc.kind.as_str() {
        KIND_EDGE => edge(src, from, to, &ctx, on_text),
        KIND_GOOGLE => google(src, from, to, &ctx, on_text),
        KIND_MYMEMORY => mymemory(svc, src, from, to, &ctx, on_text),
        KIND_OPENAI => openai(svc, src, to, &ctx, terms, on_text),
        other => Err(format!("未知服务类型：{}", other)),
    };
    let ms = started.elapsed().as_millis() as u64;
    match res {
        Ok(t) => {
            let eff_from = t.detected.as_deref().or(from);
            let text = text::apply_glossary(&t.text, terms, eff_from, to);
            Outcome {
                service_id: svc.id.clone(),
                name: svc.name.clone(),
                ok: true,
                text,
                detected: t.detected,
                ms,
                error: None,
            }
        }
        Err(e) => Outcome {
            service_id: svc.id.clone(),
            name: svc.name.clone(),
            ok: false,
            text: String::new(),
            detected: None,
            ms,
            error: Some(e),
        },
    }
}

/// 不需要看进度时的一次性调用。
pub fn run(
    svc: &Service,
    src: &str,
    from: Option<&str>,
    to: &str,
    proxy: &Proxy,
    timeout_secs: u32,
    terms: &[Term],
) -> Outcome {
    let mut sink = |_: &str| {};
    run_stream(svc, src, from, to, proxy, timeout_secs, terms, &mut sink)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_lines_append_deltas_in_order() {
        let mut out = String::new();
        let mut err = None;
        for line in [
            r#"data: {"choices":[{"delta":{"content":"你好"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"，世界"}}]}"#,
            "data: [DONE]",
        ] {
            sse_delta(line.as_bytes(), &mut out, &mut err);
        }
        assert_eq!(out, "你好，世界");
        assert!(err.is_none());
    }

    #[test]
    fn sse_ignores_comments_and_empty_deltas() {
        let mut out = String::new();
        let mut err = None;
        for line in [": ping", "event: message", "data: ", r#"data: {"choices":[{"delta":{}}]}"#] {
            sse_delta(line.as_bytes(), &mut out, &mut err);
        }
        assert!(out.is_empty());
        assert!(err.is_none());
    }

    #[test]
    fn sse_reports_a_stream_error() {
        let mut out = String::new();
        let mut err = None;
        sse_delta(r#"data: {"error":{"message":"upstream busy"}}"#.as_bytes(), &mut out, &mut err);
        assert_eq!(err.as_deref(), Some("upstream busy"));
        assert!(out.is_empty());
    }

    #[test]
    fn sse_accepts_legacy_completion_chunks() {
        let mut out = String::new();
        let mut err = None;
        sse_delta(r#"data: {"choices":[{"text":"hi"}]}"#.as_bytes(), &mut out, &mut err);
        assert_eq!(out, "hi");
    }
}
