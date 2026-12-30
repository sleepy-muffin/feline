//! The one door between a turn and the provider.
//!
//! [`request_stream`] is the only entry point a turn may use. It infers the
//! thread, its preset, its rules and its head from the store, builds the request
//! items with the same builders the reply path uses, sends them, and returns the
//! result with the bookkeeping its caller needs. [`run_stream`] performs the send
//! itself and is private to this file, so no sibling can reach the transport with
//! a differently shaped request.

use std::time::{Duration, Instant};

use anyhow::anyhow;

use crate::api::log;
use crate::api::model::{ApiKind, Preset, RequestItem, StreamMsg, ToolCall, TurnSink};
use crate::client::provider as api;
use crate::store::db::Db;
use crate::utils::text;

use super::request::{
    RequestHead, effective_preset, note_directive, plan_fold, plan_head, plan_request,
};

/// Core appends `/v1/...` itself, while presets may store the OpenAI-style base
/// with a trailing `/v1`. Strip it so both agree.
fn normalize_base(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    trimmed.strip_suffix("/v1").unwrap_or(trimmed).trim_end_matches('/').to_owned()
}

enum StreamKind {
    Reply { max_words: i64, max_paragraphs: i64 },
    Compact,
}

/// What one streamed request produced.
#[derive(Default)]
pub struct RequestResult {
    pub(super) text: String,
    pub(super) reasoning: String,
    /// Finished reasoning items as (reader-facing text, raw payload).
    pub(super) reasoning_items: Vec<(String, String)>,
    pub(super) input_tokens: Option<i64>,
    pub(super) output_tokens: Option<i64>,
    pub(super) finish_reason: Option<String>,
    pub(super) tool_calls: Vec<ToolCall>,
    pub(super) stopped_by_user: bool,
    pub(super) limit_reached: bool,
    pub(super) timed_out: bool,
    /// A transport or timeout failure that happened after some output had already
    /// reached the reader; the partial reply is kept but the turn reports the error.
    pub(super) error: Option<String>,
}

struct TaskFailure {
    message: String,
    transport: bool,
}

/// What a request needs from the host that the store does not hold: the active
/// preset index (the fallback for a thread that never chose one), the shared
/// directories, and whether an embedded browser is attached. Everything else —
/// the thread, its preset, its rules, its head — belongs to the thread and is
/// read from the store by its id.
pub struct TurnEnvironment<'a> {
    pub(super) active: usize,
    pub(super) shared_directories: &'a [String],
    pub(super) browser: bool,
}

/// One request that has already streamed, with the bookkeeping its caller needs.
pub struct StreamedRequest {
    pub(super) result: RequestResult,
    /// What the request inspector shows: the reply's transcript projection, or the
    /// summarizer's note directive.
    pub(super) prompt: String,
    /// The system message this request carried.
    pub(super) system: String,
    /// Estimated input weight, used when the provider reports no usage.
    pub(super) input_estimate: i64,
    /// The rows a summarizer's note replaces; empty for a reply.
    pub(super) folded_turn_ids: Vec<i64>,
}

/// The request a streamed call sends, whichever kind it is. One shape for the send,
/// the result and the bookkeeping, so the two kinds differ only in how the shape is
/// filled, never in what happens to it.
struct PlannedRequest {
    prompt: String,
    items: Vec<RequestItem>,
    folded_turn_ids: Vec<i64>,
    max_output_tokens: i64,
    kind: StreamKind,
}

/// The estimated token weight of one replayed request item.
fn item_tokens(item: &RequestItem) -> i64 {
    match item {
        RequestItem::Message { content, .. } => text::estimate_tokens(content),
        RequestItem::Reasoning { payload } => text::estimate_tokens(payload),
        RequestItem::ToolCall { name, arguments, .. } => {
            text::estimate_tokens(name) + text::estimate_tokens(arguments)
        }
        RequestItem::ToolResult { output, .. } => text::estimate_tokens(output),
    }
}

/// The single entry point of a streamed request: `run_stream` is private to this
/// module, and the thread, its preset, its rules, its head and its items are all
/// inferred here from the thread id. No caller can hand a request a differently
/// serialized conversation, because no caller has one to hand. `is_compact_request`
/// is the only thing a caller chooses; a compaction returns `None` when nothing is
/// eligible to fold.
pub async fn request_stream(
    db: &Db,
    thread_id: i64,
    environment: &TurnEnvironment<'_>,
    is_compact_request: bool,
    sink: &dyn TurnSink,
) -> anyhow::Result<Option<StreamedRequest>> {
    let thread = db.load_thread(thread_id)?.ok_or_else(|| anyhow!("The thread is missing."))?;
    let presets = db.presets()?;
    let preset = effective_preset(&thread.preset_id, &presets, environment.active)
        .ok_or_else(|| anyhow!("No provider preset is configured."))?;
    let rules = db.rules()?;
    let head = plan_head(
        &thread,
        &rules,
        preset,
        thread.profile,
        environment.shared_directories,
        environment.browser,
    );
    let system_tokens = text::estimate_tokens(&head.system);
    let pictures = db.pictures(thread.id)?;

    // The two kinds differ in one place only: where the items come from. They are
    // built by the same function and sent below by the same call.
    let planned = if is_compact_request {
        let turns = db.compaction_messages(thread.id, preset.auto_compact_preserve)?;
        let prompt = note_directive(&thread);
        let Some(fold) = plan_fold(&turns, &pictures, preset.supports_vision, &prompt) else {
            return Ok(None);
        };
        PlannedRequest {
            prompt,
            items: fold.items,
            folded_turn_ids: fold.folded_turn_ids,
            max_output_tokens: preset.auto_compact_budget.max(1),
            kind: StreamKind::Compact,
        }
    } else {
        let turns = db.request_messages(thread.id)?;
        let plan = plan_request(&thread, &turns, preset, &pictures);
        PlannedRequest {
            prompt: plan.prompt,
            items: plan.items,
            folded_turn_ids: Vec::new(),
            max_output_tokens: plan.max_output_tokens,
            kind: StreamKind::Reply {
                max_words: thread.max_words,
                max_paragraphs: thread.max_paragraphs,
            },
        }
    };

    let input_estimate = planned.items.iter().map(item_tokens).sum::<i64>() + system_tokens;
    let mut result = run_stream(
        preset,
        &head,
        planned.max_output_tokens,
        planned.items.clone(),
        planned.kind,
        sink,
    )
    .await?;
    // A note that hit its cap gets one more try with a larger one. The window it
    // replays is unchanged, so the second attempt still shares the same prefix.
    if is_compact_request
        && result.error.is_none()
        && !result.stopped_by_user
        && result.finish_reason.as_deref() == Some("length")
    {
        let retried_cap = (planned.max_output_tokens.saturating_mul(2)).max(2048).min(16_000);
        let retry =
            run_stream(preset, &head, retried_cap, planned.items, StreamKind::Compact, sink)
                .await?;
        if retry.error.is_none()
            && !retry.stopped_by_user
            && retry.finish_reason.as_deref() == Some("length")
        {
            anyhow::bail!("the summary hit the output limit");
        }
        result = retry;
    }
    Ok(Some(StreamedRequest {
        result,
        prompt: planned.prompt,
        system: head.system,
        input_estimate,
        folded_turn_ids: planned.folded_turn_ids,
    }))
}

async fn run_stream(
    preset: &Preset,
    head: &RequestHead,
    max_output_tokens: i64,
    items: Vec<RequestItem>,
    kind: StreamKind,
    sink: &dyn TurnSink,
) -> anyhow::Result<RequestResult> {
    let (tx, rx) = std::sync::mpsc::channel::<StreamMsg>();
    let (bridge_tx, mut bridge_rx) = tokio::sync::mpsc::unbounded_channel::<StreamMsg>();
    let bridge = tokio::task::spawn_blocking(move || {
        while let Ok(message) = rx.recv() {
            if bridge_tx.send(message).is_err() {
                break;
            }
        }
    });

    let api: ApiKind = preset.api;
    let base = normalize_base(&preset.base_url);
    let key = preset.api_key.clone();
    let certs = preset.accept_invalid_certs;
    let model = preset.model.clone();
    let effort = preset.effort.clone();
    // The head is the same object for replies and summarizers, so the two requests
    // serialize the same system message and the same tool definitions by
    // construction, never by agreement between call sites.
    let system = head.system.clone();
    let tools = head.tools.clone();
    let compact = matches!(kind, StreamKind::Compact);
    let max_input = preset.max_input_tokens;
    let retry = preset.retry();
    let mut handle = tokio::spawn(async move {
        let result = if compact {
            api::run_compaction(
                api,
                &base,
                &key,
                certs,
                &model,
                &effort,
                Some(&system),
                max_output_tokens,
                max_input,
                retry,
                &items,
                &tools,
                tx,
                || {},
            )
            .await
        } else {
            api::run_reply(
                api,
                &base,
                &key,
                certs,
                &model,
                &effort,
                Some(&system),
                max_output_tokens,
                max_input,
                retry,
                &items,
                &tools,
                tx,
                || {},
            )
            .await
        };
        result.map_err(|err| TaskFailure {
            transport: err.is::<reqwest::Error>(),
            message: err.to_string(),
        })
    });

    let deadline = Instant::now() + Duration::from_secs(preset.timeout_seconds());
    let mut result = RequestResult::default();
    loop {
        if sink.cancelled() {
            result.stopped_by_user = true;
            handle.abort();
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            result.timed_out = true;
            handle.abort();
            break;
        }
        // Wake regularly so a stop is noticed even while the stream is quiet.
        let wait = remaining.min(Duration::from_millis(100));
        match tokio::time::timeout(wait, bridge_rx.recv()).await {
            Err(_) => continue,
            Ok(None) => break,
            Ok(Some(message)) => match message {
                StreamMsg::Delta(delta) => {
                    result.text.push_str(&delta);
                    let stop = match kind {
                        StreamKind::Compact => {
                            sink.on_compaction_delta(&delta);
                            false
                        }
                        StreamKind::Reply { max_words, max_paragraphs } => {
                            if !sink.on_delta(&delta) {
                                result.stopped_by_user = true;
                                true
                            } else if max_words > 0 && text::word_count(&result.text) >= max_words {
                                result.limit_reached = true;
                                true
                            } else if max_paragraphs > 0
                                && text::paragraph_count(&result.text) > max_paragraphs
                            {
                                result.limit_reached = true;
                                true
                            } else {
                                false
                            }
                        }
                    };
                    if stop {
                        handle.abort();
                        break;
                    }
                }
                StreamMsg::ReasoningDelta(delta) => {
                    result.reasoning.push_str(&delta);
                    if !compact {
                        sink.on_reasoning(&delta);
                    }
                }
                StreamMsg::ReasoningItem { text, payload } => {
                    result.reasoning_items.push((text, payload));
                }
                StreamMsg::CompactDelta(delta) => {
                    result.text.push_str(&delta);
                    sink.on_compaction_delta(&delta);
                }
                StreamMsg::Done {
                    input_tokens, output_tokens, finish_reason, tool_calls, ..
                } => {
                    result.input_tokens = input_tokens;
                    result.output_tokens = output_tokens;
                    result.finish_reason = finish_reason;
                    result.tool_calls = tool_calls;
                }
                StreamMsg::Retry(message) | StreamMsg::Error(message) => sink.on_status(&message),
                StreamMsg::Log(entry) => log::record(entry),
                StreamMsg::ToolFinished(_) => {}
            },
        }
    }

    let mut failure: Option<TaskFailure> = None;
    if !result.stopped_by_user && !result.limit_reached && !result.timed_out {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, &mut handle).await {
            Err(_) => {
                result.timed_out = true;
                handle.abort();
            }
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(err))) => failure = Some(err),
            Ok(Err(err)) => {
                failure = Some(TaskFailure {
                    message: format!("The request task ended unexpectedly: {err}"),
                    transport: false,
                })
            }
        }
    } else if result.stopped_by_user || result.limit_reached {
        handle.abort();
    }
    drop(bridge);

    let partial = !result.text.is_empty() || !result.tool_calls.is_empty();
    if let Some(failure) = failure {
        if failure.transport && partial {
            result.error = Some(failure.message);
        } else {
            return Err(anyhow!(failure.message));
        }
    } else if result.timed_out {
        let message = format!("Request timed out after {}s.", preset.timeout_seconds());
        if partial {
            result.error = Some(message);
        } else {
            return Err(anyhow!(message));
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_a_trailing_v1() {
        assert_eq!(normalize_base("https://api.openai.com/v1/"), "https://api.openai.com");
        assert_eq!(normalize_base("https://127.0.0.1:37201"), "https://127.0.0.1:37201");
    }
}
