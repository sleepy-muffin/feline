//! Non-UI logic: the API client, configuration, storage, and the small text and
//! time helpers they share. Everything the interface drives lives here, apart
//! from the drawing code in the front end.
//!
//! Three private directories group the files:
//! - `api` — provider requests and streaming, the exchange log, and the public
//!   [`client`] façade
//! - `store` — configuration (`feline.json`), conversation models, and the
//!   SQLite schema, migrations, and thread access
//! - `utils` — prompt projections, tools, the turn pipeline, context budgeting,
//!   editing/folding/queue state, text, and time

pub mod api;
mod client;
mod store;
mod utils;

// `client.rs` is the only public surface; configuration and the storage/helper
// modules are delegated through it.

// Crate-internal aliases keep the historical module paths working inside core
// without exposing the private directories.
pub(crate) use store::chat;
pub(crate) use utils::{context, tools};
