//! The object handed to Kotlin: one `core::Interface` over the app's database
//! and settings file, plus the callback bridge for streaming turns.

use std::sync::Arc;

use feline_core::api::interface::Interface;
use feline_core::api::model::{BrowserHost, Thread, TurnSink};

use crate::error::FfiError;
use crate::models::{
    Chat, LogEntry, Picture, Project, ProviderPreset, Rule as FfiRule, TurnOutcome,
};

/// The UI's live event sink for one streaming turn.
#[uniffi::export(with_foreign)]
pub trait TurnCallback: Send + Sync {
    /// A fragment of the answer. Return `false` to stop the turn.
    fn on_delta(&self, delta: String) -> bool;
    fn on_reasoning(&self, delta: String);
    fn on_compaction_delta(&self, delta: String);
    /// The latest request's measured token usage, after each request (replies
    /// and summarizers alike).
    fn on_usage(&self, input_tokens: i64, output_tokens: i64);
    fn on_status(&self, message: String);
    fn on_prompt_added(&self, prompt: String);
    fn on_tool_call(&self, call_id: String, name: String, arguments: String);
    fn on_tool_result(&self, call_id: String, name: String, output: String);
    /// Whether the user has asked to stop the turn. Polled while the model
    /// reasons or runs tools.
    fn cancelled(&self) -> bool;
    /// A follow-up the reader steered into the streaming turn, taken once.
    fn take_steer(&self) -> Option<String>;
}

struct CallbackSink(Arc<dyn TurnCallback>);

/// The app's embedded browser, driven by the `browser` tool. `command` is a
/// small JSON document; the reply is `{"text":"..."}` or `{"error":"..."}`.
/// `browse` may block while the user solves a human check.
#[uniffi::export(with_foreign)]
pub trait BrowserCallback: Send + Sync {
    fn browse(&self, command: String) -> String;
    /// Release a still-waiting `browse` when the user asks to stop the turn.
    fn cancel(&self);
}

struct CallbackBrowser(Arc<dyn BrowserCallback>);

impl BrowserHost for CallbackBrowser {
    fn browse(&self, command: &str) -> String {
        self.0.browse(command.to_owned())
    }

    fn cancel(&self) {
        self.0.cancel()
    }
}

/// The UI's listener for recorded API exchanges (the request viewer).
#[uniffi::export(with_foreign)]
pub trait LogCallback: Send + Sync {
    fn on_log(&self, entry: LogEntry);
}

impl TurnSink for CallbackSink {
    fn on_delta(&self, delta: &str) -> bool {
        self.0.on_delta(delta.to_owned())
    }

    fn on_reasoning(&self, delta: &str) {
        self.0.on_reasoning(delta.to_owned())
    }

    fn on_compaction_delta(&self, delta: &str) {
        self.0.on_compaction_delta(delta.to_owned())
    }

    fn on_usage(&self, input_tokens: i64, output_tokens: i64) {
        self.0.on_usage(input_tokens, output_tokens)
    }

    fn on_status(&self, message: &str) {
        self.0.on_status(message.to_owned())
    }

    fn on_prompt_added(&self, prompt: &str) {
        self.0.on_prompt_added(prompt.to_owned())
    }

    fn on_tool_call(&self, call_id: &str, name: &str, arguments: &str) {
        self.0.on_tool_call(call_id.to_owned(), name.to_owned(), arguments.to_owned())
    }

    fn on_tool_result(&self, call_id: &str, name: &str, output: &str) {
        self.0.on_tool_result(call_id.to_owned(), name.to_owned(), output.to_owned())
    }

    fn cancelled(&self) -> bool {
        self.0.cancelled()
    }

    fn take_steer(&self) -> Option<String> {
        self.0.take_steer()
    }
}

fn map_err<E: std::fmt::Display>(err: E) -> FfiError {
    FfiError::Request(err.to_string())
}

fn sink(callback: Arc<dyn TurnCallback>) -> Arc<dyn TurnSink> {
    Arc::new(CallbackSink(callback))
}

#[derive(uniffi::Object)]
pub struct FelineStore {
    interface: Interface,
}

impl FelineStore {
    fn chat_from_thread(&self, thread: Thread) -> Result<Chat, FfiError> {
        let turns = self.interface.load_messages(thread.id).map_err(map_err)?;
        let usages = self.interface.load_usages(thread.id).map_err(map_err)?;
        Ok(Chat::from_parts(thread, turns, usages))
    }
}

#[uniffi::export]
impl FelineStore {
    /// Open the app's database and settings file at the given paths.
    #[uniffi::constructor]
    pub fn new(db_path: String, config_path: String) -> Result<Arc<Self>, FfiError> {
        let interface = Interface::open(&db_path, &config_path).map_err(map_err)?;
        Ok(Arc::new(Self { interface }))
    }

    /// Open the app's database with its embedded browser attached. Without a
    /// browser the `browser` tool is not offered; with one, `web_search` runs
    /// through the browser page so a human check can be solved by the user.
    #[uniffi::constructor]
    pub fn new_with_browser(
        db_path: String,
        config_path: String,
        browser: Arc<dyn BrowserCallback>,
    ) -> Result<Arc<Self>, FfiError> {
        let interface = Interface::open(&db_path, &config_path)
            .map_err(map_err)?
            .with_browser(Arc::new(CallbackBrowser(browser)));
        Ok(Arc::new(Self { interface }))
    }

    pub fn load_chats(&self) -> Result<Vec<Chat>, FfiError> {
        let threads = self.interface.load_threads().map_err(map_err)?;
        threads.into_iter().map(|thread| self.chat_from_thread(thread)).collect()
    }

    /// Every stored picture of a chat, oldest first. Kept out of `Chat` on purpose:
    /// that value travels back into Rust on every save and send, and pictures are
    /// megabytes the model never needs there. The transcript loads them once per
    /// chat and again when a finished turn adds pictures.
    pub fn load_pictures(&self, chat_id: i64) -> Result<Vec<Picture>, FfiError> {
        self.interface
            .load_pictures(chat_id)
            .map(|pictures| pictures.into_iter().map(Picture::from).collect())
            .map_err(map_err)
    }

    /// Persist a chat's settings (metadata only; the transcript belongs to core).
    pub fn save_chat(&self, chat: Chat) -> Result<(), FfiError> {
        self.interface
            .save_thread_meta(
                chat.id,
                chat.title,
                chat.preset_id,
                chat.profile.into(),
                chat.rule_ids,
                chat.pending_prompt,
                chat.instructions,
                chat.summary_instructions,
                chat.prompt_label,
                chat.answer_label,
                chat.max_words,
                chat.max_paragraphs,
                chat.pinned,
                chat.project_id,
            )
            .map_err(map_err)
    }

    pub fn save_chats(&self, chats: Vec<Chat>) -> Result<(), FfiError> {
        for chat in chats {
            self.save_chat(chat)?;
        }
        Ok(())
    }

    pub fn delete_chat(&self, chat_id: i64) -> Result<(), FfiError> {
        self.interface.delete_thread(chat_id).map_err(map_err)
    }

    /// Every project, ordered by latest activity.
    pub fn load_projects(&self) -> Result<Vec<Project>, FfiError> {
        self.interface
            .load_projects()
            .map(|projects| projects.into_iter().map(Project::from).collect())
            .map_err(map_err)
    }

    pub fn create_project(&self, name: String) -> Result<i64, FfiError> {
        self.interface.create_project(&name).map_err(map_err)
    }

    pub fn rename_project(&self, project_id: i64, name: String) -> Result<(), FfiError> {
        self.interface.rename_project(project_id, &name).map_err(map_err)
    }

    /// Delete a project; its chats are kept and return to the ungrouped list.
    pub fn delete_project(&self, project_id: i64) -> Result<(), FfiError> {
        self.interface.delete_project(project_id).map_err(map_err)
    }

    /// Move a chat into a project; `0` removes it from any project.
    pub fn set_chat_project(&self, chat_id: i64, project_id: i64) -> Result<(), FfiError> {
        self.interface.set_thread_project(chat_id, project_id).map_err(map_err)
    }

    /// Delete every conversation, including its messages and recorded usage. Provider
    /// presets and rule presets are kept.
    pub fn delete_all_threads(&self) -> Result<(), FfiError> {
        self.interface.delete_all_threads().map_err(map_err)
    }

    /// Write a consistent copy of the live database to `path`, replacing any file
    /// already there. Backs the settings page's export button.
    pub fn export_database(&self, path: String) -> Result<(), FfiError> {
        self.interface.export_database(&path).map_err(map_err)
    }

    /// Check a file the user chose to import; returns a one-line summary or the
    /// reason it was refused. Nothing is adopted here: the app stages the file and
    /// restarts to load it.
    pub fn inspect_database(&self, path: String) -> Result<String, FfiError> {
        feline_core::api::interface::inspect_database(&path).map_err(map_err)
    }

    pub fn load_rules(&self) -> Result<Vec<FfiRule>, FfiError> {
        self.interface
            .load_rules()
            .map(|rules| rules.into_iter().map(FfiRule::from).collect())
            .map_err(map_err)
    }

    pub fn save_rules(&self, rules: Vec<FfiRule>) -> Result<(), FfiError> {
        for rule in rules {
            self.interface.save_rule(rule.into()).map_err(map_err)?;
        }
        Ok(())
    }

    pub fn load_presets(&self) -> Result<Vec<ProviderPreset>, FfiError> {
        self.interface
            .load_presets()
            .map(|presets| presets.into_iter().map(ProviderPreset::from).collect())
            .map_err(map_err)
    }

    pub fn save_presets(&self, presets: Vec<ProviderPreset>) -> Result<(), FfiError> {
        for preset in presets {
            self.interface.save_preset(preset.into()).map_err(map_err)?;
        }
        Ok(())
    }

    /// Zero-based index of the app's active provider preset.
    pub fn load_active_preset(&self) -> u32 {
        self.interface.load_active_preset()
    }

    pub fn save_active_preset(&self, active: u32) {
        self.interface.change_active_preset_index(active);
    }

    /// Every recorded API exchange, oldest first.
    pub fn logs(&self) -> Vec<LogEntry> {
        self.interface.logs().into_iter().map(LogEntry::from).collect()
    }

    /// Register a listener called for every recorded API exchange.
    pub fn set_log_callback(&self, callback: Arc<dyn LogCallback>) {
        self.interface.subscribe_log(Arc::new(move |entry: &feline_core::api::log::LogEntry| {
            callback.on_log(LogEntry::from(entry.clone()));
        }));
    }

    /// Run the agent loop for one prompt: append the user's message, compact if
    /// the measured context crossed the preset's token threshold, stream the
    /// reply (with tool rounds), and persist.
    pub fn send_message(
        &self,
        chat_id: i64,
        workspace: String,
        prompt: String,
        callback: Arc<dyn TurnCallback>,
    ) -> Result<TurnOutcome, FfiError> {
        let outcome = self
            .interface
            .run_agent_loop(chat_id, workspace, prompt, sink(callback))
            .map_err(map_err)?;
        let thread_id = outcome.chat.id;
        let turns = self.interface.load_messages(thread_id).map_err(map_err)?;
        let usages = self.interface.load_usages(thread_id).map_err(map_err)?;
        Ok(TurnOutcome {
            chat: Chat::from_parts(outcome.chat, turns, usages),
            error: outcome.error,
            cancelled: outcome.cancelled,
            last_prompt: outcome.last_prompt,
            last_system: outcome.last_system,
            last_reasoning: outcome.last_reasoning,
        })
    }

    /// Fork a conversation before `turn_index` into a new persisted thread.
    pub fn branch_from(&self, chat_id: i64, turn_index: i64) -> Result<Option<Chat>, FfiError> {
        let Some(thread) = self.interface.branch_from(chat_id, turn_index).map_err(map_err)? else {
            return Ok(None);
        };
        self.chat_from_thread(thread).map(Some)
    }

    /// Replace one stored message's text without re-running its turn.
    pub fn update_message(&self, message_id: i64, content: String) -> Result<(), FfiError> {
        self.interface.update_message_content(message_id, &content).map_err(map_err)
    }

    /// Drop `message_id` and every later message of a thread.
    pub fn delete_messages_from(&self, chat_id: i64, message_id: i64) -> Result<(), FfiError> {
        self.interface.trim_messages_from(chat_id, message_id).map_err(map_err)
    }

    /// Run the given SQL against the app's database and return a plain-text
    /// report. This backs the settings page's debug terminal and the "delete all
    /// threads" action; the app never calls it on its own.
    pub fn db_terminal(&self, sql: String) -> String {
        self.interface.db_terminal(sql)
    }
}
