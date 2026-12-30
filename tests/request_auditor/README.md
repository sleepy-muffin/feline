# request_auditor

A mock LLM server that watches whether requests to it keep a **stable prefix**,
so a prompt cache can actually hold.

It implements the OpenAI **Responses API** first.

## Why

Prompt caching only pays off when consecutive requests share a long, unchanged
prefix. Clients that shuffle system prompts, reorder message arrays, or switch
`input` from a string to a message array silently break the cache. This server
compares each prompt with the previous one, token by token, and tells you where
the prefix died.

## Endpoints

| Method | Path           | Purpose                                    |
| ------ | -------------- | ------------------------------------------ |
| POST   | `/v1/responses` | OpenAI Responses API (streaming + non-streaming) |
| GET    | `/audit`        | Recent audit records                       |
| POST   | `/audit/reset`  | Forget the previous prompt and history     |
| GET    | `/health`       | Liveness                                   |

The `usage.input_tokens_details.cached_tokens` field is filled from the audit, so
a client sees the same accounting it would get from a caching provider. An extra
top-level `"audit"` object carries the full verdict on non-streaming responses.

### Streaming

When the request sets `"stream": true`, the server returns SSE
(`text/event-stream`) with the official event sequence: `response.created`,
`response.in_progress`, `response.output_item.added`,
`response.content_part.added`, `response.output_text.delta` (one per 24-char
chunk), `response.output_text.done`, `response.content_part.done`,
`response.output_item.done`, and `response.completed` (carrying `usage`). Every
event shares the same `id`/`item_id` and increments `sequence_number`, and the
stream ends with a `data: [DONE]` terminator.

## Run

```sh
cargo run --release -- --port 8787
```

Add `--audit-stdout` to print one audit line per request directly to the
terminal instead of polling `GET /audit`:

```sh
cargo run --release -- --port 8787 --audit-stdout
# 🐾 [mock-model] first request — nothing to compare, no cache to hold yet | tokens: 0 -> 5 | cached: 0
```

The line carries the same fields the `/audit` records expose: the verdict
`note`, `previous_tokens -> current_tokens`, and `cached_tokens`. Redirecting
stdout to a file (e.g. `> /tmp/request_auditor.log`) keeps the same content
readable with `cat`.

```sh
curl -s -H 'content-type: application/json' \
  -d '{"model":"mock","input":"hello"}' \
  http://127.0.0.1:8787/v1/responses
```

## Verdict fields

- `stable` — reusable prefix reaches the 1024-token cache threshold (in 128-token blocks).
- `exact_match` — prompt is identical to the previous request.
- `append_only` — previous prompt is a prefix of the current one.
- `common_prefix_tokens` — shared tokens from the start.
- `diverged_at_token` / `divergence` — where and what changed.
- `note` — plain-language verdict.

Tokenization is deliberately approximate (words, CJK characters and punctuation),
because only *relative* prefix length matters here.
