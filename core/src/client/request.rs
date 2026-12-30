//! What a request is made of, and nothing else.
//!
//! Both kinds of request a turn sends — the reply and the summarizer — are
//! assembled here, from stored rows and the thread's own settings. Nothing in this
//! file touches the network; it produces items, a head and a prompt projection, and
//! [`super::stream`] does the sending. That split is what lets the two kinds share
//! one serialization by construction: [`conversation_items`] is the only place a
//! stored row becomes a request item, so a summarizer's prompt is the reply's own
//! prefix.
//!
//! The dependency direction is part of the design: this file knows nothing about
//! `turn` or `stream`, and `stream` calls this file rather than borrowing from
//! `turn`. Only `turn` may reach both.

use std::collections::HashMap;

use serde_json::Value;

use crate::api::model::{
    Picture, Preset, Profile, RequestItem, RequestPlan, Rule, StoredMessage, Thread,
};
use crate::chat;
use crate::store;
use crate::tools;
use crate::utils::text;
use crate::utils::workspace;

/// The preset a conversation should use: its own remembered one while it still
/// exists, otherwise the app's active preset.
pub fn effective_preset<'a>(
    preset_id: &str,
    presets: &'a [Preset],
    active: usize,
) -> Option<&'a Preset> {
    if !preset_id.is_empty() {
        if let Some(preset) = presets.iter().find(|preset| preset.id == preset_id) {
            return Some(preset);
        }
    }
    presets.get(active).or_else(|| presets.first())
}

fn instructions_block(chat: &Thread, you: &str) -> String {
    let trimmed = chat.instructions.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    text::quote_as_data(&text::fill_placeholders(trimmed, you, None))
}

fn rules_block(chat: &Thread, rules: &[Rule], you: &str) -> String {
    let mut blocks = Vec::new();
    for id in &chat.rule_ids {
        let Some(rule) = rules.iter().find(|rule| &rule.id == id) else {
            continue;
        };
        let title = rule.name.trim();
        let title = if title.is_empty() { "Rule" } else { title };
        let body = text::fill_placeholders(rule.content.trim(), you, Some(title));
        blocks.push(format!("Rule — {title}:\n{}", text::quote_as_data(&body)));
    }
    blocks.join("\n\n")
}

fn length_block(chat: &Thread) -> String {
    let mut limits = Vec::new();
    if chat.max_words > 0 {
        limits.push(format!("{} words", chat.max_words));
    }
    if chat.max_paragraphs > 0 {
        limits.push(format!("{} paragraphs", chat.max_paragraphs));
    }
    if limits.is_empty() {
        String::new()
    } else {
        format!("Keep the reply within {}.", limits.join(" and "))
    }
}

fn join_non_blank(blocks: &[String]) -> String {
    blocks
        .iter()
        .map(|block| block.trim())
        .filter(|block| !block.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// One stored row as the request item it replays as: reasoning and tool traffic
/// keep their own shape, everything else is a plain message in its speaker's
/// role. `pictures` are the ones already bound to this row; tool rows ignore them
/// because [`conversation_items`] sends them separately.
fn stored_to_request(turn: &StoredMessage, pictures: &[Picture]) -> RequestItem {
    match turn.kind {
        store::KIND_REASONING => {
            RequestItem::Reasoning { payload: turn.reasoning_payload.clone().unwrap_or_default() }
        }
        store::KIND_TOOL_CALL => RequestItem::ToolCall {
            call_id: turn.tool_call_id.clone().unwrap_or_default(),
            name: turn.tool_name.clone().unwrap_or_default(),
            arguments: turn.content.clone(),
        },
        store::KIND_TOOL_RESULT => RequestItem::ToolResult {
            call_id: turn.tool_call_id.clone().unwrap_or_default(),
            output: turn.content.clone(),
        },
        _ => RequestItem::Message {
            role: if turn.is_assistant() || turn.is_summary() { "assistant" } else { "user" }
                .to_owned(),
            content: turn.content.clone(),
            pictures: pictures.to_vec(),
        },
    }
}

/// The live transcript as replayable request items: summaries hoisted first, as
/// the text prompt does, then every remaining row in order. Pictures ride beside
/// the row that produced them; a tool result's pictures become a user message
/// immediately after the result, because the `tool` role cannot hold images.
///
/// This is the only place stored rows become request items. A reply and a
/// summarizer both call it, so they cannot disagree about how the conversation
/// serializes: a summarizer's items are the reply's own prefix.
fn conversation_items(
    turns: &[StoredMessage],
    pictures: &[Picture],
    vision: bool,
) -> Vec<RequestItem> {
    let sendable = chat::sendable_turns(turns);
    let mut by_message = HashMap::new();
    if vision {
        for picture in pictures {
            by_message.entry(picture.message_id).or_insert_with(Vec::new).push(picture.clone());
        }
    }
    let mut items = Vec::with_capacity(sendable.len());
    for turn in sendable.iter().filter(|turn| turn.is_summary()) {
        items.push(stored_to_request(turn, &[]));
    }
    for turn in sendable.iter().filter(|turn| !turn.is_summary()) {
        let owned = by_message.get(&turn.id).map(Vec::as_slice).unwrap_or(&[]);
        items.push(stored_to_request(turn, owned));
        if turn.kind == store::KIND_TOOL_RESULT && !owned.is_empty() {
            items.push(picture_follow_up(owned));
        }
    }
    items
}

/// The user message that carries a tool result's pictures, captioned by the tool.
fn picture_follow_up(pictures: &[Picture]) -> RequestItem {
    let captions: Vec<&str> = pictures
        .iter()
        .map(|picture| picture.caption.trim())
        .filter(|caption| !caption.is_empty())
        .collect();
    let content =
        if captions.is_empty() { "(A picture follows.)".to_owned() } else { captions.join("\n\n") };
    RequestItem::Message { role: "user".to_owned(), content, pictures: pictures.to_vec() }
}

/// The tools offered on this platform: Android runs native workspace tools in
/// Rust plus a toybox terminal in the app workspace (so `Automatic` and
/// `Restricted` share one door there), while desktop profiles get the terminal,
/// the native workspace tools and the shared-directory sandbox for `Restricted`.
fn turn_tool_definitions(
    preset: &Preset,
    profile: Profile,
    shared: &[String],
    has_browser: bool,
) -> Vec<Value> {
    if !tools::has_tools(profile) {
        return Vec::new();
    }
    let mut definitions = workspace::tool_definitions(preset.api, profile, preset.supports_vision);
    if cfg!(target_os = "android") {
        definitions
            .extend(tools::shape_tools(preset.api, vec![tools::android_terminal_function()]));
    } else {
        definitions.extend(tools::shape_tools(
            preset.api,
            vec![tools::terminal_function(profile, shared)],
        ));
    }
    if has_browser {
        definitions.extend(tools::shape_tools(preset.api, vec![tools::browser_function()]));
    }
    definitions
}

/// The head of every request in a turn: the system message and the tool
/// definitions. A reply and a summarizer both send exactly this head, built once
/// per turn, so the serialized prefix a provider caches can never drift between
/// them — and a summarizer, which fires when the context is at its largest, keeps
/// getting the prefix its replies just paid for.
pub(super) struct RequestHead {
    pub(super) system: String,
    pub(super) tools: Vec<Value>,
}

pub(super) fn plan_head(
    thread: &Thread,
    rules: &[Rule],
    preset: &Preset,
    profile: Profile,
    shared_directories: &[String],
    browser: bool,
) -> RequestHead {
    let you = chat::prompt_name(&thread.prompt_label);
    let system = join_non_blank(&[
        rules_block(thread, rules, &you),
        instructions_block(thread, &you),
        length_block(thread),
    ]);
    RequestHead {
        system,
        tools: turn_tool_definitions(preset, profile, shared_directories, browser),
    }
}

/// The human-readable projection of a reply prompt, for the request inspector.
/// `plan_request` sends the same transcript as replayable items; this is the text
/// view of it, never what goes on the wire.
pub(super) fn reply_prompt(turns: &[StoredMessage]) -> String {
    let sendable = chat::sendable_turns(turns);
    let summaries: Vec<&StoredMessage> = sendable.iter().filter(|turn| turn.is_summary()).collect();
    let mut prompt = String::new();
    if !summaries.is_empty() {
        prompt.push_str("Earlier conversation summary:\n");
        let joined =
            summaries.iter().map(|turn| turn.content.as_str()).collect::<Vec<_>>().join("\n\n");
        prompt.push_str(&joined);
        prompt.push_str("\n\nRecent conversation:\n");
    }
    let verbatim = sendable
        .iter()
        .filter(|turn| turn.is_message())
        .map(|turn| {
            let speaker = if turn.is_user() { "User" } else { "Assistant" };
            format!("{speaker}: {}", turn.content)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    prompt.push_str(&verbatim);
    prompt
}

/// Assemble the reply request from the conversation's live turns.
pub(super) fn plan_request(
    thread: &Thread,
    turns: &[StoredMessage],
    preset: &Preset,
    pictures: &[Picture],
) -> RequestPlan {
    RequestPlan {
        prompt: reply_prompt(turns),
        items: conversation_items(turns, pictures, preset.supports_vision),
        max_output_tokens: text::output_token_cap(thread.max_words, preset.response_budget, false),
    }
}

/// The trailing user message of a summarizer request: the editable note
/// instructions, phrased as a request rather than as part of the head.
pub(super) fn note_directive(thread: &Thread) -> String {
    let you = chat::prompt_name(&thread.prompt_label);
    let summary = text::fill_placeholders(chat::summary_system(thread).trim(), &you, None);
    format!(
        "Fold the conversation above into the continuity note.\n\nSummarization instructions:\n{summary}\n\nOutput ONLY the updated note that summarizes the messages above. Do not continue the story, do not write a reply or speak as any character, and do not add any new scene text. Summarize what already happened, briefly."
    )
}

/// A replayable fold: the items a summarizer sends, and the rows those items
/// cover. The last item is the note directive, so nothing else carries it.
pub(super) struct Fold {
    pub(super) items: Vec<RequestItem>,
    pub(super) folded_turn_ids: Vec<i64>,
}

/// Plan the summarizer request from the eligible fold range already cut to the
/// preset's preserve tail. It invents no serialization of its own: the window is
/// replayed through [`conversation_items`], the same builder every reply uses,
/// and only one trailing user message is added. The summarizer's prompt is therefore
/// the reply's own prefix, so the provider serves the fold window from the cache
/// those replies already paid for. Returns `None` when nothing is eligible.
pub(super) fn plan_fold(
    turns: &[StoredMessage],
    pictures: &[Picture],
    vision: bool,
    directive: &str,
) -> Option<Fold> {
    // ADMIN MARK: AUDITABLE FUNCTION

    let folded_turn_ids: Vec<i64> =
        turns.iter().filter(|turn| !turn.is_folded()).map(|turn| turn.id).collect();
    if folded_turn_ids.is_empty() {
        return None;
    }

    let mut items = conversation_items(turns, pictures, vision);
    items.push(RequestItem::message("user", directive));
    Some(Fold { items, folded_turn_ids })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    fn next_turn_id() -> i64 {
        static NEXT: AtomicI64 = AtomicI64::new(1);
        NEXT.fetch_add(1, Ordering::SeqCst)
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

    fn head_for(thread: &Thread) -> RequestHead {
        plan_head(thread, &[], &Preset::default(), Profile::Minimal, &[], false)
    }

    fn picture(message_id: i64, caption: &str) -> Picture {
        Picture {
            id: 0,
            message_id,
            caption: caption.to_owned(),
            width: 400,
            height: 300,
            sha256: "digest".to_owned(),
            data: vec![1, 2, 3],
        }
    }

    #[test]
    fn request_plan_hoists_summaries_and_quotes_instructions() {
        let (mut thread, mut turns) = thread_with_turns(&["hello", "hi"]);
        turns.insert(
            0,
            StoredMessage::new(next_turn_id(), store::KIND_SUMMARY, "earlier note".to_owned()),
        );
        thread.instructions = "Be {{you}}.".to_owned();
        let head = head_for(&thread);
        let plan = plan_request(&thread, &turns, &Preset::default(), &[]);
        assert!(plan.prompt.starts_with("Earlier conversation summary:\nearlier note\n\n"));
        assert!(plan.prompt.contains("Recent conversation:\nUser: hello\n\nAssistant: hi"));
        assert!(matches!(
            &plan.items[0],
            RequestItem::Message { role, content, .. }
                if role == "assistant" && content == "earlier note"
        ));
        assert!(matches!(
            &plan.items[1],
            RequestItem::Message { role, content, .. } if role == "user" && content == "hello"
        ));
        assert!(matches!(
            &plan.items[2],
            RequestItem::Message { role, content, .. } if role == "assistant" && content == "hi"
        ));
        assert!(head.system.contains("Be You."), "placeholder filled: {}", head.system);
        assert!(head.system.starts_with('"'), "instructions are quoted as data");
    }

    #[test]
    fn compaction_replays_every_eligible_turn_and_closes_with_the_directive() {
        let (thread, turns) = thread_with_turns(&[
            "a".repeat(40).as_str(),
            "b".repeat(40).as_str(),
            "c".repeat(40).as_str(),
        ]);
        let directive = note_directive(&thread);
        let fold = plan_fold(&turns, &[], false, &directive).expect("fold");
        assert_eq!(fold.folded_turn_ids.len(), 3, "every eligible turn folded");
        assert_eq!(fold.items.len(), 4, "the three rows replayed, then the directive");
        assert!(
            matches!(
                fold.items.last(),
                Some(RequestItem::Message { role, content, .. })
                    if role == "user" && content == &directive
            ),
            "the note instructions close the request"
        );
    }

    #[test]
    fn compaction_folds_a_lone_summary() {
        let (_thread, _turns) = thread_with_turns(&[]);
        let summary_id = next_turn_id();
        let summary = StoredMessage::new(summary_id, store::KIND_SUMMARY, "note".to_owned());
        let fold = plan_fold(&[summary], &[], false, "directive").expect("fold");
        assert_eq!(fold.folded_turn_ids, vec![summary_id]);
        assert_eq!(fold.items.len(), 2, "the summary replayed, then the directive");
    }

    #[test]
    fn the_summarizer_prompt_is_a_prefix_of_the_reply_prompt() {
        let (thread, mut turns) = thread_with_turns(&["hello", "hi", "again"]);
        let summary_id = next_turn_id();
        turns.insert(1, StoredMessage::new(summary_id, store::KIND_SUMMARY, "note".to_owned()));
        // The eligible prefix a compaction would hand over: everything up to the newest
        // summary, cut before the preserved tail.
        let window = &turns[..2];
        let fold = plan_fold(window, &[], false, "directive").expect("fold");
        let reply = plan_request(&thread, &turns, &Preset::default(), &[]);
        assert_eq!(
            fold.items.len(),
            3,
            "the summary, one row and the directive: {}",
            fold.items.len()
        );
        assert_eq!(
            fold.items[..2],
            reply.items[..2],
            "the replayed window is the reply's own prefix, byte for byte"
        );
    }

    #[test]
    fn compaction_closes_with_the_note_instructions() {
        let (mut thread, turns) = thread_with_turns(&["a".repeat(40).as_str()]);
        thread.instructions = "Stay in {{you}}'s world.".to_owned();
        thread.summary_instructions = "Keep the note in {{you}}'s voice.".to_owned();
        let head = head_for(&thread);
        let directive = note_directive(&thread);

        assert!(
            !head.system.contains("Keep the note"),
            "note instructions must not lead the request: {}",
            head.system
        );
        assert!(
            head.system.contains("Stay in You's world."),
            "session instructions stay in the head"
        );
        assert!(
            directive.contains("Summarization instructions:\nKeep the note in You's voice."),
            "the note instructions close the prompt: {directive}"
        );
        assert!(directive.contains("Output ONLY the updated note"), "the directive follows them");

        let fold = plan_fold(&turns, &[], false, &directive).expect("fold");
        assert!(
            matches!(
                fold.items.last(),
                Some(RequestItem::Message { role, content, .. })
                    if role == "user" && content == &directive
            ),
            "the directive is the last item, after the replayed window"
        );
        assert!(
            fold.items.iter().take(fold.items.len() - 1).all(|item| !matches!(
                item,
                RequestItem::Message { content, .. } if content.contains("Keep the note")
            )),
            "the note instructions never sit among the replayed rows"
        );
    }

    #[test]
    fn the_head_carries_rules_instructions_and_length() {
        let (mut thread, _turns) = thread_with_turns(&[]);
        thread.instructions = "Be {{you}}.".to_owned();
        thread.max_words = 120;
        thread.max_paragraphs = 3;
        thread.rule_ids = vec!["r1".to_owned()];
        let rules = vec![Rule {
            id: "r1".to_owned(),
            name: "Tone".to_owned(),
            content: "Stay soft.".to_owned(),
        }];
        let head = plan_head(&thread, &rules, &Preset::default(), Profile::Automatic, &[], true);

        assert!(head.system.contains("Rule — Tone:"), "rules travel in the head");
        assert!(head.system.contains("Be You."), "placeholder filled");
        assert!(
            head.system.contains("Keep the reply within 120 words and 3 paragraphs."),
            "the length block travels in the head"
        );
        assert!(!head.tools.is_empty(), "tool definitions travel in the head too");
    }

    #[test]
    fn request_plan_replays_reasoning_and_tool_rows_as_items() {
        let (thread, mut turns) = thread_with_turns(&["hello", "hi"]);
        let mut reasoning =
            StoredMessage::new(next_turn_id(), store::KIND_REASONING, "think".to_owned());
        reasoning.reasoning_payload = Some(r#"{"type":"reasoning"}"#.to_owned());
        turns.insert(1, reasoning);
        let mut call = StoredMessage::new(next_turn_id(), store::KIND_TOOL_CALL, "{}".to_owned());
        call.tool_call_id = Some("c1".to_owned());
        call.tool_name = Some("terminal".to_owned());
        turns.insert(2, call);
        let mut result =
            StoredMessage::new(next_turn_id(), store::KIND_TOOL_RESULT, "out".to_owned());
        result.tool_call_id = Some("c1".to_owned());
        turns.insert(3, result);
        let plan = plan_request(&thread, &turns, &Preset::default(), &[]);
        assert_eq!(plan.prompt, "User: hello\n\nAssistant: hi");
        assert_eq!(plan.items.len(), 5);
        assert!(
            matches!(&plan.items[1], RequestItem::Reasoning { payload } if payload == r#"{"type":"reasoning"}"#)
        );
        assert!(matches!(
            &plan.items[2],
            RequestItem::ToolCall { call_id, name, arguments }
                if call_id == "c1" && name == "terminal" && arguments == "{}"
        ));
        assert!(matches!(
            &plan.items[3],
            RequestItem::ToolResult { call_id, output }
                if call_id == "c1" && output == "out"
        ));
        assert!(matches!(
            &plan.items[4],
            RequestItem::Message { role, content, .. }
                if role == "assistant" && content == "hi"
        ));
    }

    #[test]
    fn request_plan_attaches_pictures_and_follows_tool_results() {
        let (thread, mut turns) = thread_with_turns(&["hello", "hi"]);
        let user_id = turns[0].id;
        let mut result =
            StoredMessage::new(next_turn_id(), store::KIND_TOOL_RESULT, "out".to_owned());
        result.tool_call_id = Some("c1".to_owned());
        let result_id = result.id;
        turns.push(result);
        let pictures = vec![picture(user_id, ""), picture(result_id, "page.png (crop)")];
        let seeing = Preset { supports_vision: true, ..Preset::default() };
        let plan = plan_request(&thread, &turns, &seeing, &pictures);
        assert!(
            matches!(
                &plan.items[0],
                RequestItem::Message { role, pictures, .. }
                    if role == "user" && pictures.len() == 1
            ),
            "a prompt keeps its picture beside the text"
        );
        assert!(matches!(
            &plan.items[2],
            RequestItem::ToolResult { call_id, .. } if call_id == "c1"
        ));
        assert!(
            matches!(
                &plan.items[3],
                RequestItem::Message { role, content, pictures }
                    if role == "user" && content == "page.png (crop)" && pictures.len() == 1
            ),
            "a tool result's picture rides in a following user message"
        );
    }

    #[test]
    fn a_text_only_preset_sends_no_pictures() {
        let (thread, turns) = thread_with_turns(&["hello", "hi"]);
        let user_id = turns[0].id;
        let pictures = vec![picture(user_id, "")];
        let plan = plan_request(&thread, &turns, &Preset::default(), &pictures);
        assert!(
            matches!(
                &plan.items[0],
                RequestItem::Message { pictures, .. } if pictures.is_empty()
            ),
            "vision off means the bytes never travel"
        );
    }

    #[test]
    fn compaction_replays_reasoning_and_tool_rows() {
        let (_thread, mut turns) =
            thread_with_turns(&["a".repeat(40).as_str(), "b".repeat(40).as_str()]);
        let reasoning_id = next_turn_id();
        let mut reasoning =
            StoredMessage::new(reasoning_id, store::KIND_REASONING, "x".repeat(200));
        reasoning.reasoning_payload = Some(r#"{"type":"reasoning"}"#.to_owned());
        turns.insert(1, reasoning);
        let fold = plan_fold(&turns, &[], false, "directive").expect("fold");
        assert!(
            fold.folded_turn_ids.contains(&reasoning_id),
            "reasoning rows must fold so nothing older than the summary leaks"
        );
        assert!(
            fold.items.iter().any(|item| matches!(
                item,
                RequestItem::Reasoning { payload } if payload == r#"{"type":"reasoning"}"#
            )),
            "a folded reasoning row replays as the item the reply sent"
        );
    }

    fn defines_tool(tool: &Value, name: &str) -> bool {
        tool.get("name").and_then(Value::as_str) == Some(name)
            || tool.pointer("/function/name").and_then(Value::as_str) == Some(name)
    }

    #[test]
    fn tool_definitions_follow_the_profile() {
        let preset = Preset::default();
        assert!(turn_tool_definitions(&preset, Profile::Minimal, &[], false).is_empty());
        assert!(turn_tool_definitions(&preset, Profile::Minimal, &[], true).is_empty());
        let automatic = turn_tool_definitions(&preset, Profile::Automatic, &[], false);
        assert_eq!(automatic.len(), 12);
        assert!(automatic.iter().any(|tool| tool.to_string().contains(tools::TERMINAL_TOOL)));
        assert!(automatic.iter().any(|tool| tool.to_string().contains(tools::SEARCH_TOOL)));
        assert!(automatic.iter().any(|tool| tool.to_string().contains(workspace::READ_FILE_TOOL)));
        assert!(automatic.iter().all(|tool| !defines_tool(tool, tools::BROWSER_TOOL)));
        assert_eq!(turn_tool_definitions(&preset, Profile::Restricted, &[], false).len(), 12);
        let with_browser = turn_tool_definitions(&preset, Profile::Automatic, &[], true);
        assert_eq!(with_browser.len(), 13);
        assert!(
            with_browser.iter().any(|tool| defines_tool(tool, tools::BROWSER_TOOL)),
            "a host offers the browser"
        );
        let seeing = Preset { supports_vision: true, ..preset.clone() };
        let with_vision = turn_tool_definitions(&seeing, Profile::Automatic, &[], false);
        assert_eq!(with_vision.len(), 13);
        assert!(
            with_vision.iter().any(|tool| tool.to_string().contains(workspace::VIEW_PICTURE_TOOL)),
            "a vision preset is offered the picture inspector"
        );
    }
}
