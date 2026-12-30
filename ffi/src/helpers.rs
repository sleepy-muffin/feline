//! Pure helpers the UI asks core for: display values, turn projection, and
//! preset lookups. No persistence happens here.

use feline_core::api::interface as core;
use feline_core::api::model::{Preset, Rule as CoreRule, StoredMessage, Thread};

use crate::models::{ApiKind, Chat, ProviderPreset, RequestUsage, Rule, Turn};

fn message(turn: &Turn) -> StoredMessage {
    turn.clone().into()
}

#[uniffi::export]
pub fn estimate_tokens(text: String) -> i64 {
    core::estimate_tokens(&text)
}

#[uniffi::export]
pub fn needs_compaction(context_tokens: Option<i64>, threshold: i64) -> bool {
    core::compaction_due(context_tokens, threshold)
}

#[uniffi::export]
pub fn group_digits(value: i64) -> String {
    core::group_digits(value)
}

#[uniffi::export]
pub fn fresh_chat() -> Chat {
    Chat::from_parts(Thread::fresh(), Vec::new(), Vec::new())
}

#[uniffi::export]
pub fn display_title(chat: Chat) -> String {
    core::display_title(&chat.title)
}

#[uniffi::export]
pub fn prompt_name(chat: Chat) -> String {
    core::prompt_name(&chat.prompt_label)
}

#[uniffi::export]
pub fn answer_name(chat: Chat, manuscript: bool, playful: bool) -> String {
    core::answer_name(&chat.answer_label, manuscript, playful)
}

#[uniffi::export]
pub fn folding_target_number(chat: Chat, turn_id: i64) -> Option<i64> {
    let turn = chat.turns.iter().find(|turn| turn.id == turn_id)?;
    let turn_ids: Vec<i64> = chat.turns.iter().map(|turn| turn.id).collect();
    core::folding_target_number(&turn_ids, turn.folded_into)
}

#[uniffi::export]
pub fn live_summary(chat: Chat) -> Option<Turn> {
    chat.turns
        .iter()
        .rev()
        .find(|turn| {
            let message = message(turn);
            message.is_summary() && !message.is_folded()
        })
        .cloned()
}

#[uniffi::export]
pub fn active_summary_text(chat: Chat) -> String {
    live_summary(chat).map(|turn| turn.text).unwrap_or_default()
}

#[uniffi::export]
pub fn last_usage(chat: Chat) -> Option<RequestUsage> {
    chat.usages.last().cloned()
}

#[uniffi::export]
pub fn message_count(chat: Chat) -> i64 {
    chat.turns.len() as i64
}

#[uniffi::export]
pub fn none_summary_system() -> String {
    core::none_summary_system().to_owned()
}

#[uniffi::export]
pub fn default_preset() -> ProviderPreset {
    Preset::default().into()
}

#[uniffi::export]
pub fn fresh_rule(name: String) -> Rule {
    CoreRule::fresh(&name).into()
}

#[uniffi::export]
pub fn preset_index(presets: Vec<ProviderPreset>, id: String) -> Option<u32> {
    let presets: Vec<Preset> = presets.into_iter().map(Into::into).collect();
    core::preset_index(&presets, &id).and_then(|index| u32::try_from(index).ok())
}

#[uniffi::export]
pub fn effective_preset(
    chat: Chat,
    presets: Vec<ProviderPreset>,
    active: u32,
) -> Option<ProviderPreset> {
    let presets: Vec<Preset> = presets.into_iter().map(Into::into).collect();
    core::effective_preset(&chat.preset_id, &presets, active as usize)
        .cloned()
        .map(ProviderPreset::from)
}

#[uniffi::export]
pub fn api_kind_label(api: ApiKind) -> String {
    match api {
        ApiKind::Responses => "Responses".to_owned(),
        ApiKind::ChatCompletions => "Chat Completions".to_owned(),
    }
}
