//! `request_auditor` — a mock LLM server that audits prompt-prefix stability.
//!
//! It speaks the OpenAI Responses API (`POST /v1/responses`) and compares each
//! incoming prompt with the previous one, reporting whether the shared prefix
//! is large and stable enough for a prompt cache to hold.
//!
//! Extra endpoints:
//!   GET  /audit        — recent audit records
//!   POST /audit/reset  — forget history and the previous prompt
//!   GET  /health       — liveness

mod audit;
mod responses;
mod streaming;
mod util;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{KeepAlive, Sse},
    },
    routing::{get, post},
};
use clap::Parser;
use serde_json::json;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use audit::{Auditor, CACHE_BLOCK, CACHE_MIN_TOKENS, PromptSnapshot};
use responses::{ResponsesRequest, build_response, flatten_prompt};

#[derive(Parser, Debug)]
#[command(version, about = "Mock LLM server that audits prompt-prefix stability")]
struct Args {
    /// Address to bind. Use `127.0.0.1` to keep it local-only.
    #[arg(long, default_value = "0.0.0.0")]
    host: String,

    /// Port to listen on.
    #[arg(short, long, default_value_t = 8787)]
    port: u16,

    /// How many audit records to keep for `/audit`.
    #[arg(long, default_value_t = audit::DEFAULT_HISTORY)]
    history: usize,

    /// Print one audit line per request to stdout (same fields the `/audit`
    /// endpoint reports).
    #[arg(long)]
    audit_stdout: bool,
}

#[derive(Clone)]
struct AppState {
    auditor: Arc<Mutex<Auditor>>,
    audit_stdout: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let audit_stdout = args.audit_stdout;
    let state =
        AppState { auditor: Arc::new(Mutex::new(Auditor::new(args.history))), audit_stdout };

    let app = Router::new()
        .route("/v1/responses", post(responses_handler))
        .route("/audit", get(audit_handler))
        .route("/audit/reset", post(audit_reset_handler))
        .route("/health", get(health_handler))
        .with_state(state);

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async move {
        let addr = format!("{}:{}", args.host, args.port);
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        println!("🌸 request_auditor listening on http://{addr}");
        println!("   Responses API: POST http://{addr}/v1/responses");
        if audit_stdout {
            println!("   audit lines: on (one line per request on stdout)");
        }
        axum::serve(listener, app).await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

async fn responses_handler(
    State(state): State<AppState>,
    Json(req): Json<ResponsesRequest>,
) -> Response {
    let model = req.model_name().to_string();
    let prompt = flatten_prompt(&req);
    let snapshot = PromptSnapshot::from_text(prompt);
    let prompt_tokens = snapshot.token_count();

    let audit = {
        let mut guard = state.auditor.lock().unwrap_or_else(|e| e.into_inner());
        guard.observe(&model, snapshot)
    };

    if state.audit_stdout {
        println!("🐾 [{model}] {}", audit.summary_line());
    }

    let text = format!(
        "mock response from request_auditor 🐾 — prompt {} tokens; ~{} cacheable in {}-token blocks; stable prefix = {}",
        prompt_tokens, audit.cached_tokens, CACHE_BLOCK, audit.stable
    );

    if req.stream {
        let events = streaming::stream_events(&model, &audit, prompt_tokens, &text);
        let stream = futures_util::stream::unfold(events, |mut events| async move {
            if events.is_empty() {
                return None;
            }
            let event = events.remove(0);
            tokio::time::sleep(Duration::from_millis(2)).await;
            Some((Ok::<_, Infallible>(event), events))
        });
        return Sse::new(stream).keep_alive(KeepAlive::default()).into_response();
    }

    (StatusCode::OK, Json(build_response(&model, &audit, prompt_tokens, &text))).into_response()
}

async fn audit_handler(State(state): State<AppState>) -> Response {
    let guard = state.auditor.lock().unwrap_or_else(|e| e.into_inner());
    let records = guard.history();
    Json(json!({
        "cache_block": CACHE_BLOCK,
        "cache_min_tokens": CACHE_MIN_TOKENS,
        "count": records.len(),
        "records": records,
    }))
    .into_response()
}

async fn audit_reset_handler(State(state): State<AppState>) -> Response {
    let mut guard = state.auditor.lock().unwrap_or_else(|e| e.into_inner());
    guard.reset();
    Json(json!({ "status": "reset" })).into_response()
}

async fn health_handler() -> Response {
    Json(json!({
        "status": "ok",
        "name": "request_auditor",
        "apis": ["responses"],
    }))
    .into_response()
}
