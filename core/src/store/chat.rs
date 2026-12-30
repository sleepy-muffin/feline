//! The conversation model exchanged between the store (`db`) and the front ends.
//!
//! A [`Thread`] is the public, metadata-only projection of one `thread` row.
//! Transcript (`message`) and usage (`request_usage`) rows are loaded and
//! saved separately by thread id, so front ends never hand transcripts back
//! into the store.

use std::sync::atomic::{AtomicI64, Ordering};

use crate::api::model::{StoredMessage, Thread};
use crate::utils::text;

/// Fallback summarizer instructions for a session that left its own blank.
pub const NONE_SUMMARY_SYSTEM: &str = "You maintain a concise continuity note for this \
	conversation. The session's custom instructions are always available separately, so do not \
	repeat them here. This note replaces every earlier message, including the previous summary, \
	so it must stand on its own: keep every detail still needed to continue. Record only what has \
	happened; do not continue the conversation, do not write a reply, and do not add new content. \
	Be brief.";

static NEXT_CHAT: AtomicI64 = AtomicI64::new(1);

fn next(counter: &AtomicI64) -> i64 {
    counter.fetch_add(1, Ordering::SeqCst)
}

fn observe(counter: &AtomicI64, id: i64) {
    let mut current = counter.load(Ordering::SeqCst);
    while id >= current {
        match counter.compare_exchange_weak(current, id + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => break,
            Err(seen) => current = seen,
        }
    }
}

pub fn next_chat_id() -> i64 {
    next(&NEXT_CHAT)
}

pub fn observe_chat_id(id: i64) {
    observe(&NEXT_CHAT, id);
}

pub fn display_title(title: &str) -> String {
    if title.is_empty() { "Untitled".to_owned() } else { title.to_owned() }
}

pub fn prompt_name(label: &str) -> String {
    let label = label.trim();
    if label.is_empty() { "You".to_owned() } else { label.to_owned() }
}

pub fn answer_name(label: &str, manuscript: bool, playful: bool) -> String {
    let label = label.trim();
    if !label.is_empty() {
        return label.to_owned();
    }
    if manuscript {
        "The Tale".to_owned()
    } else if playful {
        "Your Companion".to_owned()
    } else {
        "Assistant".to_owned()
    }
}

/// The 1-based display number of the summary a turn was folded into, given the
/// transcript's message ids and the turn's fold target.
pub fn folding_target_in(turn_ids: &[i64], folded_into: Option<i64>) -> Option<i64> {
    let target = folded_into?;
    turn_ids.iter().position(|id| *id == target).map(|index| index as i64 + 1)
}

pub fn summary_system(thread: &Thread) -> String {
    let text = thread.summary_instructions.trim();
    if text.is_empty() { NONE_SUMMARY_SYSTEM.to_owned() } else { text.to_owned() }
}

/// Turns that are still live (not absorbed into a summary), in reading order.
pub fn sendable_turns(turns: &[StoredMessage]) -> Vec<StoredMessage> {
    turns.iter().filter(|turn| !turn.is_folded()).cloned().collect()
}

/// Fork a thread's metadata into a fresh thread id. The caller copies the
/// transcript rows and usage through the store.
pub fn fork_thread(thread: &Thread) -> Thread {
    Thread {
        id: next_chat_id(),
        title: thread.title.clone(),
        pending_prompt: String::new(),
        instructions: thread.instructions.clone(),
        summary_instructions: thread.summary_instructions.clone(),
        prompt_label: thread.prompt_label.clone(),
        answer_label: thread.answer_label.clone(),
        max_words: thread.max_words,
        max_paragraphs: thread.max_paragraphs,
        rule_ids: thread.rule_ids.clone(),
        preset_id: thread.preset_id.clone(),
        profile: thread.profile,
        // A branch stays in the folder its parent lived in.
        project_id: thread.project_id,
        pinned: false,
        last_at: Some(crate::utils::simple::now_epoch()),
    }
}

/// Title inferred for a brand-new chat from its first user message.
pub fn inferred_title(turns: &[StoredMessage]) -> String {
    let first =
        turns.iter().find(|turn| turn.is_user()).map(|turn| turn.content.trim()).unwrap_or("");
    if first.is_empty() { String::new() } else { text::truncate_title(first) }
}
