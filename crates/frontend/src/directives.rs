use ir::{ColumnName, Law, TableName};

use crate::error::{ErrorSource, FrontendError};
use crate::span::{TextSpan, from_byte_range};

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
    let body_start = parse_header_directives(sql, &mut directives)?;
    scan_body_for_misplaced_directives(sql, body_start)?;
    Ok(directives)
}

#[derive(Copy, Clone)]
struct LineComment<'a> {
    trimmed_directive: Option<(&'a str, TextSpan)>,
    next_pos: usize,
}

struct BlockComment<'a> {
    interior: &'a str,
    span: TextSpan,
    next_pos: usize,
}

fn parse_header_directives(
    sql: &str,
    directives: &mut QueryDirectives,
) -> Result<usize, FrontendError> {
    let mut pos = 0;
    loop {
        pos = skip_whitespace(sql, pos);
        let Some(current) = sql.get(pos..) else {
            return Ok(pos);
        };
        if current.starts_with("--") {
            let line = scan_line_comment(sql, pos);
            pos = line.next_pos;
            parse_header_line_comment(line, directives)?;
        } else if current.starts_with("/*") {
            let block = scan_block_comment(sql, pos);
            if block.interior.trim().starts_with('@') {
                return Err(FrontendError::UnsupportedDirectiveStyle { span: block.span });
            }
            pos = block.next_pos;
        } else {
            return Ok(pos);
        }
    }
}

fn scan_line_comment(sql: &str, start: usize) -> LineComment<'_> {
    let body_start = start + 2;
    let rest = sql.get(body_start..).unwrap_or("");
    let (raw_body, next_pos) = match rest.find('\n') {
        Some(rel_nl) => (rest.get(..rel_nl).unwrap_or(""), body_start + rel_nl + 1),
        None => (rest, sql.len()),
    };
    let line_body = raw_body.strip_suffix('\r').unwrap_or(raw_body);
    let leading_hws = count_leading_hws(line_body);
    let after_hws = line_body.get(leading_hws..).unwrap_or("");
    let trimmed_directive = if after_hws.starts_with('@') {
        let trimmed = after_hws.trim_end_matches(is_hws);
        let at_offset = body_start + leading_hws;
        Some((trimmed, from_byte_range(at_offset..(at_offset + trimmed.len()))))
    } else {
        None
    };
    LineComment { trimmed_directive, next_pos }
}

fn scan_block_comment(sql: &str, start: usize) -> BlockComment<'_> {
    let mut cursor = start + 2;
    let mut depth: usize = 1;
    while depth > 0 {
        let Some(rest) = sql.get(cursor..) else {
            break;
        };
        if rest.starts_with("/*") {
            depth += 1;
            cursor += 2;
        } else if rest.starts_with("*/") {
            depth -= 1;
            cursor += 2;
        } else if let Some(ch) = rest.chars().next() {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    let interior_end = if depth == 0 { cursor.saturating_sub(2) } else { cursor };
    let interior = sql.get((start + 2)..interior_end).unwrap_or("");
    let span = from_byte_range(start..cursor);
    BlockComment { interior, span, next_pos: cursor }
}

fn parse_header_line_comment(
    line: LineComment<'_>,
    directives: &mut QueryDirectives,
) -> Result<(), FrontendError> {
    let Some((text, span)) = line.trimmed_directive else {
        return Ok(());
    };
    let after_at = text.strip_prefix('@').unwrap_or("");
    let name_len = bare_word_len(after_at);
    if name_len == 0 {
        return Err(FrontendError::InvalidDirectiveSyntax {
            message: String::from("expected directive name after `@`"),
            span,
        });
    }
    let name = after_at.get(..name_len).unwrap_or("");
    let tail = after_at.get(name_len..).unwrap_or("");
    match name {
        "law" => parse_law_directive(directives, tail, span),
        "bound" => parse_bound_directive(directives, tail, span),
        other => Err(FrontendError::UnknownDirective { name: other.to_owned(), span }),
    }
}

fn parse_law_directive(
    directives: &mut QueryDirectives,
    tail: &str,
    span: TextSpan,
) -> Result<(), FrontendError> {
    let Some(args) = strip_required_hws(tail) else {
        return Err(FrontendError::InvalidDirectiveSyntax {
            message: String::from("expected whitespace and law specification after `@law`"),
            span,
        });
    };
    match DirectiveParser::new(args).parse_law() {
        Ok(law) => {
            directives.laws.push(SpannedLaw { law, span });
            Ok(())
        }
        Err(message) => Err(FrontendError::InvalidDirectiveSyntax { message, span }),
    }
}

fn parse_bound_directive(
    directives: &mut QueryDirectives,
    tail: &str,
    span: TextSpan,
) -> Result<(), FrontendError> {
    let Some(arg) = strip_required_hws(tail) else {
        return Err(FrontendError::InvalidDirectiveSyntax {
            message: String::from("expected whitespace and positive integer after `@bound`"),
            span,
        });
    };
    if !arg.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(FrontendError::InvalidDirectiveSyntax {
            message: format!("invalid `@bound` value `{arg}`; expected a positive integer"),
            span,
        });
    }
    let Ok(bound) = arg.parse::<usize>() else {
        return Err(FrontendError::InvalidDirectiveSyntax {
            message: format!("`@bound` value `{arg}` exceeds maximum supported bound"),
            span,
        });
    };
    if directives.bound_override.is_some() {
        return Err(FrontendError::DuplicateBoundDirective { span });
    }
    if bound == 0 {
        return Err(FrontendError::InvalidBound {
            max_bound: 0,
            source: ErrorSource::Query,
            span: Some(span),
        });
    }
    directives.bound_override = Some((bound, span));
    Ok(())
}

fn scan_body_for_misplaced_directives(sql: &str, mut pos: usize) -> Result<(), FrontendError> {
    while let Some(next_pos) = step_body_scan(sql, pos)? {
        pos = next_pos;
    }
    Ok(())
}

fn step_body_scan(sql: &str, pos: usize) -> Result<Option<usize>, FrontendError> {
    let rest = sql.get(pos..).unwrap_or("");
    let Some(first) = rest.chars().next() else {
        return Ok(None);
    };
    match first {
        '\'' | '"' => Ok(Some(skip_quoted_segment(sql, pos, first))),
        '-' if rest.starts_with("--") => check_body_line_comment(sql, pos).map(Some),
        '/' if rest.starts_with("/*") => check_body_block_comment(sql, pos).map(Some),
        _ => Ok(Some(pos + first.len_utf8())),
    }
}

fn check_body_line_comment(sql: &str, pos: usize) -> Result<usize, FrontendError> {
    let line = scan_line_comment(sql, pos);
    let next_pos = line.next_pos;
    if let Some((text, span)) = line.trimmed_directive
        && starts_with_directive_keyword(text)
    {
        return Err(FrontendError::DirectiveAfterSql { span });
    }
    Ok(next_pos)
}

fn check_body_block_comment(sql: &str, pos: usize) -> Result<usize, FrontendError> {
    let block = scan_block_comment(sql, pos);
    if starts_with_directive_keyword(block.interior.trim()) {
        return Err(FrontendError::UnsupportedDirectiveStyle { span: block.span });
    }
    Ok(block.next_pos)
}

fn skip_quoted_segment(sql: &str, start: usize, quote: char) -> usize {
    let mut cursor = start + quote.len_utf8();
    while let Some(ch) = sql.get(cursor..).and_then(|rest| rest.chars().next()) {
        cursor += ch.len_utf8();
        if ch != quote {
            continue;
        }
        // SQL string literals and delimited identifiers escape quotes by doubling ('' and "").
        if sql.get(cursor..).is_some_and(|rest| rest.starts_with(quote)) {
            cursor += quote.len_utf8();
            continue;
        }
        break;
    }
    cursor
}

fn starts_with_directive_keyword(trimmed: &str) -> bool {
    ["@law", "@bound"].into_iter().any(|keyword| {
        trimmed.strip_prefix(keyword).is_some_and(|after| {
            after.chars().next().is_none_or(|ch| ch == '(' || ch.is_whitespace())
        })
    })
}

fn skip_whitespace(sql: &str, mut pos: usize) -> usize {
    while let Some(ch) = sql.get(pos..).and_then(|rest| rest.chars().next()) {
        if !ch.is_whitespace() {
            break;
        }
        pos += ch.len_utf8();
    }
    pos
}

fn is_hws(ch: char) -> bool {
    matches!(ch, ' ' | '\t')
}

fn count_leading_hws(text: &str) -> usize {
    text.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count()
}

fn strip_required_hws(text: &str) -> Option<&str> {
    let leading = count_leading_hws(text);
    if leading == 0 {
        return None;
    }
    text.get(leading..).filter(|rest| !rest.is_empty())
}

fn bare_word_len(text: &str) -> usize {
    let mut bytes = text.bytes();
    let Some(first) = bytes.next() else {
        return 0;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return 0;
    }
    1 + bytes.take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_').count()
}

struct DirectiveParser<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> DirectiveParser<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        self.input.get(self.pos..).unwrap_or("")
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.input.len()
    }

    fn skip_hws(&mut self) {
        self.pos += count_leading_hws(self.rest());
    }

    fn eat_str(&mut self, token: &str) -> bool {
        if self.rest().starts_with(token) {
            self.pos += token.len();
            true
        } else {
            false
        }
    }

    fn expect_str(&mut self, token: &str) -> Result<(), String> {
        if self.eat_str(token) { Ok(()) } else { Err(format!("expected `{token}`")) }
    }

    fn take_bare_word(&mut self) -> Option<&'a str> {
        let len = bare_word_len(self.rest());
        if len == 0 {
            return None;
        }
        let start = self.pos;
        self.pos += len;
        self.input.get(start..self.pos)
    }

    fn parse_law(&mut self) -> Result<Law, String> {
        let law = match self.take_bare_word() {
            Some("unique") => self.parse_unique_law()?,
            Some("not_null") => self.parse_not_null_law()?,
            Some("preserves_sum") => self.parse_preserves_sum_law()?,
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
        self.skip_hws();
        if !self.is_eof() {
            return Err(format!("unexpected trailing token `{}`", self.rest()));
        }
        Ok(law)
    }

    fn parse_unique_law(&mut self) -> Result<Law, String> {
        self.skip_hws();
        self.expect_str("(")?;
        self.skip_hws();
        if self.peek_nulls_distinct_option() {
            return Err(String::from(
                "`unique` law requires at least one column before `nulls_distinct`",
            ));
        }
        let mut columns = vec![ColumnName::new(self.parse_ident()?)];
        let mut nulls_distinct = false;
        loop {
            self.skip_hws();
            if self.eat_str(")") {
                return Ok(Law::Unique { columns, nulls_distinct });
            }
            self.expect_str(",")?;
            self.skip_hws();
            if self.peek_nulls_distinct_option() {
                nulls_distinct = self.parse_nulls_distinct_option()?;
                self.skip_hws();
                self.expect_str(")")?;
                return Ok(Law::Unique { columns, nulls_distinct });
            }
            columns.push(ColumnName::new(self.parse_ident()?));
        }
    }

    fn peek_nulls_distinct_option(&self) -> bool {
        self.rest()
            .strip_prefix("nulls_distinct")
            .is_some_and(|after| after.trim_start_matches(is_hws).starts_with('='))
    }

    fn parse_nulls_distinct_option(&mut self) -> Result<bool, String> {
        self.expect_str("nulls_distinct")?;
        self.skip_hws();
        self.expect_str("=")?;
        self.skip_hws();
        match self.take_bare_word() {
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(other) => {
                Err(format!("invalid `nulls_distinct` value `{other}`; expected `true` or `false`"))
            }
            None => Err(String::from("expected `true` or `false` for `nulls_distinct`")),
        }
    }

    fn parse_not_null_law(&mut self) -> Result<Law, String> {
        self.skip_hws();
        self.expect_str("(")?;
        self.skip_hws();
        let column = ColumnName::new(self.parse_ident()?);
        self.skip_hws();
        self.expect_str(")")?;
        Ok(Law::NotNull { column })
    }

    fn parse_preserves_sum_law(&mut self) -> Result<Law, String> {
        self.skip_hws();
        self.expect_str("(")?;
        self.skip_hws();
        let input_table = TableName::new(self.parse_ident()?);
        self.expect_str(".")?;
        let input_column = ColumnName::new(self.parse_ident()?);
        self.skip_hws();
        self.expect_str("->")?;
        self.skip_hws();
        let output_column = ColumnName::new(self.parse_ident()?);
        self.skip_hws();
        self.expect_str(")")?;
        Ok(Law::PreservesSum { input_table, input_column, output_column })
    }

    fn parse_ident(&mut self) -> Result<String, String> {
        if self.rest().starts_with('"') {
            self.parse_quoted_ident()
        } else {
            self.parse_unquoted_ident()
        }
    }

    fn parse_unquoted_ident(&mut self) -> Result<String, String> {
        let Some(word) = self.take_bare_word() else {
            return Err(String::from("expected identifier"));
        };
        // SQL unquoted identifiers fold ASCII letters to lowercase.
        Ok(word.to_ascii_lowercase())
    }

    fn parse_quoted_ident(&mut self) -> Result<String, String> {
        self.expect_str("\"")?;
        let mut ident = String::new();
        while let Some(ch) = self.rest().chars().next() {
            self.pos += ch.len_utf8();
            if ch != '"' {
                ident.push(ch);
                continue;
            }
            // SQL delimited identifiers escape an embedded double quote as "".
            if self.eat_str("\"") {
                ident.push('"');
                continue;
            }
            if ident.is_empty() {
                return Err(String::from("quoted identifier cannot be empty"));
            }
            return Ok(ident);
        }
        Err(String::from("unterminated quoted identifier"))
    }
}
