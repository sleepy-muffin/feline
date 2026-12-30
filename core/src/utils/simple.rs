//! Time helpers: SQLite timestamps and elapsed-time formatting.
//!
//! The app stores `CURRENT_TIMESTAMP` values (UTC, `YYYY-MM-DD HH:MM:SS`) and
//! never needs calendar arithmetic beyond subtracting two instants, so this
//! stays dependency-free.

/// Seconds since the epoch for `now`, for interval arithmetic in the thread list.
pub fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |span| span.as_secs() as i64)
}
