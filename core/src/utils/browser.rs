//! The `browser` tool: a real page rendered by the front end's own browser.
//!
//! A server-side `fetch` is answered with a bot check on the pages that matter;
//! this tool instead drives the host's browser, which can show the page to the
//! user when a human has to solve a check, and keeps the session (cookies,
//! storage) inside the app. The host hides its page unless a check is up.
//!
//! The host speaks two small JSON documents: a command in, a reply out. A reply
//! is `{"text": "..."}`; the host may answer `{"error": "..."}` when it could
//! not load the page. Plain text is accepted as a text reply for hosts that
//! predate this contract.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::model::BrowserHost;
use crate::utils::tools::{self, BROWSER_TOOL};

pub(crate) const OUTPUT_LIMIT: usize = 8000;
const SEARCH_DEFAULT_COUNT: usize = 10;
const SEARCH_MAX_COUNT: usize = 20;
/// The search pages a call may name. `duckduckgo` has the better index; `bing`
/// drives `www.bing.com`, which mainland networks redirect to `cn.bing.com`, so it
/// answers where DuckDuckGo does not. The host reports the page that served the
/// list, so the model sees where it actually landed.
pub(crate) const SEARCH_ENGINES: [&str; 2] = ["duckduckgo", "bing"];
pub(crate) const SEARCH_DEFAULT_ENGINE: &str = "duckduckgo";
/// How long the caller waits between checks of a user stop.
const STOP_POLL: Duration = Duration::from_millis(200);
/// A stop releases the host's wait; this bounds how long the worker is joined.
const STOP_GRACE: Duration = Duration::from_secs(2);
/// The longest a tool call may wait on the host, even if the host never answers.
///
/// The host applies its own, shorter budgets (a page load, then a human solving a
/// check); this is the outer guard that keeps a broken or wedged host, or a
/// front end that forgot its own timeout, from stalling the turn forever.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(90);

/// What a wait that runs out does to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OnTimeout {
    /// Release the host's request and report the timeout. The tool path, where the
    /// caller is the only one interested in the page.
    Release,
    /// Leave the host's request running and report the timeout now. The Lua path,
    /// where a script has its own short wall clock and cannot sit through a page
    /// load: the page stays with the host, so a later `read` finds it.
    Detach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Read,
    Links,
    Search,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Open => "open",
            Action::Read => "read",
            Action::Links => "links",
            Action::Search => "search",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        match name {
            "open" => Some(Action::Open),
            "read" => Some(Action::Read),
            "links" => Some(Action::Links),
            "search" => Some(Action::Search),
            _ => None,
        }
    }
}

/// The tool definition offered to the model.
pub(crate) fn function() -> Value {
    json!({
        "name": BROWSER_TOOL,
        "description": "Open a page in the app's own browser and return its visible text. Use this \
                        when `fetch` is answered with a bot or security check: this is a real \
                        browser on the device, and when a human check appears the user is asked to \
                        solve it, after which the page is returned automatically. The current page \
                        stays loaded between calls. Actions: `open` loads `url`; `read` re-reads \
                        the current page; `links` lists the current page's links with their \
                        addresses. The call never waits forever: a page that is not readable \
                        within about 15 seconds is reported as a timeout, and once the page is \
                        shown to the user they have about a minute to finish a check. If the page \
                        stops responding, the browser throws it away and starts fresh, so a reset \
                        error is worth retrying as it is. A timeout is an error, so try \
                        another URL or the `fetch` tool.",
        "parameters": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["open", "read", "links"],
                    "description": "`open` a URL, `read` the current page, or list its `links`."
                },
                "url": {
                    "type": "string",
                    "description": "The http(s) address to open; required for `open`."
                }
            },
            "required": ["action"],
            "additionalProperties": false
        }
    })
}

fn parse(arguments: &str) -> Result<(Action, Option<String>), String> {
    let value: Value =
        serde_json::from_str(arguments).map_err(|err| format!("Invalid tool arguments: {err}"))?;
    let action = value.get("action").and_then(Value::as_str).map(str::trim).ok_or_else(|| {
        "Invalid tool arguments: missing `action` (use `open`, `read` or `links`).".to_owned()
    })?;
    let action = Action::parse(action).ok_or_else(|| {
        format!(
            "Invalid tool arguments: unknown `action` `{action}`; use `open`, `read` or `links`."
        )
    })?;
    if action != Action::Open {
        if value.get("url").and_then(Value::as_str).is_some() {
            return Err(format!(
                "Invalid tool arguments: `url` is only accepted with `action` `open`, not `{}`.",
                action.name()
            ));
        }
        return Ok((action, None));
    }
    let url = value
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| "Invalid tool arguments: missing `url` for `action` `open`.".to_owned())?
        .to_owned();
    let parsed = reqwest::Url::parse(&url).map_err(|err| format!("Invalid URL `{url}`: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Unsupported URL scheme `{}`; only http and https are allowed.",
            parsed.scheme()
        ));
    }
    Ok((action, Some(parsed.to_string())))
}

/// Run one `browser` call. The host may block while a page loads or the user solves
/// a check, so it runs on its own thread and the caller keeps watching for a stop;
/// the wait is still bounded by [`ANSWER_TIMEOUT`], so a silent host is reported as
/// a timeout instead of hanging the turn.
pub(crate) fn run(
    host: &Arc<dyn BrowserHost>,
    arguments: &str,
    cancelled: &dyn Fn() -> bool,
) -> String {
    let (action, url) = match parse(arguments) {
        Ok(parsed) => parsed,
        Err(message) => return message,
    };
    let command = match url {
        Some(url) => json!({ "action": action.name(), "url": url }).to_string(),
        None => json!({ "action": action.name() }).to_string(),
    };
    let text = match ask(host, &command, cancelled) {
        Reply::Text(text) => text,
        Reply::Error(message) => return message,
        Reply::Stopped(message) => return message,
    };
    let text = text.trim();
    match action {
        Action::Links if text.is_empty() => "The page has no links.".to_owned(),
        _ if text.is_empty() => format!(
            "The browser returned no readable text for `{}`; the page may be empty. Try `read` \
             once it has loaded.",
            action.name()
        ),
        _ => tools::cap_output(text.to_owned(), OUTPUT_LIMIT),
    }
}

/// Read the optional `engine` argument, defaulting to the engine that reads best.
/// An unknown name is refused with the list rather than silently replaced: a model
/// that named one engine should never be handed another engine's results without
/// being told.
pub(crate) fn search_engine(value: &Value) -> Result<String, String> {
    match value.get("engine").and_then(Value::as_str) {
        Some(engine) => named_engine(engine),
        None => Ok(SEARCH_DEFAULT_ENGINE.to_owned()),
    }
}

/// Validate one engine name as a caller wrote it; the Lua sandbox passes the name
/// straight in, without a JSON value to read it from.
pub(crate) fn named_engine(engine: &str) -> Result<String, String> {
    let engine = engine.trim().to_ascii_lowercase();
    if SEARCH_ENGINES.contains(&engine.as_str()) {
        return Ok(engine);
    }
    Err(format!(
        "Unknown search engine `{engine}`; use `duckduckgo` (the default) or `bing` \
         (`www.bing.com`, which answers in mainland China and elsewhere)."
    ))
}

/// Run a `web_search` call through the browser. The search engine's page is a
/// real rendered page, so a check can be handed to the user instead of failing.
/// The host page names the engine that actually answered; the model names the
/// engine it wants (`duckduckgo` by default, `bing` where DuckDuckGo is blocked).
pub(crate) fn search(
    host: &Arc<dyn BrowserHost>,
    arguments: &str,
    cancelled: &dyn Fn() -> bool,
) -> String {
    let value: Value = match serde_json::from_str(arguments) {
        Ok(value) => value,
        Err(err) => return format!("Invalid tool arguments: {err}"),
    };
    let query = match value
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|query| !query.is_empty())
    {
        Some(query) => query.to_owned(),
        None => return "Invalid tool arguments: missing `query`.".to_owned(),
    };
    let count = value
        .get("count")
        .and_then(Value::as_i64)
        .map(|count| count.clamp(1, SEARCH_MAX_COUNT as i64) as usize)
        .unwrap_or(SEARCH_DEFAULT_COUNT);
    let engine = match search_engine(&value) {
        Ok(engine) => engine,
        Err(message) => return message,
    };
    let command = json!({
        "action": "search",
        "query": query,
        "count": count,
        "engine": engine,
    })
    .to_string();
    let text = match ask(host, &command, cancelled) {
        Reply::Text(text) => text,
        Reply::Error(message) => return message,
        Reply::Stopped(message) => return message,
    };
    let text = text.trim();
    if text.is_empty() {
        return format!("No web results for `{query}` from `{engine}`.");
    }
    tools::cap_output(format!("Web results for `{query}`:\n{text}"), OUTPUT_LIMIT)
}

pub(crate) enum Reply {
    Text(String),
    Error(String),
    Stopped(String),
}

fn parse_reply(raw: &str) -> Reply {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Reply::Text(raw.to_owned());
    };
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Reply::Error(error.to_owned());
    }
    match value.get("text").and_then(Value::as_str) {
        Some(text) => Reply::Text(text.to_owned()),
        None => Reply::Text(raw.to_owned()),
    }
}

fn ask(host: &Arc<dyn BrowserHost>, command: &str, cancelled: &dyn Fn() -> bool) -> Reply {
    ask_within(host, command, cancelled, ANSWER_TIMEOUT, OnTimeout::Release)
}

/// One wait from the Lua sandbox. A page that outlives the per-call budget keeps
/// loading in the host, so the script is told to come back rather than made to
/// wait: its own wall clock is checked only between instructions, never inside a
/// host call.
pub(crate) fn ask_detached(
    host: &Arc<dyn BrowserHost>,
    command: &str,
    cancelled: &dyn Fn() -> bool,
    limit: Duration,
) -> Reply {
    ask_within(host, command, cancelled, limit, OnTimeout::Detach)
}

fn ask_within(
    host: &Arc<dyn BrowserHost>,
    command: &str,
    cancelled: &dyn Fn() -> bool,
    limit: Duration,
    on_timeout: OnTimeout,
) -> Reply {
    if cancelled() {
        return Reply::Stopped(
            "The browser tool was stopped by the user; the page was not read.".to_owned(),
        );
    }
    // The work is owned (`Arc`, `String`), so either a scoped thread that is joined
    // or a detached one that reports through the channel can carry it.
    let (sender, receiver) = channel();
    let worker = Arc::clone(host);
    let command = command.to_owned();
    let browse = move || {
        let reply = worker.browse(&command);
        let _ = sender.send(reply);
    };
    match on_timeout {
        OnTimeout::Release => std::thread::scope(|scope| {
            scope.spawn(browse);
            observe(host, cancelled, limit, on_timeout, &receiver)
        }),
        OnTimeout::Detach => {
            // The caller stops watching, but the host keeps the page: a check that
            // appeared while the script ran stays up for the user to solve.
            std::thread::spawn(browse);
            observe(host, cancelled, limit, on_timeout, &receiver)
        }
    }
}

fn observe(
    host: &Arc<dyn BrowserHost>,
    cancelled: &dyn Fn() -> bool,
    limit: Duration,
    on_timeout: OnTimeout,
    receiver: &Receiver<String>,
) -> Reply {
    let started = Instant::now();
    loop {
        match receiver.recv_timeout(STOP_POLL) {
            Ok(raw) => return parse_reply(&raw),
            Err(RecvTimeoutError::Timeout) => {
                if cancelled() {
                    host.cancel();
                    // Let the host release its wait so a joined worker can return.
                    let _ = receiver.recv_timeout(STOP_GRACE);
                    return Reply::Stopped(
                        "The browser tool was stopped by the user; the page was not read."
                            .to_owned(),
                    );
                }
                if started.elapsed() >= limit {
                    let seconds = limit.as_secs().max(1);
                    if on_timeout == OnTimeout::Release {
                        host.cancel();
                        // As above: the host must let the worker return before the scope joins.
                        let _ = receiver.recv_timeout(STOP_GRACE);
                        return Reply::Error(format!(
                            "The browser did not answer within {seconds} seconds, so the page \
                             was not read. Try again, or open the page with the `fetch` tool."
                        ));
                    }
                    return Reply::Error(format!(
                        "The browser is still busy with this page after {seconds} seconds: it is \
                         loading, or a security check is waiting for the user. The page stays \
                         loaded in the app, so wait a moment and read it again; if a check is on \
                         screen, ask the user to finish it first."
                    ));
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Reply::Error("The browser host stopped before it answered.".to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    struct FakeHost {
        reply: String,
        commands: Mutex<Vec<String>>,
        calls: AtomicUsize,
        block: AtomicBool,
        cancelled: AtomicBool,
    }

    impl FakeHost {
        fn answering(reply: &str) -> Arc<Self> {
            Arc::new(Self {
                reply: reply.to_owned(),
                commands: Mutex::new(Vec::new()),
                calls: AtomicUsize::new(0),
                block: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
            })
        }
    }

    impl BrowserHost for FakeHost {
        fn browse(&self, command: &str) -> String {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.commands.lock().expect("lock commands").push(command.to_owned());
            while self.block.load(Ordering::SeqCst) && !self.cancelled.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.reply.clone()
        }

        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }

    fn host(reply: &str) -> Arc<dyn BrowserHost> {
        FakeHost::answering(reply)
    }

    #[test]
    fn open_sends_the_canonical_command() {
        let fake = FakeHost::answering(r#"{"text":"Title\nhttps://example.com\n\nPage body"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = run(&host, r#"{"action":"open","url":"https://example.com"}"#, &|| false);
        assert!(output.contains("Page body"), "{output}");
        let commands = fake.commands.lock().expect("lock commands");
        assert_eq!(commands.len(), 1);
        let command: Value = serde_json::from_str(&commands[0]).expect("command JSON");
        assert_eq!(command["action"], "open");
        assert_eq!(command["url"], "https://example.com/");
    }

    #[test]
    fn read_and_links_do_not_carry_a_url() {
        let fake =
            FakeHost::answering(r#"{"text":"one\nhttps://a.example\n\ntwo\nhttps://b.example"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = run(&host, r#"{"action":"links"}"#, &|| false);
        assert!(output.contains("https://b.example"), "{output}");
        let commands = fake.commands.lock().expect("lock commands");
        let command: Value = serde_json::from_str(&commands[0]).expect("command JSON");
        assert_eq!(command["action"], "links");
        assert!(command.get("url").is_none(), "{command}");
    }

    #[test]
    fn a_host_error_is_returned_verbatim() {
        let output = run(
            &host(r#"{"error":"The page could not be loaded: ERR_NAME_NOT_RESOLVED"}"#),
            r#"{"action":"open","url":"https://nothing.test"}"#,
            &|| false,
        );
        assert!(output.contains("ERR_NAME_NOT_RESOLVED"), "{output}");
    }

    #[test]
    fn empty_pages_are_named_as_such() {
        let output = run(&host(r#"{"text":"  "}"#), r#"{"action":"read"}"#, &|| false);
        assert!(output.contains("no readable text"), "{output}");
    }

    #[test]
    fn arguments_are_checked() {
        let host = host(r#"{"text":""}"#);
        let error = run(&host, r#"{"action":"open"}"#, &|| false);
        assert!(error.contains("missing `url`"), "{error}");
        let error = run(&host, r#"{"action":"open","url":"file:///etc/passwd"}"#, &|| false);
        assert!(error.contains("Unsupported URL scheme"), "{error}");
        let error = run(&host, r#"{"action":"read","url":"https://example.com"}"#, &|| false);
        assert!(error.contains("only accepted with"), "{error}");
        let error = run(&host, r#"{"action":"jump"}"#, &|| false);
        assert!(error.contains("unknown `action`"), "{error}");
        let error = run(&host, r#"{"action":"open","url":"https://example.com"}"#, &|| true);
        assert!(error.contains("stopped by the user"), "{error}");
    }

    #[test]
    fn search_parses_the_web_search_arguments_and_labels_the_list() {
        let fake = FakeHost::answering(r#"{"text":"1. Rust\nhttps://rust-lang.org\nA language"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = search(&host, r#"{"query":"rust lang","count":99}"#, &|| false);
        assert!(output.starts_with("Web results for `rust lang`:"), "{output}");
        assert!(output.contains("https://rust-lang.org"), "{output}");
        let commands = fake.commands.lock().expect("lock commands");
        let command: Value = serde_json::from_str(&commands[0]).expect("command JSON");
        assert_eq!(command["action"], "search");
        assert_eq!(command["query"], "rust lang");
        assert_eq!(command["count"], 20);
    }

    #[test]
    fn search_names_the_engine_and_defaults_to_duckduckgo() {
        let fake = FakeHost::answering(r#"{"text":"1. Rust\nhttps://rust-lang.org"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        search(&host, r#"{"query":"rust"}"#, &|| false);
        let commands = fake.commands.lock().expect("lock commands");
        let command: Value = serde_json::from_str(&commands[0]).expect("command JSON");
        assert_eq!(command["engine"], "duckduckgo");
    }

    #[test]
    fn a_named_engine_is_passed_through_and_an_unknown_one_is_refused() {
        let fake = FakeHost::answering(r#"{"text":"1. Rust\nhttps://rust-lang.org"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        search(&host, r#"{"query":"rust","engine":"Bing"}"#, &|| false);
        let commands = fake.commands.lock().expect("lock commands");
        let command: Value = serde_json::from_str(&commands[0]).expect("command JSON");
        assert_eq!(command["engine"], "bing");
        let refused = search(&host, r#"{"query":"rust","engine":"google"}"#, &|| false);
        assert!(refused.contains("Unknown search engine `google`"), "{refused}");
        assert!(refused.contains("bing"), "{refused}");
    }

    #[test]
    fn an_empty_result_set_names_the_engine_it_was_asked_of() {
        let host = host(r#"{"text":""}"#);
        let output = search(&host, r#"{"query":"rust","engine":"bing"}"#, &|| false);
        assert!(output.contains("No web results for `rust` from `bing`"), "{output}");
    }

    #[test]
    fn a_stop_releases_a_waiting_host() {
        let fake = FakeHost::answering(r#"{"text":"late"}"#);
        fake.block.store(true, Ordering::SeqCst);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let started = Instant::now();
        let output = run(&host, r#"{"action":"open","url":"https://example.com"}"#, &|| {
            started.elapsed() > Duration::from_millis(50)
        });
        assert!(output.contains("stopped by the user"), "{output}");
        assert!(fake.cancelled.load(Ordering::SeqCst), "the host was told to release");
    }

    #[test]
    fn a_silent_host_is_given_up_on_instead_of_waited_for_forever() {
        let fake = FakeHost::answering(r#"{"text":"late"}"#);
        fake.block.store(true, Ordering::SeqCst);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let started = Instant::now();
        let reply = ask_within(
            &host,
            r#"{"action":"read"}"#,
            &|| false,
            Duration::from_millis(120),
            OnTimeout::Release,
        );
        match reply {
            Reply::Error(message) => assert!(message.contains("did not answer"), "{message}"),
            Reply::Text(text) => panic!("expected a timeout, got text `{text}`"),
            Reply::Stopped(message) => panic!("expected a timeout, got `{message}`"),
        }
        assert!(fake.cancelled.load(Ordering::SeqCst), "the host was told to release");
        assert!(started.elapsed() < Duration::from_secs(5), "the wait was bounded");
    }
}
