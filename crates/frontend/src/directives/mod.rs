mod scan;

use sqlws_ir::{ColumnName, RelationName, SchemaName, TableQualifier, VerificationBound};

use crate::error::FrontendError;
use crate::span::TextSpan;

use self::scan::{SPACE_OR_TAB, Segment, closing_quote, next_segment};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ParsedLaw {
    Unique {
        columns: Vec<ColumnName>,
        nulls_distinct: bool,
    },
    NotNull {
        column: ColumnName,
    },
    PreservesSum {
        input_table: TableQualifier,
        input_column: ColumnName,
        output_column: ColumnName,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpannedLaw {
    pub law: ParsedLaw,
    pub span: TextSpan,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueryDirectives {
    pub bound_override: Option<(VerificationBound, TextSpan)>,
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
    let mut region = Region::Header;
    let mut pos = 0;
    while let Some((segment, next_pos)) = next_segment(sql, pos) {
        match (segment, region) {
            (Segment::Blank, _) => {}
            (Segment::Code, _) => region = Region::Body,
            (Segment::LineDirective(text, span), Region::Header) => directives.add(text, span)?,
            (Segment::LineDirective(text, span), Region::Body) => {
                if is_known_directive(text) {
                    return Err(FrontendError::DirectiveAfterSql { span });
                }
            }
            (Segment::BlockComment(text, span), _) => {
                let is_directive = match region {
                    Region::Header => text.starts_with('@'),
                    Region::Body => is_known_directive(text),
                };
                if is_directive {
                    return Err(FrontendError::UnsupportedDirectiveStyle { span });
                }
            }
        }
        pos = next_pos;
    }
    Ok(directives)
}

#[derive(Clone, Copy)]
enum Region {
    Header,
    Body,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DirectiveKind {
    Law,
    Bound,
}

enum DirectiveHead<'a> {
    Known(DirectiveKind, &'a str),
    Unknown(&'a str),
    MissingName,
}

fn is_known_directive(text: &str) -> bool {
    matches!(parse_directive_head(text), Some(DirectiveHead::Known(_, _)))
}

fn parse_directive_head(text: &str) -> Option<DirectiveHead<'_>> {
    let rest = text.strip_prefix('@')?;
    let Some((name, tail)) = split_bare_word(rest) else {
        return Some(DirectiveHead::MissingName);
    };
    let head = match name {
        "law" => DirectiveHead::Known(DirectiveKind::Law, tail),
        "bound" => DirectiveHead::Known(DirectiveKind::Bound, tail),
        other => DirectiveHead::Unknown(other),
    };
    Some(head)
}

impl QueryDirectives {
    fn add(&mut self, text: &str, span: TextSpan) -> Result<(), FrontendError> {
        match parse_directive_head(text) {
            Some(DirectiveHead::Known(DirectiveKind::Law, tail)) => {
                let law = parse_law(tail, span)?;
                self.laws.push(SpannedLaw { law, span });
            }
            Some(DirectiveHead::Known(DirectiveKind::Bound, tail)) => {
                let bound = parse_bound(tail, span)?;
                if self.bound_override.is_some() {
                    return Err(FrontendError::DuplicateBoundDirective { span });
                }
                let Some(bound) = VerificationBound::new(bound) else {
                    return Err(FrontendError::InvalidBound { max_bound: 0, span: Some(span) });
                };
                self.bound_override = Some((bound, span));
            }
            Some(DirectiveHead::Unknown(name)) => {
                return Err(FrontendError::UnknownDirective { name: name.to_owned(), span });
            }
            Some(DirectiveHead::MissingName) | None => {
                return Err(syntax_error(span, "expected directive name after `@`"));
            }
        }
        Ok(())
    }
}

fn syntax_error(span: TextSpan, message: impl Into<String>) -> FrontendError {
    FrontendError::InvalidDirectiveSyntax { message: message.into(), span }
}

fn parse_bound(tail: &str, span: TextSpan) -> Result<usize, FrontendError> {
    let arg = strip_required_whitespace(tail).ok_or_else(|| {
        syntax_error(span, "expected whitespace and positive integer after `@bound`")
    })?;
    if !arg.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(syntax_error(
            span,
            format!("invalid `@bound` value `{arg}`; expected a positive integer"),
        ));
    }
    arg.parse().map_err(|_| {
        syntax_error(span, format!("`@bound` value `{arg}` exceeds maximum supported bound"))
    })
}

fn parse_law(tail: &str, span: TextSpan) -> Result<ParsedLaw, FrontendError> {
    let args = strip_required_whitespace(tail).ok_or_else(|| {
        syntax_error(span, "expected whitespace and law specification after `@law`")
    })?;
    let mut parser = LawParser { rest: args, span };
    let law = match parser.bare_word() {
        Some("unique") => parser.unique(),
        Some("not_null") => parser.not_null(),
        Some("preserves_sum") => parser.preserves_sum(),
        Some(other) => Err(syntax_error(
            span,
            format!("unknown law `{other}`; expected `unique`, `not_null`, or `preserves_sum`"),
        )),
        None => {
            Err(syntax_error(span, "expected law kind (`unique`, `not_null`, or `preserves_sum`)"))
        }
    }?;
    parser.skip_whitespace();
    if !parser.rest.is_empty() {
        return Err(syntax_error(span, format!("unexpected trailing token `{}`", parser.rest)));
    }
    Ok(law)
}

fn strip_required_whitespace(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(SPACE_OR_TAB)?.trim_start_matches(SPACE_OR_TAB);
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
    span: TextSpan,
}

impl<'a> LawParser<'a> {
    fn err(&self, message: impl Into<String>) -> FrontendError {
        syntax_error(self.span, message)
    }

    fn unique(&mut self) -> Result<ParsedLaw, FrontendError> {
        self.token("(")?;
        if self.eat_nulls_distinct_option() {
            return Err(
                self.err("`unique` law requires at least one column before `nulls_distinct`")
            );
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
        Ok(ParsedLaw::Unique { columns, nulls_distinct })
    }

    fn not_null(&mut self) -> Result<ParsedLaw, FrontendError> {
        self.token("(")?;
        let column = ColumnName::new(self.ident()?);
        self.token(")")?;
        Ok(ParsedLaw::NotNull { column })
    }

    fn preserves_sum(&mut self) -> Result<ParsedLaw, FrontendError> {
        self.token("(")?;
        let first = self.ident()?;
        self.rest = self.rest.strip_prefix('.').ok_or_else(|| self.err("expected `.`"))?;
        let second = self.adjacent_ident()?;
        let (input_table, input_column) = if let Some(rest) = self.rest.strip_prefix('.') {
            self.rest = rest;
            let third = self.adjacent_ident()?;
            if let Some(after_third_dot) = self.rest.strip_prefix('.') {
                self.rest = after_third_dot;
                let _ = self.adjacent_ident()?;
                return Err(self.err(
                    "catalog-qualified table name is not supported; expected table.column or schema.table.column",
                ));
            }
            (
                TableQualifier::qualified(SchemaName::new(first), RelationName::new(second)),
                ColumnName::new(third),
            )
        } else {
            (TableQualifier::unqualified(RelationName::new(first)), ColumnName::new(second))
        };
        self.token("->")?;
        let output_column = ColumnName::new(self.ident()?);
        self.token(")")?;
        Ok(ParsedLaw::PreservesSum { input_table, input_column, output_column })
    }

    fn eat_nulls_distinct_option(&mut self) -> bool {
        let start = self.rest;
        let found = self.eat("nulls_distinct") && self.eat("=");
        if !found {
            self.rest = start;
        }
        found
    }

    fn bool_value(&mut self) -> Result<bool, FrontendError> {
        self.skip_whitespace();
        match self.bare_word() {
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(other) => Err(self.err(format!(
                "invalid `nulls_distinct` value `{other}`; expected `true` or `false`"
            ))),
            None => Err(self.err("expected `true` or `false` for `nulls_distinct`")),
        }
    }

    fn ident(&mut self) -> Result<String, FrontendError> {
        self.skip_whitespace();
        self.adjacent_ident()
    }

    fn adjacent_ident(&mut self) -> Result<String, FrontendError> {
        if let Some(quoted) = self.rest.strip_prefix('"') {
            return self.quoted_ident(quoted);
        }
        // SQL unquoted identifiers fold ASCII letters to lowercase.
        self.bare_word().map(str::to_ascii_lowercase).ok_or_else(|| self.err("expected identifier"))
    }

    fn quoted_ident(&mut self, quoted: &'a str) -> Result<String, FrontendError> {
        let close =
            closing_quote(quoted, '"').ok_or_else(|| self.err("unterminated quoted identifier"))?;
        let ident = quoted.get(..close).unwrap_or_default().replace("\"\"", "\"");
        if ident.is_empty() {
            return Err(self.err("quoted identifier cannot be empty"));
        }
        self.rest = quoted.get(close + 1..).unwrap_or_default();
        Ok(ident)
    }

    fn bare_word(&mut self) -> Option<&'a str> {
        let (word, rest) = split_bare_word(self.rest)?;
        self.rest = rest;
        Some(word)
    }

    fn eat(&mut self, token: &str) -> bool {
        self.skip_whitespace();
        let Some(rest) = self.rest.strip_prefix(token) else { return false };
        self.rest = rest;
        true
    }

    fn token(&mut self, token: &str) -> Result<(), FrontendError> {
        if self.eat(token) { Ok(()) } else { Err(self.err(format!("expected `{token}`"))) }
    }

    fn skip_whitespace(&mut self) {
        self.rest = self.rest.trim_start_matches(SPACE_OR_TAB);
    }
}
