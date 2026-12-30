//! OpenAI **Responses API** (`POST /v1/responses`) support.
//!
//! The mock only needs two jobs here: flatten an incoming request into a
//! canonical prompt string (so prefixes can be compared across requests), and
//! return a well-formed `response` object that reports how many input tokens
//! would have been served from cache.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::audit::AuditResult;
use crate::util;

/// Minimal view of a Responses request. Unknown fields are ignored.
#[derive(Debug, Deserialize)]
pub struct ResponsesRequest {
    pub model: Option<String>,
    pub instructions: Option<String>,
    pub input: Option<Value>,
    #[serde(default)]
    pub stream: bool,
}

impl ResponsesRequest {
    pub fn model_name(&self) -> &str {
        self.model.as_deref().unwrap_or("mock-model")
    }
}

/// Flatten `instructions` + `input` into one canonical string. Identical
/// requests always produce an identical string, which is what makes prefix
/// comparison meaningful.
pub fn flatten_prompt(req: &ResponsesRequest) -> String {
    let mut out = String::new();

    if let Some(instructions) = &req.instructions {
        out.push_str("instructions: ");
        out.push_str(instructions);
        out.push('\n');
    }

    if let Some(input) = &req.input {
        render_input(input, &mut out);
    }

    out
}

fn render_input(input: &Value, out: &mut String) {
    match input {
        Value::String(text) => out.push_str(text),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                render_item(item, out);
            }
        }
        other => out.push_str(&other.to_string()),
    }
}

fn render_item(item: &Value, out: &mut String) {
    let Some(obj) = item.as_object() else {
        out.push_str(&item.to_string());
        return;
    };

    let role = obj.get("role").and_then(Value::as_str).unwrap_or("user");
    out.push_str(role);
    out.push_str(": ");

    match obj.get("content") {
        Some(Value::String(text)) => out.push_str(text),
        Some(Value::Array(parts)) => {
            let mut first = true;
            for part in parts {
                let Some(text) = part.get("text").and_then(Value::as_str) else {
                    continue;
                };
                if !first {
                    out.push('\n');
                }
                out.push_str(text);
                first = false;
            }
        }
        Some(other) => out.push_str(&other.to_string()),
        None => {
            // Tool calls and other content-less items: keep the compact JSON
            // form so their ordering still contributes to the prefix.
            out.push_str(&item.to_string());
        }
    }
}

/// Build the `usage` object, including cached tokens from the audit.
pub fn usage_json(audit: &AuditResult, prompt_tokens: usize, text: &str) -> Value {
    let output_tokens = util::estimate_tokens(text);
    json!({
        "input_tokens": prompt_tokens,
        "output_tokens": output_tokens,
        "total_tokens": prompt_tokens + output_tokens,
        "input_tokens_details": { "cached_tokens": audit.cached_tokens }
    })
}

/// A single `output_text` content part.
pub fn output_text_part(text: &str) -> Value {
    json!({ "type": "output_text", "text": text, "annotations": [] })
}

/// An assistant `message` output item with the given status and content.
pub fn message_item(id: &str, status: &str, content: Value) -> Value {
    json!({
        "type": "message",
        "id": id,
        "status": status,
        "role": "assistant",
        "content": content
    })
}

/// A bare `response` object. Callers may add extra fields (e.g. `audit`).
pub fn response_object(id: &str, model: &str, status: &str, output: Value, usage: Value) -> Value {
    json!({
        "id": id,
        "object": "response",
        "created_at": util::now_unix(),
        "status": status,
        "model": model,
        "output": output,
        "usage": usage
    })
}

/// Build the `response` object returned to the client. `audit` is an extra,
/// non-standard field so the caller can see the verdict inline.
pub fn build_response(model: &str, audit: &AuditResult, prompt_tokens: usize, text: &str) -> Value {
    let id = util::new_id("resp");
    let message_id = util::new_id("msg");
    let usage = usage_json(audit, prompt_tokens, text);
    let output = json!([message_item(&message_id, "completed", json!([output_text_part(text)]))]);
    let mut response = response_object(&id, model, "completed", output, usage);
    response["audit"] = serde_json::to_value(audit).unwrap_or(Value::Null);
    response
}
