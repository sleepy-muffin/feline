//! Server-Sent Events for the Responses API.
//!
//! Emits the same event sequence a real provider does: `response.created`,
//! `response.in_progress`, the output item / content part lifecycle, streamed
//! `response.output_text.delta` chunks, the corresponding `*.done` events, and
//! finally `response.completed`. Each event carries a monotonic
//! `sequence_number`, and all events share one response id and message id.

use axum::response::sse::Event;
use serde_json::{Value, json};

use crate::audit::AuditResult;
use crate::responses::{message_item, output_text_part, response_object, usage_json};
use crate::util;

/// Number of characters per streamed delta.
const DELTA_CHARS: usize = 24;

/// Ids that must stay identical across every event in one stream.
struct ResponseIds {
    response: String,
    message: String,
}

impl ResponseIds {
    fn new() -> Self {
        Self { response: util::new_id("resp"), message: util::new_id("msg") }
    }
}

/// Build the full event list for one Responses API stream.
pub fn stream_events(
    model: &str,
    audit: &AuditResult,
    prompt_tokens: usize,
    text: &str,
) -> Vec<Event> {
    let ids = ResponseIds::new();
    let message_id = ids.message.clone();
    let mut out = Vec::new();
    let mut seq = 0u64;

    // response.created + response.in_progress
    let created = base_response(&ids, model, "in_progress", json!([]), Value::Null);
    push(&mut out, "response.created", &mut seq, json!({ "response": created }));
    let in_progress = base_response(&ids, model, "in_progress", json!([]), Value::Null);
    push(&mut out, "response.in_progress", &mut seq, json!({ "response": in_progress }));

    // output item + content part lifecycle begins
    let empty_item = message_item(&message_id, "in_progress", json!([]));
    push(
        &mut out,
        "response.output_item.added",
        &mut seq,
        json!({ "output_index": 0, "item": empty_item }),
    );
    push(
        &mut out,
        "response.content_part.added",
        &mut seq,
        json!({
            "item_id": message_id,
            "output_index": 0,
            "content_index": 0,
            "part": output_text_part("")
        }),
    );

    // streamed text deltas
    for chunk in chunks(text) {
        push(
            &mut out,
            "response.output_text.delta",
            &mut seq,
            json!({
                "item_id": message_id,
                "output_index": 0,
                "content_index": 0,
                "delta": chunk,
                "logprobs": []
            }),
        );
    }

    // lifecycle ends
    push(
        &mut out,
        "response.output_text.done",
        &mut seq,
        json!({
            "item_id": message_id,
            "output_index": 0,
            "content_index": 0,
            "text": text,
            "logprobs": []
        }),
    );
    push(
        &mut out,
        "response.content_part.done",
        &mut seq,
        json!({
            "item_id": message_id,
            "output_index": 0,
            "content_index": 0,
            "part": output_text_part(text)
        }),
    );
    let done_item = message_item(&message_id, "completed", json!([output_text_part(text)]));
    push(
        &mut out,
        "response.output_item.done",
        &mut seq,
        json!({ "output_index": 0, "item": done_item }),
    );

    // response.completed with usage
    let usage = usage_json(audit, prompt_tokens, text);
    let output = json!([message_item(&message_id, "completed", json!([output_text_part(text)]))]);
    let completed = base_response(&ids, model, "completed", output, usage);
    push(&mut out, "response.completed", &mut seq, json!({ "response": completed }));

    // Generic SSE terminator; harmless for Responses parsers and helpful for
    // clients that reuse a Chat Completions style reader.
    out.push(Event::default().data("[DONE]"));
    out
}

fn push(out: &mut Vec<Event>, name: &str, seq: &mut u64, mut data: Value) {
    data["type"] = Value::String(name.to_string());
    data["sequence_number"] = Value::from(*seq);
    *seq += 1;
    out.push(Event::default().event(name).data(data.to_string()));
}

/// A `response` object with the extra fields a client may expect.
fn base_response(
    ids: &ResponseIds,
    model: &str,
    status: &str,
    output: Value,
    usage: Value,
) -> Value {
    let mut response = response_object(&ids.response, model, status, output, usage);
    response["error"] = Value::Null;
    response["incomplete_details"] = Value::Null;
    response["instructions"] = Value::Null;
    response["max_output_tokens"] = Value::Null;
    response["metadata"] = json!({});
    response["parallel_tool_calls"] = Value::Bool(true);
    response["previous_response_id"] = Value::Null;
    response["reasoning"] = Value::Null;
    response["store"] = Value::Bool(true);
    response["temperature"] = json!(1.0);
    response["text"] = json!({ "format": { "type": "text" } });
    response["tool_choice"] = Value::String("auto".to_string());
    response["tools"] = json!([]);
    response["top_p"] = json!(1.0);
    response["truncation"] = Value::String("disabled".to_string());
    response["user"] = Value::Null;
    response
}

fn chunks(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(DELTA_CHARS).map(|chunk| chunk.iter().collect()).collect()
}
