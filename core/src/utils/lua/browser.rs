//! The `browser` table for the Lua sandbox.
//!
//! Scripts drive the same host browser the `browser` tool does: one page stays
//! loaded between calls, the host puts a human check on screen for the user, and
//! nothing leaves the app but text. `browser.shot` is the only call that produces a
//! file; it stores the capture inside the workspace, because a script cannot carry
//! image bytes into the chat — the model looks at the saved file with the standard
//! `view_picture` tool, which also knows how to crop it.
//!
//! Each call carries its own budget: [`CALL_TIMEOUT`] for an ordinary action, and
//! whatever `wait_for`/`wait` asked for, up to [`WAIT_MAX_MS`]. A script's clock is
//! checked between Lua instructions, so a host call cannot be interrupted from
//! inside the sandbox; the wait is bounded here instead, and the time it spends is
//! given back to the script when it returns — see [`Budget`]. A page that outlives
//! its wait is released, not cancelled: it keeps loading in the host, and a later
//! `browser.read` finds it once it settles.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use mlua::{Lua, Result, Table};
use serde_json::{Value, json};

use crate::api::model::BrowserHost;
use crate::utils::browser::{Reply, SEARCH_DEFAULT_ENGINE, ask_detached, named_engine};
use crate::utils::simple;
use crate::utils::workspace::{self, Workspace};

use super::budget::Budget;
use super::host_error;

/// How long one ordinary call may wait on the host. Short enough to leave most of a
/// script's own time for work around it, long enough for a page that is already warm.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// The outer limit for a wait: the host answers at its own deadline, so core has to
/// outlast it by more than one probe, or its generic "still busy" would hide the
/// host's precise "nothing appeared".
const WAIT_GUARD: Duration = Duration::from_secs(2);

/// The longest a script may ask a wait to look, mirroring the host's own ceiling.
const WAIT_MAX_MS: i64 = 30_000;
const WAIT_DEFAULT_MS: i64 = 5_000;
const PAUSE_DEFAULT_MS: i64 = 1_000;
const WAIT_MIN_MS: i64 = 100;
/// A stop is noticed from a pause at this granularity.
const PAUSE_SLICE: Duration = Duration::from_millis(50);

const SEARCH_DEFAULT_COUNT: i64 = 10;
const SEARCH_MAX_COUNT: i64 = 20;
const SCROLL_DEFAULT: i64 = 600;
const SCROLL_LIMIT: i64 = 20_000;
const CAPTURE_DEFAULT_MAX: i64 = 1600;
const CAPTURE_MAX_LIMIT: i64 = 4000;
const CAPTURE_MIN_MAX: i64 = 200;
const CAPTURE_DEFAULT_QUALITY: i64 = 85;

const NO_HOST: &str = "The `browser` table needs the app's own browser, and this front end has \
                      none. Use `download`, or the `fetch` tool where it is offered.";
const EMPTY_PAGE: &str = "The browser returned no readable text; the page may be empty or still \
                          loading. Call `browser.read()` again shortly.";

pub(super) fn install(
    lua: &Lua,
    globals: &Table,
    ws: &Workspace,
    host: Option<&Arc<dyn BrowserHost>>,
    cancelled: &'static dyn Fn() -> bool,
    budget: &Rc<Budget>,
) -> Result<()> {
    let table = lua.create_table()?;

    // Every front end gets the table, so a script on desktop says what is missing
    // instead of failing on `attempt to index a nil value`.
    let driver = Driver { host: host.cloned(), cancelled, budget: Rc::clone(budget) };

    let open = driver.clone();
    table.set(
        "open",
        lua.create_function(move |_, url: String| {
            page_text(&open, json!({ "action": "open", "url": web_url(&url)? }), CALL_TIMEOUT)
        })?,
    )?;

    let read = driver.clone();
    table.set(
        "read",
        lua.create_function(move |_, ()| {
            page_text(&read, json!({ "action": "read" }), CALL_TIMEOUT)
        })?,
    )?;

    let page = driver.clone();
    table.set(
        "page",
        lua.create_function(move |lua, ()| {
            let text = page.send(json!({ "action": "page" }), CALL_TIMEOUT)?;
            let value: Value = serde_json::from_str(&text).map_err(|err| {
                host_error(format!("The browser returned an unreadable page: {err}"))
            })?;
            let info = lua.create_table()?;
            info.set("url", value.get("url").and_then(Value::as_str).unwrap_or(""))?;
            info.set("title", value.get("title").and_then(Value::as_str).unwrap_or(""))?;
            info.set("text", value.get("text").and_then(Value::as_str).unwrap_or(""))?;
            Ok(info)
        })?,
    )?;

    let links = driver.clone();
    table.set(
        "links",
        lua.create_function(move |_, ()| {
            let text = links.send(json!({ "action": "links" }), CALL_TIMEOUT)?;
            if text.trim().is_empty() { Ok("The page has no links.".to_owned()) } else { Ok(text) }
        })?,
    )?;

    let elements = driver.clone();
    table.set(
        "elements",
        lua.create_function(move |_, selector: String| {
            let selector = selector.trim().to_owned();
            selector_argument(&selector)?;
            let text = elements
                .send(json!({ "action": "elements", "selector": selector }), CALL_TIMEOUT)?;
            if text.trim().is_empty() {
                return Ok("No elements match that selector.".to_owned());
            }
            Ok(text)
        })?,
    )?;

    let field = driver.clone();
    table.set(
        "value",
        lua.create_function(move |_, selector: String| {
            let selector = selector.trim().to_owned();
            selector_argument(&selector)?;
            // A field really may be empty, so this is the one answer that is not a page.
            field.send(json!({ "action": "value", "selector": selector }), CALL_TIMEOUT)
        })?,
    )?;

    let search = driver.clone();
    table.set(
        "search",
        lua.create_function(
            move |_, (query, count, engine): (String, Option<i64>, Option<String>)| {
                let query = query.trim().to_owned();
                if query.is_empty() {
                    return Err(host_error("`browser.search` needs a non-empty query.".to_owned()));
                }
                let count = count.unwrap_or(SEARCH_DEFAULT_COUNT);
                if count < 1 {
                    return Err(host_error(
                        "`browser.search` needs a positive `count`.".to_owned(),
                    ));
                }
                let count = count.min(SEARCH_MAX_COUNT);
                // The script names the engine, so a blocked network is its decision to work
                // around, never a silent substitution behind its back.
                let engine = match engine {
                    Some(engine) => named_engine(&engine).map_err(host_error)?,
                    None => SEARCH_DEFAULT_ENGINE.to_owned(),
                };
                let text = search.send(
                    json!({
                        "action": "search",
                        "query": query,
                        "count": count,
                        "engine": engine,
                    }),
                    CALL_TIMEOUT,
                )?;
                if text.trim().is_empty() {
                    return Ok(format!("No web results for `{query}` from `{engine}`."));
                }
                Ok(format!("Web results for `{query}`:\n{text}"))
            },
        )?,
    )?;

    let click = driver.clone();
    table.set(
        "click",
        lua.create_function(move |_, selector: String| {
            // `text=Learn more` picks a clickable element by what it says, which is what a
            // model can read from `elements` or `links`; anything else is a CSS selector.
            if let Some(text) = selector.strip_prefix("text=") {
                let text = text.trim();
                if text.is_empty() {
                    return Err(host_error(
                        "`browser.click(\"text=…\")` needs the text to look for.".to_owned(),
                    ));
                }
                return page_text(
                    &click,
                    json!({ "action": "click_text", "text": text }),
                    CALL_TIMEOUT,
                );
            }
            selector_argument(&selector)?;
            page_text(&click, json!({ "action": "click", "selector": selector }), CALL_TIMEOUT)
        })?,
    )?;

    let typing = driver.clone();
    table.set(
        "type",
        lua.create_function(move |_, (selector, text): (String, String)| {
            selector_argument(&selector)?;
            page_text(
                &typing,
                json!({ "action": "type", "selector": selector, "text": text }),
                CALL_TIMEOUT,
            )
        })?,
    )?;

    let scroll = driver.clone();
    table.set(
        "scroll",
        lua.create_function(move |_, dy: Option<f64>| {
            let dy = match dy {
                None => SCROLL_DEFAULT,
                Some(dy) if dy.is_finite() => {
                    (dy.round() as i64).clamp(-SCROLL_LIMIT, SCROLL_LIMIT)
                }
                Some(_) => {
                    return Err(host_error(
                        "`browser.scroll` needs a finite pixel count.".to_owned(),
                    ));
                }
            };
            page_text(&scroll, json!({ "action": "scroll", "dy": dy }), CALL_TIMEOUT)
        })?,
    )?;

    let back = driver.clone();
    table.set(
        "back",
        lua.create_function(move |_, ()| {
            page_text(&back, json!({ "action": "back" }), CALL_TIMEOUT)
        })?,
    )?;

    let forward = driver.clone();
    table.set(
        "forward",
        lua.create_function(move |_, ()| {
            page_text(&forward, json!({ "action": "forward" }), CALL_TIMEOUT)
        })?,
    )?;

    // A page that updates in place raises no navigation signal, so a click cannot tell
    // when the new content is really there. `wait_for` asks for the target directly
    // instead of hoping a poll saw the update.
    let waiting = driver.clone();
    table.set(
        "wait_for",
        lua.create_function(move |_, (target, timeout): (String, Option<f64>)| {
            let millis = millis_argument(timeout, WAIT_DEFAULT_MS, "timeout_ms")?;
            let limit = wait_limit(millis);
            if let Some(text) = target.strip_prefix("text=") {
                let text = text.trim();
                if text.is_empty() {
                    return Err(host_error(
                        "`browser.wait_for(\"text=…\")` needs the text to look for.".to_owned(),
                    ));
                }
                return page_text(
                    &waiting,
                    json!({ "action": "wait_for", "text": text, "wait": millis }),
                    limit,
                );
            }
            let selector = target.trim().to_owned();
            selector_argument(&selector)?;
            page_text(
                &waiting,
                json!({ "action": "wait_for", "selector": selector, "wait": millis }),
                limit,
            )
        })?,
    )?;

    // The simple retry: pause, then read again in one call. The pause is script-invisible
    // time, charged like any other browser work, and sliced so a stop is still heard.
    let pausing = driver.clone();
    table.set(
        "wait",
        lua.create_function(move |_, millis: Option<f64>| {
            let millis = millis_argument(millis, PAUSE_DEFAULT_MS, "ms")?;
            pause(&pausing, Duration::from_millis(millis as u64))?;
            page_text(&pausing, json!({ "action": "read" }), CALL_TIMEOUT)
        })?,
    )?;

    let shot = driver;
    let ws_shot = Workspace::clone(ws);
    table.set(
        "shot",
        lua.create_function(move |lua, (path, options): (Option<String>, Option<Table>)| {
            capture(lua, &shot, &ws_shot, path, options)
        })?,
    )?;

    globals.set("browser", table)?;
    Ok(())
}

#[derive(Clone)]
struct Driver {
    host: Option<Arc<dyn BrowserHost>>,
    cancelled: &'static dyn Fn() -> bool,
    budget: Rc<Budget>,
}

impl Driver {
    /// One host call with its own budget. The script clock covers script time only,
    /// so the time the call spent is given back to it, and browser time is charged
    /// against its own allowance.
    fn send(&self, command: Value, limit: Duration) -> Result<String> {
        let Some(host) = self.host.as_ref() else {
            return Err(host_error(NO_HOST.to_owned()));
        };
        if let Some(message) = self.budget.browser_refusal() {
            return Err(host_error(message));
        }
        let command = command.to_string();
        let started = Instant::now();
        let reply = ask_detached(host, &command, self.cancelled, limit);
        self.budget.browser_spent(started.elapsed());
        match reply {
            Reply::Text(text) => Ok(text),
            Reply::Error(message) => Err(host_error(message)),
            Reply::Stopped(message) => Err(host_error(message)),
        }
    }
}

/// Pause the script, in slices, so a stop is still heard while Lua itself is not
/// running. Charged like a browser call: not script time, but bounded by the
/// script's browser allowance.
fn pause(driver: &Driver, period: Duration) -> Result<()> {
    if let Some(message) = driver.budget.browser_refusal() {
        return Err(host_error(message));
    }
    let started = Instant::now();
    while started.elapsed() < period {
        if (driver.cancelled)() {
            return Err(host_error("The script was stopped by the user.".to_owned()));
        }
        std::thread::sleep(PAUSE_SLICE.min(period - started.elapsed()));
    }
    driver.budget.browser_spent(started.elapsed());
    Ok(())
}

/// A wait is allowed to look for as long as it said, within the ceiling, plus one
/// guard so the host's own timeout message wins.
fn wait_limit(millis: i64) -> Duration {
    Duration::from_millis(millis.clamp(0, WAIT_MAX_MS) as u64) + WAIT_GUARD
}

fn millis_argument(requested: Option<f64>, default: i64, label: &str) -> Result<i64> {
    let millis = match requested {
        None => default,
        Some(value) if value.is_finite() && value >= 0.0 => value.round() as i64,
        Some(_) => {
            return Err(host_error(format!(
                "`{label}` must be a non-negative number of milliseconds."
            )));
        }
    };
    Ok(millis.clamp(WAIT_MIN_MS, WAIT_MAX_MS))
}

/// Page actions answer with the page's readable text; an empty answer is a
/// statement about the page, so it is said plainly instead of returning `""`.
fn page_text(driver: &Driver, command: Value, limit: Duration) -> Result<String> {
    let text = driver.send(command, limit)?;
    if text.trim().is_empty() {
        return Err(host_error(EMPTY_PAGE.to_owned()));
    }
    Ok(text)
}

fn selector_argument(selector: &str) -> Result<()> {
    if selector.trim().is_empty() {
        return Err(host_error("A non-empty CSS `selector` is required.".to_owned()));
    }
    Ok(())
}

fn web_url(raw: &str) -> Result<String> {
    let raw = raw.trim();
    let parsed = reqwest::Url::parse(raw)
        .map_err(|err| host_error(format!("Invalid URL `{raw}`: {err}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(host_error(format!(
            "Unsupported URL scheme `{}`; only http and https are allowed.",
            parsed.scheme()
        )));
    }
    Ok(parsed.to_string())
}

/// Capture what is on screen and save it inside the workspace.
fn capture(
    lua: &Lua,
    driver: &Driver,
    ws: &Workspace,
    path: Option<String>,
    options: Option<Table>,
) -> Result<Table> {
    let format = capture_format(&options)?;
    let quality = capture_quality(&options)?;
    let max = capture_max(&options)?;
    let raw = match path {
        Some(path) => path.trim().to_owned(),
        None => default_capture_path(format),
    };
    if raw.is_empty() {
        return Err(host_error("`browser.shot` needs a non-empty path.".to_owned()));
    }

    let text = driver.send(
        json!({
            "action": "shot",
            "format": format.name(),
            "quality": quality,
            "max": max,
        }),
        CALL_TIMEOUT,
    )?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| host_error(format!("The browser returned an unreadable capture: {err}")))?;
    let image = value.get("image").and_then(Value::as_str).ok_or_else(|| {
        host_error(
            "The browser captured nothing. The page has to be on screen to be captured: \
        					 ask the user to show the browser, then try again."
                .to_owned(),
        )
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image)
        .map_err(|err| host_error(format!("The browser returned a damaged capture: {err}")))?;
    let written = workspace::write_bytes(ws, &raw, &bytes).map_err(host_error)?;

    let info = lua.create_table()?;
    info.set("path", raw)?;
    info.set("bytes", written as i64)?;
    info.set("width", value.get("width").and_then(Value::as_i64).unwrap_or(0))?;
    info.set("height", value.get("height").and_then(Value::as_i64).unwrap_or(0))?;
    info.set("url", value.get("url").and_then(Value::as_str).unwrap_or(""))?;
    Ok(info)
}

#[derive(Clone, Copy)]
enum Format {
    Jpeg,
    Png,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Format::Jpeg => "jpeg",
            Format::Png => "png",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
        }
    }
}

fn capture_format(options: &Option<Table>) -> Result<Format> {
    let Some(table) = options else {
        return Ok(Format::Jpeg);
    };
    match table.get::<Option<String>>("format")? {
        None => Ok(Format::Jpeg),
        Some(name) => match name.trim().to_ascii_lowercase().as_str() {
            "jpeg" | "jpg" => Ok(Format::Jpeg),
            "png" => Ok(Format::Png),
            other => Err(host_error(format!(
                "Unknown capture format `{other}`; use \"jpeg\" or \"png\"."
            ))),
        },
    }
}

fn capture_quality(options: &Option<Table>) -> Result<i64> {
    let Some(table) = options else {
        return Ok(CAPTURE_DEFAULT_QUALITY);
    };
    match table.get::<Option<i64>>("quality")? {
        None => Ok(CAPTURE_DEFAULT_QUALITY),
        Some(quality) if (1..=100).contains(&quality) => Ok(quality),
        Some(_) => Err(host_error("`quality` must be 1..100 (JPEG only).".to_owned())),
    }
}

fn capture_max(options: &Option<Table>) -> Result<i64> {
    let Some(table) = options else {
        return Ok(CAPTURE_DEFAULT_MAX);
    };
    match table.get::<Option<i64>>("max")? {
        None => Ok(CAPTURE_DEFAULT_MAX),
        Some(max) if max >= CAPTURE_MIN_MAX => Ok(max.min(CAPTURE_MAX_LIMIT)),
        Some(_) => Err(host_error(format!(
            "`max` must be at least {CAPTURE_MIN_MAX} pixels on the longest edge."
        ))),
    }
}

fn default_capture_path(format: Format) -> String {
    format!("Pictures/Browser/page-{}.{}", simple::now_epoch(), format.extension())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    use crate::utils::lua::run_inline;

    struct FakeHost {
        reply: String,
        commands: Mutex<Vec<String>>,
        delay: Duration,
        block: AtomicBool,
        cancelled: AtomicBool,
        calls: AtomicUsize,
    }

    impl FakeHost {
        fn answering(reply: &str) -> Arc<Self> {
            Arc::new(Self {
                reply: reply.to_owned(),
                commands: Mutex::new(Vec::new()),
                delay: Duration::ZERO,
                block: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
                calls: AtomicUsize::new(0),
            })
        }

        fn slow(reply: &str, delay: Duration) -> Arc<Self> {
            Arc::new(Self {
                reply: reply.to_owned(),
                commands: Mutex::new(Vec::new()),
                delay,
                block: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
                calls: AtomicUsize::new(0),
            })
        }
    }

    impl BrowserHost for FakeHost {
        fn browse(&self, command: &str) -> String {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.commands.lock().expect("lock commands").push(command.to_owned());
            if !self.delay.is_zero() {
                std::thread::sleep(self.delay);
            }
            while self.block.load(Ordering::SeqCst) && !self.cancelled.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.reply.clone()
        }

        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("feline-lua-browser-{tag}-{stamp}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn script(dir: &Path, source: &str, host: Option<&Arc<dyn BrowserHost>>) -> String {
        let ws = Workspace::new(dir, false).expect("workspace");
        run_inline(&ws, source, &[], &|| false, host)
    }

    fn commands(fake: &FakeHost) -> Vec<Value> {
        fake.commands
            .lock()
            .expect("lock commands")
            .iter()
            .map(|command| serde_json::from_str(command).expect("command JSON"))
            .collect()
    }

    #[test]
    fn a_script_drives_the_host_with_canonical_commands() {
        let dir = temp_dir("commands");
        let fake = FakeHost::answering(r#"{"text":"Page body"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let source = r##"
print(browser.open("https://example.com"))
print(browser.click("#next"))
print(browser.type("input[name=q]", "rust"))
print(browser.scroll(-400))
print(browser.back())
print(browser.forward())
print(browser.links())
print(browser.elements("a"))
"##;
        let output = script(&dir, source, Some(&host));
        assert_eq!(output.lines().filter(|line| *line == "Page body").count(), 8, "{output}");
        let sent = commands(&fake);
        assert_eq!(sent.len(), 8);
        assert_eq!(sent[0]["action"], "open");
        assert_eq!(sent[0]["url"], "https://example.com/");
        assert_eq!(sent[1]["action"], "click");
        assert_eq!(sent[1]["selector"], "#next");
        assert_eq!(sent[2]["action"], "type");
        assert_eq!(sent[2]["text"], "rust");
        assert_eq!(sent[3]["action"], "scroll");
        assert_eq!(sent[3]["dy"], -400);
        assert_eq!(sent[4]["action"], "back");
        assert_eq!(sent[5]["action"], "forward");
        assert_eq!(sent[6]["action"], "links");
        assert_eq!(sent[7]["action"], "elements");
        assert_eq!(sent[7]["selector"], "a");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_snapshot_becomes_a_table() {
        let dir = temp_dir("page");
        // The host answers inside its usual envelope; the page snapshot travels as a JSON string.
        let page = json!({
            "title": "Example",
            "url": "https://example.com/",
            "text": "Body",
        })
        .to_string();
        let fake = FakeHost::answering(&json!({ "text": page }).to_string());
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r#"local page = browser.page()
print(page.url, page.title, page.text)"#,
            Some(&host),
        );
        assert_eq!(output.trim(), "https://example.com/\tExample\tBody");
        let sent = commands(&fake);
        assert_eq!(sent[0]["action"], "page");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_text_click_carries_the_text_instead_of_a_selector() {
        let dir = temp_dir("click-text");
        let fake = FakeHost::answering(r#"{"text":"Page body"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(&dir, r#"print(browser.click("text=Learn more"))"#, Some(&host));
        assert_eq!(output.trim(), "Page body");
        let sent = commands(&fake);
        assert_eq!(sent[0]["action"], "click_text");
        assert_eq!(sent[0]["text"], "Learn more");
        assert_eq!(sent[0].get("selector"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_value_may_be_the_empty_string() {
        let dir = temp_dir("value");
        let fake = FakeHost::answering(r#"{"text":""}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r#"local ok, value = pcall(browser.value, "input[name=q]")
print(ok, value == "")"#,
            Some(&host),
        );
        assert_eq!(output.trim(), "true\ttrue", "{output}");
        let sent = commands(&fake);
        assert_eq!(sent[0]["action"], "value");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_inspection_calls_need_a_selector() {
        let dir = temp_dir("inspect-selector");
        let fake = FakeHost::answering(r#"{"text":"Page body"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r##"for _, call in ipairs({ browser.elements, browser.value, browser.wait_for }) do
  local ok, err = pcall(call, "  ")
  print(ok, err)
end
local ok, err = pcall(browser.wait_for, "text= ")
print(ok, err)
local ok, err = pcall(browser.wait_for, "#next", -1)
print(ok, err)"##,
            Some(&host),
        );
        assert_eq!(
            output.lines().filter(|line| line.starts_with("false\t")).count(),
            5,
            "{output}"
        );
        assert!(output.contains("A non-empty CSS `selector` is required."), "{output}");
        assert!(output.contains("needs the text to look for"), "{output}");
        assert!(output.contains("non-negative number of milliseconds"), "{output}");
        assert!(fake.commands.lock().expect("lock commands").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_search_is_labelled_and_bounded() {
        let dir = temp_dir("search");
        let fake = FakeHost::answering(r#"{"text":"1. Rust\nhttps://rust-lang.org"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(&dir, r#"print(browser.search("rust lang", 99, "bing"))"#, Some(&host));
        assert!(output.starts_with("Web results for `rust lang`:"), "{output}");
        assert!(output.contains("https://rust-lang.org"), "{output}");
        let sent = commands(&fake);
        assert_eq!(sent[0]["action"], "search");
        assert_eq!(sent[0]["count"], 20);
        assert_eq!(sent[0]["engine"], "bing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_search_defaults_to_duckduckgo_and_refuses_an_unknown_engine() {
        let dir = temp_dir("search engine");
        let fake = FakeHost::answering(r#"{"text":"1. Rust"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r#"print(browser.search("rust"))
print(pcall(browser.search, "rust", 5, "google"))"#,
            Some(&host),
        );
        let sent = commands(&fake);
        assert_eq!(sent.len(), 1, "the refused engine never reached the host");
        assert_eq!(sent[0]["engine"], "duckduckgo");
        assert!(output.contains("Unknown search engine `google`"), "{output}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_capture_is_saved_byte_for_byte() {
        let dir = temp_dir("shot");
        let picture = ::image::RgbaImage::from_pixel(4, 3, ::image::Rgba([200, 40, 10, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::ImageRgba8(picture)
            .write_to(&mut png, ::image::ImageFormat::Png)
            .expect("encode png");
        let png = png.into_inner();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&png);
        let reply = json!({
            "image": encoded,
            "width": 4,
            "height": 3,
            "url": "https://example.com/page",
        })
        .to_string();
        let fake = FakeHost::answering(&reply);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r#"local page = browser.shot("Pictures/Browser/page.png", { format = "png" })
print(page.path, page.bytes, page.width, page.height, page.url)"#,
            Some(&host),
        );
        assert!(output.contains("Pictures/Browser/page.png"), "{output}");
        assert!(output.contains("4\t3"), "{output}");
        assert!(output.contains("https://example.com/page"), "{output}");
        let saved = std::fs::read(dir.join("Pictures/Browser/page.png")).expect("capture saved");
        assert_eq!(saved, png, "the capture is written byte for byte");
        let sent = commands(&fake);
        assert_eq!(sent[0]["action"], "shot");
        assert_eq!(sent[0]["format"], "png");
        assert_eq!(sent[0]["max"], 1600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_default_capture_lands_in_the_pictures_folder() {
        let dir = temp_dir("default-shot");
        let fake = FakeHost::answering(r#"{"image":"AQID","width":1,"height":1,"url":""}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(&dir, r#"print(browser.shot().path)"#, Some(&host));
        let path = output.trim();
        assert!(path.starts_with("Pictures/Browser/page-"), "{output}");
        assert!(path.ends_with(".jpg"), "{output}");
        assert_eq!(std::fs::read(dir.join(path)).expect("capture"), vec![1, 2, 3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_host_the_table_says_what_is_missing() {
        let dir = temp_dir("no-host");
        let output = script(
            &dir,
            r#"local ok, err = pcall(browser.read)
print(ok, err)"#,
            None,
        );
        assert!(output.contains("false"), "{output}");
        assert!(output.contains("needs the app's own browser"), "{output}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_host_error_becomes_a_lua_error() {
        let dir = temp_dir("host-error");
        let fake = FakeHost::answering(r#"{"error":"No page is open yet; use `open` first."}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r#"local ok, err = pcall(browser.read)
print(ok)
print(err)"#,
            Some(&host),
        );
        assert!(output.contains("false"), "{output}");
        assert!(output.contains("No page is open yet"), "{output}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_capture_is_a_lua_error() {
        let dir = temp_dir("bad-capture");
        let fake = FakeHost::answering(r#"{"url":"https://example.com/"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r#"local ok, err = pcall(browser.shot, "Pictures/x.png")
print(ok, err)"#,
            Some(&host),
        );
        assert!(output.contains("false"), "{output}");
        assert!(output.contains("captured nothing"), "{output}");
        assert!(!dir.join("Pictures/x.png").exists(), "nothing is written: {output}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stop_releases_a_waiting_host() {
        let dir = temp_dir("stop");
        let fake = FakeHost::answering(r#"{"text":"late"}"#);
        fake.block.store(true, Ordering::SeqCst);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let started = Instant::now();
        let ws = Workspace::new(&dir, false).expect("workspace");
        let output = run_inline(
            &ws,
            r#"print(browser.read())"#,
            &[],
            &|| started.elapsed() > Duration::from_millis(50),
            Some(&host),
        );
        assert_eq!(output, crate::utils::workspace::STOPPED, "{}", output);
        assert!(fake.cancelled.load(Ordering::SeqCst), "the host was told to release");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_slow_page_inside_the_budget_still_answers() {
        let dir = temp_dir("slow");
        let host: Arc<dyn BrowserHost> =
            FakeHost::slow(r#"{"text":"Page body"}"#, Duration::from_millis(120));
        let output = script(&dir, r#"print(browser.read())"#, Some(&host));
        assert!(output.contains("Page body"), "{output}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_slow_page_is_not_charged_to_the_script_clock() {
        let dir = temp_dir("slow-budget");
        // The test clock is 500 ms, so this page alone would outlast it; the loop after
        // it is only long enough for the hook to look at the clock again.
        let host: Arc<dyn BrowserHost> =
            FakeHost::slow(r#"{"text":"Page body"}"#, Duration::from_millis(900));
        let output = script(
            &dir,
            r#"
print(browser.read())
local n = 0
for i = 1, 100000 do n = n + 1 end
print(n)
"#,
            Some(&host),
        );
        assert!(output.contains("Page body"), "{output}");
        assert!(output.contains("100000"), "{output}");
        assert!(!output.contains("time limit"), "{output}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wait_for_carries_its_target_and_budget() {
        let dir = temp_dir("wait-for");
        let fake = FakeHost::answering(r#"{"text":"Page body"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let output = script(
            &dir,
            r##"
print(browser.wait_for("#result"))
print(browser.wait_for("text=Sign in", 1200))
print(browser.wait_for("#more", 999999))
"##,
            Some(&host),
        );
        assert_eq!(output.lines().filter(|line| *line == "Page body").count(), 3, "{output}");
        let sent = commands(&fake);
        assert_eq!(sent[0]["action"], "wait_for");
        assert_eq!(sent[0]["selector"], "#result");
        assert_eq!(sent[0]["wait"], 5000);
        assert_eq!(sent[0].get("text"), None);
        assert_eq!(sent[1]["action"], "wait_for");
        assert_eq!(sent[1]["text"], "Sign in");
        assert_eq!(sent[1]["wait"], 1200);
        assert_eq!(sent[1].get("selector"), None);
        assert_eq!(sent[2]["wait"], 30000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wait_pauses_then_reads() {
        let dir = temp_dir("wait");
        let fake = FakeHost::answering(r#"{"text":"Page body"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        let started = Instant::now();
        let output = script(&dir, r#"print(browser.wait())"#, Some(&host));
        assert!(output.contains("Page body"), "{output}");
        assert!(started.elapsed() >= Duration::from_millis(1000), "the pause is real");
        let sent = commands(&fake);
        assert_eq!(sent[0]["action"], "read");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_browser_allowance_is_enforced() {
        let dir = temp_dir("allowance");
        let fake = FakeHost::answering(r#"{"text":"Page body"}"#);
        let host: Arc<dyn BrowserHost> = fake.clone();
        // The test allowance is 1.5 s, so a loop of 400 ms pauses is refused at the fifth
        // instead of letting a script hold the browser forever.
        let output = script(
            &dir,
            r#"
local done = 0
for _ = 1, 10 do
  local ok, err = pcall(browser.wait, 400)
  if not ok then print(done, err); break end
  done = done + 1
end
"#,
            Some(&host),
        );
        assert!(output.contains("already spent"), "{output}");
        let pauses = output
            .lines()
            .find_map(|line| line.split_once('\t'))
            .and_then(|(count, _)| count.parse::<usize>().ok())
            .unwrap_or(0);
        assert!((3..=5).contains(&pauses), "the loop was cut short: {output}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
