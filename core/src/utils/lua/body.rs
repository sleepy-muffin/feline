//! Top-level blocks of `word/document.xml`.
//!
//! Insertion anchors used to be raw substrings, which move silently when the
//! marker is edited or appears twice in the document. Listing the body's direct
//! children lets a script say "before block 3" and check what block 3 is first
//! instead.

/// The most characters a preview keeps before it is shortened with `…`.
const PREVIEW_CHARS: usize = 80;

/// One direct child of `w:body`, as it appears in the current document.
pub(crate) struct Block {
    /// `paragraph`, `table`, `content`, `section` or `other`.
    pub(crate) kind: &'static str,
    /// Byte offset of the child's opening tag.
    pub(crate) start: usize,
    /// Flattened text preview, never longer than `PREVIEW_CHARS` characters.
    pub(crate) text: String,
}

/// List the direct children of `w:body`, in document order.
///
/// Nested paragraphs (inside table cells, content controls and so on) are part
/// of their parent block; only depth-zero elements start a new one.
pub(crate) fn blocks(document: &str) -> Result<Vec<Block>, String> {
    let body = document
        .find("<w:body")
        .ok_or_else(|| "`word/document.xml` has no `w:body` element.".to_owned())?;
    let body_open = document[body..]
        .find('>')
        .map(|offset| body + offset + 1)
        .ok_or_else(|| "The `w:body` tag is unterminated.".to_owned())?;
    if document[body..body_open].trim_end().ends_with("/>") {
        return Ok(Vec::new());
    }

    let mut blocks = Vec::new();
    let mut open: Option<(&str, usize)> = None;
    let mut depth = 0usize;
    let mut cursor = body_open;
    while let Some(offset) = document[cursor..].find('<') {
        let start = cursor + offset;
        let Some(end) = document[start..].find('>').map(|offset| start + offset + 1) else {
            break;
        };
        let tag = &document[start..end];
        if !tag.starts_with("<?") && !tag.starts_with("<!") {
            let closing = tag.starts_with("</");
            let self_closing = tag.ends_with("/>");
            let name = tag_name(tag);
            if closing && name == "w:body" {
                break;
            }
            if closing {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && let Some((name, block_start)) = open.take()
                {
                    blocks.push(Block {
                        kind: kind(name),
                        start: block_start,
                        text: preview(&document[block_start..end]),
                    });
                }
            } else if depth == 0 {
                if self_closing {
                    blocks.push(Block { kind: kind(name), start, text: String::new() });
                } else {
                    open = Some((name, start));
                }
                depth = usize::from(!self_closing);
            } else if !self_closing {
                depth += 1;
            }
        }
        cursor = end;
    }
    Ok(blocks)
}

/// The element name of a tag, without the angle brackets, slash or attributes.
fn tag_name(tag: &str) -> &str {
    let tag = tag.strip_prefix('<').unwrap_or(tag);
    let tag = tag.strip_prefix('/').unwrap_or(tag);
    tag.split(|ch: char| ch.is_ascii_whitespace() || ch == '>' || ch == '/').next().unwrap_or("")
}

fn kind(name: &str) -> &'static str {
    match name {
        "w:p" => "paragraph",
        "w:tbl" => "table",
        "w:sdt" | "w:altChunk" => "content",
        "w:sectPr" => "section",
        _ => "other",
    }
}

/// Flatten one block into a single line: text runs joined, cells separated by
/// `|`, entities decoded, whitespace collapsed, and the result length-capped.
fn preview(fragment: &str) -> String {
    let mut text = String::new();
    let mut cursor = 0;
    while let Some(offset) = fragment[cursor..].find('<') {
        let start = cursor + offset;
        let Some(end) = fragment[start..].find('>').map(|offset| start + offset + 1) else {
            break;
        };
        let tag = &fragment[start..end];
        let name = tag_name(tag);
        if name == "w:t" && !tag.ends_with("/>") {
            // A run's text extends to its closing tag; decode it afterwards.
            if let Some(close) = fragment[end..].find("</w:t>") {
                text.push_str(&fragment[end..end + close]);
                cursor = end + close + "</w:t>".len();
                continue;
            }
        } else if name == "w:br" || name == "w:tab" {
            text.push(' ');
        } else if name == "w:tc" && tag.starts_with("</") && !text.is_empty() {
            text.push_str(" | ");
        }
        cursor = end;
    }
    shorten(collapse(&decode(&text)))
}

/// Expand the predefined entities and numeric character references.
fn decode(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(position) = rest.find('&') {
        out.push_str(&rest[..position]);
        let tail = &rest[position..];
        let entity = tail[1..].find(';').filter(|end| *end <= 12).map(|end| &tail[1..1 + end]);
        let decoded = entity.and_then(|entity| match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        });
        match (decoded, entity) {
            (Some(ch), _) => out.push(ch),
            (None, Some(entity)) => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
            (None, None) => out.push('&'),
        }
        rest = &tail[match entity {
            Some(entity) => entity.len() + 2,
            None => 1,
        }..];
    }
    out.push_str(rest);
    out
}

/// Collapse whitespace runs to one space and trim both ends.
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending = true;
            continue;
        }
        if pending && !out.is_empty() {
            out.push(' ');
        }
        pending = false;
        out.push(ch);
    }
    // Cell separators are written eagerly, so a table preview ends with `|`.
    while out.ends_with('|') {
        out.pop();
        while out.ends_with(' ') {
            out.pop();
        }
    }
    out
}

fn shorten(text: String) -> String {
    if text.chars().count() <= PREVIEW_CHARS {
        return text;
    }
    let mut cut: String = text.chars().take(PREVIEW_CHARS - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCUMENT: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>\
<w:p><w:r><w:t>Alpha</w:t></w:r></w:p>\
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>\
<w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>\
<w:p><w:r><w:t>Beta &amp; beyond</w:t></w:r><w:r><w:br/></w:r>\
<w:r><w:t>Gamma</w:t></w:r></w:p>\
<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/></w:sectPr>\
</w:body></w:document>";

    #[test]
    fn lists_top_level_blocks_with_previews() {
        let blocks = blocks(DOCUMENT).expect("blocks");
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0].kind, "paragraph");
        assert_eq!(blocks[0].text, "Alpha");
        // Nested paragraphs inside cells belong to the table block.
        assert_eq!(blocks[1].kind, "table");
        assert_eq!(blocks[1].text, "A | B");
        // A run break separates words; entities are decoded.
        assert_eq!(blocks[2].text, "Beta & beyond Gamma");
        assert_eq!(blocks[3].kind, "section");
        // Offsets point at the opening tag, so insertion lands outside the block.
        assert_eq!(&DOCUMENT[blocks[1].start..blocks[1].start + 6], "<w:tbl");
    }

    #[test]
    fn previews_are_capped_with_an_ellipsis() {
        let long = "字".repeat(PREVIEW_CHARS + 20);
        let element = format!("<w:p><w:r><w:t>{long}</w:t></w:r></w:p>");
        let document = format!("<w:body>{element}</w:body>");
        let blocks = blocks(&document).expect("blocks");
        assert_eq!(blocks[0].text.chars().count(), PREVIEW_CHARS);
        assert!(blocks[0].text.ends_with('…'), "{}", blocks[0].text);
    }

    #[test]
    fn a_document_without_a_body_is_an_error() {
        assert!(blocks("<w:html/>").is_err());
    }
}
