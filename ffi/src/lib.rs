//! UniFFI boundary over `feline-core` for the Android client.
//!
//! Nothing here owns logic: each export is a thin shim onto the core crate so the
//! Kotlin side calls the same code as the egui front end.

uniffi::setup_scaffolding!();

mod error;
mod helpers;
mod models;
mod store;

pub use error::FfiError;
pub use helpers::*;
pub use models::*;
pub use store::{BrowserCallback, FelineStore, TurnCallback};
