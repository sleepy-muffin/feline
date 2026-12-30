//! Public data types shared by the API façade and the front ends.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::api::log::LogEntry;
use crate::chat::next_chat_id;
use crate::store::{KIND_ASSISTANT, KIND_SUMMARY, KIND_USER};

/// Where the settings live, relative to the working directory.
pub(crate) const CONFIG_PATH: &str = "feline.json";

/// One HTTP request's raw usage, keyed by the turn's opening message.
/// `message_ids` are the transcript rows that request's prompt was built from,
/// in order: the visible conversation for a reply, the folded rows for a
/// summarizer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestUsage {
    pub user_message_id: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub message_ids: Vec<i64>,
}

/// One conversation's metadata and activity summary. Its transcript and
/// recorded usage are loaded separately by thread id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: i64,
    pub title: String,
    pub pending_prompt: String,
    pub instructions: String,
    pub summary_instructions: String,
    pub prompt_label: String,
    pub answer_label: String,
    pub max_words: i64,
    pub max_paragraphs: i64,
    pub rule_ids: Vec<String>,
    /// `""` follows the app's active provider preset.
    pub preset_id: String,
    /// What tools this thread may use.
    pub profile: Profile,
    /// The `project` row this thread belongs to; `0` means no project.
    pub project_id: i64,
    /// Pinned threads lead the list under their own heading.
    pub pinned: bool,
    /// Last activity as seconds since the Unix epoch. `None` for a thread that has
    /// no messages yet.
    pub last_at: Option<i64>,
}

impl Thread {
    /// A fresh, empty session with a new id.
    pub fn fresh() -> Self {
        Self {
            id: next_chat_id(),
            title: String::new(),
            pending_prompt: String::new(),
            instructions: String::new(),
            summary_instructions: String::new(),
            prompt_label: String::new(),
            answer_label: String::new(),
            max_words: 0,
            max_paragraphs: 0,
            rule_ids: Vec::new(),
            preset_id: String::new(),
            profile: Profile::default(),
            project_id: 0,
            pinned: false,
            last_at: None,
        }
    }
}

/// One stored message as the front end sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: i64,
    pub kind: i64,
    pub content: String,
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
    /// Raw Responses reasoning item, replayed so the provider keeps its reasoning
    /// continuity. `None` for thoughts captured from Chat Completions.
    pub reasoning_payload: Option<String>,
    /// SQLite `CURRENT_TIMESTAMP` at insertion (UTC). Empty for rows shown in the
    /// live frame before they are re-read from the store.
    pub made_at: String,
    /// The summary message this row is folded into (`compacted_at`), if any.
    pub folded_into: Option<i64>,
}

impl StoredMessage {
    pub fn new(id: i64, kind: i64, content: String) -> Self {
        Self {
            id,
            kind,
            content,
            tool_call_id: None,
            tool_name: None,
            reasoning_payload: None,
            made_at: String::new(),
            folded_into: None,
        }
    }

    /// The message is a compaction summary standing in for older messages.
    pub fn is_summary(&self) -> bool {
        self.kind == KIND_SUMMARY
    }

    /// The message has been folded into a later summary.
    pub fn is_folded(&self) -> bool {
        self.folded_into.is_some()
    }

    /// The message is a user prompt.
    pub fn is_user(&self) -> bool {
        self.kind == KIND_USER
    }

    /// The message is an assistant reply.
    pub fn is_assistant(&self) -> bool {
        self.kind == KIND_ASSISTANT
    }

    /// The message is a user or assistant line of the dialogue (not a summary,
    /// reasoning, or tool row).
    pub fn is_message(&self) -> bool {
        self.is_user() || self.is_assistant()
    }
}

/// One picture the model can look at.
///
/// The bytes are a normalised derivative, never the user's original: ingestion
/// decodes the source, crops or shrinks it to at most 1600 px on the long edge,
/// flattens transparency onto white and encodes JPEG. Keeping the derivative in
/// the database rather than on disk means a request replays exactly the same bytes
/// every step, which is what the providers' prefix caches rely on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub id: i64,
    /// The message that produced the picture: a user prompt or a tool result.
    pub message_id: i64,
    /// Short text describing the picture, sent beside it and shown in the transcript.
    pub caption: String,
    pub width: u32,
    pub height: u32,
    pub sha256: String,
    pub data: Vec<u8>,
}

impl Picture {
    /// The stored derivative is always JPEG.
    pub const MEDIA_TYPE: &'static str = crate::utils::picture::MEDIA_TYPE;

    pub fn byte_size(&self) -> i64 {
        self.data.len() as i64
    }
}

/// Which API dialect to speak.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKind {
    Responses,
    ChatCompletions,
}

impl ApiKind {
    /// Name stored in the `preset.api` column. Matches the serde `snake_case`
    /// spelling so the database and JSON agree.
    pub fn as_str(self) -> &'static str {
        match self {
            ApiKind::Responses => "responses",
            ApiKind::ChatCompletions => "chat_completions",
        }
    }

    /// Read back [`Self::as_str`]. Anything unknown is `Responses`.
    pub fn from_name(name: &str) -> Self {
        match name {
            "chat_completions" => ApiKind::ChatCompletions,
            _ => ApiKind::Responses,
        }
    }
}

pub struct ThreadRow {
    pub id: i64,
    pub title: String,
    /// Last activity as seconds since the Unix epoch. `None` for a thread that has
    /// no messages yet; the list turns it into a relative interval on the fly, so
    /// the clock is never stale between refreshes.
    pub last_at: Option<i64>,
    /// Pinned threads lead the list under their own heading.
    pub pinned: bool,
}

/// One user-created folder that groups threads. The list orders projects by the
/// latest message of any thread inside them, so the busiest project leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: i64,
    pub name: String,
    /// Last activity of any thread inside the project, as seconds since the Unix
    /// epoch. `None` for a project whose threads have no messages yet.
    pub last_at: Option<i64>,
}

/// How many times a failed request is retried, and how long to wait between tries.
#[derive(Clone, Copy, Debug)]
pub struct Retry {
    /// Extra attempts after the first failure. Zero disables retrying.
    pub times: u32,
    /// Wait between attempts.
    pub interval: std::time::Duration,
}

/// One replayable piece of the conversation. Tool calls and results are separate
/// items because the two API families serialize them differently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestItem {
    Message {
        role: String,
        content: String,
        /// Pictures that belong to this message. They travel beside the text: a
        /// user prompt carries its own pictures, and pictures produced by a tool
        /// result are sent in a user message right after the result, because the
        /// `tool` role cannot hold images.
        pictures: Vec<Picture>,
    },
    /// A raw Responses reasoning item, replayed verbatim. Empty payloads (thoughts
    /// captured from Chat Completions) are skipped.
    Reasoning {
        payload: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    ToolResult {
        call_id: String,
        output: String,
    },
}

impl RequestItem {
    /// A text-only message item.
    pub fn message(role: &str, content: impl Into<String>) -> Self {
        Self::Message { role: role.to_owned(), content: content.into(), pictures: Vec::new() }
    }
}

/// Messages the background stream task sends to the UI.
pub enum StreamMsg {
    Delta(String),
    /// A thought the model streamed before (or alongside) its answer. Persisted as
    /// its own row and never replayed as text.
    ReasoningDelta(String),
    /// A finished Responses reasoning item: reader-facing summary text plus the raw
    /// item (`id`, `encrypted_content`) to replay on the next request.
    ReasoningItem {
        text: String,
        payload: String,
    },
    /// A summarizer delta. Kept apart from `Delta` so compaction text is never
    /// mistaken for — or persisted as — assistant output.
    CompactDelta(String),
    Done {
        response_id: Option<String>,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        finish_reason: Option<String>,
        tool_calls: Vec<ToolCall>,
    },
    /// Tool execution finished off the UI thread.
    ToolFinished(Vec<ToolResult>),
    /// A finished request/response exchange, for the log window to keep.
    Log(LogEntry),
    /// A transient failure is being retried; the UI shows this while it waits.
    Retry(String),
    Error(String),
}

/// One tool call as the model emitted it. `arguments` is the raw JSON string so
/// it can be persisted and replayed byte-for-byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug)]
pub struct ToolResult {
    pub call_id: String,
    pub name: String,
    pub output: String,
}

/// Receiver of the live streamed events for one turn.
pub trait TurnSink: Send + Sync {
    /// A fragment of the assistant's answer. Return `false` to stop the turn.
    fn on_delta(&self, delta: &str) -> bool;
    /// A fragment of the model's reasoning, if any.
    fn on_reasoning(&self, _delta: &str) {}
    /// A fragment of the compacted summary being written.
    fn on_compaction_delta(&self, _delta: &str) {}
    /// The latest request's measured token usage, after each request (replies
    /// and summarizers alike).
    fn on_usage(&self, _input_tokens: i64, _output_tokens: i64) {}
    /// A transient status line (for example a retry notice).
    fn on_status(&self, _message: &str) {}
    /// The user's prompt has been accepted and stored as a turn.
    fn on_prompt_added(&self, _prompt: &str) {}
    /// The model asked to call a tool.
    fn on_tool_call(&self, _call_id: &str, _name: &str, _arguments: &str) {}
    /// A tool call finished; `output` is what it returned.
    fn on_tool_result(&self, _call_id: &str, _name: &str, _output: &str) {}
    /// Whether the user has asked to stop the turn. Polled while the model
    /// reasons, while the stream is quiet, and while tools run, so a stop does
    /// not depend on answer text still arriving.
    fn cancelled(&self) -> bool {
        false
    }
    /// A follow-up the reader steered into this turn while it was streaming.
    /// Polled at step boundaries; returning it consumes it so the loop can add
    /// it as the next user message instead of finishing.
    fn take_steer(&self) -> Option<String> {
        None
    }
}

/// The host's embedded browser, driven by the `browser` tool. Implementations
/// marshal the request to their UI thread and block until the page settles,
/// revealing the browser to the user when a human challenge has to be solved.
pub trait BrowserHost: Send + Sync {
    /// Drive the browser. `command` is a small JSON object such as
    /// `{"action":"open","url":"https://..."}`; the reply is the page's
    /// readable text, a numbered result list, or a clear failure message.
    fn browse(&self, command: &str) -> String;

    /// Release a [`browse`](Self::browse) that is still waiting, so a user
    /// stop does not leave the host holding a page for its whole timeout.
    fn cancel(&self);
}

/// A sink that ignores every event, useful for tests and headless callers.
pub struct SilentSink;

impl TurnSink for SilentSink {
    fn on_delta(&self, _delta: &str) -> bool {
        true
    }
}

/// Everything the front end needs after one send.
pub struct TurnOutcome {
    pub chat: Thread,
    pub error: Option<String>,
    pub cancelled: bool,
    pub last_prompt: String,
    pub last_system: String,
    pub last_reasoning: String,
}

/// The request assembled from a conversation.
pub struct RequestPlan {
    /// Human-readable projection of the transcript for the request inspector.
    pub prompt: String,
    /// The replayable request items built from the live transcript.
    pub items: Vec<RequestItem>,
    pub max_output_tokens: i64,
}

/// An in-place edit of a user prompt. Nothing is written until the edit is
/// submitted; submitting rewinds the thread to this message and re-runs the turn.
pub struct Editing {
    pub message_id: i64,
    pub thread_id: i64,
    pub buffer: String,
    /// Ask the text editor for keyboard focus on its first frame.
    pub focus: bool,
    /// The discard confirmation is showing.
    pub confirm: bool,
    pub submit: bool,
}

/// A message whose stored text is being edited directly. Unlike [`Editing`],
/// saving writes the new text in place and does not rewind or re-run the turn.
pub struct MessageEditor {
    pub message_id: i64,
    pub thread_id: i64,
    pub buffer: String,
    /// Ask the text box for keyboard focus on its first frame.
    pub focus: bool,
}

/// The provider, profile and rules a prompt was composed with. Captured when
/// the prompt is queued so a later auto-send does not inherit whatever the
/// composer happens to show while another thread is being viewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueContext {
    pub preset: String,
    pub profile: Profile,
    pub rules: Vec<String>,
}

/// A follow-up typed while a reply is streaming. Mirrors Zed's message queue:
/// entries are sent in order, and only the front entry's `steer` flag matters.
pub struct QueuedMessage {
    pub id: u64,
    pub content: String,
    /// When true, this message interrupts the turn at the next step boundary
    /// instead of waiting for generation to finish.
    pub steer: bool,
    pub context: QueueContext,
}

/// Per-thread follow-up queue. `None` keys the unsaved draft thread.
#[derive(Default)]
pub struct Queue {
    pub entries: VecDeque<QueuedMessage>,
    /// Auto-send waits until the user re-engages after a manual stop or an error.
    pub paused: bool,
    /// The user just queued something, so Enter on an empty composer may send the
    /// front entry straight away (Zed's fast-track).
    pub can_fast_track: bool,
}

/// What tools a thread may use. `Automatic` runs the terminal as the real shell
/// with no restrictions; `Restricted` keeps commands inside a virtual root built
/// from the shared directories. `fetch` is read-only and available in both, while
/// `Minimal` withholds every tool.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    // `write` was the old name for unrestricted access; it is now `Automatic`.
    #[serde(alias = "write")]
    Automatic,
    Minimal,
    Restricted,
}

impl Profile {
    pub const ALL: [Profile; 3] = [Profile::Automatic, Profile::Minimal, Profile::Restricted];

    pub fn label(self) -> &'static str {
        match self {
            Profile::Automatic => "Automatic",
            Profile::Minimal => "Minimal",
            Profile::Restricted => "Restricted",
        }
    }

    /// The name stored on disk and in the `thread.profile` column. Matches the
    /// serde `snake_case` spelling so config and database agree.
    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Automatic => "automatic",
            Profile::Minimal => "minimal",
            Profile::Restricted => "restricted",
        }
    }

    /// Read back [`Self::as_str`]. Anything unknown or blank is `Automatic`, which
    /// is also what a migrated legacy thread defaults to.
    pub fn from_name(name: &str) -> Self {
        match name {
            "minimal" => Profile::Minimal,
            "restricted" => Profile::Restricted,
            _ => Profile::Automatic,
        }
    }
}

impl Default for Profile {
    fn default() -> Self {
        Profile::Automatic
    }
}

/// A named endpoint configuration the user can switch between.
#[derive(Serialize, Deserialize, Clone)]
pub struct Preset {
    /// Stable identity, so a thread can remember its preset across a rename.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    /// Skip TLS certificate verification for this endpoint. Local gateways often
    /// present a self-signed certificate; never turn this on for a public server.
    #[serde(default)]
    pub accept_invalid_certs: bool,
    pub api: ApiKind,
    pub model: String,
    /// Reasoning effort: "low", "high", or "max".
    #[serde(default = "default_effort")]
    pub effort: String,
    /// Estimated input size a request may carry. A request that estimates larger
    /// than this is refused before it is sent. `0` disables the cap.
    #[serde(default = "default_max_input")]
    pub max_input_tokens: i64,
    /// Measured context size (last prompt plus its reply) that triggers
    /// auto-compaction. `0` disables the check.
    #[serde(default = "default_threshold")]
    pub auto_compact_threshold: i64,
    /// Newest tokens kept verbatim after compaction; older material is folded into
    /// the summary.
    #[serde(default = "default_preserve")]
    pub auto_compact_preserve: i64,
    /// Output cap for the summarizer request (`max_output_tokens` / `max_tokens`).
    #[serde(default = "default_compact_budget")]
    pub auto_compact_budget: i64,
    /// Output cap for a normal model response. `0` lets the provider use the model's
    /// own limit instead of imposing a small cap.
    #[serde(default = "default_response_budget")]
    pub response_budget: i64,
    /// Extra attempts after a failed request before the turn gives up. `0` disables
    /// retrying.
    #[serde(default = "default_retry_times")]
    pub retry_times: u32,
    /// Seconds to wait between retry attempts.
    #[serde(default = "default_retry_interval")]
    pub retry_interval: f32,
    /// Reasoning effort for the compaction summarizer.
    #[serde(default = "default_compact_effort")]
    pub auto_compact_reasoning_effort: String,
    /// Seconds one streamed request may run before the caller gives up.
    #[serde(default = "default_request_timeout")]
    pub request_timeout: i64,
    /// The preset's model can read pictures. When false, `view_picture` is not
    /// offered and no picture is ever sent, so a text-only model never pays for
    /// image tokens by accident.
    #[serde(default)]
    pub supports_vision: bool,
}

fn default_request_timeout() -> i64 {
    180
}

fn default_effort() -> String {
    "high".to_owned()
}

/// A named block of rules the user can attach to threads. Many threads may
/// reference the same rule, and a thread may carry none.
#[derive(Serialize, Deserialize, Clone)]
pub struct Rule {
    /// Stable identity, so a thread's association survives a rename.
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub content: String,
}

impl Rule {
    pub fn fresh(name: &str) -> Self {
        Self { id: fresh_id(), name: name.to_owned(), content: String::new() }
    }
}

/// A per-process counter appended to the clock, so two rules created in the same
/// nanosecond still differ.
fn fresh_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn default_max_input() -> i64 {
    200_000
}

fn default_threshold() -> i64 {
    100_000
}

fn default_preserve() -> i64 {
    8_000
}

fn default_compact_budget() -> i64 {
    4_000
}

fn default_response_budget() -> i64 {
    0
}

fn default_retry_times() -> u32 {
    2
}

fn default_retry_interval() -> f32 {
    3.0
}

fn default_compact_effort() -> String {
    "none".to_owned()
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            id: fresh_id(),
            name: "Local (Responses)".to_owned(),
            base_url: "https://127.0.0.1:37201".to_owned(),
            api_key: "Rosmontis".to_owned(),
            api: ApiKind::Responses,
            model: "deepseek-flash".to_owned(),
            effort: "high".to_owned(),
            max_input_tokens: default_max_input(),
            auto_compact_threshold: default_threshold(),
            auto_compact_preserve: default_preserve(),
            auto_compact_budget: default_compact_budget(),
            response_budget: default_response_budget(),
            retry_times: default_retry_times(),
            retry_interval: default_retry_interval(),
            accept_invalid_certs: false,
            auto_compact_reasoning_effort: default_compact_effort(),
            request_timeout: default_request_timeout(),
            supports_vision: false,
        }
    }
}

impl Preset {
    /// Retry wait as a finite, non-negative duration. A hand-edited file may hold
    /// a negative or non-finite value, which `Duration::from_secs_f32` would
    /// otherwise panic on.
    pub fn retry_delay(&self) -> std::time::Duration {
        let secs = if self.retry_interval.is_finite() {
            self.retry_interval.clamp(0.0, 3_600.0)
        } else {
            0.0
        };
        std::time::Duration::from_secs_f32(secs)
    }

    /// The client's retry policy for this preset.
    pub fn retry(&self) -> Retry {
        Retry { times: self.retry_times, interval: self.retry_delay() }
    }

    /// Request timeout as seconds, clamped to a sane range.
    pub fn timeout_seconds(&self) -> u64 {
        self.request_timeout.clamp(1, 3_600) as u64
    }
}

#[derive(Serialize, Deserialize)]
pub struct Config {
    /// Index into the provider presets (stored in `feline.db`) of the active one.
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub profile: Profile,
    /// Directories the restricted profile may touch. They appear as the
    /// subdirectories of a virtual root inside the sandbox.
    #[serde(default)]
    pub shared_directories: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { active: 0, profile: Profile::default(), shared_directories: Vec::new() }
    }
}

impl Config {
    /// Load from a specific path, falling back to defaults on a missing or broken
    /// file. Unlike [`Self::load`], a missing file is not written back to disk.
    pub fn load_from(path: &str) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                eprintln!("invalid {path} ({err}); using defaults");
                Config::default()
            }),
            Err(_) => Config::default(),
        }
    }

    /// Persist to a specific path, logging but never crashing on failure.
    pub fn save_to(&self, path: &str) {
        match serde_json::to_string_pretty(self) {
            Ok(text) => {
                if let Err(err) = std::fs::write(path, text) {
                    eprintln!("failed to write {path}: {err}");
                }
            }
            Err(err) => eprintln!("failed to serialize config: {err}"),
        }
    }

    /// Load from disk, or write and return defaults if no file exists yet.
    pub fn load() -> Self {
        match std::fs::read_to_string(CONFIG_PATH) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                eprintln!("invalid {CONFIG_PATH} ({err}); using defaults");
                Config::default()
            }),
            Err(_) => {
                let config = Config::default();
                config.save();
                config
            }
        }
    }

    /// Persist the current settings, logging (but not crashing) on failure.
    pub fn save(&self) {
        self.save_to(CONFIG_PATH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_round_trip() {
        let json = serde_json::to_string_pretty(&Config::default()).expect("serialize");
        assert!(!json.contains("custom_instructions"), "global instructions are deprecated");
        assert!(json.contains("\"profile\": \"automatic\""));

        let back: Config = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.profile, Profile::Automatic);
        assert!(back.shared_directories.is_empty());
    }

    #[test]
    fn legacy_global_instructions_are_ignored() {
        // Old files still carry the global instruction fields; loading drops them and
        // the session's own instructions are the only source.
        let json = r#"{ "custom_instructions": "be nice", "auto_compact_custom_instructions": "summarize" }"#;
        let config: Config = serde_json::from_str(json).expect("deserialize");
        let resaved = serde_json::to_string(&config).expect("serialize");
        assert!(!resaved.contains("custom_instructions"));
    }

    #[test]
    fn preset_defaults_carry_the_compaction_knobs() {
        let preset = Preset::default();
        assert!(!preset.id.is_empty(), "default presets carry a stable id");
        assert_eq!(preset.max_input_tokens, 200_000);
        assert_eq!(preset.auto_compact_threshold, 100_000);
        assert_eq!(preset.auto_compact_preserve, 8_000);
        assert_eq!(preset.auto_compact_budget, 4_000);
        assert_eq!(preset.response_budget, 0);
        assert_eq!(preset.retry_times, 2);
        assert_eq!(preset.retry_interval, 3.0);
        assert_eq!(preset.auto_compact_reasoning_effort, "none");
    }

    #[test]
    fn retry_settings_backfill_an_old_preset() {
        let json = r#"{ "name": "p", "base_url": "u", "api": "responses", "model": "m" }"#;
        let preset: Preset = serde_json::from_str(json).expect("deserialize");
        assert_eq!(preset.retry_times, default_retry_times());
        assert_eq!(preset.retry_interval, default_retry_interval());
        assert_eq!(preset.auto_compact_reasoning_effort, "none");
    }

    #[test]
    fn retry_delay_tolerates_a_hand_edited_interval() {
        let mut preset = Preset { retry_interval: -5.0, ..Preset::default() };
        assert_eq!(preset.retry_delay(), std::time::Duration::ZERO);
        preset.retry_interval = f32::NAN;
        assert_eq!(preset.retry_delay(), std::time::Duration::ZERO);
        preset.retry_interval = 1.5;
        assert_eq!(preset.retry_delay(), std::time::Duration::from_millis(1_500));
    }

    #[test]
    fn old_config_files_still_load() {
        let json = r#"{ "active": 0, "profile": "write" }"#;
        let config: Config = serde_json::from_str(json).expect("deserialize");
        assert_eq!(config.profile, Profile::Automatic);
    }

    #[test]
    fn profile_names_round_trip() {
        for profile in Profile::ALL {
            assert_eq!(Profile::from_name(profile.as_str()), profile);
        }
        assert_eq!(Profile::from_name("write"), Profile::Automatic);
        assert_eq!(Profile::from_name(""), Profile::Automatic);
    }
}
