use ir::{ColumnName, Law, TableName};

use crate::error::{ErrorSource, FrontendError};
use crate::span::{TextSpan, from_byte_range};

const HORIZONTAL_WHITESPACE: [char; 2] = [' ', '\t'];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpannedLaw {
    pub law: Law,
    pub span: TextSpan,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueryDirectives {
    pub bound_override: Option<(usize, TextSpan)>,
    pub laws: Vec<SpannedLaw>,
}

/// Parses leading `-- @law` and `-- @bound` directives from a SQL query and rejects misplaced or
/// block-comment directives later in the file.
///
/// # Errors
/// Returns [`FrontendError`] if a header directive is malformed, unknown, duplicated, specifies a
/// zero bound, uses block-comment syntax (`/* @... */`), or if a `@law` or `@bound` directive
/// appears after SQL tokens begin.
pub fn parse_sql_directives(sql: &str) -> Result<QueryDirectives, FrontendError> {
    let mut directives = QueryDirectives { bound_override: None, laws: Vec::new() };
    let mut in_header = true;
    let mut pos = 0;
    while let Some((segment, next_pos)) = next_segment(sql, pos) {
        match segment {
            Segment::Blank => {}
            Segment::Code => in_header = false,
            Segment::LineDirective(text, span) if in_header => directives.add(text, span)?,
            Segment::LineDirective(text, span) => {
                if names_law_or_bound(text) {
                    return Err(FrontendError::DirectiveAfterSql { span });
                }
            }
            Segment::BlockComment(text, span) => {
                let is_directive =
                    if in_header { text.starts_with('@') } else { names_law_or_bound(text) };
                if is_directive {
                    return Err(FrontendError::UnsupportedDirectiveStyle { span });
                }
            }
        }
        pos = next_pos;
    }
    Ok(directives)
}

enum Segment<'a> {
    Blank,
    Code,
    LineDirective(&'a str, TextSpan),
    BlockComment(&'a str, TextSpan),
}

fn next_segment(sql: &str, start: usize) -> Option<(Segment<'_>, usize)> {
    let rest = sql.get(start..)?;
    let first = rest.chars().next()?;
    if rest.starts_with("--") {
        return Some(line_comment(sql, start + 2));
    }
    if rest.starts_with("/*") {
        return Some(block_comment(sql, start));
    }
    let next_pos = start + first.len_utf8();
    if first.is_whitespace() {
        return Some((Segment::Blank, next_pos));
    }
    if first == '\'' || first == '"' {
        return Some((Segment::Code, quoted_segment_end(sql, next_pos, first)));
    }
    Some((Segment::Code, next_pos))
}

fn line_comment(sql: &str, body_start: usize) -> (Segment<'_>, usize) {
    let body = sql.get(body_start..).unwrap_or("");
    let (line, next_pos) = match body.split_once('\n') {
        Some((line, _)) => (line, body_start + line.len() + 1),
        None => (body, sql.len()),
    };
    let line = line.strip_suffix('\r').unwrap_or(line);
    let text = line.trim_start_matches(HORIZONTAL_WHITESPACE);
    if !text.starts_with('@') {
        return (Segment::Blank, next_pos);
    }
    let offset = body_start + (line.len() - text.len());
    let text = text.trim_end_matches(HORIZONTAL_WHITESPACE);
    (Segment::LineDirective(text, TextSpan { offset, len: text.len() }), next_pos)
}

fn block_comment(sql: &str, start: usize) -> (Segment<'_>, usize) {
    let interior_start = start + 2;
    let (interior_end, end) = match block_comment_end(sql, interior_start) {
        Some(end) => (end - 2, end),
        None => (sql.len(), sql.len()),
    };
    let interior = sql.get(interior_start..interior_end).unwrap_or("").trim();
    (Segment::BlockComment(interior, from_byte_range(start..end)), end)
}

// SQL block comments nest: every `/*` inside a comment needs its own matching `*/`.
fn block_comment_end(sql: &str, interior_start: usize) -> Option<usize> {
    let mut depth = 1_usize;
    let mut cursor = interior_start;
    while depth > 0 {
        let rest = sql.get(cursor..)?;
        let close = rest.find("*/")?;
        if let Some(open) = rest.find("/*").filter(|&open| open < close) {
            depth += 1;
            cursor += open + 2;
        } else {
            depth -= 1;
            cursor += close + 2;
        }
    }
    Some(cursor)
}

fn quoted_segment_end(sql: &str, content_start: usize, quote: char) -> usize {
    let mut rest = sql.get(content_start..).unwrap_or("");
    while let Some((_, after_quote)) = rest.split_once(quote) {
        // SQL string literals and delimited identifiers escape quotes by doubling ('' and "").
        let Some(after_escape) = after_quote.strip_prefix(quote) else {
            return sql.len() - after_quote.len();
        };
        rest = after_escape;
    }
    sql.len()
}

fn names_law_or_bound(text: &str) -> bool {
    ["@law", "@bound"].into_iter().any(|keyword| {
        text.strip_prefix(keyword).is_some_and(|after| {
            after.chars().next().is_none_or(|ch| ch == '(' || ch.is_whitespace())
        })
    })
}

impl QueryDirectives {
    fn add(&mut self, text: &str, span: TextSpan) -> Result<(), FrontendError> {
        let syntax_error = |message| FrontendError::InvalidDirectiveSyntax { message, span };
        let Some((name, tail)) = text.strip_prefix('@').and_then(split_bare_word) else {
            return Err(syntax_error(String::from("expected directive name after `@`")));
        };
        match name {
            "law" => {
                let law = parse_law(tail).map_err(syntax_error)?;
                self.laws.push(SpannedLaw { law, span });
            }
            "bound" => {
                let bound = parse_bound(tail).map_err(syntax_error)?;
                if self.bound_override.is_some() {
                    return Err(FrontendError::DuplicateBoundDirective { span });
                }
                if bound == 0 {
                    let source = ErrorSource::Query;
                    return Err(FrontendError::InvalidBound {
                        max_bound: 0,
                        source,
                        span: Some(span),
                    });
                }
                self.bound_override = Some((bound, span));
            }
            other => return Err(FrontendError::UnknownDirective { name: other.to_owned(), span }),
        }
        Ok(())
    }
}

fn parse_bound(tail: &str) -> Result<usize, String> {
    let arg = strip_required_whitespace(tail)
        .ok_or("expected whitespace and positive integer after `@bound`")?;
    if !arg.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("invalid `@bound` value `{arg}`; expected a positive integer"));
    }
    arg.parse().map_err(|_| format!("`@bound` value `{arg}` exceeds maximum supported bound"))
}

fn parse_law(tail: &str) -> Result<Law, String> {
    let args = strip_required_whitespace(tail)
        .ok_or("expected whitespace and law specification after `@law`")?;
    let mut parser = LawParser { rest: args };
    let law = match parser.bare_word() {
        Some("unique") => parser.unique()?,
        Some("not_null") => parser.not_null()?,
        Some("preserves_sum") => parser.preserves_sum()?,
        Some(other) => {
            return Err(format!(
                "unknown law `{other}`; expected `unique`, `not_null`, or `preserves_sum`"
            ));
        }
        None => {
            return Err(String::from(
                "expected law kind (`unique`, `not_null`, or `preserves_sum`)",
            ));
        }
    };
    parser.skip_whitespace();
    if !parser.rest.is_empty() {
        return Err(format!("unexpected trailing token `{}`", parser.rest));
    }
    Ok(law)
}

fn strip_required_whitespace(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(HORIZONTAL_WHITESPACE)?.trim_start_matches(HORIZONTAL_WHITESPACE);
    (!rest.is_empty()).then_some(rest)
}

fn split_bare_word(text: &str) -> Option<(&str, &str)> {
    if !text.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_') {
        return None;
    }
    let len = text.find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'));
    text.split_at_checked(len.unwrap_or(text.len()))
}

struct LawParser<'a> {
    rest: &'a str,
}

impl<'a> LawParser<'a> {
    fn unique(&mut self) -> Result<Law, String> {
        self.token("(")?;
        if self.eat_nulls_distinct_option() {
            return Err(String::from(
                "`unique` law requires at least one column before `nulls_distinct`",
            ));
        }
        let mut columns = vec![ColumnName::new(self.ident()?)];
        let mut nulls_distinct = false;
        while !self.eat(")") {
            self.token(",")?;
            if self.eat_nulls_distinct_option() {
                nulls_distinct = self.bool_value()?;
                self.token(")")?;
                break;
            }
            columns.push(ColumnName::new(self.ident()?));
        }
        Ok(Law::Unique { columns, nulls_distinct })
    }

    fn not_null(&mut self) -> Result<Law, String> {
        self.token("(")?;
        let column = ColumnName::new(self.ident()?);
        self.token(")")?;
        Ok(Law::NotNull { column })
    }

    fn preserves_sum(&mut self) -> Result<Law, String> {
        self.token("(")?;
        let input_table = TableName::new(self.ident()?);
        self.rest = self.rest.strip_prefix('.').ok_or("expected `.`")?;
        let input_column = ColumnName::new(self.adjacent_ident()?);
        self.token("->")?;
        let output_column = ColumnName::new(self.ident()?);
        self.token(")")?;
        Ok(Law::PreservesSum { input_table, input_column, output_column })
    }

    fn eat_nulls_distinct_option(&mut self) -> bool {
        self.skip_whitespace();
        let Some(value) = self
            .rest
            .strip_prefix("nulls_distinct")
            .and_then(|after| after.trim_start_matches(HORIZONTAL_WHITESPACE).strip_prefix('='))
        else {
            return false;
        };
        self.rest = value;
        true
    }

    fn bool_value(&mut self) -> Result<bool, String> {
        self.skip_whitespace();
        match self.bare_word() {
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(other) => {
                Err(format!("invalid `nulls_distinct` value `{other}`; expected `true` or `false`"))
            }
            None => Err(String::from("expected `true` or `false` for `nulls_distinct`")),
        }
    }

    fn ident(&mut self) -> Result<String, String> {
        self.skip_whitespace();
        self.adjacent_ident()
    }

    fn adjacent_ident(&mut self) -> Result<String, String> {
        if let Some(quoted) = self.rest.strip_prefix('"') {
            return self.quoted_ident(quoted);
        }
        // SQL unquoted identifiers fold ASCII letters to lowercase.
        self.bare_word()
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| String::from("expected identifier"))
    }

    fn quoted_ident(&mut self, mut rest: &'a str) -> Result<String, String> {
        let mut ident = String::new();
        loop {
            let (chunk, after_quote) =
                rest.split_once('"').ok_or("unterminated quoted identifier")?;
            ident.push_str(chunk);
            // SQL delimited identifiers escape an embedded double quote as "".
            if let Some(after_escape) = after_quote.strip_prefix('"') {
                ident.push('"');
                rest = after_escape;
                continue;
            }
            if ident.is_empty() {
                return Err(String::from("quoted identifier cannot be empty"));
            }
            self.rest = after_quote;
            return Ok(ident);
        }
    }

    fn bare_word(&mut self) -> Option<&'a str> {
        let (word, rest) = split_bare_word(self.rest)?;
        self.rest = rest;
        Some(word)
    }

    fn eat(&mut self, token: &str) -> bool {
        self.skip_whitespace();
        let Some(rest) = self.rest.strip_prefix(token) else {
            return false;
        };
        self.rest = rest;
        true
    }

    fn token(&mut self, token: &str) -> Result<(), String> {
        if self.eat(token) { Ok(()) } else { Err(format!("expected `{token}`")) }
    }

    fn skip_whitespace(&mut self) {
        self.rest = self.rest.trim_start_matches(HORIZONTAL_WHITESPACE);
    }
}
