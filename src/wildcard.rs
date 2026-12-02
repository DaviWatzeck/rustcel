use regex::{Regex, RegexBuilder};

pub(crate) fn compile(
    pattern: &str,
    match_case: bool,
    whole_cell: bool,
) -> Result<Regex, regex::Error> {
    let mut body = String::new();
    let mut literal = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '~' => {
                if let Some(escaped) = chars.next() {
                    literal.push(escaped);
                }
            }
            '*' | '?' => {
                body.push_str(&regex::escape(&literal));
                literal.clear();
                if ch == '?' {
                    body.push('.');
                } else if !matches!(chars.peek(), Some('*')) {
                    body.push_str(if chars.peek().is_none() { ".*" } else { ".*?" });
                }
            }
            ch => literal.push(ch),
        }
    }
    body.push_str(&regex::escape(&literal));
    build(body, match_case, whole_cell)
}

pub(crate) fn compile_literal(pattern: &str) -> Result<Regex, regex::Error> {
    build(regex::escape(pattern), false, true)
}

fn build(mut body: String, match_case: bool, whole_cell: bool) -> Result<Regex, regex::Error> {
    if whole_cell || body.is_empty() {
        body = format!("\\A(?:{body})\\z");
    }
    RegexBuilder::new(&body)
        .case_insensitive(!match_case)
        .dot_matches_new_line(true)
        .build()
}
