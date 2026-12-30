//! Typed values crossing the UniFFI boundary, mirroring the core models.

use feline_core::api::log::LogEntry as CoreLogEntry;
use feline_core::api::model::{
    ApiKind as CoreApiKind, Picture as CorePicture, Preset, Profile as CoreProfile,
    Project as CoreProject, RequestUsage as CoreRequestUsage, Rule as CoreRule, StoredMessage,
    Thread,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ApiKind {
    Responses,
    ChatCompletions,
}

/// What tools a thread may use, mirroring core's `Profile`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Profile {
    Automatic,
    Minimal,
    Restricted,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RequestUsage {
    pub user_message_id: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub message_ids: Vec<i64>,
}

/// One stored picture as the UI sees it. Loaded on demand per chat instead of riding
/// in `Chat`, whose fields travel back into Rust on every save and send.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Picture {
    pub id: i64,
    /// The message that produced it: a user prompt or a tool result.
    pub message_id: i64,
    pub caption: String,
    pub width: u32,
    pub height: u32,
    /// The stored JPEG derivative, exactly the bytes a replay sends.
    pub data: Vec<u8>,
}

/// One recorded API exchange, as the request viewer sees it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct LogEntry {
    pub at: i64,
    pub title: String,
    pub status: String,
    pub request: String,
    pub response: String,
}

/// One stored message as the UI sees it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Turn {
    pub id: i64,
    pub kind: i64,
    pub text: String,
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
    pub reasoning_payload: Option<String>,
    pub made_at: String,
    pub folded_into: Option<i64>,
}

/// A full conversation.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    pub turns: Vec<Turn>,
    pub pending_prompt: String,
    pub instructions: String,
    pub usages: Vec<RequestUsage>,
    pub summary_instructions: String,
    pub prompt_label: String,
    pub answer_label: String,
    pub max_words: i64,
    pub max_paragraphs: i64,
    pub rule_ids: Vec<String>,
    pub preset_id: String,
    pub profile: Profile,
    /// The project grouping this chat; `0` means no project.
    pub project_id: i64,
    pub pinned: bool,
    pub last_at: Option<i64>,
}

impl Chat {
    /// Assemble the UI-facing conversation from core's metadata-only thread and
    /// its separately loaded transcript and usage.
    pub fn from_parts(
        thread: Thread,
        turns: Vec<StoredMessage>,
        usages: Vec<CoreRequestUsage>,
    ) -> Self {
        Self {
            id: thread.id,
            title: thread.title,
            turns: turns.into_iter().map(Turn::from).collect(),
            pending_prompt: thread.pending_prompt,
            instructions: thread.instructions,
            usages: usages.into_iter().map(RequestUsage::from).collect(),
            summary_instructions: thread.summary_instructions,
            prompt_label: thread.prompt_label,
            answer_label: thread.answer_label,
            max_words: thread.max_words,
            max_paragraphs: thread.max_paragraphs,
            rule_ids: thread.rule_ids,
            preset_id: thread.preset_id,
            profile: thread.profile.into(),
            project_id: thread.project_id,
            pinned: thread.pinned,
            last_at: thread.last_at,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ProviderPreset {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub accept_invalid_certs: bool,
    pub api: ApiKind,
    pub model: String,
    pub effort: String,
    pub max_input_tokens: i64,
    pub auto_compact_threshold: i64,
    pub auto_compact_preserve: i64,
    pub auto_compact_budget: i64,
    pub response_budget: i64,
    pub retry_times: u32,
    pub retry_interval: f32,
    pub auto_compact_reasoning_effort: String,
    pub request_timeout: i64,
    /// The preset's model can read pictures: enables `view_picture` and sends image
    /// parts in requests.
    pub supports_vision: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub content: String,
}

/// One user-created folder grouping chats.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Project {
    pub id: i64,
    pub name: String,
    /// Latest message time inside the project, epoch seconds; `None` while it is empty.
    pub last_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TurnOutcome {
    pub chat: Chat,
    pub error: Option<String>,
    pub cancelled: bool,
    pub last_prompt: String,
    pub last_system: String,
    pub last_reasoning: String,
}

impl From<CorePicture> for Picture {
    fn from(picture: CorePicture) -> Self {
        Self {
            id: picture.id,
            message_id: picture.message_id,
            caption: picture.caption,
            width: picture.width,
            height: picture.height,
            data: picture.data,
        }
    }
}

impl From<StoredMessage> for Turn {
    fn from(message: StoredMessage) -> Self {
        Self {
            id: message.id,
            kind: message.kind,
            text: message.content,
            tool_call_id: message.tool_call_id,
            tool_name: message.tool_name,
            reasoning_payload: message.reasoning_payload,
            made_at: message.made_at,
            folded_into: message.folded_into,
        }
    }
}

impl From<Turn> for StoredMessage {
    fn from(turn: Turn) -> Self {
        Self {
            id: turn.id,
            kind: turn.kind,
            content: turn.text,
            tool_call_id: turn.tool_call_id,
            tool_name: turn.tool_name,
            reasoning_payload: turn.reasoning_payload,
            made_at: turn.made_at,
            folded_into: turn.folded_into,
        }
    }
}

impl From<CoreRequestUsage> for RequestUsage {
    fn from(usage: CoreRequestUsage) -> Self {
        Self {
            user_message_id: usage.user_message_id,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            message_ids: usage.message_ids,
        }
    }
}

impl From<RequestUsage> for CoreRequestUsage {
    fn from(usage: RequestUsage) -> Self {
        Self {
            user_message_id: usage.user_message_id,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            message_ids: usage.message_ids,
        }
    }
}

impl From<CoreApiKind> for ApiKind {
    fn from(api: CoreApiKind) -> Self {
        match api {
            CoreApiKind::Responses => ApiKind::Responses,
            CoreApiKind::ChatCompletions => ApiKind::ChatCompletions,
        }
    }
}

impl From<ApiKind> for CoreApiKind {
    fn from(api: ApiKind) -> Self {
        match api {
            ApiKind::Responses => CoreApiKind::Responses,
            ApiKind::ChatCompletions => CoreApiKind::ChatCompletions,
        }
    }
}

impl From<CoreProfile> for Profile {
    fn from(profile: CoreProfile) -> Self {
        match profile {
            CoreProfile::Automatic => Profile::Automatic,
            CoreProfile::Minimal => Profile::Minimal,
            CoreProfile::Restricted => Profile::Restricted,
        }
    }
}

impl From<Profile> for CoreProfile {
    fn from(profile: Profile) -> Self {
        match profile {
            Profile::Automatic => CoreProfile::Automatic,
            Profile::Minimal => CoreProfile::Minimal,
            Profile::Restricted => CoreProfile::Restricted,
        }
    }
}

impl From<Preset> for ProviderPreset {
    fn from(preset: Preset) -> Self {
        Self {
            id: preset.id,
            name: preset.name,
            base_url: preset.base_url,
            api_key: preset.api_key,
            accept_invalid_certs: preset.accept_invalid_certs,
            api: preset.api.into(),
            model: preset.model,
            effort: preset.effort,
            max_input_tokens: preset.max_input_tokens,
            auto_compact_threshold: preset.auto_compact_threshold,
            auto_compact_preserve: preset.auto_compact_preserve,
            auto_compact_budget: preset.auto_compact_budget,
            response_budget: preset.response_budget,
            retry_times: preset.retry_times,
            retry_interval: preset.retry_interval,
            auto_compact_reasoning_effort: preset.auto_compact_reasoning_effort,
            request_timeout: preset.request_timeout,
            supports_vision: preset.supports_vision,
        }
    }
}

impl From<ProviderPreset> for Preset {
    fn from(preset: ProviderPreset) -> Self {
        Self {
            id: preset.id,
            name: preset.name,
            base_url: preset.base_url,
            api_key: preset.api_key,
            accept_invalid_certs: preset.accept_invalid_certs,
            api: preset.api.into(),
            model: preset.model,
            effort: preset.effort,
            max_input_tokens: preset.max_input_tokens,
            auto_compact_threshold: preset.auto_compact_threshold,
            auto_compact_preserve: preset.auto_compact_preserve,
            auto_compact_budget: preset.auto_compact_budget,
            response_budget: preset.response_budget,
            retry_times: preset.retry_times,
            retry_interval: preset.retry_interval,
            auto_compact_reasoning_effort: preset.auto_compact_reasoning_effort,
            request_timeout: preset.request_timeout,
            supports_vision: preset.supports_vision,
        }
    }
}

impl From<CoreRule> for Rule {
    fn from(rule: CoreRule) -> Self {
        Self { id: rule.id, name: rule.name, content: rule.content }
    }
}

impl From<CoreProject> for Project {
    fn from(project: CoreProject) -> Self {
        Self { id: project.id, name: project.name, last_at: project.last_at }
    }
}

impl From<Rule> for CoreRule {
    fn from(rule: Rule) -> Self {
        Self { id: rule.id, name: rule.name, content: rule.content }
    }
}

impl From<CoreLogEntry> for LogEntry {
    fn from(entry: CoreLogEntry) -> Self {
        Self {
            at: entry.at,
            title: entry.title,
            status: entry.status,
            request: entry.request,
            response: entry.response,
        }
    }
}
