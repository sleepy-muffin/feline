//! Context budgeting: deciding when to compact, estimating how much input a
//! request carries, and refusing one that would exceed the preset's cap.

use serde_json::Value;

use crate::api::model::RequestItem;
use crate::utils::picture;
use crate::utils::text::estimate_tokens;

/// Whether the last measured context size reached the compaction threshold.
/// `0` (or less) disables the check, and an unknown size never triggers it.
pub fn compaction_due(context_tokens: Option<i64>, threshold: i64) -> bool {
    threshold > 0 && context_tokens.is_some_and(|usage| usage >= threshold)
}

/// Estimated input tokens for one request: instructions, every replayed item,
/// and the serialized tool definitions. The estimate mirrors the compaction
/// walk (roughly four ASCII characters per token), so exactness is not claimed.
pub fn estimate_input_tokens(
    instructions: Option<&str>,
    items: &[RequestItem],
    tools: &[Value],
) -> i64 {
    let mut total = instructions.map_or(0, estimate_tokens);
    for item in items {
        total += match item {
            RequestItem::Message { role, content, pictures } => {
                estimate_tokens(role)
                    + estimate_tokens(content)
                    + 4
                    + pictures
                        .iter()
                        .map(|picture| picture::estimated_tokens(picture.width, picture.height))
                        .sum::<i64>()
            }
            RequestItem::Reasoning { payload } => estimate_tokens(payload),
            RequestItem::ToolCall { call_id, name, arguments } => {
                estimate_tokens(call_id) + estimate_tokens(name) + estimate_tokens(arguments)
            }
            RequestItem::ToolResult { call_id, output } => {
                estimate_tokens(call_id) + estimate_tokens(output)
            }
        };
    }
    if !tools.is_empty() {
        if let Ok(json) = serde_json::to_string(tools) {
            total += estimate_tokens(&json);
        }
    }
    total
}

/// Refuse a request larger than the configured input limit. `limit <= 0`
/// disables the cap, so a preset can opt out.
pub fn check_input_limit(limit: i64, estimated_tokens: i64) -> anyhow::Result<()> {
    if limit > 0 && estimated_tokens > limit {
        anyhow::bail!(
            "Estimated input is {} tokens, over this preset's {} token limit.",
            crate::utils::text::group_digits(estimated_tokens),
            crate::utils::text::group_digits(limit)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_triggers_at_the_threshold() {
        assert!(!compaction_due(Some(99_999), 100_000));
        assert!(compaction_due(Some(100_000), 100_000));
        assert!(compaction_due(Some(120_000), 100_000));
        assert!(!compaction_due(None, 100_000));
        assert!(!compaction_due(Some(1_000_000), 0));
    }

    #[test]
    fn input_limit_refuses_only_oversized_requests() {
        assert!(check_input_limit(0, 1_000_000).is_ok(), "0 disables the cap");
        assert!(check_input_limit(128, 128).is_ok());
        let err = check_input_limit(128, 129).expect_err("over the cap").to_string();
        assert!(err.contains("129"), "mentions the estimate: {err}");
        assert!(err.contains("128"), "mentions the limit: {err}");
    }

    #[test]
    fn estimate_counts_instructions_and_items() {
        let items = vec![
            RequestItem::Message {
                role: "user".to_owned(),
                content: "x".repeat(40),
                pictures: Vec::new(),
            },
            RequestItem::ToolResult { call_id: "c".to_owned(), output: "y".repeat(40) },
        ];
        let estimate = estimate_input_tokens(Some(&"z".repeat(40)), &items, &[]);
        // 10 + (1 + 10 + 4) + (1 + 10)
        assert_eq!(estimate, 36);
    }

    #[test]
    fn estimate_counts_pictures_by_area() {
        let picture = crate::api::model::Picture {
            id: 0,
            message_id: 0,
            caption: String::new(),
            width: 400,
            height: 300,
            sha256: String::new(),
            data: Vec::new(),
        };
        let with_picture = vec![RequestItem::Message {
            role: "user".to_owned(),
            content: String::new(),
            pictures: vec![picture.clone()],
        }];
        let without = vec![RequestItem::message("user", "")];
        let extra = estimate_input_tokens(None, &with_picture, &[])
            - estimate_input_tokens(None, &without, &[]);
        assert_eq!(extra, picture::estimated_tokens(picture.width, picture.height));
        assert!(extra >= 120, "a picture never estimates as free");
    }
}
