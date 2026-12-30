//! Text helpers shared across the app.

/// Cheap token estimate, matching `local_notebook`'s `str::estimate_tokens`:
/// one token per four ASCII bytes (rounded up) plus one per non-ASCII scalar.
/// It is used only for deciding where to cut the preserved tail, so exactness
/// is not required.
pub fn estimate_tokens(text: &str) -> i64 {
    let mut ascii = 0i64;
    let mut non_ascii = 0i64;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    (ascii + 3) / 4 + non_ascii
}

/// Words in `text`, counted by whitespace runs.
pub fn word_count(text: &str) -> i64 {
    let mut count = 0i64;
    let mut in_word = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            in_word = false;
        } else if !in_word {
            count += 1;
            in_word = true;
        }
    }
    count
}

/// Paragraphs in `text`, counted as blank-line-separated blocks.
pub fn paragraph_count(text: &str) -> i64 {
    let mut count = 0i64;
    let mut in_paragraph = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            in_paragraph = false;
        } else if !in_paragraph {
            count += 1;
            in_paragraph = true;
        }
    }
    count
}

/// Keep only the first `max_paragraphs` blank-line-separated paragraphs, dropping
/// a partial following paragraph.
pub fn trim_to_paragraphs(text: &str, max_paragraphs: i64) -> String {
    if max_paragraphs <= 0 {
        return text.to_owned();
    }
    let blocks = split_paragraphs(text);
    if blocks.len() as i64 <= max_paragraphs {
        return text.to_owned();
    }
    let keep = max_paragraphs as usize;
    blocks[..keep].join("\n\n").trim_end().to_owned()
}

fn split_paragraphs(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut blocks = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            let mut cursor = index + 1;
            while cursor < bytes.len() && (bytes[cursor] as char).is_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'\n' {
                blocks.push(&text[start..index]);
                start = cursor + 1;
                index = start;
                continue;
            }
        }
        index += 1;
    }
    blocks.push(&text[start..]);
    blocks
}

/// Serialises free-form user text as an inert JSON string, so nothing in it can
/// break out of its section or impersonate the conversation around it.
pub fn quote_as_data(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

/// Replaces the session's template placeholders in user-authored text.
pub fn fill_placeholders(text: &str, you: &str, rule_title: Option<&str>) -> String {
    let mut out = text.replace("{{you}}", you);
    out = out.replace("{{user}}", you);
    if let Some(title) = rule_title {
        out = out.replace("{{rule_title}}", title);
    }
    out
}

/// Enforce configured word maxima with an API token cap as well as prompt guidance.
/// A non-positive `fallback` means no explicit provider cap; the provider's own
/// model limit applies unless a word maximum is configured.
pub fn output_token_cap(max_words: i64, fallback: i64, summary: bool) -> i64 {
    let configured = fallback.max(0);
    if max_words <= 0 {
        return if summary { configured.min(256) } else { configured };
    }
    let word_limit = if summary {
        max_words.saturating_mul(3) / 2 + 8
    } else {
        max_words.saturating_mul(2) + 16
    };
    let word_cap = word_limit.min(128_000).max(1);
    if configured > 0 { configured.min(word_cap) } else { word_cap }
}

/// Width budget for a title in Latin-character units.
const TITLE_WIDTH_LIMIT: usize = 40;
/// A Han character occupies several Latin-character units, so a Chinese title
/// cuts after at most 5 characters while a Latin title keeps all 40.
const HAN_WIDTH: usize = 5;

/// A short thread title from its first user prompt, truncated once it exceeds
/// the width budget and ellipsised when cut.
pub fn truncate_title(text: &str) -> String {
    let text = text.trim();
    let mut title = String::new();
    let mut width = 0usize;
    let mut cut = false;
    for ch in text.chars() {
        let step = if is_han(ch) { HAN_WIDTH } else { 1 };
        if width + step > TITLE_WIDTH_LIMIT {
            cut = true;
            break;
        }
        width += step;
        title.push(ch);
    }
    if cut {
        title.push('…');
    }
    title
}

fn is_han(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2EBEF
            | 0x30000..=0x323AF
    )
}

/// Group a non-negative count with thin separators for the context tooltip.
pub fn group_digits(value: i64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    grouped
}

/// Strip an HTML document down to readable text: drop script/style bodies and
/// tags, decode the common entities, and collapse whitespace.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let Some(end) = bytes[i..].iter().position(|&b| b == b'>').map(|rel| i + rel) else {
                break;
            };
            let tag = html[i + 1..end].trim();
            let closing = tag.starts_with('/');
            let name: String = tag
                .trim_start_matches('/')
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            if !closing && matches!(name.as_str(), "script" | "style" | "noscript") {
                let closing_tag = format!("</{name}");
                let rest = &html[end + 1..];
                if let Some(close) = rest.to_ascii_lowercase().find(&closing_tag)
                    && let Some(gt) = rest[close..].find('>')
                {
                    i = end + 1 + close + gt + 1;
                    continue;
                }
                i = end + 1;
                continue;
            }
            if matches!(
                name.as_str(),
                "br" | "p"
                    | "div"
                    | "li"
                    | "tr"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "section"
                    | "article"
                    | "header"
                    | "footer"
                    | "blockquote"
                    | "pre"
            ) {
                out.push('\n');
            }
            i = end + 1;
            continue;
        }
        let ch = html[i..].chars().next().expect("char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    let decoded = decode_entities(&out);
    collapse_whitespace(&decoded)
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let Some(end) = tail.find(';').filter(|&end| end <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                let code = if let Some(hex) =
                    entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse::<u32>().ok()
                } else {
                    None
                };
                code.and_then(char::from_u32)
            }
        };
        if let Some(ch) = decoded {
            out.push(ch);
        } else {
            out.push_str(&tail[..=end]);
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_count_width_per_character() {
        assert_eq!(truncate_title("hello world"), "hello world");
        let long = "a".repeat(41);
        assert_eq!(truncate_title(&long), format!("{}…", "a".repeat(40)));
        assert_eq!(truncate_title("今天天气很好我想出去走走"), "今天天气很好我想…");
        assert_eq!(truncate_title("请检查一下这个 Rust 错误"), "请检查一下这个 Rust…");
        assert_eq!(truncate_title("今天天气很好abcd"), "今天天气很好abcd");
        assert_eq!(truncate_title("short"), "short");
    }

    #[test]
    fn matches_the_notebook_estimate() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("山"), 1);
        assert_eq!(estimate_tokens("a山b"), 2);
    }

    #[test]
    fn groups_digits_in_threes() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1_000), "1,000");
        assert_eq!(group_digits(1_234_567), "1,234,567");
    }

    #[test]
    fn html_becomes_readable_text() {
        let html = "<html><head><title>Title</title><style>p { color: red }</style></head>\
			<body><h1>Hello</h1><p>World &amp; <b>friends</b></p>\
			<script>alert(1)</script></body></html>";
        let text = html_to_text(html);
        assert!(text.contains("Hello"), "{text}");
        assert!(text.contains("World & friends"), "{text}");
        assert!(!text.contains('<'), "{text}");
        assert!(!text.contains("alert"), "{text}");
    }
}
