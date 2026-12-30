//! Small XML helpers shared by the document builders.
//!
//! The builders only ever write text they own, so the escaping here is the
//! conservative XML 1.0 set: the five predefined entities plus removal of
//! control characters that are not allowed in XML content.

/// Escape a string for XML text content (`&`, `<`, `>`).
pub(crate) fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_escaped(&mut out, text, false);
    out
}

/// Escape a string for a quoted XML attribute value.
pub(crate) fn escape_attr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_escaped(&mut out, text, true);
    out
}

fn push_escaped(out: &mut String, text: &str, attribute: bool) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\'' if attribute => out.push_str("&apos;"),
            '\t' if attribute => out.push_str("&#9;"),
            '\n' if attribute => out.push_str("&#10;"),
            '\r' if attribute => out.push_str("&#13;"),
            '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' => {}
            other => out.push(other),
        }
    }
}

/// Insert `addition` immediately before the first `marker` in `document`.
pub(crate) fn insert_before(
    document: &str,
    marker: &str,
    addition: &str,
) -> Result<String, String> {
    let index =
        document.find(marker).ok_or_else(|| format!("The document has no `{marker}` section."))?;
    let mut updated = String::with_capacity(document.len() + addition.len());
    updated.push_str(&document[..index]);
    updated.push_str(addition);
    updated.push_str(&document[index..]);
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_attributes_escape_the_same_entities() {
        assert_eq!(escape_text("a & <b>"), "a &amp; &lt;b&gt;");
        assert_eq!(escape_attr("<a x=\"1\"/>"), "&lt;a x=&quot;1&quot;/&gt;");
        assert_eq!(escape_attr("it's"), "it&apos;s");
        assert_eq!(
            escape_text("keep \"quotes\" and 'apostrophes'"),
            "keep \"quotes\" and 'apostrophes'"
        );
    }

    #[test]
    fn insertion_requires_the_marker() {
        let updated = insert_before("<a><b/></a>", "</a>", "<c/>").unwrap();
        assert_eq!(updated, "<a><b/><c/></a>");
        assert!(insert_before("<a/>", "</a>", "<c/>").is_err());
    }
}
