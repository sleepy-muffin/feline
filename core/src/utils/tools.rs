//! The model-facing tools: a terminal, a URL fetcher and a web search for the
//! desktop profiles, plus the workspace shell tool used by the turn pipeline
//! (its shell path is chosen by `cfg(target_os)`).
//!
//! `Automatic` runs terminal commands through `sh` as-is. `Restricted` parses
//! commands, refuses anything outside a small allowlist, rejects paths that could
//! leave the sandbox, and runs at the root of a throwaway directory whose entries
//! are symlinks to the configured shared directories. `fetch` and `web_search`
//! are read-only and available in both profiles; `Minimal` withholds every tool.

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::model::{ApiKind, Profile, ToolCall, ToolResult};
use crate::utils::{browser, text};

pub const TERMINAL_TOOL: &str = "terminal";
pub const FETCH_TOOL: &str = "fetch";
/// Searching has one sanctioned route: a real page rendered by the front end's
/// embedded browser (`browser`), where a human check can be handed to the user.
///
/// **Bing's RSS feed is banned and gone; never bring it back.** It was tried, its
/// reply was mostly promotional spam, and scraping a feed from a server-side
/// request cannot survive a bot challenge anyway. That ban is on the feed only:
/// the `bing` engine renders `www.bing.com`'s ordinary results page in the browser
/// (mainland networks redirect it to `cn.bing.com`), which is the same kind of page
/// `duckduckgo` renders and the only engine that answers on mainland networks. When
/// no browser host is attached the tool says so instead of guessing. A keyed search
/// API is the other acceptable route, never an unauthenticated server-side HTML
/// scrape.
pub const SEARCH_TOOL: &str = "web_search";
pub const BROWSER_TOOL: &str = "browser";

const COMMAND_TIMEOUT_SECONDS: u64 = 20;
const COMMAND_OUTPUT_LIMIT: usize = 8000;

pub fn has_tools(profile: Profile) -> bool {
    matches!(profile, Profile::Automatic | Profile::Restricted)
}

pub(crate) fn terminal_function(profile: Profile, shared: &[String]) -> Value {
    json!({
        "name": TERMINAL_TOOL,
        "description": terminal_description(profile, shared),
        "parameters": {
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "The command line to run."
                }
            },
            "required": ["command"],
            "additionalProperties": false
        }
    })
}

pub(crate) fn android_terminal_function() -> Value {
    json!({
        "name": TERMINAL_TOOL,
        "description": android_terminal_description(),
        "parameters": {
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Shell command to run."
                }
            },
            "required": ["command"],
            "additionalProperties": false
        }
    })
}

pub(crate) fn fetch_function() -> Value {
    json!({
        "name": FETCH_TOOL,
        "description": fetch_description(),
        "parameters": {
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "The http(s) URL to fetch."
                }
            },
            "required": ["url"],
            "additionalProperties": false
        }
    })
}

pub(crate) fn search_function() -> Value {
    json!({
        "name": SEARCH_TOOL,
        "description": search_description(),
        "parameters": {
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "The search terms."
                },
                "count": {
                    "type": "integer",
                    "description": "Number of results (default 10, at most 20)."
                },
                "lang": {
                    "type": "string",
                    "description": "Optional result language, for example `en` or `zh-CN`."
                },
                "engine": {
                    "type": "string",
                    "enum": ["duckduckgo", "bing"],
                    "description": "Which engine runs the query. `duckduckgo` (the default) has the better index but is unreachable from some networks, mainland China included; `bing` renders `www.bing.com`, which mainland networks redirect to `cn.bing.com`, so it answers there. If a call reports that the engine could not be reached, retry the same query with the other one instead of giving up."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        }
    })
}

/// The embedded-browser tool, offered only when the front end attaches a host.
pub(crate) fn browser_function() -> Value {
    browser::function()
}

/// Shape flat function definitions for the selected API family.
pub(crate) fn shape_tools(api: ApiKind, functions: Vec<Value>) -> Vec<Value> {
    match api {
        // Responses tools are flat: the type sits beside the function fields.
        ApiKind::Responses => functions
            .into_iter()
            .map(|mut function| {
                function["type"] = json!("function");
                function
            })
            .collect(),
        ApiKind::ChatCompletions => functions
            .into_iter()
            .map(|function| json!({ "type": "function", "function": function }))
            .collect(),
    }
}

fn fetch_description() -> String {
    "Fetch an http(s) URL and return its HTTP status, content type, and text body. \
    HTML bodies are reduced to plain text. For a web search use `web_search` instead: \
    fetching a search engine's HTML page is usually answered with a bot challenge. If a \
    page is challenged, the `browser` tool (when offered) renders it and lets the user \
    solve the check."
        .to_owned()
}

fn search_description() -> String {
    "Search the web and return the top results as a numbered list of title, URL and snippet. \
    On a front end with an embedded browser the query is run through a real page, and if a \
    human check appears the user is asked to solve it. The list ends with the address of the \
    page it came from. `duckduckgo` is the default; use `bing` when `duckduckgo` cannot be \
    reached, since `www.bing.com` answers on networks that block DuckDuckGo (mainland \
    networks redirect it to `cn.bing.com`). Open a result's \
    URL with `fetch` or `browser` to read the page. `count` defaults to 10 and is capped at 20; \
    `lang` optionally sets the result language, for example `en` or `zh-CN`."
        .to_owned()
}

fn android_terminal_description() -> String {
    "Run a shell command (via /system/bin/sh) in the app's workspace directory. Relative paths \
     resolve against the workspace. Returns the combined stdout/stderr and exit status. Android's \
     toybox provides basic utilities (ls, cat, mkdir, rm, mv, cp, grep, sed, echo, ...); there is no \
     bash, python or node. Prefer the workspace for all file changes."
        .to_owned()
}

fn terminal_description(profile: Profile, shared: &[String]) -> String {
    let mut text = "Run a command in the terminal and return its combined output.".to_owned();
    if profile == Profile::Restricted && !shared.is_empty() {
        let names: Vec<String> = shared.iter().map(|dir| virtual_name(dir)).collect();
        text.push_str(&format!(
            " The working directory is a virtual root whose subdirectories are: {}. \
             Paths are relative to that root.",
            names.join(", ")
        ));
    }
    text
}

/// Execute one call. Unknown tool names are reported back to the model rather
/// than treated as a hard error.
#[cfg(test)]
pub fn execute(profile: Profile, shared: &[String], call: &ToolCall) -> ToolResult {
    execute_until(profile, shared, call, &|| false)
}

/// Execute one call, checking `cancelled` while a command runs so a user stop
/// can end it early.
pub fn execute_until(
    profile: Profile,
    shared: &[String],
    call: &ToolCall,
    cancelled: &dyn Fn() -> bool,
) -> ToolResult {
    let output = match call.name.as_str() {
        TERMINAL_TOOL => run_terminal(profile, shared, &call.arguments, cancelled),
        FETCH_TOOL => run_fetch(profile, &call.arguments),
        SEARCH_TOOL => run_search(profile, &call.arguments),
        other => format!(
            "Unknown tool `{other}`; available tools are `{TERMINAL_TOOL}`, `{FETCH_TOOL}` and \
                 `{SEARCH_TOOL}`."
        ),
    };
    ToolResult { call_id: call.id.clone(), name: call.name.clone(), output }
}

fn run_fetch(profile: Profile, arguments: &str) -> String {
    if !has_tools(profile) {
        return "No tools are available under this profile.".to_owned();
    }
    let url = match parse_url(arguments) {
        Ok(url) => url,
        Err(message) => return message,
    };
    fetch_url(&url)
}

fn run_search(profile: Profile, arguments: &str) -> String {
    if !has_tools(profile) {
        return "No tools are available under this profile.".to_owned();
    }
    // Validate the arguments so a malformed call is reported as such, then say
    // plainly that this front end has no route to a search engine. The model can
    // open a known page with `fetch`, or use `browser` when it is offered.
    if let Err(message) = parse_search_query(arguments) {
        return message;
    }
    search_unavailable()
}

/// The message for a search tool with no engine behind it.
pub(crate) fn search_unavailable() -> String {
    "Web search is not available in this build: it needs a front end with an embedded browser, \
     or a keyed search API. Open a known page with `fetch`, or use the `browser` tool when it is \
     offered."
        .to_owned()
}

fn parse_search_query(arguments: &str) -> Result<String, String> {
    let value: Value =
        serde_json::from_str(arguments).map_err(|err| format!("Invalid tool arguments: {err}"))?;
    // An engine this build does not drive is refused even before a host is asked,
    // so a typo is reported now rather than only where a browser exists.
    browser::search_engine(&value)?;
    value
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Invalid tool arguments: missing `query`.".to_owned())
}

pub(crate) fn parse_url(arguments: &str) -> Result<String, String> {
    let value: Value =
        serde_json::from_str(arguments).map_err(|err| format!("Invalid tool arguments: {err}"))?;
    value
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Invalid tool arguments: missing `url`.".to_owned())
}

const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const FETCH_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/126.0.0.0 Mobile Safari/537.36 Feline/0.1";

fn fetch_url(url: &str) -> String {
    fetch_url_capped(url, MAX_OUTPUT)
}

pub(crate) fn fetch_url_capped(url: &str, limit: usize) -> String {
    let parsed = match reqwest::Url::parse(url) {
        Ok(parsed) => parsed,
        Err(err) => return format!("Invalid URL `{url}`: {err}"),
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return format!(
            "Unsupported URL scheme `{}`; only http and https are allowed.",
            parsed.scheme()
        );
    }

    let client = match blocking_client(FETCH_TIMEOUT) {
        Ok(client) => client,
        Err(message) => return message,
    };

    let response = match client
        .get(parsed)
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.5",
        )
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9,zh-CN;q=0.8,zh;q=0.7")
        .header("Sec-Fetch-Dest", "document")
        .header("Sec-Fetch-Mode", "navigate")
        .header("Sec-Fetch-Site", "none")
        .header("Upgrade-Insecure-Requests", "1")
        .send()
    {
        Ok(response) => response,
        Err(err) => return format!("Fetch failed: {err}"),
    };

    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = response.text().unwrap_or_else(|err| format!("[failed to read body: {err}]"));
    let lower_type = content_type.to_ascii_lowercase();
    let looks_html = lower_type.contains("html")
        || body.trim_start().to_ascii_lowercase().starts_with("<!doctype html")
        || body.trim_start().to_ascii_lowercase().starts_with("<html");
    if looks_html && looks_like_challenge(&body) {
        return format!(
            "Fetch blocked: `{url}` answered with a bot challenge (HTTP {status}) instead of \
                 content. If you meant to search the web, use the `{SEARCH_TOOL}` tool; otherwise open \
                 a different URL."
        );
    }
    let body = if looks_html { text::html_to_text(&body) } else { body };

    let mut text = format!("HTTP {status}");
    if !content_type.is_empty() {
        text.push_str(&format!("\ncontent-type: {content_type}"));
    }
    text.push_str("\n\n");
    if body.trim().is_empty() {
        text.push_str("[empty body]");
        return text;
    }
    text.push_str(&body);
    cap_output(text, limit)
}

pub(crate) fn cap_output(text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    cap_with_marker(&text, 0, limit)
}

/// Fit a buffer plus characters that never entered it under `limit`, replacing
/// the tail with a marker that says how many characters were dropped. The marker
/// is itself part of the budget, so the shown head and the reported count are
/// settled together: the count decides the marker length, which decides the
/// head length, which decides the count.
pub(crate) fn cap_with_marker(buffer: &str, dropped: usize, limit: usize) -> String {
    let buffer_length = buffer.chars().count();
    let total = buffer_length + dropped;
    let mut reported = dropped;
    let mut marker = format!("… ({reported} more characters)");
    for _ in 0..8 {
        let room = limit.saturating_sub(marker.chars().count() + 1);
        let shown = room.min(buffer_length);
        let next = total - shown;
        if next == reported {
            break;
        }
        reported = next;
        marker = format!("… ({reported} more characters)");
    }
    let room = limit.saturating_sub(marker.chars().count() + 1);
    let head: String = buffer.chars().take(room).collect();
    format!("{head}\n{marker}")
}

/// Signs of an anti-bot interstitial rather than the page that was asked for.
/// The markers are deliberately specific: a normal page that merely embeds a
/// CAPTCHA widget still has to be readable.
pub(crate) fn looks_like_challenge(body: &str) -> bool {
    const MARKERS: [&str; 7] = [
        "anomaly-modal",
        "bots use duckduckgo",
        "cf-browser-verification",
        "cf-challenge",
        "_cf_chl_opt",
        "enable javascript and cookies to continue",
        "unusual traffic from your computer network",
    ];
    let lower = body.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// The default ceiling for one `download`: generous enough for a release APK,
/// small enough that a runaway script cannot fill the device.
pub(crate) const DOWNLOAD_DEFAULT_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// The hard ceiling a script may raise `max_bytes` to.
pub(crate) const DOWNLOAD_MAX_BYTES_LIMIT: u64 = 4 * 1024 * 1024 * 1024;

/// A total timeout for one `download`; big files need far more than a web page.
pub(crate) const DOWNLOAD_DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);

/// The hard ceiling a script may raise `timeout` to.
pub(crate) const DOWNLOAD_TIMEOUT_LIMIT: Duration = Duration::from_secs(3600);

/// What one completed transfer produced.
#[derive(Debug)]
pub(crate) struct Downloaded {
    pub(crate) status: u16,
    pub(crate) content_type: String,
    /// The total size of the finished file.
    pub(crate) bytes: u64,
    /// Bytes reused from one or more earlier interrupted attempts.
    pub(crate) skipped: u64,
    /// Whether the transfer appended to a surviving `.part` instead of starting over.
    pub(crate) resumed: bool,
}

pub(crate) fn blocking_client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    let builder = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent(FETCH_USER_AGENT);
    // Tests talk to a loopback mock, and the environment of whoever runs them may
    // carry `HTTP_PROXY` variables that would hijack that connection.
    #[cfg(test)]
    let builder = builder.no_proxy();
    builder.build().map_err(|err| format!("Failed to build HTTP client: {err}"))
}

/// Fetch `url` straight into `path`, wget style. The body is streamed, so a 60 MB
/// release APK never sits in memory. It lands in a sibling `.part` file and is
/// renamed only when complete, so a failure never publishes a half file. A stop or
/// a dropped connection leaves that `.part` (and a bookmark) behind, so a later
/// `download` of the same URL continues it with `Range` and `If-Range`; a changed
/// validator restarts cleanly rather than stitching two versions together. Only 2xx
/// answers are written, and `should_stop` is checked between chunks.
/// `download_to` is the headerless form the tests use; the sandbox goes through
/// `download_with_headers` so a script can pass request headers.
#[cfg(test)]
pub(crate) fn download_to(
    url: &str,
    path: &Path,
    timeout: Duration,
    max_bytes: u64,
    should_stop: &dyn Fn() -> bool,
) -> Result<Downloaded, String> {
    download_with_headers(url, path, timeout, max_bytes, &[], should_stop)
}

/// `download_to` with extra request headers, so a script can satisfy CDNs that
/// demand an `Referer` or a particular `Accept` (or override the default agent).
pub(crate) fn download_with_headers(
    url: &str,
    path: &Path,
    timeout: Duration,
    max_bytes: u64,
    headers: &[(String, String)],
    should_stop: &dyn Fn() -> bool,
) -> Result<Downloaded, String> {
    let parsed = reqwest::Url::parse(url).map_err(|err| format!("Invalid URL `{url}`: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Unsupported URL scheme `{}`; only http and https are allowed.",
            parsed.scheme()
        ));
    }
    let mut extra_headers = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let header_name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|err| format!("Invalid header name `{name}`: {err}"))?;
        let header_value = reqwest::header::HeaderValue::from_str(value)
            .map_err(|err| format!("Invalid value for header `{name}`: {err}"))?;
        extra_headers.push((header_name, header_value));
    }
    let client = blocking_client(timeout)?;
    let Some(name) = path.file_name().map(|name| name.to_string_lossy().to_string()) else {
        return Err(format!("`{}` has no file name.", path.display()));
    };
    let part = path.with_file_name(format!("{name}.part"));
    let bookmark_path = path.with_file_name(format!("{name}.part.meta"));

    // A finished file means any sibling `.part` is a leftover, not progress.
    if path.exists() {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(&bookmark_path);
    }

    let mut skipped = 0u64;
    let mut validator = None;
    if part.is_file()
        && let Some(bookmark) = PartBookmark::read(&bookmark_path)
        && bookmark.url == url
    {
        skipped = fs::metadata(&part).map(|data| data.len()).unwrap_or(0);
        validator = bookmark.validator;
    }
    if skipped == 0 {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(&bookmark_path);
    }

    // A server that ignores `Range`, or a validator that no longer matches, gets
    // exactly one second chance to start the body over from the top.
    let mut retried = false;
    loop {
        let mut request = client.get(parsed.clone());
        for (name, value) in &extra_headers {
            request = request.header(name.clone(), value.clone());
        }
        if skipped > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={skipped}-"));
            if let Some(value) = &validator {
                request = request.header(reqwest::header::IF_RANGE, value.as_str());
            }
        }
        let mut response = request.send().map_err(|err| format!("Fetch failed: {err}"))?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();

        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            // `bytes */total` with `total == skipped` means the `.part` already holds
            // the whole resource: the previous attempt broke just before the rename.
            let already_whole = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(content_range_total)
                .is_some_and(|total| total == skipped);
            if already_whole {
                drop(response);
                return finish_download(
                    &part,
                    path,
                    &bookmark_path,
                    skipped,
                    skipped,
                    status.as_u16(),
                    content_type,
                );
            }
            if !retried {
                retried = true;
                skipped = 0;
                validator = None;
                let _ = fs::remove_file(&part);
                let _ = fs::remove_file(&bookmark_path);
                continue;
            }
            return Err(format!(
                "The server would not accept a ranged request for `{}`; the partial download was kept.",
                path.display()
            ));
        }

        if !status.is_success() {
            return Err(if skipped > 0 {
                format!(
                    "The server answered HTTP {status}; kept the {skipped} bytes already in `{}`.",
                    part.display()
                )
            } else {
                format!(
                    "The server answered HTTP {status}; nothing was written to `{}`.",
                    path.display()
                )
            });
        }

        let append = match (skipped > 0, status == reqwest::StatusCode::PARTIAL_CONTENT) {
            (false, _) => false,
            (true, true) => {
                let start = response
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                    .and_then(content_range_start);
                if start == Some(skipped) {
                    true
                } else if retried {
                    return Err(format!(
                        "The server sent an unexpected content range for `{}`; the partial download was \
                         kept.",
                        path.display()
                    ));
                } else {
                    retried = true;
                    skipped = 0;
                    validator = None;
                    let _ = fs::remove_file(&part);
                    let _ = fs::remove_file(&bookmark_path);
                    continue;
                }
            }
            // A 200 to a ranged request: the server ignored `Range`, or the resource
            // changed. Write this full body from the top instead of stitching versions.
            (true, false) => {
                skipped = 0;
                false
            }
        };

        if let Some(length) = response.content_length() {
            let total = length.saturating_add(skipped);
            if total > max_bytes {
                let _ = fs::remove_file(&part);
                let _ = fs::remove_file(&bookmark_path);
                return Err(format!(
                    "The resource is {total} bytes, over the {max_bytes}-byte limit; raise `max_bytes` to \
                     download it."
                ));
            }
        }
        let bookmark =
            PartBookmark { url: url.to_owned(), validator: response_validator(&response) };
        let _ = bookmark.write(&bookmark_path);

        let mut file = match fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(&part)
        {
            Ok(file) => file,
            Err(err) => return Err(format!("Could not create `{}`: {err}", part.display())),
        };
        let mut written = skipped;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            if should_stop() {
                drop(file);
                return Err(format!(
                    "The download was stopped after {written} bytes; run `download` again to resume from \
                     `{}`.",
                    part.display()
                ));
            }
            let read = match response.read(&mut buffer) {
                Ok(read) => read,
                Err(err) => {
                    drop(file);
                    return Err(format!(
                        "The connection dropped after {written} bytes ({err}); run `download` again to \
                         resume from `{}`.",
                        part.display()
                    ));
                }
            };
            if read == 0 {
                break;
            }
            written += read as u64;
            if written > max_bytes {
                drop(file);
                let _ = fs::remove_file(&part);
                let _ = fs::remove_file(&bookmark_path);
                return Err(format!(
                    "The download passed the {max_bytes}-byte limit and was abandoned; raise \
                     `max_bytes` to keep it."
                ));
            }
            if let Err(err) = file.write_all(&buffer[..read]) {
                drop(file);
                let _ = fs::remove_file(&part);
                let _ = fs::remove_file(&bookmark_path);
                return Err(format!("Could not write `{}`: {err}", part.display()));
            }
        }
        drop(file);
        return finish_download(
            &part,
            path,
            &bookmark_path,
            written,
            skipped,
            status.as_u16(),
            content_type,
        );
    }
}

/// The bookmark that lets a later `download` append to a surviving `.part`.
///
/// It records the URL (so a part is never continued from a different resource) and
/// the validator (`ETag` or `Last-Modified`) that a resumed request sends as
/// `If-Range`, so two versions of a file are never stitched together.
struct PartBookmark {
    url: String,
    validator: Option<String>,
}

impl PartBookmark {
    fn read(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        let mut lines = text.lines();
        let url = lines.next()?.trim().to_owned();
        if url.is_empty() {
            return None;
        }
        let validator =
            lines.next().map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
        Some(Self { url, validator })
    }

    fn write(&self, path: &Path) -> std::io::Result<()> {
        let mut text = String::with_capacity(self.url.len() + 64);
        text.push_str(&self.url);
        text.push('\n');
        text.push_str(self.validator.as_deref().unwrap_or(""));
        text.push('\n');
        fs::write(path, text)
    }
}

/// A resumed request can only carry `If-Range` if the validator is strong, so a
/// weak `ETag` falls back to `Last-Modified`.
fn response_validator(response: &reqwest::blocking::Response) -> Option<String> {
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim_start().starts_with("W/"));
    if let Some(etag) = etag {
        return Some(etag.to_owned());
    }
    response
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// `bytes 1234-5678/9000` -> `Some(1234)`; `bytes */9000` -> `None`.
fn content_range_start(value: &str) -> Option<u64> {
    let (range, _total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    range.trim().split_once('-')?.0.trim().parse().ok()
}

/// `bytes */9000` or `bytes 0-8999/9000` -> `Some(9000)`.
fn content_range_total(value: &str) -> Option<u64> {
    let (_range, total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    total.trim().parse().ok()
}

fn finish_download(
    part: &Path,
    path: &Path,
    bookmark_path: &Path,
    bytes: u64,
    skipped: u64,
    status: u16,
    content_type: String,
) -> Result<Downloaded, String> {
    if let Err(err) = fs::rename(part, path) {
        return Err(format!("Could not move the download into place: {err}"));
    }
    let _ = fs::remove_file(bookmark_path);
    Ok(Downloaded { status, content_type, bytes, skipped, resumed: skipped > 0 })
}

fn run_terminal(
    profile: Profile,
    shared: &[String],
    arguments: &str,
    cancelled: &dyn Fn() -> bool,
) -> String {
    let command = match parse_command(arguments) {
        Ok(command) => command,
        Err(message) => return message,
    };

    match profile {
        Profile::Automatic => run_shell(&command, None, cancelled),
        Profile::Restricted => run_restricted(shared, &command, cancelled),
        Profile::Minimal => "No tools are available under this profile.".to_owned(),
    }
}

fn parse_command(arguments: &str) -> Result<String, String> {
    let value: Value =
        serde_json::from_str(arguments).map_err(|err| format!("Invalid tool arguments: {err}"))?;
    value
        .get("command")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "Invalid tool arguments: missing `command`.".to_owned())
}

// --- unrestricted ---

fn run_shell(command: &str, cwd: Option<&Path>, cancelled: &dyn Fn() -> bool) -> String {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    capture(&mut cmd, cancelled)
}

// --- Android workspace terminal (toybox) ---

pub(crate) fn execute_workspace_terminal(
    workspace: &Path,
    call: &ToolCall,
    cancelled: &dyn Fn() -> bool,
) -> ToolResult {
    let output = match parse_command(&call.arguments) {
        Ok(command) => run_workspace_command(workspace, &command, cancelled),
        Err(message) => message,
    };
    ToolResult { call_id: call.id.clone(), name: call.name.clone(), output }
}

fn run_workspace_command(workspace: &Path, command: &str, cancelled: &dyn Fn() -> bool) -> String {
    let _ = fs::create_dir_all(workspace);
    #[cfg(target_os = "android")]
    let shell = "/system/bin/sh";
    #[cfg(not(target_os = "android"))]
    let shell = "sh";
    let merged = format!("exec 2>&1\n{command}");
    let mut command = Command::new(shell);
    command
        .arg("-c")
        .arg(merged)
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return format!("Could not start command: {err}"),
    };

    let stdout = child.stdout.take();
    let output = Arc::new(std::sync::Mutex::new(Vec::new()));
    let collected = Arc::clone(&output);
    let reader = stdout.map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        let mut sink = collected.lock().unwrap_or_else(|e| e.into_inner());
                        if sink.len() < COMMAND_OUTPUT_LIMIT * 4 {
                            sink.extend_from_slice(&buffer[..count]);
                        }
                    }
                }
            }
        })
    });

    let deadline = Instant::now() + Duration::from_secs(COMMAND_TIMEOUT_SECONDS);
    let timed_out = AtomicBool::new(false);
    let stopped = AtomicBool::new(false);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if cancelled() {
                    stopped.store(true, Ordering::SeqCst);
                    terminate(&mut child);
                    break None;
                }
                if Instant::now() >= deadline {
                    timed_out.store(true, Ordering::SeqCst);
                    terminate(&mut child);
                    break None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break None,
        }
    };
    if let Some(reader) = reader {
        let _ = reader.join();
    }
    let bytes = output.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut text: String = String::from_utf8_lossy(&bytes).into_owned();
    if text.chars().count() > COMMAND_OUTPUT_LIMIT {
        text = text.chars().take(COMMAND_OUTPUT_LIMIT).collect();
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if stopped.load(Ordering::SeqCst) {
        text.push_str("[stopped]");
    } else if timed_out.load(Ordering::SeqCst) {
        text.push_str(&format!("[timed out after {COMMAND_TIMEOUT_SECONDS}s]"));
    } else if let Some(status) = status {
        let code = status.code().map_or_else(|| "unknown".to_owned(), |value| value.to_string());
        text.push_str(&format!("[exit status: {code}]"));
    } else {
        text.push_str("[exit status: unknown]");
    }
    text
}

// --- restricted ---

/// Read-only and write commands the sandboxed profile may run. Each runs as a
/// direct child process, never through a shell, so a filtered command cannot
/// smuggle a second one in.
const ALLOWED: &[&str] = &[
    "ls", "cat", "grep", "find", "head", "tail", "wc", "pwd", "stat", "file", "du", "mkdir",
    "touch", "cp", "mv", "rm", "rmdir", "ln",
];

/// Flags that turn an otherwise harmless command into an escape hatch.
const DENIED_FLAGS: &[&str] =
    &["-exec", "-execdir", "-delete", "-ok", "-okdir", "-fprint", "-fprintf", "-fls"];

fn run_restricted(shared: &[String], command: &str, cancelled: &dyn Fn() -> bool) -> String {
    let tokens = match tokenize(command) {
        Ok(tokens) => tokens,
        Err(message) => return message,
    };
    let Some(program) = tokens.first() else {
        return "Empty command.".to_owned();
    };
    if !ALLOWED.contains(&program.as_str()) {
        return format!(
            "Command `{program}` is not allowed in the restricted profile. \
             Allowed commands: {}.",
            ALLOWED.join(", ")
        );
    }
    for argument in &tokens[1..] {
        if DENIED_FLAGS.contains(&argument.as_str()) {
            return format!("Flag `{argument}` is not allowed in the restricted profile.");
        }
        if let Err(message) = check_path_argument(argument) {
            return message;
        }
    }

    let root = match make_root(shared) {
        Ok(root) => root,
        Err(err) => return format!("Failed to prepare the sandbox: {err}"),
    };
    let mut cmd = Command::new(program);
    cmd.args(&tokens[1..]);
    cmd.current_dir(&root);
    let mut text = capture(&mut cmd, cancelled);

    // Hide the throwaway root so the model sees the virtual layout.
    let root_text = root.to_string_lossy().to_string();
    if !root_text.is_empty() {
        text = text.replace(&root_text, "");
    }
    let _ = fs::remove_dir_all(&root);

    if text.trim().is_empty() { "[no output]".to_owned() } else { text }
}

/// Split a command line into words, honouring quotes. Shell metacharacters are
/// refused outside quotes; inside quotes they are ordinary characters because no
/// shell ever sees the result.
fn tokenize(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }

        match ch {
            '\'' | '"' => quote = Some(ch),
            '\\' => escaped = true,
            ';' | '|' | '&' | '<' | '>' | '$' | '`' | '(' | ')' | '\n' | '\r' => {
                return Err(format!(
                    "Shell metacharacter `{ch}` is not allowed in the restricted profile."
                ));
            }
            ch if ch.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            ch => current.push(ch),
        }
    }

    if quote.is_some() {
        return Err("Unterminated quote in command.".to_owned());
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

/// Reject absolute paths, home-relative paths, `..`, and options that embed a
/// path. Relative names are resolved inside the sandbox root.
fn check_path_argument(argument: &str) -> Result<(), String> {
    if argument.starts_with('-') && argument.contains('/') {
        return Err(format!("Option `{argument}` carrying a path is not allowed."));
    }
    let value = argument.split_once('=').map(|(_, value)| value).unwrap_or(argument);
    if value.starts_with('/') || value.starts_with('~') {
        return Err(format!("Absolute or home-relative path `{argument}` is not allowed."));
    }
    if value.split(['/', '\\']).any(|component| component == "..") {
        return Err(format!("Path traversal `{argument}` is not allowed."));
    }
    Ok(())
}

/// A throwaway directory whose entries symlink to the shared directories. The
/// restricted command runs here, so relative paths can only reach the sandbox.
pub(crate) fn make_root(shared: &[String]) -> std::io::Result<PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("feline-root-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&root)?;

    let mut used = HashSet::new();
    for dir in shared {
        let base = virtual_name(dir);
        let mut name = base.clone();
        let mut suffix = 2;
        while !used.insert(name.clone()) {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        let _ = std::os::unix::fs::symlink(dir, root.join(name));
    }
    Ok(root)
}

fn virtual_name(dir: &str) -> String {
    let name = Path::new(dir).file_name().and_then(|name| name.to_str()).unwrap_or("shared");
    let cleaned: String =
        name.chars().map(|ch| if ch.is_control() || ch == '/' { '_' } else { ch }).collect();
    if cleaned.is_empty() { "shared".to_owned() } else { cleaned }
}

// --- output ---

/// Kill a command and the whole process group it leads, so grandchildren such as
/// the `sleep` inside `sh -c` cannot outlive a stop or hold the output pipe open.
fn terminate(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

const MAX_OUTPUT: usize = 60_000;

fn capture(cmd: &mut Command, cancelled: &dyn Fn() -> bool) -> String {
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return format!("Failed to run command: {err}"),
    };
    let stdout_reader = child.stdout.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let stderr_reader = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let stopped = AtomicBool::new(false);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if cancelled() {
                    stopped.store(true, Ordering::SeqCst);
                    terminate(&mut child);
                    break None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break None,
        }
    };
    let stdout = stdout_reader.and_then(|reader| reader.join().ok()).unwrap_or_default();
    let stderr = stderr_reader.and_then(|reader| reader.join().ok()).unwrap_or_default();

    let mut text = String::new();
    text.push_str(&String::from_utf8_lossy(&stdout));
    if !stderr.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&stderr));
    }
    if stopped.load(Ordering::SeqCst) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str("[stopped]");
    } else {
        match status.and_then(|status| status.code()) {
            Some(0) => {}
            Some(code) => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&format!("[exit code {code}]"));
            }
            None => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str("[terminated by a signal]");
            }
        }
    }
    if text.trim().is_empty() {
        return "[no output]".to_owned();
    }

    cap_output(text, MAX_OUTPUT)
}

#[cfg(test)]
mod tests {
    use std::io::BufRead;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicU32;

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("feline-test-{tag}-{stamp}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    struct MockRequest {
        headers: Vec<(String, String)>,
    }

    impl MockRequest {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        }
    }

    struct MockReply {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    /// A tiny HTTP/1.1 file server on a loopback port. Each connection is answered
    /// with whatever `handler` returns, and the thread stops once `stop` is set.
    fn serve_file<F>(handler: F) -> (String, Arc<AtomicBool>)
    where
        F: Fn(&MockRequest) -> MockReply + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock server");
        let address = listener.local_addr().expect("mock server address");
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let handler = Arc::new(handler);
        thread::spawn(move || {
            listener.set_nonblocking(true).expect("non-blocking listener");
            while !flag.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                stream.set_nonblocking(false).expect("blocking stream");
                let Some(request) = read_mock_request(&mut stream) else { continue };
                write_mock_reply(&mut stream, handler(&request));
            }
        });
        (format!("http://{address}"), stop)
    }

    fn read_mock_request(stream: &mut TcpStream) -> Option<MockRequest> {
        let mut reader = std::io::BufReader::new(stream.try_clone().ok()?);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).ok()?;
        if request_line.trim().is_empty() {
            return None;
        }
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).ok()?;
            let line = line.trim();
            if line.is_empty() {
                break;
            }
            if let Some((key, value)) = line.split_once(':') {
                headers.push((key.trim().to_owned(), value.trim().to_owned()));
            }
        }
        Some(MockRequest { headers })
    }

    fn write_mock_reply(stream: &mut TcpStream, reply: MockReply) {
        let mut head = format!("HTTP/1.1 {} {}\r\n", reply.status, mock_reason(reply.status));
        let mut has_length = false;
        for (key, value) in &reply.headers {
            if key.eq_ignore_ascii_case("content-length") {
                has_length = true;
            }
            head.push_str(&format!("{key}: {value}\r\n"));
        }
        if !has_length {
            head.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
        }
        head.push_str("Connection: close\r\n\r\n");
        // A download that was stopped walks away mid-body, so a failed write here
        // is expected and not the test's business.
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&reply.body);
        let _ = stream.flush();
    }

    fn mock_reason(status: u16) -> &'static str {
        match status {
            200 => "OK",
            206 => "Partial Content",
            416 => "Range Not Satisfiable",
            _ => "Response",
        }
    }

    /// Serves `body`, honouring a `Range` request when `ranges` is set and the
    /// client's `If-Range` (if any) matches `etag`.
    fn mock_file(
        request: &MockRequest,
        body: &[u8],
        etag: Option<&str>,
        ranges: bool,
    ) -> MockReply {
        let mut headers = vec![("Content-Type".to_owned(), "application/octet-stream".to_owned())];
        if let Some(etag) = etag {
            headers.push(("ETag".to_owned(), etag.to_owned()));
        }
        let range = request.header("range").and_then(mock_range);
        let agrees = request.header("if-range").is_none_or(|value| etag == Some(value));
        if let Some((start, end)) = range.filter(|_| ranges && agrees) {
            let len = body.len() as u64;
            if start >= len {
                headers.push(("Content-Range".to_owned(), format!("bytes */{len}")));
                return MockReply { status: 416, headers, body: Vec::new() };
            }
            let last = end.unwrap_or(len - 1).min(len - 1).max(start);
            headers.push(("Content-Range".to_owned(), format!("bytes {start}-{last}/{len}")));
            let slice = body[start as usize..=last as usize].to_vec();
            return MockReply { status: 206, headers, body: slice };
        }
        MockReply { status: 200, headers, body: body.to_vec() }
    }

    fn mock_range(value: &str) -> Option<(u64, Option<u64>)> {
        let rest = value.trim().strip_prefix("bytes=")?;
        let (start, end) = rest.split_once('-')?;
        Some((start.trim().parse().ok()?, end.trim().parse().ok()))
    }

    #[test]
    fn workspace_terminal_runs_in_the_workspace() {
        let dir = temp_dir("workspace-terminal");
        fs::write(dir.join("note.txt"), "hello").expect("write note");
        let call = ToolCall {
            id: "call".to_owned(),
            name: TERMINAL_TOOL.to_owned(),
            arguments: r#"{"command":"cat note.txt"}"#.to_owned(),
        };
        let result = execute_workspace_terminal(&dir, &call, &|| false);
        assert!(result.output.contains("hello"), "{}", result.output);
        assert!(result.output.contains("[exit status: 0]"), "{}", result.output);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_terminal_stop_ends_a_running_command() {
        let dir = temp_dir("workspace-stop");
        let flag = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&flag);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            trigger.store(true, Ordering::SeqCst);
        });
        let call = ToolCall {
            id: "call_stop".to_owned(),
            name: TERMINAL_TOOL.to_owned(),
            arguments: r#"{"command":"sleep 5"}"#.to_owned(),
        };
        let started = Instant::now();
        let result = execute_workspace_terminal(&dir, &call, &|| flag.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(result.output.contains("[stopped]"), "{}", result.output);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn automatic_is_unrestricted() {
        // Shared directories do not narrow `Automatic`: it is the full shell, and
        // runs in the real working directory rather than a sandbox root.
        let shared = vec!["definitely-not-a-real-dir".to_owned()];
        let call = ToolCall {
            id: "call_1".to_owned(),
            name: TERMINAL_TOOL.to_owned(),
            arguments: r#"{"command":"printf hi | tr a-z A-Z"}"#.to_owned(),
        };
        let result = execute(Profile::Automatic, &shared, &call);
        assert_eq!(result.output.trim(), "HI");

        assert!(has_tools(Profile::Automatic));
        assert!(has_tools(Profile::Restricted));
        assert!(!has_tools(Profile::Minimal));
    }

    #[test]
    fn tool_shapes_match_the_api_family() {
        let shared = vec!["/tmp".to_owned()];
        let responses =
            shape_tools(ApiKind::Responses, vec![terminal_function(Profile::Automatic, &shared)]);
        assert_eq!(responses[0]["type"], "function");
        assert_eq!(responses[0]["name"], TERMINAL_TOOL);
        assert!(responses[0].get("function").is_none());

        let chat = shape_tools(
            ApiKind::ChatCompletions,
            vec![terminal_function(Profile::Automatic, &shared)],
        );
        assert_eq!(chat[0]["type"], "function");
        assert_eq!(chat[0]["function"]["name"], TERMINAL_TOOL);
    }

    #[test]
    fn terminal_description_mentions_shared_directories_only_when_restricted() {
        let shared = vec!["/tmp/project".to_owned()];
        assert!(!terminal_description(Profile::Automatic, &shared).contains("virtual root"));
        assert!(terminal_description(Profile::Restricted, &shared).contains("virtual root"));
    }

    #[test]
    fn fetch_refuses_other_schemes_and_bad_arguments() {
        let cases = [
            (r#"{"url":"file:///etc/passwd"}"#, "Unsupported URL scheme"),
            (r#"{"url":"ftp://example.com"}"#, "Unsupported URL scheme"),
            (r#"{"url":"not a url"}"#, "Invalid URL"),
            (r#"{}"#, "missing `url`"),
            ("nonsense", "Invalid tool arguments"),
        ];
        for (arguments, expected) in cases {
            let call = ToolCall {
                id: "call".to_owned(),
                name: FETCH_TOOL.to_owned(),
                arguments: arguments.to_owned(),
            };
            let result = execute(Profile::Restricted, &[], &call);
            assert!(
                result.output.contains(expected),
                "{arguments} should report `{expected}`, got {}",
                result.output
            );
        }
    }

    #[test]
    fn restricted_runs_inside_the_virtual_root() {
        let dir = temp_dir("sandbox");
        fs::write(dir.join("apple.txt"), "hello").expect("write file");
        let name = dir.file_name().expect("name").to_string_lossy().to_string();
        let shared = vec![dir.to_string_lossy().to_string()];

        let call = ToolCall {
            id: "call_1".to_owned(),
            name: TERMINAL_TOOL.to_owned(),
            arguments: format!(r#"{{"command":"cat {name}/apple.txt"}}"#),
        };
        let result = execute(Profile::Restricted, &shared, &call);
        assert!(result.output.contains("hello"), "output was {}", result.output);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restricted_refuses_escapes() {
        let shared = vec!["/tmp".to_owned()];
        for command in [
            r#"{"command":"ls; rm -rf /"}"#,
            r#"{"command":"cat /etc/passwd"}"#,
            r#"{"command":"cat ../../etc/passwd"}"#,
            r#"{"command":"sh -c ls"}"#,
            r#"{"command":"find . -exec rm {} \\;"}"#,
            r#"{"command":"ls -f/etc/passwd"}"#,
        ] {
            let call = ToolCall {
                id: "call".to_owned(),
                name: TERMINAL_TOOL.to_owned(),
                arguments: command.to_owned(),
            };
            let result = execute(Profile::Restricted, &shared, &call);
            assert!(
                result.output.contains("not allowed"),
                "{command} should be refused, got {}",
                result.output
            );
        }
    }

    #[test]
    fn minimal_has_no_terminal() {
        let call = ToolCall {
            id: "call".to_owned(),
            name: TERMINAL_TOOL.to_owned(),
            arguments: r#"{"command":"ls"}"#.to_owned(),
        };
        let result = execute(Profile::Minimal, &[], &call);
        assert!(result.output.contains("No tools"));
    }

    #[test]
    fn stop_ends_a_running_shell_command() {
        let flag = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&flag);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            trigger.store(true, Ordering::SeqCst);
        });
        let call = ToolCall {
            id: "call_stop".to_owned(),
            name: TERMINAL_TOOL.to_owned(),
            arguments: r#"{"command":"sleep 5"}"#.to_owned(),
        };
        let started = Instant::now();
        let result = execute_until(Profile::Automatic, &[], &call, &|| flag.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(result.output.contains("[stopped]"), "{}", result.output);
    }

    #[test]
    fn a_stopped_download_keeps_its_part_and_resumes() {
        let body: Vec<u8> = (0..200_000u32).map(|index| (index % 251) as u8).collect();
        let (base, stop) = serve_file({
            let body = body.clone();
            move |request| mock_file(request, &body, Some("\"v1\""), true)
        });
        let dir = temp_dir("download-resume");
        let target = dir.join("payload.bin");
        let checks = AtomicU32::new(0);
        let error = download_to(
            &format!("{base}/payload.bin"),
            &target,
            Duration::from_secs(10),
            10 * 1024 * 1024,
            &|| checks.fetch_add(1, Ordering::SeqCst) >= 2,
        )
        .expect_err("the stop ends the transfer");
        assert!(error.contains("resume"), "{error}");
        assert!(!target.exists(), "a stop must not publish a partial file");
        let part = dir.join("payload.bin.part");
        let kept = fs::metadata(&part).expect("the part survives").len();
        assert!(kept > 0 && kept < body.len() as u64, "kept {kept} bytes");

        let resumed = download_to(
            &format!("{base}/payload.bin"),
            &target,
            Duration::from_secs(10),
            10 * 1024 * 1024,
            &|| false,
        )
        .expect("the second call resumes");
        assert!(resumed.resumed, "it continued the earlier attempt");
        assert_eq!(resumed.skipped, kept);
        assert_eq!(resumed.bytes, body.len() as u64);
        assert_eq!(resumed.status, 206);
        assert_eq!(fs::read(&target).expect("read the download"), body);
        assert!(!part.exists(), "the part is consumed on success");
        stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_changed_resource_restarts_instead_of_stitching_versions() {
        let original: Vec<u8> = (0..120_000u32).map(|index| (index % 251) as u8).collect();
        let replacement = vec![7u8; 150_000];
        let generation = Arc::new(AtomicU32::new(0));
        let (base, stop) = serve_file({
            let original = original.clone();
            let replacement = replacement.clone();
            let generation = Arc::clone(&generation);
            move |request| match generation.load(Ordering::SeqCst) {
                0 => mock_file(request, &original, Some("\"v1\""), true),
                _ => mock_file(request, &replacement, Some("\"v2\""), true),
            }
        });
        let dir = temp_dir("download-restart");
        let target = dir.join("payload.bin");
        let checks = AtomicU32::new(0);
        download_to(
            &format!("{base}/payload.bin"),
            &target,
            Duration::from_secs(10),
            10 * 1024 * 1024,
            &|| checks.fetch_add(1, Ordering::SeqCst) >= 1,
        )
        .expect_err("the first attempt stops early");
        let part = dir.join("payload.bin.part");
        let kept = fs::metadata(&part).expect("the part survives").len();
        assert!(kept > 0 && kept < original.len() as u64);

        generation.store(1, Ordering::SeqCst);
        let second = download_to(
            &format!("{base}/payload.bin"),
            &target,
            Duration::from_secs(10),
            10 * 1024 * 1024,
            &|| false,
        )
        .expect("it restarts cleanly");
        assert!(!second.resumed, "a changed validator must not append");
        assert_eq!(second.status, 200);
        assert_eq!(second.skipped, 0);
        assert_eq!(second.bytes, replacement.len() as u64);
        assert_eq!(fs::read(&target).expect("read the download"), replacement);
        assert!(!part.exists());
        stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_part_that_is_already_whole_is_published_without_refetching() {
        let body = vec![3u8; 90_000];
        let (base, stop) = serve_file({
            let body = body.clone();
            move |request| mock_file(request, &body, Some("\"v1\""), true)
        });
        let dir = temp_dir("download-complete");
        let target = dir.join("payload.bin");
        let part = dir.join("payload.bin.part");
        fs::write(&part, &body).expect("stage the complete part");
        fs::write(dir.join("payload.bin.part.meta"), format!("{base}/payload.bin\n\"v1\"\n"))
            .expect("stage the bookmark");

        let outcome = download_to(
            &format!("{base}/payload.bin"),
            &target,
            Duration::from_secs(10),
            10 * 1024 * 1024,
            &|| false,
        )
        .expect("the complete part is recognized");
        assert!(outcome.resumed);
        assert_eq!(outcome.skipped, body.len() as u64);
        assert_eq!(outcome.bytes, body.len() as u64);
        assert_eq!(fs::read(&target).expect("read the download"), body);
        stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_dir_all(&dir);
    }

    fn challenge_reply() -> MockReply {
        MockReply {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "text/html".to_owned())],
            body: b"<html><body><div class=\"anomaly-modal\">challenge</div></body></html>"
                .to_vec(),
        }
    }

    #[test]
    fn web_search_names_the_route_it_needs_instead_of_pretending() {
        let call = ToolCall {
            id: "1".to_owned(),
            name: SEARCH_TOOL.to_owned(),
            arguments: r#"{"query":"rust"}"#.to_owned(),
        };
        let output = execute(Profile::Automatic, &[], &call).output;
        assert!(output.contains(BROWSER_TOOL), "{output}");
        let malformed = ToolCall {
            id: "2".to_owned(),
            name: SEARCH_TOOL.to_owned(),
            arguments: r#"{"count":3}"#.to_owned(),
        };
        let error = execute(Profile::Automatic, &[], &malformed).output;
        assert!(error.contains("missing `query`"), "{error}");
    }

    #[test]
    fn web_search_refuses_an_engine_this_build_cannot_drive() {
        let call = ToolCall {
            id: "1".to_owned(),
            name: SEARCH_TOOL.to_owned(),
            arguments: r#"{"query":"rust","engine":"google"}"#.to_owned(),
        };
        let output = execute(Profile::Automatic, &[], &call).output;
        assert!(output.contains("Unknown search engine `google`"), "{output}");
        assert!(output.contains("bing"), "{output}");
    }

    #[test]
    fn fetch_names_a_bot_challenge_instead_of_the_page() {
        let (base, stop) = serve_file(|_| challenge_reply());
        let output = fetch_url_capped(&format!("{base}/search?q=rust"), 8000);
        assert!(output.contains("bot challenge"), "{output}");
        assert!(output.contains(SEARCH_TOOL), "{output}");
        stop.store(true, Ordering::SeqCst);
    }
}
