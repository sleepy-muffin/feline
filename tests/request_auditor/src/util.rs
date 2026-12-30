//! Small helpers shared across the server: a rough token estimator, id
//! generation and timestamps. They live here so handlers stay readable.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Split text into rough tokens. Latin words count as one token each, CJK
/// characters count as one token each, and punctuation counts as a token.
/// This is deliberately approximate: the auditor only cares about *relative*
/// prefix lengths, not an exact BPE split.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '\'' {
            word.push(ch);
            continue;
        }
        if !word.is_empty() {
            tokens.push(std::mem::take(&mut word));
        }
        if ch.is_cjk() {
            tokens.push(ch.to_string());
        } else if !ch.is_whitespace() {
            tokens.push(ch.to_string());
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

/// Rough token count, used only for reporting.
pub fn estimate_tokens(text: &str) -> usize {
    tokenize(text).len()
}

/// Cheap CJK-ish test. `char::is_alphabetic` is not enough because we want to
/// count Han, Hiragana, Katakana and Hangul individually.
trait IsCjk {
    fn is_cjk(self) -> bool;
}

impl IsCjk for char {
    fn is_cjk(self) -> bool {
        matches!(self as u32,
            0x3040..=0x30FF     // Hiragana + Katakana
            | 0x3400..=0x4DBF   // CJK Ext A
            | 0x4E00..=0x9FFF   // CJK Unified
            | 0xF900..=0xFAFF   // CJK Compat
            | 0xAC00..=0xD7AF   // Hangul
            | 0xFF00..=0xFFEF   // Halfwidth / fullwidth
            | 0x20000..=0x2FA1F // CJK Ext B+
        )
    }
}

/// Monotonic counter used to keep freshly minted ids unique.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Build an opaque id like `resp_<unix secs>_<counter>`.
pub fn new_id(prefix: &str) -> String {
    let secs = now_unix();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}_{secs}_{n:04}")
}

/// Current wall-clock time in whole seconds since the UNIX epoch.
pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Truncate for display without splitting on odd byte boundaries.
pub fn preview(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}
