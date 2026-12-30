//! The time a script may use, and what a host call costs it.
//!
//! The sandbox hook can only stop a script between Lua instructions, so a host
//! call — a page load, an explicit wait, a download — is invisible to it and
//! lasts as long as its own budget allows. Rather than let such a call eat the
//! script's time, this clock holds *script* time: a call measures itself, and
//! the time it spent is given back once it returns. Browser calls borrow from a
//! separate, larger allowance, so a script cannot cycle through slow pages
//! forever while paying nothing.

use std::cell::Cell;
use std::time::{Duration, Instant};

pub(super) struct Budget {
    /// When the script's own time is gone. Host calls are excused from it, so
    /// this moves forward by exactly the time they spent.
    deadline: Cell<Instant>,
    /// Browser time spent so far, which has its own ceiling.
    browser: Cell<Duration>,
    browser_limit: Duration,
}

impl Budget {
    pub(super) fn new(script_time: Duration, browser_limit: Duration) -> Self {
        Self {
            deadline: Cell::new(Instant::now() + script_time),
            browser: Cell::new(Duration::ZERO),
            browser_limit,
        }
    }

    /// Whether the script's own time is gone. The hook asks this, and it is
    /// checked between instructions only, never from inside a host call.
    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.deadline.get()
    }

    /// Give back the time one host call spent on the script's behalf. Called
    /// whether the call answered or failed, so wrapping it in `pcall` does not
    /// change the arithmetic.
    pub(super) fn excused(&self, spent: Duration) {
        self.deadline.set(self.deadline.get() + spent);
    }

    /// The refusal to send, once a script has used its browser allowance. It is
    /// asked before the call, so a spent script does not touch the page at all.
    pub(super) fn browser_refusal(&self) -> Option<String> {
        if self.browser.get() < self.browser_limit {
            return None;
        }
        Some(format!(
            "This script has already spent {} seconds in the browser, which is all a script may \
             use; the call was not made. Split the work into smaller scripts.",
            self.browser_limit.as_secs()
        ))
    }

    /// Charge one browser call and excuse its time from the script clock.
    pub(super) fn browser_spent(&self, spent: Duration) {
        self.browser.set(self.browser.get() + spent);
        self.excused(spent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_call_is_given_back_to_the_clock() {
        let budget = Budget::new(Duration::from_millis(20), Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(30));
        assert!(budget.expired(), "the clock ran out while the call was running");
        budget.excused(Duration::from_millis(30));
        assert!(!budget.expired(), "the call's time is script time again");
    }

    #[test]
    fn the_browser_allowance_runs_out() {
        let budget = Budget::new(Duration::from_millis(20), Duration::from_millis(10));
        assert!(budget.browser_refusal().is_none());
        budget.browser_spent(Duration::from_millis(12));
        let refusal = budget.browser_refusal().expect("the allowance is spent");
        assert!(refusal.contains("browser"), "{refusal}");
    }
}
