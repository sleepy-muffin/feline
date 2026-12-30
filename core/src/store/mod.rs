//! Persistent storage: configuration (`feline.json`), conversation models, and
//! the SQLite schema, migrations, and thread access.

pub mod chat;
pub mod config;
pub mod db;

pub(crate) use db::{
    KIND_ASSISTANT, KIND_REASONING, KIND_SUMMARY, KIND_TOOL_CALL, KIND_TOOL_RESULT, KIND_USER,
};
