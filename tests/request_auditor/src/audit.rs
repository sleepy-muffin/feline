//! Prefix auditing core.
//!
//! An LLM prompt cache only helps when consecutive requests share a stable
//! prefix. This module keeps the previous request's prompt and compares it,
//! token by token, with the incoming one. It answers the question the server
//! exists for: *would the cache still be holding?*

use serde::Serialize;
use std::collections::VecDeque;

use crate::util;

/// OpenAI rounds prompt caching down to blocks of 128 tokens.
pub const CACHE_BLOCK: usize = 128;

/// Below this many tokens OpenAI will not cache the prefix at all.
pub const CACHE_MIN_TOKENS: usize = 1024;

/// How many prior audit records to keep for `/audit`.
pub const DEFAULT_HISTORY: usize = 256;

/// A prompt flattened into rough tokens plus the original text.
#[derive(Clone, Debug)]
pub struct PromptSnapshot {
    pub tokens: Vec<String>,
    pub text: String,
}

impl PromptSnapshot {
    pub fn from_text(text: String) -> Self {
        let tokens = util::tokenize(&text);
        Self { tokens, text }
    }

    pub fn token_count(&self) -> usize {
        self.tokens.len()
    }
}

/// Verdict for a single request compared against its predecessor.
#[derive(Clone, Debug, Serialize)]
pub struct AuditResult {
    /// True when the reusable prefix is large enough for the cache to hold.
    pub stable: bool,
    /// Same prompt as the previous request, token for token.
    pub exact_match: bool,
    /// Previous prompt is a prefix of the current one (append-only growth).
    pub append_only: bool,
    /// Tokens shared from the start of both prompts.
    pub common_prefix_tokens: usize,
    /// Best-effort cached token count, rounded to cache blocks.
    pub cached_tokens: usize,
    pub previous_tokens: usize,
    pub current_tokens: usize,
    /// First token index that differs, if any.
    pub diverged_at_token: Option<usize>,
    /// Short human-readable window around the first difference.
    pub divergence: String,
    /// Plain-language verdict.
    pub note: String,
}

impl AuditResult {
    /// One-line summary for stdout logs. Mirrors the fields the `/audit`
    /// endpoint exposes, in a human-scannable order.
    pub fn summary_line(&self) -> String {
        format!(
            "{} | tokens: {} -> {} | cached: {}",
            self.note, self.previous_tokens, self.current_tokens, self.cached_tokens
        )
    }
}

/// One entry in the running audit trail.
#[derive(Clone, Debug, Serialize)]
pub struct AuditRecord {
    pub at: u64,
    pub model: String,
    pub result: AuditResult,
    pub prefix_preview: String,
}

/// Holds the previous prompt and the recent history.
#[derive(Debug, Default)]
pub struct Auditor {
    last: Option<PromptSnapshot>,
    records: VecDeque<AuditRecord>,
    max_records: usize,
}

impl Auditor {
    pub fn new(max_records: usize) -> Self {
        Self { last: None, records: VecDeque::new(), max_records }
    }

    /// Compare a new prompt against the previous one and record the verdict.
    pub fn observe(&mut self, model: &str, snapshot: PromptSnapshot) -> AuditResult {
        let result = match &self.last {
            Some(prev) => compare(prev, &snapshot),
            None => first_request(&snapshot),
        };

        self.records.push_back(AuditRecord {
            at: util::now_unix(),
            model: model.to_string(),
            result: result.clone(),
            prefix_preview: util::preview(&snapshot.text, 200),
        });
        while self.records.len() > self.max_records {
            self.records.pop_front();
        }

        self.last = Some(snapshot);
        result
    }

    pub fn history(&self) -> Vec<AuditRecord> {
        self.records.iter().cloned().collect()
    }

    pub fn reset(&mut self) {
        self.last = None;
        self.records.clear();
    }
}

fn first_request(current: &PromptSnapshot) -> AuditResult {
    AuditResult {
        stable: false,
        exact_match: false,
        append_only: false,
        common_prefix_tokens: 0,
        cached_tokens: 0,
        previous_tokens: 0,
        current_tokens: current.token_count(),
        diverged_at_token: None,
        divergence: String::new(),
        note: "first request — nothing to compare, no cache to hold yet".to_string(),
    }
}

fn compare(prev: &PromptSnapshot, current: &PromptSnapshot) -> AuditResult {
    let common = prev.tokens.iter().zip(current.tokens.iter()).take_while(|(a, b)| a == b).count();

    let exact_match = common == prev.token_count() && common == current.token_count();
    let append_only = common == prev.token_count() && current.token_count() >= prev.token_count();

    // Reusable prefix: the whole previous prompt when everything matched up to
    // its end, otherwise only the shared head.
    let reusable = if append_only { prev.token_count() } else { common };
    let cached_tokens = reusable / CACHE_BLOCK * CACHE_BLOCK;
    let stable = cached_tokens >= CACHE_MIN_TOKENS;

    let diverged_at_token = if common < prev.token_count() || common < current.token_count() {
        Some(common)
    } else {
        None
    };

    let divergence = build_divergence(prev, current, common);
    let note = verdict_note(prev, current, common, stable, exact_match, append_only);

    AuditResult {
        stable,
        exact_match,
        append_only,
        common_prefix_tokens: common,
        cached_tokens,
        previous_tokens: prev.token_count(),
        current_tokens: current.token_count(),
        diverged_at_token,
        divergence,
        note,
    }
}

fn verdict_note(
    prev: &PromptSnapshot,
    current: &PromptSnapshot,
    common: usize,
    stable: bool,
    exact_match: bool,
    append_only: bool,
) -> String {
    if exact_match {
        return format!("identical prompt — {} tokens fully reusable, cache holds", common);
    }
    if append_only {
        return if stable {
            format!(
                "append-only growth — previous {} tokens are a stable prefix, cache holds",
                prev.token_count()
            )
        } else {
            format!(
                "append-only, but only {} reusable tokens (< {CACHE_MIN_TOKENS}) — cache too small to hold",
                common
            )
        };
    }
    if current.token_count() < prev.token_count() && common == current.token_count() {
        return format!(
            "request shrank — the new {} tokens are still a prefix of the previous request",
            common
        );
    }
    if common == 0 {
        return "no shared prefix at all — the cache will start cold".to_string();
    }
    if stable {
        format!(
            "prefix diverged at token {common}; {common} reusable tokens survive above the {} threshold",
            CACHE_MIN_TOKENS
        )
    } else {
        format!(
            "prefix diverged at token {common}; only {common} reusable tokens — cache cannot hold",
        )
    }
}

fn build_divergence(prev: &PromptSnapshot, current: &PromptSnapshot, common: usize) -> String {
    if common == prev.token_count() && common == current.token_count() {
        return String::new();
    }
    let from = common.saturating_sub(6);
    let before = join_tokens(&prev.tokens, from, common);
    let prev_after = join_tokens(&prev.tokens, common, common + 6);
    let cur_after = join_tokens(&current.tokens, common, common + 6);
    format!("…{before} ⟪ prev: {prev_after} | now: {cur_after} ⟫")
}

fn join_tokens(tokens: &[String], start: usize, end: usize) -> String {
    let end = end.min(tokens.len());
    if start >= end {
        return String::new();
    }
    util::preview(&tokens[start..end].join(" "), 160)
}
