//! One conversation turn, end to end: appending the user's message, deciding
//! and running token-based compaction, driving the tool loop, and persisting the
//! outcome.
//!
//! This file composes; it does not compose the wire. The request's head, items and
//! projection are assembled in [`super::request`], and [`super::stream`] is the
//! only door to the provider — it calls `request` and never borrows from here.
//! The front ends only draw; everything that decides *what to send* and *what to
//! store* lives on this side, against `db` and `config` values.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, anyhow};

use crate::api::model::{
    BrowserHost, Picture, Preset, Profile, RequestUsage, StoredMessage, Thread, ToolCall,
    ToolResult, TurnOutcome, TurnSink,
};
use crate::chat;
use crate::context;
use crate::store;
use crate::tools;
use crate::utils::browser;
use crate::utils::picture;
use crate::utils::simple;
use crate::utils::text;
use crate::utils::workspace;

use crate::store::db::Db;

use super::stream::{RequestResult, StreamedRequest, TurnEnvironment, request_stream};

pub use super::request::effective_preset;

use super::request::reply_prompt;

/// The measured context size the next request would carry, or `None` when the
/// newest usage belongs to a summarizer request (which describes the
/// pre-compaction prompt).
pub fn context_usage(turns: &[StoredMessage], usages: &[RequestUsage]) -> Option<i64> {
    let last = usages.last()?;
    let summary_ids: HashSet<i64> =
        turns.iter().filter(|turn| turn.is_summary()).map(|turn| turn.id).collect();
    if summary_ids.contains(&last.user_message_id) {
        return None;
    }
    Some(last.input_tokens + last.output_tokens)
}

/// What a summarizer attempt did. Only a `Compacted` outcome has written a
/// summary row; a failed or cancelled attempt leaves the transcript untouched.
enum CompactionOutcome {
    Compacted { prompt: String, system: String },
    NothingToDo,
    Cancelled,
}

async fn compact_chat(
    db: &Db,
    thread_id: i64,
    environment: &TurnEnvironment<'_>,
    sink: &dyn TurnSink,
) -> anyhow::Result<CompactionOutcome> {
    let Some(streamed) = request_stream(db, thread_id, environment, true, sink).await? else {
        return Ok(CompactionOutcome::NothingToDo);
    };
    let StreamedRequest { result, prompt, system, input_estimate, folded_turn_ids } = streamed;
    if result.stopped_by_user {
        return Ok(CompactionOutcome::Cancelled);
    }
    if let Some(err) = result.error {
        anyhow::bail!("{err}");
    }
    let summary = result.text.trim().to_owned();
    if summary.is_empty() {
        anyhow::bail!("the summarizer returned an empty summary");
    }

    let summary_id = db.add_message(thread_id, store::KIND_SUMMARY, &summary)?;
    db.compact_messages(&folded_turn_ids, summary_id)?;
    let input = result.input_tokens.unwrap_or(input_estimate);
    let output = result.output_tokens.unwrap_or_else(|| text::estimate_tokens(&summary));
    db.add_usage(summary_id, input, output, &folded_turn_ids)?;
    sink.on_usage(input, output);
    Ok(CompactionOutcome::Compacted { prompt, system })
}

/// `/compact` runs the summarizer without a reply request or a stored user
/// message; the stored summary is the only visible trace.
async fn manual_compaction(
    db: &Db,
    thread: &mut Thread,
    environment: &TurnEnvironment<'_>,
    sink: &dyn TurnSink,
) -> anyhow::Result<TurnOutcome> {
    let (error, cancelled, last_prompt, last_system) =
        match compact_chat(db, thread.id, environment, sink).await {
            Ok(CompactionOutcome::Compacted { prompt, system }) => {
                thread.last_at = Some(simple::now_epoch());
                db.save_thread(thread).context("save compacted conversation")?;
                (None, false, prompt, system)
            }
            Ok(CompactionOutcome::NothingToDo) => (
                Some("There is nothing to compact yet.".to_owned()),
                false,
                String::new(),
                String::new(),
            ),
            Ok(CompactionOutcome::Cancelled) => (None, true, String::new(), String::new()),
            Err(err) => {
                (Some(format!("Compaction failed: {err}")), false, String::new(), String::new())
            }
        };
    Ok(TurnOutcome {
        chat: thread.clone(),
        error,
        cancelled,
        last_prompt,
        last_system,
        last_reasoning: String::new(),
    })
}

/// Append a follow-up steered into the running turn as the next user message.
/// Returns whether a message was appended, so the loop should make another
/// request instead of finishing.
fn append_steer(db: &Db, thread: &Thread, sink: &dyn TurnSink) -> anyhow::Result<bool> {
    let Some(content) = sink.take_steer() else {
        return Ok(false);
    };
    let content = content.trim();
    if content.is_empty() {
        return Ok(false);
    }
    db.add_message(thread.id, store::KIND_USER, content)?;
    sink.on_prompt_added(content);
    Ok(true)
}

/// The reasoning rows a reply round leaves behind: one per finished reasoning
/// item (carrying the raw payload for replay), or one from the streamed text
/// when the provider sends no items.
fn reasoning_rows(result: &RequestResult) -> Vec<(String, Option<String>)> {
    let mut rows = Vec::new();
    if result.reasoning_items.is_empty() {
        if !result.reasoning.is_empty() {
            rows.push((result.reasoning.clone(), None));
        }
    } else {
        let single = result.reasoning_items.len() == 1;
        for (text, payload) in &result.reasoning_items {
            let content =
                if text.is_empty() && single { result.reasoning.clone() } else { text.clone() };
            rows.push((content, Some(payload.clone())));
        }
    }
    rows
}

fn no_tools(call: &ToolCall) -> ToolResult {
    ToolResult {
        call_id: call.id.clone(),
        name: call.name.clone(),
        output: "No tools are available under this profile.".to_owned(),
    }
}

fn execute_tool(
    workspace: &Path,
    profile: Profile,
    shared: &[String],
    call: &ToolCall,
    cancelled: &dyn Fn() -> bool,
    vision: bool,
    pictures: &mut Vec<picture::CapturedPicture>,
    browser: Option<&Arc<dyn BrowserHost>>,
) -> ToolResult {
    if !vision && call.name == workspace::VIEW_PICTURE_TOOL {
        return ToolResult {
            call_id: call.id.clone(),
            name: call.name.clone(),
            output: "The picture inspector is unavailable: this provider preset is marked as \
                     text-only. Enable vision for this preset to look at pictures."
                .to_owned(),
        };
    }
    if let Some(host) = browser {
        if tools::has_tools(profile) {
            if call.name == tools::BROWSER_TOOL {
                let output = browser::run(host, &call.arguments, cancelled);
                return ToolResult { call_id: call.id.clone(), name: call.name.clone(), output };
            }
            // A search through the real browser is the only route that can hand a
            // check to the user instead of returning an empty list.
            if call.name == tools::SEARCH_TOOL {
                let output = browser::search(host, &call.arguments, cancelled);
                return ToolResult { call_id: call.id.clone(), name: call.name.clone(), output };
            }
        }
    }
    if cfg!(target_os = "android") {
        if tools::has_tools(profile) {
            return workspace::execute_capturing(workspace, call, cancelled, pictures, browser);
        }
        return no_tools(call);
    }
    if !tools::has_tools(profile) {
        return no_tools(call);
    }
    if workspace::is_workspace_tool(call.name.as_str()) {
        return match profile {
            Profile::Restricted => {
                // `Automatic` uses the real working directory and ignores shared
                // directories; `Restricted` gets a virtual root of shared symlinks.
                let root = match tools::make_root(shared) {
                    Ok(root) => root,
                    Err(err) => {
                        return ToolResult {
                            call_id: call.id.clone(),
                            name: call.name.clone(),
                            output: format!("Failed to prepare the sandbox: {err}"),
                        };
                    }
                };
                let result =
                    workspace::execute_shared_capturing(&root, call, cancelled, pictures, browser);
                let _ = std::fs::remove_dir_all(&root);
                result
            }
            Profile::Automatic => {
                workspace::execute_capturing(workspace, call, cancelled, pictures, browser)
            }
            Profile::Minimal => no_tools(call),
        };
    }
    tools::execute_until(profile, shared, call, cancelled)
}

/// Append the user's message (or run a manual `/compact`), compact if due,
/// stream the reply (with tool rounds), and persist the result.
#[allow(clippy::too_many_arguments)]
pub async fn send_message(
    db: &Db,
    thread: &mut Thread,
    presets: &[Preset],
    active: usize,
    profile: Profile,
    shared_directories: &[String],
    workspace: &Path,
    prompt: &str,
    browser: Option<Arc<dyn BrowserHost>>,
    sink: &dyn TurnSink,
) -> anyhow::Result<TurnOutcome> {
    let preset = effective_preset(&thread.preset_id, presets, active)
        .cloned()
        .ok_or_else(|| anyhow!("No provider preset is configured."))?;
    if preset.api_key.trim().is_empty() {
        anyhow::bail!("This provider preset has no API key.");
    }
    // Every request of this turn infers the same preset, rules and head from the same
    // thread, so their serialized prefixes agree by construction rather than by
    // agreement between call sites.
    let environment = TurnEnvironment { active, shared_directories, browser: browser.is_some() };
    if prompt.trim() == "/compact" {
        return manual_compaction(db, thread, &environment, sink).await;
    }

    let user_message_id = db.add_message(thread.id, store::KIND_USER, prompt)?;
    if thread.title.trim().is_empty() {
        let turns = db.load_messages(thread.id)?;
        thread.title = chat::inferred_title(&turns);
    }
    thread.pending_prompt.clear();
    db.save_thread(thread).context("save conversation before sending")?;
    sink.on_prompt_added(prompt);

    let mut wrote_text = false;
    let mut reasoning = String::new();
    let mut request_error: Option<String> = None;
    let mut cancelled = false;
    let mut generated = false;
    let mut loop_start_id = user_message_id;
    let mut first_step = true;
    #[allow(unused_assignments)]
    let mut last_prompt = String::new();
    #[allow(unused_assignments)]
    let mut last_system = String::new();

    loop {
        let turns = db.request_messages(thread.id)?;
        let usages = db.load_usages(thread.id)?;
        if context::compaction_due(context_usage(&turns, &usages), preset.auto_compact_threshold) {
            match compact_chat(db, thread.id, &environment, sink).await {
                Ok(CompactionOutcome::Compacted { .. }) => {
                    thread.last_at = Some(simple::now_epoch());
                    db.save_thread(thread).context("save compacted conversation")?;
                }
                Ok(CompactionOutcome::NothingToDo) => {}
                Ok(CompactionOutcome::Cancelled) => {
                    cancelled = true;
                    break;
                }
                Err(err) => {
                    request_error = Some(format!("Auto-compaction failed: {err}"));
                    break;
                }
            }
        }
        let turns = db.request_messages(thread.id)?;
        let message_ids: Vec<i64> = turns.iter().map(|turn| turn.id).collect();
        if first_step {
            loop_start_id = turns.last().map(|turn| turn.id).unwrap_or(user_message_id);
            first_step = false;
        }
        // The inspector's prompt projection is cheap and lets a failed request still
        // report what it was going to send.
        let planned_prompt = reply_prompt(&turns);
        let streamed = match request_stream(db, thread.id, &environment, false, sink).await {
            Ok(Some(streamed)) => streamed,
            Ok(None) => {
                // A reply always plans items; only a compaction can come back empty.
                request_error = Some("The reply request had nothing to send.".to_owned());
                last_prompt = planned_prompt;
                break;
            }
            Err(err) => {
                request_error = Some(err.to_string());
                last_prompt = planned_prompt;
                break;
            }
        };
        let StreamedRequest {
            result,
            prompt: sent_prompt,
            system: sent_system,
            input_estimate,
            ..
        } = streamed;
        let hit_length = result.finish_reason.as_deref() == Some("length");
        if let Some(err) = &result.error {
            request_error = Some(err.clone());
        }

        let rows = reasoning_rows(&result);
        if !rows.is_empty() {
            generated = true;
        }
        for (content, payload) in rows {
            db.add_reasoning(thread.id, &content, payload.as_deref())?;
        }

        if !result.reasoning.is_empty() {
            if !reasoning.is_empty() {
                reasoning.push_str("\n\n");
            }
            reasoning.push_str(&result.reasoning);
        }
        let input = result.input_tokens.unwrap_or(input_estimate);
        let output = result.output_tokens.unwrap_or_else(|| text::estimate_tokens(&result.text));
        db.add_usage(user_message_id, input, output, &message_ids)?;
        sink.on_usage(input, output);
        last_prompt = sent_prompt;
        last_system = sent_system;

        let mut piece = result.text.trim().to_owned();
        if result.limit_reached && thread.max_paragraphs > 0 {
            piece = text::trim_to_paragraphs(&piece, thread.max_paragraphs);
        }
        if !piece.trim().is_empty() {
            db.add_message(thread.id, store::KIND_ASSISTANT, piece.trim())?;
            wrote_text = true;
            generated = true;
        }
        if result.stopped_by_user {
            cancelled = true;
            break;
        }
        if result.limit_reached {
            break;
        }
        if request_error.is_some() {
            break;
        }
        if result.tool_calls.is_empty() {
            if hit_length {
                request_error = Some(
					"The reply hit the output limit and was cut off. Raise or clear the response budget and try again."
						.to_owned(),
				);
            } else if append_steer(db, thread, sink)? {
                continue;
            }
            break;
        }
        if sink.cancelled() {
            cancelled = true;
            break;
        }
        let calls = result.tool_calls;
        for call in &calls {
            db.add_tool_call(thread.id, &call.id, &call.name, &call.arguments)?;
            generated = true;
            sink.on_tool_call(&call.id, &call.name, &call.arguments);
        }
        let mut results: Vec<(ToolResult, Vec<picture::CapturedPicture>)> =
            Vec::with_capacity(calls.len());
        for call in &calls {
            if sink.cancelled() {
                results.push((
                    ToolResult {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        output: "Tool execution cancelled.".to_owned(),
                    },
                    Vec::new(),
                ));
                continue;
            }
            let mut captured = Vec::new();
            let mut executed = execute_tool(
                workspace,
                profile,
                shared_directories,
                call,
                &|| sink.cancelled(),
                preset.supports_vision,
                &mut captured,
                browser.as_ref(),
            );
            if hit_length && executed.output.starts_with("Invalid tool arguments") {
                executed.output = format!(
                    "The tool call was cut off because the reply hit the output limit ({}). Retry with smaller arguments or raise the response budget.",
                    executed.output
                );
            }
            results.push((executed, captured));
        }
        for (result, captured) in &results {
            let result_id =
                db.add_tool_result(thread.id, &result.call_id, &result.name, &result.output)?;
            if preset.supports_vision {
                for picture in captured {
                    db.add_picture(
                        thread.id,
                        result_id,
                        &Picture {
                            id: 0,
                            message_id: result_id,
                            caption: picture.caption.clone(),
                            width: picture.width,
                            height: picture.height,
                            sha256: picture.sha256.clone(),
                            data: picture.data.clone(),
                        },
                    )?;
                }
            }
            generated = true;
            sink.on_tool_result(&result.call_id, &result.name, &result.output);
        }
        if sink.cancelled() {
            cancelled = true;
            break;
        }
        append_steer(db, thread, sink)?;
    }

    if !wrote_text {
        if cancelled && generated {
            // Stopping after output arrived keeps the rows the model already wrote.
        } else if request_error.is_some() || cancelled {
            thread.pending_prompt = prompt.to_owned();
            db.delete_messages_after(thread.id, loop_start_id)?;
            let last_is_user = db
                .load_last_message(thread.id)
                .is_ok_and(|message| message.id == user_message_id && !message.is_folded());
            if last_is_user {
                db.trim_messages_from(thread.id, user_message_id)?;
            }
        } else {
            db.add_message(thread.id, store::KIND_ASSISTANT, "(No reply text.)")?;
        }
    }
    if !db.empty_thread(thread.id)? {
        thread.last_at = Some(simple::now_epoch());
    }
    db.save_thread(thread).context("save conversation after sending")?;

    Ok(TurnOutcome {
        chat: thread.clone(),
        error: request_error,
        cancelled,
        last_prompt,
        last_system,
        last_reasoning: reasoning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn next_turn_id() -> i64 {
        static NEXT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    }

    fn thread_with_turns(texts: &[&str]) -> (Thread, Vec<StoredMessage>) {
        let thread = Thread::fresh();
        let mut turns = Vec::new();
        for (index, text) in texts.iter().enumerate() {
            let kind = if index % 2 == 0 { store::KIND_USER } else { store::KIND_ASSISTANT };
            turns.push(StoredMessage::new(next_turn_id(), kind, (*text).to_owned()));
        }
        (thread, turns)
    }

    #[test]
    fn reasoning_rows_prefer_finished_items() {
        let mut result = RequestResult::default();
        result.reasoning = "streamed".to_owned();
        result.reasoning_items.push(("summary".to_owned(), "payload".to_owned()));
        assert_eq!(
            reasoning_rows(&result),
            vec![("summary".to_owned(), Some("payload".to_owned()))]
        );
        result.reasoning_items.clear();
        assert_eq!(reasoning_rows(&result), vec![("streamed".to_owned(), None)]);
    }

    struct RecordingBrowser {
        commands: Mutex<Vec<String>>,
    }

    impl BrowserHost for RecordingBrowser {
        fn browse(&self, command: &str) -> String {
            self.commands.lock().expect("lock commands").push(command.to_owned());
            if command.contains("\"search\"") {
                r#"{"text":"1. Result\nhttps://example.com"}"#.to_owned()
            } else {
                r#"{"text":"the page text"}"#.to_owned()
            }
        }

        fn cancel(&self) {}
    }

    #[test]
    fn the_browser_host_serves_both_the_browser_and_search_tools() {
        let host: Arc<dyn BrowserHost> =
            Arc::new(RecordingBrowser { commands: Mutex::new(Vec::new()) });
        let call = ToolCall {
            id: "browser".to_owned(),
            name: tools::BROWSER_TOOL.to_owned(),
            arguments: r#"{"action":"read"}"#.to_owned(),
        };
        let result = execute_tool(
            std::path::Path::new("."),
            Profile::Automatic,
            &[],
            &call,
            &|| false,
            false,
            &mut Vec::new(),
            Some(&host),
        );
        assert!(result.output.contains("the page text"), "{}", result.output);
        assert_eq!(result.name, tools::BROWSER_TOOL);

        let call = ToolCall {
            id: "search".to_owned(),
            name: tools::SEARCH_TOOL.to_owned(),
            arguments: r#"{"query":"rust"}"#.to_owned(),
        };
        let result = execute_tool(
            std::path::Path::new("."),
            Profile::Automatic,
            &[],
            &call,
            &|| false,
            false,
            &mut Vec::new(),
            Some(&host),
        );
        assert!(result.output.starts_with("Web results for `rust`:"), "{}", result.output);
        assert!(result.output.contains("https://example.com"), "{}", result.output);

        let result = execute_tool(
            std::path::Path::new("."),
            Profile::Automatic,
            &[],
            &ToolCall {
                id: "browser".to_owned(),
                name: tools::BROWSER_TOOL.to_owned(),
                arguments: r#"{"action":"read"}"#.to_owned(),
            },
            &|| false,
            false,
            &mut Vec::new(),
            None,
        );
        assert!(
            result.output.contains("Unknown tool"),
            "a front end without a host must not pretend to browse: {}",
            result.output
        );
    }

    #[test]
    fn desktop_profiles_use_the_right_workspace_root() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("feline-turn-workspace-{stamp}"));
        let workspace = base.join("workspace");
        let shared = base.join("shared");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        std::fs::create_dir_all(&shared).expect("create shared");
        let shared_list = vec![shared.to_string_lossy().into_owned()];

        let call = ToolCall {
            id: "call".to_owned(),
            name: workspace::WRITE_FILE_TOOL.to_owned(),
            arguments: r#"{"path":"note.txt","content":"automatic"}"#.to_owned(),
        };
        let result = execute_tool(
            &workspace,
            Profile::Automatic,
            &shared_list,
            &call,
            &|| false,
            false,
            &mut Vec::new(),
            None,
        );
        assert!(result.output.contains("Wrote"), "{}", result.output);
        assert!(workspace.join("note.txt").exists());
        assert!(!shared.join("note.txt").exists());

        let call = ToolCall {
            id: "call".to_owned(),
            name: workspace::WRITE_FILE_TOOL.to_owned(),
            arguments: r#"{"path":"shared/note.txt","content":"restricted"}"#.to_owned(),
        };
        let result = execute_tool(
            &workspace,
            Profile::Restricted,
            &shared_list,
            &call,
            &|| false,
            false,
            &mut Vec::new(),
            None,
        );
        assert!(result.output.contains("Wrote"), "{}", result.output);
        assert!(shared.join("note.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn context_usage_ignores_summary_paired_usage() {
        let (_thread, mut turns) = thread_with_turns(&["hello"]);
        let summary_id = next_turn_id();
        turns.push(StoredMessage::new(summary_id, store::KIND_SUMMARY, "note".to_owned()));
        let usages = vec![RequestUsage {
            user_message_id: summary_id,
            input_tokens: 10,
            output_tokens: 5,
            message_ids: Vec::new(),
        }];
        assert!(context_usage(&turns, &usages).is_none());
    }
}
