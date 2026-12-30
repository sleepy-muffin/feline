//! Statement splitting for the debug SQL terminal. The terminal accepts a whole
//! script (the "delete all threads" action is three statements at once), so the
//! runner needs to know where one statement ends.

/// Split `script` into individual statements on `;`. Semicolons inside a single-
/// or double-quoted string do not split, and a doubled quote (`''` inside a
/// `'...'` literal) is treated as escaped rather than as the end of the quote.
/// Whitespace-only fragments (a trailing semicolon) are dropped.
pub fn split_statements(script: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = script.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(delimiter) => {
                current.push(ch);
                if ch == delimiter {
                    if chars.peek() == Some(&delimiter) {
                        // A doubled delimiter stays inside the literal.
                        if let Some(repeated) = chars.next() {
                            current.push(repeated);
                        }
                    } else {
                        quote = None;
                    }
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                ';' => push_statement(&mut statements, &mut current),
                _ => current.push(ch),
            },
        }
    }
    push_statement(&mut statements, &mut current);
    statements
}

fn push_statement(statements: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        statements.push(trimmed.to_owned());
    }
    current.clear();
}

#[cfg(test)]
mod tests {
    use super::split_statements;

    #[test]
    fn splits_a_script_on_semicolons() {
        let statements = split_statements("DELETE FROM a; DELETE FROM b;");
        assert_eq!(statements, vec!["DELETE FROM a", "DELETE FROM b"]);
    }

    #[test]
    fn keeps_a_single_statement_without_a_trailing_semicolon() {
        assert_eq!(split_statements("  SELECT 1  "), vec!["SELECT 1"]);
    }

    #[test]
    fn a_semicolon_inside_a_string_does_not_split() {
        let statements = split_statements("INSERT INTO t VALUES ('a;b'); SELECT 1;");
        assert_eq!(statements, vec!["INSERT INTO t VALUES ('a;b')", "SELECT 1"]);
    }

    #[test]
    fn a_doubled_quote_is_escaped() {
        let statements = split_statements("SELECT 'it''s fine'; SELECT 2;");
        assert_eq!(statements, vec!["SELECT 'it''s fine'", "SELECT 2"]);
    }

    #[test]
    fn an_empty_script_has_no_statements() {
        assert!(split_statements("   ;  ; ").is_empty());
    }
}
