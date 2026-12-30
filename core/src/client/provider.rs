use std::collections::{BTreeMap, HashSet};
use std::sync::mpsc::Sender;

use base64::Engine;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::log::LogEntry;
use crate::api::model::{ApiKind, Picture, RequestItem, Retry, StreamMsg, ToolCall};
use crate::utils::simple;

// --- Responses API event shapes ---

#[derive(Deserialize)]
struct ResponsesEvent {
    #[serde(rename = "type")]
    kind: String,
    delta: Option<String>,
    message: Option<String>,
    /// Kept raw: a reasoning item must be replayed byte-for-byte, including fields
    /// this client does not interpret (`encrypted_content`, for example).
    item: Option<Value>,
    response: Option<ResponseInfo>,
}

#[derive(Deserialize)]
struct ResponseInfo {
    id: Option<String>,
    error: Option<ResponseError>,
    usage: Option<ResponsesUsage>,
    incomplete_details: Option<IncompleteDetails>,
    output: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct IncompleteDetails {
    reason: Option<String>,
}

#[derive(Deserialize)]
struct ResponsesUsage {
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct ResponseError {
    message: Option<String>,
}

// --- Chat Completions chunk shapes ---

#[derive(Deserialize)]
struct ChatChunk {
    id: Option<String>,
    #[serde(default)]
    choices: Vec<ChatChoice>,
    error: Option<ApiError>,
    usage: Option<ChatUsage>,
}

#[derive(Deserialize)]
struct ChatChoice {
    delta: Option<ChatDelta>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChatDelta {
    content: Option<String>,
    /// DeepSeek-family reasoning text. `reasoning` is the name used by several
    /// OpenAI-compatible servers for the same field.
    reasoning_content: Option<String>,
    reasoning: Option<String>,
    tool_calls: Option<Vec<ChatToolCall>>,
}

#[derive(Deserialize)]
struct ChatToolCall {
    index: Option<usize>,
    id: Option<String>,
    function: Option<ChatFunction>,
}

#[derive(Deserialize)]
struct ChatFunction {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct ChatUsage {
    prompt_tokens: Option<i64>,
    completion_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct ApiError {
    message: Option<String>,
}

fn responses_body(
    model: &str,
    effort: &str,
    instructions: Option<&str>,
    max_output_tokens: i64,
    items: &[RequestItem],
    tools: &[Value],
) -> Value {
    let mut input: Vec<Value> = Vec::with_capacity(items.len());
    for item in items {
        match item {
            RequestItem::Message { role, content, pictures } => {
                input.push(responses_message(role, content, pictures));
            }
            RequestItem::Reasoning { payload } => {
                // An empty payload means the thought came from Chat Completions and
                // has no Responses item form; nothing to replay.
                if let Ok(value) = serde_json::from_str::<Value>(payload) {
                    input.push(value);
                }
            }
            RequestItem::ToolCall { call_id, name, arguments } => input.push(json!({
                "type": "function_call",
                "call_id": call_id,
                "name": name,
                "arguments": arguments,
            })),
            RequestItem::ToolResult { call_id, output } => input.push(json!({
                "type": "function_call_output",
                "call_id": call_id,
                "output": output,
            })),
        }
    }

    let mut body = json!({
        "model": model,
        "input": input,
        "stream": true,
        // Stateless requests must carry reasoning items back, including the
        // encrypted form of hidden reasoning; ask the server to include it.
        "include": ["reasoning.encrypted_content"],
    });
    if !effort.is_empty() {
        body["reasoning"] = json!({ "effort": effort });
    }
    if let Some(instructions) = instructions {
        body["instructions"] = json!(instructions);
    }
    if max_output_tokens > 0 {
        body["max_output_tokens"] = json!(max_output_tokens);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    }
    body
}

/// A data URL the image fields accept. The bytes are the stored derivative, so the
/// same picture produces the same URL on every replay.
fn data_url(picture: &Picture) -> String {
    format!(
        "data:{};base64,{}",
        Picture::MEDIA_TYPE,
        base64::engine::general_purpose::STANDARD.encode(&picture.data)
    )
}

/// A Responses message. Plain text stays a string; pictures turn it into a content
/// array of `input_text` and `input_image` parts.
fn responses_message(role: &str, content: &str, pictures: &[Picture]) -> Value {
    if pictures.is_empty() {
        return json!({ "type": "message", "role": role, "content": content });
    }
    let mut parts: Vec<Value> = Vec::with_capacity(pictures.len() + 1);
    if !content.is_empty() {
        parts.push(json!({ "type": "input_text", "text": content }));
    }
    for picture in pictures {
        parts.push(json!({ "type": "input_image", "image_url": data_url(picture) }));
    }
    json!({ "type": "message", "role": role, "content": parts })
}

/// A Chat Completions message with pictures: `text` and `image_url` parts.
fn chat_message(role: &str, content: &str, pictures: &[Picture]) -> Value {
    if pictures.is_empty() {
        return json!({ "role": role, "content": content });
    }
    let mut parts: Vec<Value> = Vec::with_capacity(pictures.len() + 1);
    if !content.is_empty() {
        parts.push(json!({ "type": "text", "text": content }));
    }
    for picture in pictures {
        parts.push(json!({ "type": "image_url", "image_url": { "url": data_url(picture) } }));
    }
    json!({ "role": role, "content": parts })
}

fn chat_body(
    model: &str,
    effort: &str,
    instructions: Option<&str>,
    max_output_tokens: i64,
    items: &[RequestItem],
    tools: &[Value],
) -> Value {
    #[derive(Default)]
    struct Pending {
        content: String,
        calls: Vec<Value>,
    }

    /// Chat wants assistant text and its tool calls in one message, followed by
    /// the `tool` messages that answer them.
    fn flush(pending: &mut Pending, entries: &mut Vec<Value>) {
        if pending.content.is_empty() && pending.calls.is_empty() {
            return;
        }
        let mut entry = json!({ "role": "assistant", "content": pending.content });
        if !pending.calls.is_empty() {
            entry["tool_calls"] = json!(std::mem::take(&mut pending.calls));
        }
        entries.push(entry);
        pending.content.clear();
    }

    let mut entries: Vec<Value> = Vec::with_capacity(items.len() + 1);
    if let Some(instructions) = instructions {
        entries.push(json!({ "role": "system", "content": instructions }));
    }

    // A result whose call is not in the window (its call was compacted away, or a
    // turn was stopped) would be rejected by the server, so it is dropped.
    let known: HashSet<&str> = items
        .iter()
        .filter_map(|item| match item {
            RequestItem::ToolCall { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();

    let mut pending = Pending::default();
    for item in items {
        match item {
            RequestItem::Message { role, content, .. } if role == "assistant" => {
                if !pending.content.is_empty() {
                    pending.content.push('\n');
                }
                pending.content.push_str(content);
            }
            RequestItem::Message { role, content, pictures } => {
                flush(&mut pending, &mut entries);
                entries.push(chat_message(role, content, pictures));
            }
            // Chat has no item form for thoughts and rejects reasoning text being
            // replayed, so they are dropped here.
            RequestItem::Reasoning { .. } => {}
            RequestItem::ToolCall { call_id, name, arguments } => {
                pending.calls.push(json!({
                    "id": call_id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments },
                }));
            }
            RequestItem::ToolResult { call_id, output } => {
                if !known.contains(call_id.as_str()) {
                    continue;
                }
                flush(&mut pending, &mut entries);
                entries.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": output,
                }));
            }
        }
    }
    flush(&mut pending, &mut entries);

    let mut body = json!({
        "model": model,
        "messages": entries,
        "stream": true,
        // Ask the server to send token usage in the final chunk.
        "stream_options": { "include_usage": true },
    });
    // "none" is omitted: OpenAI rejects an explicit "none" effort, and a model
    // that does not reason ignores the field anyway.
    if !effort.is_empty() && effort != "none" {
        body["reasoning_effort"] = json!(effort);
    }
    if max_output_tokens > 0 {
        body["max_tokens"] = json!(max_output_tokens);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    }
    body
}

/// Stream an assistant reply in the chosen dialect, emitting `StreamMsg::Delta`.
#[allow(clippy::too_many_arguments)]
pub async fn run_reply(
    api: ApiKind,
    base_url: &str,
    api_key: &str,
    accept_invalid_certs: bool,
    model: &str,
    effort: &str,
    instructions: Option<&str>,
    max_output_tokens: i64,
    max_input_tokens: i64,
    retry: Retry,
    items: &[RequestItem],
    tools: &[Value],
    tx: Sender<StreamMsg>,
    notify: impl Fn() + Send,
) -> anyhow::Result<()> {
    let estimated = crate::utils::context::estimate_input_tokens(instructions, items, tools);
    crate::utils::context::check_input_limit(max_input_tokens, estimated)?;
    run_stream(
        api,
        base_url,
        api_key,
        accept_invalid_certs,
        model,
        effort,
        instructions,
        max_output_tokens,
        false,
        retry,
        items,
        tools,
        tx,
        notify,
    )
    .await
}

/// Stream a summarizer response, emitting `StreamMsg::CompactDelta` so the UI can
/// draw the growing recap without ever persisting it as assistant text.
#[allow(clippy::too_many_arguments)]
pub async fn run_compaction(
    api: ApiKind,
    base_url: &str,
    api_key: &str,
    accept_invalid_certs: bool,
    model: &str,
    effort: &str,
    instructions: Option<&str>,
    max_output_tokens: i64,
    max_input_tokens: i64,
    retry: Retry,
    items: &[RequestItem],
    tools: &[Value],
    tx: Sender<StreamMsg>,
    notify: impl Fn() + Send,
) -> anyhow::Result<()> {
    let estimated = crate::utils::context::estimate_input_tokens(instructions, items, tools);
    crate::utils::context::check_input_limit(max_input_tokens, estimated)?;
    run_stream(
        api,
        base_url,
        api_key,
        accept_invalid_certs,
        model,
        effort,
        instructions,
        max_output_tokens,
        true,
        retry,
        items,
        tools,
        tx,
        notify,
    )
    .await
}

#[derive(Default)]
struct StreamState {
    response_id: Option<String>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    finish_reason: Option<String>,
    tool_calls: Vec<ToolCall>,
    /// Chat streams a call across many chunks, keyed by `index`; the id and name
    /// arrive first, then argument fragments.
    chat_calls: BTreeMap<usize, ChatCall>,
    /// Whether any reasoning arrived as deltas, so a completed reasoning item does
    /// not repeat the same thought.
    reasoning_seen: bool,
    /// Reasoning item ids already absorbed, so `output_item.done` and
    /// `response.completed` cannot persist the same item twice. Keyed by id: the
    /// two events serialize one item slightly differently (the `done` copy may
    /// carry `encrypted_content`, the `completed` copy may not), so a whole-payload
    /// key would treat them as distinct.
    reasoning_seen_ids: HashSet<String>,
}

#[derive(Default)]
struct ChatCall {
    id: String,
    name: String,
    arguments: String,
}

impl StreamState {
    fn push_call(&mut self, call: ToolCall) {
        if let Some(existing) = self.tool_calls.iter_mut().find(|c| c.id == call.id) {
            if existing.name.is_empty() {
                existing.name = call.name;
            }
            if existing.arguments.is_empty() {
                existing.arguments = call.arguments;
            }
        } else {
            self.tool_calls.push(call);
        }
    }

    /// Returns `(summary text, raw payload)` for a reasoning item; `None` otherwise.
    fn absorb_responses_item(&mut self, item: &Value) -> Option<(String, String)> {
        match item["type"].as_str() {
            Some("reasoning") => {
                let payload = item.to_string();
                // The same item arrives from both `response.output_item.done` and
                // `response.completed`, serialized slightly differently, so dedupe by
                // the stable item id rather than the whole payload.
                let key = item["id"].as_str().map(str::to_owned).unwrap_or_else(|| payload.clone());
                if !self.reasoning_seen_ids.insert(key) {
                    return None;
                }
                Some((reasoning_text(item), payload))
            }
            Some("function_call") => {
                let call_id = item["call_id"].as_str()?.to_owned();
                let name = item["name"].as_str()?.to_owned();
                let arguments = item["arguments"].as_str()?.to_owned();
                self.push_call(ToolCall { id: call_id, name, arguments });
                None
            }
            _ => None,
        }
    }

    fn finish_chat_calls(&mut self) {
        let calls: Vec<ToolCall> = self
            .chat_calls
            .values()
            .filter(|call| !call.id.is_empty())
            .map(|call| ToolCall {
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
            })
            .collect();
        for call in calls {
            self.push_call(call);
        }
        self.chat_calls.clear();
    }
}

/// Stream a request in the chosen dialect, retrying transient failures.
///
/// `notify` is called after each emission so the UI can request a repaint.
#[allow(clippy::too_many_arguments)]
async fn run_stream(
    api: ApiKind,
    base_url: &str,
    api_key: &str,
    accept_invalid_certs: bool,
    model: &str,
    effort: &str,
    instructions: Option<&str>,
    max_output_tokens: i64,
    compact: bool,
    retry: Retry,
    items: &[RequestItem],
    tools: &[Value],
    tx: Sender<StreamMsg>,
    notify: impl Fn() + Send,
) -> anyhow::Result<()> {
    let client =
        reqwest::Client::builder().danger_accept_invalid_certs(accept_invalid_certs).build()?;

    let mut remaining = retry.times;
    loop {
        match attempt_stream(
            &client,
            api,
            base_url,
            api_key,
            model,
            effort,
            instructions,
            max_output_tokens,
            compact,
            items,
            tools,
            &tx,
            &notify,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(failure) if failure.can_retry(remaining) => {
                remaining -= 1;
                let delay = retry.interval;
                let attempt = retry.times - remaining;
                let _ = tx.send(StreamMsg::Retry(format!(
                    "Request failed ({}); retrying in {:.0}s [{attempt}/{}]",
                    failure.error,
                    delay.as_secs_f32(),
                    retry.times
                )));
                notify();
                // A user stop aborts the task; that cancels this sleep too, so a
                // deliberate stop never turns into another attempt.
                tokio::time::sleep(delay).await;
            }
            Err(failure) => return Err(failure.error),
        }
    }
}

/// One failed attempt, classified for the retry loop.
struct StreamFailure {
    error: anyhow::Error,
    /// Whether trying again could plausibly succeed (transport, 429, 5xx).
    retryable: bool,
    /// Whether response data already reached the UI, so a retry would duplicate it.
    emitted: bool,
}

impl StreamFailure {
    /// Only retry transient failures that have not started a visible stream, and
    /// only while attempts remain.
    fn can_retry(&self, remaining: u32) -> bool {
        self.retryable && !self.emitted && remaining > 0
    }
}

/// Make one request and stream its body, emitting `StreamMsg`s as they arrive.
#[allow(clippy::too_many_arguments)]
async fn attempt_stream(
    client: &reqwest::Client,
    api: ApiKind,
    base_url: &str,
    api_key: &str,
    model: &str,
    effort: &str,
    instructions: Option<&str>,
    max_output_tokens: i64,
    compact: bool,
    items: &[RequestItem],
    tools: &[Value],
    tx: &Sender<StreamMsg>,
    notify: &impl Fn(),
) -> Result<(), StreamFailure> {
    let (url, mut body) = match api {
        ApiKind::Responses => (
            format!("{base_url}/v1/responses"),
            responses_body(model, effort, instructions, max_output_tokens, items, tools),
        ),
        ApiKind::ChatCompletions => (
            format!("{base_url}/v1/chat/completions"),
            chat_body(model, effort, instructions, max_output_tokens, items, tools),
        ),
    };
    // A summarizer carries the reply's tools only so its serialized prompt prefix
    // stays identical; the note must never be replaced by a tool call instead.
    if compact && !tools.is_empty() {
        body["tool_choice"] = json!("none");
    }

    let title = match (api, compact) {
        (ApiKind::Responses, false) => "Responses · reply",
        (ApiKind::Responses, true) => "Responses · compaction",
        (ApiKind::ChatCompletions, false) => "Chat completions · reply",
        (ApiKind::ChatCompletions, true) => "Chat completions · compaction",
    };
    // The log keeps the exact bodies this turn sends and receives. It is sent once,
    // when the exchange ends, so the response is a single message rather than one
    // per streamed chunk.
    let mut entry = LogEntry {
        at: simple::now_epoch(),
        title: title.to_owned(),
        status: String::new(),
        request: serde_json::to_string_pretty(&body).unwrap_or_else(|_| body.to_string()),
        response: String::new(),
    };

    let response = match client.post(&url).bearer_auth(api_key).json(&body).send().await {
        Ok(response) => response,
        Err(err) => {
            entry.status = "request failed".to_owned();
            entry.response = err.to_string();
            emit_log(tx, notify, entry);
            return Err(StreamFailure { error: err.into(), retryable: true, emitted: false });
        }
    };

    // Surface the server's own error body — a bare status hides the reason.
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        entry.status = status.to_string();
        entry.response = text.clone();
        emit_log(tx, notify, entry);
        // 429 and 5xx (plus a request timeout) are transient; a 4xx is not.
        let retryable = status.is_server_error() || matches!(status.as_u16(), 408 | 429);
        return Err(StreamFailure {
            error: anyhow::anyhow!("HTTP {status}: {text}"),
            retryable,
            emitted: false,
        });
    }

    let mut stream = response.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    let mut state = StreamState::default();
    // Once any data line has been parsed, a retry would replay it into the
    // transcript, so the retry loop must leave the decision to the user.
    let mut streamed = false;

    // SSE frames are newline-delimited, and a chunk may split a line or a
    // multi-byte character, so buffer raw bytes and only consume complete lines.
    loop {
        let chunk = match stream.next().await {
            Some(Ok(chunk)) => chunk,
            Some(Err(err)) => {
                entry.status = format!("{status} · stream error");
                emit_log(tx, notify, entry);
                return Err(StreamFailure {
                    error: err.into(),
                    retryable: true,
                    emitted: streamed,
                });
            }
            None => break,
        };
        buf.extend_from_slice(&chunk);

        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\r', '\n']);

            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data.is_empty() || data == "[DONE]" {
                continue;
            }

            streamed = true;
            entry.response.push_str(data);
            entry.response.push('\n');

            let handled = match api {
                ApiKind::Responses => handle_responses(data, tx, notify, compact, &mut state),
                ApiKind::ChatCompletions => handle_chat(data, tx, notify, compact, &mut state),
            };
            if let Err(err) = handled {
                entry.status = format!("{status} · parse error");
                emit_log(tx, notify, entry);
                return Err(StreamFailure { error: err, retryable: false, emitted: true });
            }
        }
    }

    entry.status = status.to_string();
    emit_log(tx, notify, entry);

    state.finish_chat_calls();
    let response_id = state.response_id.take();
    let input_tokens = state.input_tokens;
    let output_tokens = state.output_tokens;
    let finish_reason = state.finish_reason.take();
    let tool_calls = std::mem::take(&mut state.tool_calls);
    let _ = tx.send(StreamMsg::Done {
        response_id,
        input_tokens,
        output_tokens,
        finish_reason,
        tool_calls,
    });
    notify();
    Ok(())
}

/// Hand a finished exchange to the log window and wake it to draw.
fn emit_log(tx: &Sender<StreamMsg>, notify: &impl Fn(), entry: LogEntry) {
    let _ = tx.send(StreamMsg::Log(entry));
    notify();
}

fn emit_delta(tx: &Sender<StreamMsg>, compact: bool, delta: String) {
    let msg = if compact { StreamMsg::CompactDelta(delta) } else { StreamMsg::Delta(delta) };
    let _ = tx.send(msg);
}

/// Thoughts are a reader-facing extra, so a summarizer request does not surface
/// them. Returns whether anything was emitted.
fn emit_reasoning(tx: &Sender<StreamMsg>, compact: bool, text: String) -> bool {
    if compact || text.is_empty() {
        return false;
    }
    let _ = tx.send(StreamMsg::ReasoningDelta(text));
    true
}

/// The reader-facing text of a reasoning item. Hidden reasoning may carry none.
fn reasoning_text(item: &Value) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for key in ["summary", "content"] {
        if let Some(array) = item.get(key).and_then(Value::as_array) {
            for part in array {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        parts.push(text);
                    }
                }
            }
        }
    }
    parts.join("\n")
}

/// A finished Responses item holds either a tool call or a reasoning item. The
/// reasoning payload is always kept for replay; its text only feeds the live
/// view when no deltas were streamed.
fn emit_item(
    tx: &Sender<StreamMsg>,
    notify: &impl Fn(),
    compact: bool,
    state: &mut StreamState,
    item: &Value,
) {
    let Some((text, payload)) = state.absorb_responses_item(item) else {
        return;
    };
    if compact {
        return;
    }
    let _ = tx.send(StreamMsg::ReasoningItem { text: text.clone(), payload });
    if !text.is_empty() && !state.reasoning_seen {
        state.reasoning_seen = true;
        emit_reasoning(tx, compact, text);
    }
    notify();
}

fn handle_responses(
    data: &str,
    tx: &Sender<StreamMsg>,
    notify: &impl Fn(),
    compact: bool,
    state: &mut StreamState,
) -> anyhow::Result<()> {
    let Ok(event) = serde_json::from_str::<ResponsesEvent>(data) else {
        return Ok(());
    };

    match event.kind.as_str() {
        "response.output_text.delta" => {
            if let Some(delta) = event.delta {
                emit_delta(tx, compact, delta);
                notify();
            }
        }
        "response.reasoning_summary_text.delta"
        | "response.reasoning_text.delta"
        | "response.reasoning_summary.delta" => {
            if let Some(delta) = event.delta {
                if emit_reasoning(tx, compact, delta) {
                    state.reasoning_seen = true;
                    notify();
                }
            }
        }
        "response.output_item.done" => {
            if let Some(item) = event.item {
                emit_item(tx, notify, compact, state, &item);
            }
        }
        "response.completed" | "response.incomplete" => {
            if let Some(resp) = event.response {
                state.response_id = resp.id;
                if let Some(usage) = resp.usage {
                    if let Some(input) = usage.input_tokens {
                        state.input_tokens = Some(input);
                    }
                    if let Some(output) = usage.output_tokens {
                        state.output_tokens = Some(output);
                    }
                }
                let finish = resp
                    .incomplete_details
                    .and_then(|details| details.reason)
                    .filter(|reason| !reason.is_empty())
                    .map(|reason| match reason.as_str() {
                        "max_output_tokens" => "length".to_owned(),
                        _ => reason,
                    })
                    .or_else(|| (event.kind == "response.completed").then(|| "stop".to_owned()));
                if let Some(reason) = finish {
                    state.finish_reason = Some(reason);
                }
                if let Some(output) = resp.output {
                    for item in output {
                        emit_item(tx, notify, compact, state, &item);
                    }
                }
            }
        }
        "response.failed" => {
            // Failure arrives mid-stream, so it is an event, not a status.
            if let Some(msg) = event.response.and_then(|r| r.error).and_then(|e| e.message) {
                anyhow::bail!("{msg}");
            }
        }
        "error" => {
            if let Some(msg) = event.message {
                anyhow::bail!("{msg}");
            }
        }
        _ => {}
    }
    Ok(())
}

fn handle_chat(
    data: &str,
    tx: &Sender<StreamMsg>,
    notify: &impl Fn(),
    compact: bool,
    state: &mut StreamState,
) -> anyhow::Result<()> {
    let Ok(chunk) = serde_json::from_str::<ChatChunk>(data) else {
        return Ok(());
    };

    if let Some(err) = chunk.error {
        if let Some(msg) = err.message {
            anyhow::bail!("{msg}");
        }
    }

    if state.response_id.is_none() {
        state.response_id = chunk.id;
    }

    if let Some(usage) = chunk.usage {
        if let Some(prompt) = usage.prompt_tokens {
            state.input_tokens = Some(prompt);
        }
        if let Some(completion) = usage.completion_tokens {
            state.output_tokens = Some(completion);
        }
    }

    for choice in chunk.choices {
        if let Some(reason) = choice.finish_reason {
            if !reason.is_empty() {
                state.finish_reason = Some(reason);
            }
        }
        let Some(delta) = choice.delta else {
            continue;
        };
        let mut emitted = false;
        if let Some(text) = delta.content {
            if !text.is_empty() {
                emit_delta(tx, compact, text);
                emitted = true;
            }
        }
        let thought = delta.reasoning_content.or(delta.reasoning);
        if let Some(text) = thought {
            if emit_reasoning(tx, compact, text) {
                state.reasoning_seen = true;
                emitted = true;
            }
        }
        if let Some(calls) = delta.tool_calls {
            for (position, call) in calls.into_iter().enumerate() {
                let index = call.index.unwrap_or(position);
                let accum = state.chat_calls.entry(index).or_default();
                if let Some(id) = call.id {
                    if !id.is_empty() {
                        accum.id = id;
                    }
                }
                if let Some(function) = call.function {
                    if let Some(name) = function.name {
                        if !name.is_empty() {
                            accum.name = name;
                        }
                    }
                    if let Some(arguments) = function.arguments {
                        accum.arguments.push_str(&arguments);
                    }
                }
            }
        }
        if emitted {
            notify();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assistant(text: &str) -> RequestItem {
        RequestItem::message("assistant", text)
    }

    fn user(text: &str) -> RequestItem {
        RequestItem::message("user", text)
    }

    #[test]
    fn only_transient_unstreamed_failures_are_retried() {
        let failure = |retryable, emitted| StreamFailure {
            error: anyhow::anyhow!("boom"),
            retryable,
            emitted,
        };
        assert!(failure(true, false).can_retry(1));
        assert!(!failure(true, false).can_retry(0), "no attempts left");
        assert!(!failure(false, false).can_retry(1), "a 4xx is not transient");
        assert!(!failure(true, true).can_retry(1), "a started stream would duplicate");
    }

    #[test]
    fn responses_body_uses_flat_tool_items() {
        let items = vec![
            user("hi"),
            RequestItem::ToolCall {
                call_id: "c1".to_owned(),
                name: "terminal".to_owned(),
                arguments: r#"{"command":"ls"}"#.to_owned(),
            },
            RequestItem::ToolResult { call_id: "c1".to_owned(), output: "file".to_owned() },
        ];
        let tools = vec![json!({"type": "function", "name": "terminal"})];
        let body = responses_body("m", "high", None, 0, &items, &tools);

        assert_eq!(body["input"][0]["type"], "message");
        assert_eq!(body["input"][1]["type"], "function_call");
        assert_eq!(body["input"][1]["call_id"], "c1");
        assert_eq!(body["input"][2]["type"], "function_call_output");
        assert_eq!(body["tools"][0]["name"], "terminal");
        assert_eq!(body["tool_choice"], "auto");
    }

    #[test]
    fn chat_body_groups_text_and_calls() {
        let items = vec![
            assistant("thinking"),
            RequestItem::ToolCall {
                call_id: "c1".to_owned(),
                name: "terminal".to_owned(),
                arguments: r#"{"command":"ls"}"#.to_owned(),
            },
            RequestItem::ToolResult { call_id: "c1".to_owned(), output: "file".to_owned() },
            user("next"),
        ];
        let body = chat_body("m", "high", Some("be nice"), 0, &items, &[]);
        let messages = body["messages"].as_array().expect("messages");

        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"], "thinking");
        assert_eq!(messages[1]["tool_calls"][0]["id"], "c1");
        assert_eq!(messages[1]["tool_calls"][0]["function"]["name"], "terminal");
        assert_eq!(messages[2]["role"], "tool");
        assert_eq!(messages[2]["tool_call_id"], "c1");
        assert_eq!(messages[3]["role"], "user");
        assert_eq!(messages[3]["content"], "next");
    }

    #[test]
    fn chat_body_drops_orphan_tool_results() {
        let items = vec![
            RequestItem::ToolResult { call_id: "gone".to_owned(), output: "stale".to_owned() },
            user("hi"),
        ];
        let body = chat_body("m", "high", None, 0, &items, &[]);
        let messages = body["messages"].as_array().expect("messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["role"], "user");
    }

    fn sample_picture() -> Picture {
        Picture {
            id: 0,
            message_id: 1,
            caption: "page.png".to_owned(),
            width: 4,
            height: 4,
            sha256: String::new(),
            data: vec![1, 2, 3],
        }
    }

    #[test]
    fn both_families_carry_pictures_as_image_parts() {
        let items = vec![RequestItem::Message {
            role: "user".to_owned(),
            content: "see".to_owned(),
            pictures: vec![sample_picture()],
        }];

        let responses = responses_body("m", "high", None, 0, &items, &[]);
        let parts = responses["input"][0]["content"].as_array().expect("content parts");
        assert_eq!(parts[0]["type"], "input_text");
        assert_eq!(parts[0]["text"], "see");
        assert_eq!(parts[1]["type"], "input_image");
        let url = parts[1]["image_url"].as_str().expect("data url");
        assert_eq!(url, "data:image/jpeg;base64,AQID");

        let chat = chat_body("m", "high", None, 0, &items, &[]);
        let parts = chat["messages"][0]["content"].as_array().expect("content parts");
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(parts[1]["image_url"]["url"], url, "both families send identical bytes");
    }

    #[test]
    fn a_picture_alone_is_an_image_part() {
        let items = vec![RequestItem::Message {
            role: "user".to_owned(),
            content: String::new(),
            pictures: vec![sample_picture()],
        }];
        let body = chat_body("m", "high", None, 0, &items, &[]);
        let parts = body["messages"][0]["content"].as_array().expect("content parts");
        assert_eq!(parts.len(), 1, "no empty text part");
        assert_eq!(parts[0]["type"], "image_url");
    }

    #[test]
    fn chat_stream_accumulates_tool_arguments() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let notify = || {};
        let mut state = StreamState::default();

        let chunks = [
            r#"{"id":"r","choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"terminal","arguments":"{\"comm"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"and\":\"ls\"}"}}]}}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":7}}"#,
        ];
        for chunk in chunks {
            handle_chat(chunk, &tx, &notify, false, &mut state).expect("chunk");
        }
        state.finish_chat_calls();

        assert_eq!(state.input_tokens, Some(11));
        assert_eq!(state.output_tokens, Some(7));
        assert_eq!(state.tool_calls.len(), 1);
        assert_eq!(state.tool_calls[0].id, "c1");
        assert_eq!(state.tool_calls[0].name, "terminal");
        assert_eq!(state.tool_calls[0].arguments, r#"{"command":"ls"}"#);
    }

    fn drain(rx: std::sync::mpsc::Receiver<StreamMsg>) -> (String, String) {
        let mut thoughts = String::new();
        let mut answer = String::new();
        for msg in rx.try_iter() {
            match msg {
                StreamMsg::ReasoningDelta(text) => thoughts.push_str(&text),
                StreamMsg::Delta(text) => answer.push_str(&text),
                _ => {}
            }
        }
        (thoughts, answer)
    }

    #[test]
    fn chat_streams_reasoning_content() {
        let (tx, rx) = std::sync::mpsc::channel();
        let notify = || {};
        let mut state = StreamState::default();

        let chunks = [
            r#"{"choices":[{"delta":{"reasoning_content":"pon"}}]}"#,
            r#"{"choices":[{"delta":{"reasoning":"der"}}]}"#,
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
        ];
        for chunk in chunks {
            handle_chat(chunk, &tx, &notify, false, &mut state).expect("chunk");
        }

        let (thoughts, answer) = drain(rx);
        assert_eq!(thoughts, "ponder");
        assert_eq!(answer, "hi");
    }

    #[test]
    fn responses_streams_reasoning_deltas_once() {
        let (tx, rx) = std::sync::mpsc::channel();
        let notify = || {};
        let mut state = StreamState::default();

        let events = [
            r#"{"type":"response.reasoning_summary_text.delta","delta":"think"}"#,
            // A completed reasoning item must not repeat the streamed thought.
            r#"{"type":"response.output_item.done","item":{"type":"reasoning","summary":[{"text":"think"}]}}"#,
            r#"{"type":"response.output_text.delta","delta":"hi"}"#,
        ];
        for event in events {
            handle_responses(event, &tx, &notify, false, &mut state).expect("event");
        }

        let (thoughts, answer) = drain(rx);
        assert_eq!(thoughts, "think");
        assert_eq!(answer, "hi");
    }

    #[test]
    fn responses_dedupes_a_reasoning_item_across_events() {
        let (tx, rx) = std::sync::mpsc::channel();
        let notify = || {};
        let mut state = StreamState::default();

        // The same item arrives twice, serialized differently: the `done` copy
        // carries an empty `encrypted_content`, the `completed` copy does not.
        let events = [
            r#"{"type":"response.output_item.done","item":{"type":"reasoning","id":"rs_1","encrypted_content":"","summary":[{"text":"think"}]}}"#,
            r#"{"type":"response.completed","response":{"id":"resp_1","output":[{"type":"reasoning","id":"rs_1","summary":[{"text":"think"}]}]}}"#,
        ];
        for event in events {
            handle_responses(event, &tx, &notify, false, &mut state).expect("event");
        }

        let items =
            rx.try_iter().filter(|msg| matches!(msg, StreamMsg::ReasoningItem { .. })).count();
        assert_eq!(items, 1, "the reasoning item is absorbed once");
    }

    #[test]
    fn responses_item_carries_reasoning_without_deltas() {
        let (tx, rx) = std::sync::mpsc::channel();
        let notify = || {};
        let mut state = StreamState::default();

        let event = r#"{"type":"response.output_item.done","item":{"type":"reasoning","content":[{"text":"quiet thought"}]}}"#;
        handle_responses(event, &tx, &notify, false, &mut state).expect("event");

        let mut payload = None;
        for msg in rx.try_iter() {
            if let StreamMsg::ReasoningItem { payload: item, .. } = msg {
                payload = Some(item);
            }
        }
        let payload = payload.expect("reasoning item");
        assert!(payload.contains("quiet thought"));
    }

    #[test]
    fn responses_replays_reasoning_payloads() {
        let payload = r#"{"type":"reasoning","id":"rs_1","encrypted_content":"abc"}"#;
        let items = vec![
            RequestItem::Reasoning { payload: payload.to_owned() },
            RequestItem::Reasoning { payload: String::new() },
            user("hi"),
        ];
        let body = responses_body("m", "high", None, 0, &items, &[]);
        let input = body["input"].as_array().expect("input");

        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["type"], "reasoning");
        assert_eq!(input[0]["id"], "rs_1");
        assert_eq!(input[0]["encrypted_content"], "abc");
        assert_eq!(input[1]["type"], "message");
        assert_eq!(body["include"][0], "reasoning.encrypted_content");
    }

    #[test]
    fn chat_drops_reasoning_items() {
        let items = vec![
            RequestItem::Reasoning { payload: r#"{"type":"reasoning"}"#.to_owned() },
            user("hi"),
        ];
        let body = chat_body("m", "high", None, 0, &items, &[]);
        let messages = body["messages"].as_array().expect("messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["role"], "user");
    }
}
