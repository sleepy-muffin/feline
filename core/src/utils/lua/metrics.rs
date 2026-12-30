//! Approximate text metrics for layout decisions.
//!
//! There is no font rasteriser in the sandbox, so these widths are estimates
//! from a per-character advance table rather than real shaping. They are good
//! enough to answer "will this line overflow a 12 cm box?" and honest about
//! being estimates in the help text: Latin prose lands within a few percent,
//! CJK is close to exact (one full width per glyph), and kerning, ligatures
//! and font-specific metrics are not modelled at all.

/// Advance width of one character in em units.
fn char_width(ch: char) -> f64 {
    match ch {
        // Zero width: combining marks and joiners.
        '\u{0300}'..='\u{036f}' | '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}' => 0.0,
        // Full-width East Asian characters (CJK, Hangul, kana, full-width forms).
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe10}'..='\u{fe19}'
        | '\u{fe30}'..='\u{fe6f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{1f300}'..='\u{1faff}'
        | '\u{20000}'..='\u{3fffd}' => 1.0,
        // Tab advances to the next stop; treat it as four spaces.
        '\t' => 1.12,
        // Digits and capitals are wider than lowercase in most sans faces.
        '0'..='9' => 0.55,
        'A'..='Z' => 0.66,
        'a'..='z' => 0.54,
        ' ' => 0.28,
        // Narrow punctuation.
        '.' | ',' | ':' | ';' | '\'' | '"' | '!' | '?' | '|' | '(' | ')' | '[' | ']' | '/' => 0.30,
        '-' | '+' | '*' | '=' | '<' | '>' | '&' | '%' | '~' | '^' | '`' => 0.58,
        // Everything else: a middling proportional glyph.
        _ => 0.55,
    }
}

/// Estimated width of `text` at `size_points`, in points.
pub(crate) fn width_points(text: &str, size_points: f64) -> f64 {
    if size_points <= 0.0 {
        return 0.0;
    }
    text.chars().map(char_width).sum::<f64>() * size_points
}

/// Estimated number of lines `text` occupies in a box `width_points` wide.
///
/// Soft-wrapped at spaces where possible and between CJK characters otherwise;
/// hard line breaks in the text are counted. An empty string is one line.
pub(crate) fn wrap_lines(text: &str, width_points: f64, size_points: f64) -> u32 {
    if width_points <= 0.0 {
        return text.lines().count().max(1) as u32;
    }
    let mut lines = 0u32;
    for paragraph in text.split('\n') {
        lines += wrapped_paragraph_lines(paragraph, width_points, size_points);
    }
    lines.max(1)
}

/// Atoms for wrapping: a run of non-breaking Latin text, or one breakable glyph.
fn atoms(paragraph: &str) -> Vec<(String, f64)> {
    let mut grouped: Vec<(String, f64)> = Vec::new();
    for ch in paragraph.chars() {
        let width = char_width(ch);
        match grouped.last_mut() {
            Some((text, total)) if !is_breakable(ch) && ch != ' ' => {
                text.push(ch);
                *total += width;
            }
            _ => grouped.push((ch.to_string(), width)),
        }
    }
    grouped
}

fn wrapped_paragraph_lines(paragraph: &str, width_points: f64, size_points: f64) -> u32 {
    if paragraph.is_empty() {
        return 1;
    }
    let mut lines = 1u32;
    let mut used = 0.0f64;
    for (text, em) in atoms(paragraph) {
        if text == " " {
            // A space only takes room when something already shares the line.
            if used > 0.0 {
                used += em * size_points;
            }
            continue;
        }
        let advance = em * size_points;
        if used > 0.0 && used + advance > width_points {
            lines += 1;
            used = 0.0;
        }
        if advance > width_points {
            // A single atom wider than the box is split across lines.
            lines += (advance / width_points).floor() as u32;
            used = advance % width_points;
        } else {
            used += advance;
        }
    }
    lines
}

/// Characters a line may break before/after without a space.
fn is_breakable(ch: char) -> bool {
    matches!(ch, '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{ff00}'..='\u{ff60}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_and_cjk_widths_are_in_the_expected_range() {
        // Twelve Latin characters at 12 pt: roughly 6 pt per glyph average.
        let latin = width_points("abcdefghijkl", 12.0);
        assert!((60.0..=90.0).contains(&latin), "{latin}");
        // Ten CJK glyphs at 12 pt: 120 pt, exactly one em each.
        let cjk = width_points("一二三四五六七八九十", 12.0);
        assert!((cjk - 120.0).abs() < 0.01, "{cjk}");
        assert_eq!(width_points("", 12.0), 0.0);
    }

    #[test]
    fn wrapping_counts_lines() {
        // Every glyph is one em: 10 CJK glyphs in a 5 em box is two lines.
        assert_eq!(wrap_lines("一二三四五六七八九十", 60.0, 12.0), 2);
        // A hard break always adds a line.
        assert_eq!(wrap_lines("a\nb", 1_000.0, 12.0), 2);
        // Empty is one line.
        assert_eq!(wrap_lines("", 100.0, 12.0), 1);
    }
}
