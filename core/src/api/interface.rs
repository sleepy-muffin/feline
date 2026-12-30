//! The public façade the front ends drive: one open database, one config path,
//! and blocking entry points onto the turn pipeline.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, anyhow};

use crate::api::log::{LogEntry, LogListener};
use crate::api::model::{
    BrowserHost, CONFIG_PATH, Config, Picture, Preset, Profile, RequestUsage, Rule, StoredMessage,
    Thread, TurnOutcome, TurnSink,
};
use crate::client::turn;
use crate::store::db::{self, Db};
use crate::store::{
    KIND_REASONING, KIND_TOOL_CALL, KIND_TOOL_RESULT, chat as chat_view, config as config_view,
};
use crate::utils::{context, text};

/// The app's shared state as the front end sees it.
pub struct Interface {
    db: Db,
    config_path: String,
    /// `None` until a front end attaches its embedded browser; the `browser`
    /// tool is offered only when this is `Some`.
    browser: Option<Arc<dyn BrowserHost>>,
}

impl Interface {
    /// Open `feline.db` in the working directory and read the settings path from
    /// the default [`CONFIG_PATH`].
    pub fn new() -> anyhow::Result<Self> {
        Self::open("feline.db", CONFIG_PATH)
    }

    /// Open an arbitrary database and settings file. Front ends that keep both
    /// outside the working directory (Android's `filesDir`) use this instead of
    /// [`Self::new`].
    pub fn open(db_path: &str, config_path: &str) -> anyhow::Result<Self> {
        let db = Db::open(db_path).with_context(|| format!("open {db_path}"))?;
        Ok(Self { db, config_path: config_path.to_owned(), browser: None })
    }

    /// Attach the front end's embedded browser. Without it the `browser` tool is
    /// never offered, and `web_search` reports that this build has no route to an
    /// engine rather than scraping a feed.
    pub fn with_browser(mut self, browser: Arc<dyn BrowserHost>) -> Self {
        self.browser = Some(browser);
        self
    }

    pub fn load_threads(&self) -> anyhow::Result<Vec<Thread>> {
        let db = &self.db;
        db.load_threads().map_err(Into::into)
    }

    pub fn load_thread(&self, thread_id: i64) -> anyhow::Result<Option<Thread>> {
        let db = &self.db;
        db.load_thread(thread_id).map_err(Into::into)
    }

    pub fn load_messages(&self, thread_id: i64) -> anyhow::Result<Vec<StoredMessage>> {
        let db = &self.db;
        db.load_messages(thread_id).map_err(Into::into)
    }

    pub fn load_usages(&self, thread_id: i64) -> anyhow::Result<Vec<RequestUsage>> {
        let db = &self.db;
        db.load_usages(thread_id).map_err(Into::into)
    }

    pub fn load_pictures(&self, thread_id: i64) -> anyhow::Result<Vec<Picture>> {
        let db = &self.db;
        db.pictures(thread_id).map_err(Into::into)
    }

    /// Save a thread's metadata (never its transcript or usage).
    #[allow(clippy::too_many_arguments)]
    pub fn save_thread_meta(
        &self,
        thread_id: i64,
        title: String,
        preset_id: String,
        profile: Profile,
        rule_ids: Vec<String>,
        pending_prompt: String,
        instructions: String,
        summary_instructions: String,
        prompt_label: String,
        answer_label: String,
        max_words: i64,
        max_paragraphs: i64,
        pinned: bool,
        project_id: i64,
    ) -> anyhow::Result<()> {
        let db = &self.db;
        let mut thread = match db.load_thread(thread_id)? {
            Some(thread) => thread,
            None => Thread {
                id: thread_id,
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
                pinned: false,
                project_id: 0,
                last_at: None,
            },
        };
        thread.title = title;
        thread.preset_id = preset_id;
        thread.profile = profile;
        thread.rule_ids = rule_ids;
        thread.pending_prompt = pending_prompt;
        thread.instructions = instructions;
        thread.summary_instructions = summary_instructions;
        thread.prompt_label = prompt_label;
        thread.answer_label = answer_label;
        thread.max_words = max_words;
        thread.max_paragraphs = max_paragraphs;
        thread.pinned = pinned;
        thread.project_id = project_id;
        db.save_thread(&thread)?;
        Ok(())
    }

    pub fn delete_thread(&self, chat_id: i64) -> anyhow::Result<()> {
        let db = &self.db;
        db.delete_thread(chat_id)?;
        Ok(())
    }

    /// Remove every thread, its messages and the recorded usage in one go. Provider
    /// presets and rule presets are kept. This backs the settings page's "delete all
    /// threads" button, which used to run the three statements through the debug
    /// terminal instead.
    pub fn delete_all_threads(&self) -> anyhow::Result<()> {
        let db = &self.db;
        db.delete_all_threads()?;
        Ok(())
    }

    /// Write a copy of the live database to `path`, which must not exist yet. The
    /// copy is taken with `VACUUM INTO`, so it is one consistent file even while a
    /// turn is writing -- this backs the settings page's export button, which hands
    /// the snapshot to the user. An existing file is refused rather than replaced:
    /// the path comes from the host, and core does not delete files it did not
    /// create.
    pub fn export_database(&self, path: &str) -> anyhow::Result<()> {
        self.db.export_to(path).with_context(|| format!("export {path}"))?;
        Ok(())
    }

    pub fn create_thread(&self, title: &str) -> anyhow::Result<i64> {
        let db = &self.db;
        db.create_thread(title, "").map_err(Into::into)
    }

    /// Every project, ordered by latest activity.
    pub fn load_projects(&self) -> anyhow::Result<Vec<crate::api::model::Project>> {
        let db = &self.db;
        db.projects().map_err(Into::into)
    }

    pub fn create_project(&self, name: &str) -> anyhow::Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("a project needs a name");
        }
        let db = &self.db;
        db.create_project(name).map_err(Into::into)
    }

    pub fn rename_project(&self, project_id: i64, name: &str) -> anyhow::Result<()> {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("a project needs a name");
        }
        let db = &self.db;
        db.rename_project(project_id, name)?;
        Ok(())
    }

    pub fn delete_project(&self, project_id: i64) -> anyhow::Result<()> {
        let db = &self.db;
        db.delete_project(project_id)?;
        Ok(())
    }

    /// Move a thread into a project; `0` removes it from any project.
    pub fn set_thread_project(&self, thread_id: i64, project_id: i64) -> anyhow::Result<()> {
        let db = &self.db;
        if project_id != 0 && !db.projects()?.iter().any(|project| project.id == project_id) {
            anyhow::bail!("no project {project_id}");
        }
        db.set_thread_project(thread_id, project_id)?;
        Ok(())
    }

    pub fn set_thread_rules(&self, thread_id: i64, rule_ids: &[String]) -> anyhow::Result<()> {
        let db = &self.db;
        db.set_thread_rules(thread_id, rule_ids)?;
        Ok(())
    }

    pub fn set_thread_selection(
        &self,
        thread_id: i64,
        preset: &str,
        profile: &str,
    ) -> anyhow::Result<()> {
        let db = &self.db;
        db.set_thread_selection(thread_id, preset, profile)?;
        Ok(())
    }

    pub fn set_thread_pinned(&self, thread_id: i64, pinned: bool) -> anyhow::Result<()> {
        let db = &self.db;
        db.set_thread_pinned(thread_id, pinned)?;
        Ok(())
    }

    pub fn rename_thread(&self, thread_id: i64, title: &str) -> anyhow::Result<()> {
        let db = &self.db;
        db.rename_thread(thread_id, title)?;
        Ok(())
    }

    pub fn close_dangling_tools(&self, thread_id: i64) -> anyhow::Result<()> {
        let db = &self.db;
        db.close_dangling_tools(thread_id)?;
        Ok(())
    }

    pub fn load_rules(&self) -> anyhow::Result<Vec<Rule>> {
        let db = &self.db;
        db.rules().map_err(Into::into)
    }

    pub fn load_presets(&self) -> anyhow::Result<Vec<Preset>> {
        let db = &self.db;
        db.presets().map_err(Into::into)
    }

    pub fn save_rule(&self, rule: Rule) -> anyhow::Result<()> {
        let db = &self.db;
        db.set_rule(&rule)?;
        Ok(())
    }

    pub fn save_preset(&self, preset: Preset) -> anyhow::Result<()> {
        let db = &self.db;
        db.set_preset(&preset)?;
        Ok(())
    }

    /// Zero-based index of the app's active provider preset.
    pub fn load_active_preset(&self) -> u32 {
        Config::load_from(&self.config_path).active as u32
    }

    pub fn change_active_preset_index(&self, active: u32) {
        let mut config = Config::load_from(&self.config_path);
        config.active = active as usize;
        config.save_to(&self.config_path);
    }

    /// Append the user's message, compact if the measured context crossed the
    /// preset's token threshold before each step, stream the reply (with tool
    /// rounds), and persist.
    ///
    /// No database lock is held across the turn: every `Db` call holds the one
    /// connection for that call alone, so a front end may run this method on
    /// several threads at once and read the store while a reply streams.
    /// Callers keep one active turn per thread; two turns writing one
    /// transcript would interleave its rows.
    pub fn run_agent_loop(
        &self,
        thread_id: i64,
        workspace: String,
        prompt: String,
        callback: Arc<dyn TurnSink>,
    ) -> anyhow::Result<TurnOutcome> {
        let config = Config::load_from(&self.config_path);
        let active = config.active;
        let shared_directories = config.shared_directories;
        let db = &self.db;
        let mut thread =
            db.load_thread(thread_id)?.ok_or_else(|| anyhow!("The thread is missing."))?;
        let presets = db.presets()?;
        let profile = thread.profile;
        let outcome = runtime().block_on(turn::send_message(
            db,
            &mut thread,
            &presets,
            active,
            profile,
            &shared_directories,
            Path::new(&workspace),
            &prompt,
            self.browser.clone(),
            callback.as_ref(),
        ))?;
        Ok(outcome)
    }

    /// Replace one stored message's text without re-running its turn.
    pub fn update_message_content(&self, message_id: i64, content: &str) -> anyhow::Result<()> {
        let db = &self.db;
        db.update_message_content(message_id, content)?;
        Ok(())
    }

    /// Drop `message_id` and every later message of a thread.
    pub fn trim_messages_from(&self, thread_id: i64, message_id: i64) -> anyhow::Result<()> {
        let db = &self.db;
        db.trim_messages_from(thread_id, message_id)?;
        Ok(())
    }

    /// Fork a thread before `turn_index` into a new thread, remapping message ids
    /// and fold targets. Returns the new thread's metadata. An index past the last
    /// message is refused, but `turns.len()` itself is accepted: that copies the whole
    /// thread, which is how a branch that keeps its last reply is made.
    pub fn branch_from(&self, thread_id: i64, turn_index: i64) -> anyhow::Result<Option<Thread>> {
        let db = &self.db;
        let Some(thread) = db.load_thread(thread_id)? else {
            return Ok(None);
        };
        let Ok(index) = usize::try_from(turn_index) else {
            return Ok(None);
        };
        let turns = db.load_messages(thread_id)?;
        if index > turns.len() {
            return Ok(None);
        }
        let usages = db.load_usages(thread_id)?;
        let branch = chat_view::fork_thread(&thread);
        db.save_thread(&branch)?;
        let mut id_map = std::collections::HashMap::new();
        for turn in &turns[..index] {
            let new_id = if turn.kind == KIND_REASONING {
                db.add_reasoning(branch.id, &turn.content, turn.reasoning_payload.as_deref())?
            } else if turn.kind == KIND_TOOL_CALL {
                db.add_tool_call(
                    branch.id,
                    turn.tool_call_id.as_deref().unwrap_or(""),
                    turn.tool_name.as_deref().unwrap_or(""),
                    &turn.content,
                )?
            } else if turn.kind == KIND_TOOL_RESULT {
                db.add_tool_result(
                    branch.id,
                    turn.tool_call_id.as_deref().unwrap_or(""),
                    turn.tool_name.as_deref().unwrap_or(""),
                    &turn.content,
                )?
            } else {
                db.add_message(branch.id, turn.kind, &turn.content)?
            };
            id_map.insert(turn.id, new_id);
        }
        for turn in &turns[..index] {
            if let Some(target) = turn.folded_into
                && let (Some(&new_id), Some(&new_target)) =
                    (id_map.get(&turn.id), id_map.get(&target))
            {
                db.compact_messages(&[new_id], new_target)?;
            }
        }
        for usage in &usages {
            if let Some(&new_user) = id_map.get(&usage.user_message_id) {
                let ids: Vec<i64> =
                    usage.message_ids.iter().filter_map(|id| id_map.get(id).copied()).collect();
                db.add_usage(new_user, usage.input_tokens, usage.output_tokens, &ids)?;
            }
        }
        Ok(Some(branch))
    }

    /// The newest non-summarizer request's raw usage for a thread, straight from
    /// the database.
    pub fn query_last_usage_for_thread(
        &self,
        thread_id: i64,
    ) -> anyhow::Result<Option<(i64, i64)>> {
        let db = &self.db;
        db.latest_usage(thread_id).map_err(Into::into)
    }

    /// Every recorded API exchange, oldest first.
    pub fn logs(&self) -> Vec<LogEntry> {
        crate::api::log::entries()
    }

    /// Register a listener called for every recorded API exchange.
    pub fn subscribe_log(&self, listener: LogListener) {
        crate::api::log::subscribe(listener);
    }

    /// This function is prepared for the users to **DEBUG** the program,
    /// our program must not call it automatically. It runs `sql` against the app's
    /// database and returns a plain-text report; errors are reported as text.
    pub fn db_terminal(&self, sql: String) -> String {
        let db = &self.db;
        match db.run_sql(&sql) {
            Ok(report) => report,
            Err(err) => format!("error: {err:#}"),
        }
    }
}

// --- Read-only helpers the front ends ask the core for. ---

/// Check a database file that the user chose to import, without adopting it.
/// Returns a one-line summary (threads, messages, schema) for the confirmation
/// dialog; the error says why the file was refused.
pub fn inspect_database(path: &str) -> anyhow::Result<String> {
    db::inspect_database(path)
}

/// The title a thread is displayed under (`Untitled` when blank).
pub fn display_title(title: &str) -> String {
    chat_view::display_title(title)
}

/// The speaker label for the user's side of the transcript.
pub fn prompt_name(label: &str) -> String {
    chat_view::prompt_name(label)
}

/// The speaker label for the assistant's side of the transcript.
pub fn answer_name(label: &str, manuscript: bool, playful: bool) -> String {
    chat_view::answer_name(label, manuscript, playful)
}

/// The 1-based display number of the summary a turn was folded into, if any.
pub fn folding_target_number(turn_ids: &[i64], folded_into: Option<i64>) -> Option<i64> {
    chat_view::folding_target_in(turn_ids, folded_into)
}

/// The fallback summarizer instructions.
pub fn none_summary_system() -> &'static str {
    chat_view::NONE_SUMMARY_SYSTEM
}

/// Index of the preset with the given id.
pub fn preset_index(presets: &[Preset], id: &str) -> Option<usize> {
    config_view::preset_index(presets, id)
}

/// The preset a thread talks through: its own id, else the active index.
pub fn effective_preset<'a>(
    preset_id: &str,
    presets: &'a [Preset],
    active: usize,
) -> Option<&'a Preset> {
    turn::effective_preset(preset_id, presets, active)
}

/// Cheap token estimate for a piece of text.
pub fn estimate_tokens(content: &str) -> i64 {
    text::estimate_tokens(content)
}

/// Whether a measured context has crossed the preset's compaction threshold.
pub fn compaction_due(context_tokens: Option<i64>, threshold: i64) -> bool {
    context::compaction_due(context_tokens, threshold)
}

/// Format an integer with thousands separators.
pub fn group_digits(value: i64) -> String {
    text::group_digits(value)
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .thread_name("feline-core")
            .build()
            .expect("build the feline-core tokio runtime")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{KIND_ASSISTANT, KIND_TOOL_RESULT, KIND_USER};

    fn derivative(message_id: i64, caption: &str) -> Picture {
        let source = image::RgbaImage::from_pixel(400, 300, image::Rgba([201, 129, 172, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(source)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode png");
        let normalised = crate::utils::picture::normalise(&png, None, caption).expect("normalise");
        Picture {
            id: 0,
            message_id,
            caption: caption.to_owned(),
            width: normalised.width,
            height: normalised.height,
            sha256: normalised.sha256,
            data: normalised.data,
        }
    }

    #[test]
    fn pictures_are_loaded_per_thread_in_insertion_order() {
        let interface = Interface::open(":memory:", "unused.json").expect("open interface");
        let first = interface.db.create_thread("first", "high").expect("first thread");
        let second = interface.db.create_thread("second", "high").expect("second thread");
        let first_message =
            interface.db.add_message(first, KIND_USER, "look").expect("first message");
        let second_message =
            interface.db.add_message(second, KIND_TOOL_RESULT, "look").expect("second message");
        interface
            .db
            .add_picture(first, first_message, &derivative(first_message, "one.png"))
            .expect("first picture");
        interface
            .db
            .add_picture(first, first_message, &derivative(first_message, "two.png"))
            .expect("second picture");
        interface
            .db
            .add_picture(second, second_message, &derivative(second_message, "three.png"))
            .expect("other thread's picture");

        let pictures = interface.load_pictures(first).expect("pictures");
        assert_eq!(
            pictures.iter().map(|picture| picture.caption.as_str()).collect::<Vec<_>>(),
            ["one.png", "two.png"],
            "oldest first and only this thread's pixels"
        );
        assert_eq!(pictures[0].message_id, first_message);
        assert_eq!((pictures[0].width, pictures[0].height), (400, 300));
        assert_eq!(interface.load_pictures(second).expect("second thread").len(), 1);
    }

    #[test]
    fn a_branch_may_copy_the_whole_thread() {
        let interface = Interface::open(":memory:", "unused.json").expect("open interface");
        let thread = interface.db.create_thread("tale", "high").expect("thread");
        interface.db.add_message(thread, KIND_USER, "once").expect("prompt");
        interface.db.add_message(thread, KIND_ASSISTANT, "upon").expect("answer");

        let branch = interface
            .branch_from(thread, 2)
            .expect("branch")
            .expect("a branch may end after the last message");
        let messages = interface.db.load_messages(branch.id).expect("messages");
        assert_eq!(
            messages.iter().map(|message| message.content.as_str()).collect::<Vec<_>>(),
            ["once", "upon"],
            "the reply stays in the branch"
        );
    }
}
