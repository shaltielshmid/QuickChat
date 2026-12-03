//! One streaming call per provider. Everything but Anthropic speaks OpenAI's chat-completions SSE.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader};

#[derive(Clone, Copy, PartialEq)]
pub enum Wire { OpenAi, Anthropic }

pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// Chat-completions base URL; Ollama's comes from settings.
    pub base: &'static str,
    pub wire: Wire,
    pub key_hint: &'static str,
    /// Suggested models, default first.
    pub models: [&'static str; 5],
}

pub const PROVIDERS: [Provider; 6] = [
    Provider { id: "openai", name: "OpenAI", base: "https://api.openai.com/v1", wire: Wire::OpenAi, key_hint: "sk-...",
        models: ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-sol", "gpt-6.1-terra", "gpt-6-luna"] },
    Provider { id: "anthropic", name: "Anthropic", base: "https://api.anthropic.com/v1", wire: Wire::Anthropic, key_hint: "sk-ant-...",
        models: ["claude-opus-5-5", "claude-fable-5-2", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-opus-5"] },
    Provider { id: "gemini", name: "Gemini", base: "https://generativelanguage.googleapis.com/v1beta/openai", wire: Wire::OpenAi, key_hint: "AI...",
        models: ["gemini-3.8-flash", "gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen", "gemini-3.5-flash-lite"] },
    Provider { id: "grok", name: "Grok", base: "https://api.x.ai/v1", wire: Wire::OpenAi, key_hint: "xai-...",
        models: ["grok-4.7", "grok-4.6", "grok-4.5", "grok-4.3", "grok-4.20-0309-reasoning"] },
    Provider { id: "openrouter", name: "OpenRouter", base: "https://openrouter.ai/api/v1", wire: Wire::OpenAi, key_hint: "sk-or-...",
        models: ["deepseek/deepseek-v4.1-flash", "anthropic/claude-opus-5.5", "z-ai/glm-5.3-flash", "tencent/hy4-flash", "openai/gpt-6-luna"] },
    Provider { id: "ollama", name: "Ollama", base: "", wire: Wire::OpenAi, key_hint: "",
        models: ["qwen3", "gpt-oss", "gemma3", "llama3.3", "deepseek-r1"] },
];

pub fn provider(id: &str) -> &'static Provider {
    PROVIDERS.iter().find(|p| p.id == id).unwrap_or(&PROVIDERS[0])
}

pub enum Chunk { Text(String), Thinking }

pub struct Request<'a> {
    pub provider: &'static Provider,
    pub key: &'a str,
    pub ollama_url: &'a str,
    pub model: &'a str,
    pub system: &'a str,
    pub prompt: &'a str,
}

/// Blocking: call from a worker thread. `on_chunk` sees each delta as it arrives.
pub fn stream(r: Request, mut on_chunk: impl FnMut(Chunk)) -> Result<(), String> {
    let p = r.provider;
    if p.id != "ollama" && r.key.trim().is_empty() {
        return Err(format!("{} API key not configured. Press Ctrl+, to set it up.", p.name));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
    let mut resp = match p.wire {
        Wire::OpenAi => {
            let base = if p.id == "ollama" { format!("{}/v1", r.ollama_url.trim_end_matches('/')) } else { p.base.into() };
            let body = json!({ "model": r.model, "stream": true, "messages": [
                { "role": "system", "content": r.system },
                { "role": "user", "content": r.prompt },
            ]});
            agent.post(format!("{base}/chat/completions"))
                .header("Authorization", format!("Bearer {}", r.key.trim()))
                .header("Content-Type", "application/json")
                .send(body.to_string())
        }
        Wire::Anthropic => {
            let mut body = json!({ "model": r.model, "max_tokens": 64000, "stream": true, "system": r.system,
                "messages": [{ "role": "user", "content": r.prompt }] });
            let mut req = agent.post(format!("{}/messages", p.base))
                .header("x-api-key", r.key.trim())
                .header("anthropic-version", "2026-10-21")
                .header("Content-Type", "application/json");
            // Server-side refusal fallback; Haiku has none.
            if !r.model.contains("haiku") {
                body["fallbacks"] = json!("default");
                req = req.header("anthropic-beta", "server-side-fallback-2026-07-01");
            }
            req.send(body.to_string())
        }
    }.map_err(|e| format!("Request failed: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(api_error(&text).unwrap_or_else(|| format!("HTTP {status}: {text}")));
    }
    for line in BufReader::new(resp.body_mut().as_reader()).lines() {
        let line = line.map_err(|e| format!("Stream broke: {e}"))?;
        match parse_line(p.wire, &line)? {
            Some(Event::Chunk(c)) => on_chunk(c),
            Some(Event::Done) => break,
            None => {}
        }
    }
    Ok(())
}

enum Event { Chunk(Chunk), Done }

fn api_error(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let e = v.get("error")?;
    Some(e.get("message").and_then(Value::as_str).map_or_else(|| e.to_string(), str::to_owned))
}

/// One SSE line → at most one event. Non-`data:` lines (event names, keep-alives) are skipped.
fn parse_line(wire: Wire, line: &str) -> Result<Option<Event>, String> {
    let Some(data) = line.strip_prefix("data:").map(str::trim) else { return Ok(None) };
    if data == "[DONE]" { return Ok(Some(Event::Done)) }
    let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(None) };
    if let Some(msg) = api_error(data) { return Err(msg) }
    let str_at = |ptr: &str| v.pointer(ptr).and_then(Value::as_str).filter(|s| !s.is_empty());
    Ok(match wire {
        Wire::OpenAi => {
            if let Some(t) = str_at("/choices/0/delta/content") { Some(Event::Chunk(Chunk::Text(t.into()))) }
            else if str_at("/choices/0/delta/reasoning").or(str_at("/choices/0/delta/reasoning_content")).is_some() {
                Some(Event::Chunk(Chunk::Thinking))
            } else { None }
        }
        Wire::Anthropic => match (str_at("/type"), str_at("/delta/type")) {
            (Some("content_block_delta"), Some("text_delta")) => str_at("/delta/text").map(|t| Event::Chunk(Chunk::Text(t.into()))),
            (Some("content_block_delta"), Some("thinking_delta")) => Some(Event::Chunk(Chunk::Thinking)),
            (Some("message_delta"), _) if str_at("/delta/stop_reason") == Some("refusal") => {
                return Err("The model declined to answer this request.".into());
            }
            (Some("message_stop"), _) => Some(Event::Done),
            _ => None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(wire: Wire, line: &str) -> Option<String> {
        match parse_line(wire, line).unwrap() { Some(Event::Chunk(Chunk::Text(t))) => Some(t), _ => None }
    }

    #[test]
    fn parses_both_wires() {
        assert_eq!(text(Wire::OpenAi, r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#).as_deref(), Some("hi"));
        assert!(matches!(parse_line(Wire::OpenAi, r#"data: {"choices":[{"delta":{"reasoning":"hm"}}]}"#), Ok(Some(Event::Chunk(Chunk::Thinking)))));
        assert!(matches!(parse_line(Wire::OpenAi, "data: [DONE]"), Ok(Some(Event::Done))));
        assert!(parse_line(Wire::OpenAi, ": keep-alive").unwrap().is_none());
        assert_eq!(text(Wire::Anthropic, r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"yo"}}"#).as_deref(), Some("yo"));
        assert!(parse_line(Wire::Anthropic, r#"data: {"type":"message_delta","delta":{"stop_reason":"refusal"}}"#).is_err());
        assert_eq!(parse_line(Wire::Anthropic, r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#).err().as_deref(), Some("Overloaded"));
    }
}
