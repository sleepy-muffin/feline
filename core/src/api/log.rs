//! A small in-memory ledger of API exchanges, for the review window.
//!
//! Each entry keeps the pretty-printed request body and the response body — the
//! accumulated SSE payloads on success, or the server's error text on failure —
//! so the exact bytes a turn sent and received can be read back later.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

/// The log window keeps only the most recent exchanges, so response bodies cannot
/// grow the buffer without bound over a long session.
pub const MAX_ENTRIES: usize = 50;

/// One recorded request/response exchange. The log window lists `title` and
/// `status` on the left and shows the bodies on the right.
#[derive(Clone)]
pub struct LogEntry {
    /// Unix time the request began, used for the age shown in the list.
    pub at: i64,
    /// A short label, e.g. `Responses · reply` or `Chat completions · compaction`.
    pub title: String,
    /// The HTTP status line, or a short note when the request never got one.
    pub status: String,
    /// The pretty-printed JSON request body.
    pub request: String,
    /// The response body: accumulated SSE payloads, or the error text.
    pub response: String,
}

impl LogEntry {
    /// A one-line summary for the left-hand list.
    pub fn summary(&self) -> String {
        format!("{} · {}", self.title, self.status)
    }
}

static LOG_BUS: OnceLock<Mutex<VecDeque<LogEntry>>> = OnceLock::new();

fn bus() -> &'static Mutex<VecDeque<LogEntry>> {
    LOG_BUS.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// A listener called for each recorded exchange. Register one with [`subscribe`].
pub type LogListener = Arc<dyn Fn(&LogEntry) + Send + Sync>;

static LISTENERS: OnceLock<Mutex<Vec<LogListener>>> = OnceLock::new();

fn listeners() -> &'static Mutex<Vec<LogListener>> {
    LISTENERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Register a listener called whenever an exchange is recorded.
pub fn subscribe(listener: LogListener) {
    listeners().lock().unwrap_or_else(|err| err.into_inner()).push(listener);
}

/// Record one finished exchange on the app-wide log bus, keeping only the most
/// recent [`MAX_ENTRIES`], and notify every subscribed listener.
pub fn record(entry: LogEntry) {
    {
        let mut entries = bus().lock().unwrap_or_else(|err| err.into_inner());
        entries.push_back(entry.clone());
        while entries.len() > MAX_ENTRIES {
            entries.pop_front();
        }
    }
    let snapshot = listeners().lock().unwrap_or_else(|err| err.into_inner()).clone();
    for listener in snapshot {
        listener(&entry);
    }
}

/// Every recorded exchange, oldest first.
pub fn entries() -> Vec<LogEntry> {
    bus().lock().unwrap_or_else(|err| err.into_inner()).iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn subscribers_hear_recorded_entries() {
        let seen = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&seen);
        subscribe(Arc::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        record(LogEntry {
            at: 0,
            title: "test".to_owned(),
            status: "200".to_owned(),
            request: "{}".to_owned(),
            response: "".to_owned(),
        });
        assert!(seen.load(Ordering::SeqCst) >= 1);
    }
}
