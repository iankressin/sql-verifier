use sqlws_ir::{IrError, SqlType, TableName};
use sqlws_laws::{HostError, LawError};

use crate::lower::{CastType, JoinUsingError, RangeError};
use crate::numeric::NumericError;
use crate::span::TextSpan;
use crate::temporal::TemporalError;

#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub enum FrontendError {
    #[error("TOML parse error: {message}")]
    TomlParse { message: String, span: Option<TextSpan> },

    #[error("schema must define at least one table")]
    EmptyCatalog,

    #[error("duplicate table name `{0}`")]
    DuplicateTableName(TableName),

    #[error("invalid verification bound {max_bound}: bound must be at least 1")]
    InvalidBound { max_bound: usize, span: Option<TextSpan> },

    #[error("unknown directive `@{name}`")]
    UnknownDirective { name: String, span: TextSpan },

    #[error("invalid directive syntax: {message}")]
    InvalidDirectiveSyntax { message: String, span: TextSpan },

    #[error("unsupported directive style: directives must use `-- @...` line comments")]
    UnsupportedDirectiveStyle { span: TextSpan },

    #[error("directive must appear before SQL statements")]
    DirectiveAfterSql { span: TextSpan },

    #[error("duplicate `@bound` directive")]
    DuplicateBoundDirective { span: TextSpan },

    #[error("query must declare at least one law directive")]
    NoLawsDeclared,

    #[error("SQL parse error: {message}")]
    SqlParse { message: String },

    #[error("query contains no SQL statement")]
    EmptyQuery,

    #[error("expected a single SQL statement, found {count}")]
    MultipleStatements { count: usize, span: Option<TextSpan> },

    #[error("unsupported SQL construct: {construct}")]
    UnsupportedConstruct { construct: String, span: Option<TextSpan> },

    #[error("expression `{expr}` in SELECT list requires an explicit AS alias")]
    MissingAlias { expr: String, span: Option<TextSpan> },

    #[error("{source}")]
    InvalidNumeric {
        #[source]
        source: NumericError,
        span: Option<TextSpan>,
    },

    #[error("{source}")]
    InvalidTemporalLiteral {
        #[source]
        source: TemporalError,
        span: Option<TextSpan>,
    },

    #[error("cannot cast type {from} to {to}")]
    InvalidCast { from: SqlType, to: CastType, span: Option<TextSpan> },

    #[error("{source}")]
    InvalidRange {
        #[source]
        source: RangeError,
        span: Option<TextSpan>,
    },

    #[error("{source}")]
    InvalidJoinUsing {
        #[source]
        source: JoinUsingError,
        span: Option<TextSpan>,
    },

    #[error("{source}")]
    Ir {
        #[source]
        source: IrError,
        span: Option<TextSpan>,
    },

    #[error("{source}")]
    Law {
        #[source]
        source: LawError,
        span: Option<TextSpan>,
    },
}

impl FrontendError {
    #[must_use]
    pub fn span(&self) -> Option<TextSpan> {
        match self {
            Self::TomlParse { span, .. }
            | Self::InvalidBound { span, .. }
            | Self::MultipleStatements { span, .. }
            | Self::UnsupportedConstruct { span, .. }
            | Self::MissingAlias { span, .. }
            | Self::InvalidNumeric { span, .. }
            | Self::InvalidTemporalLiteral { span, .. }
            | Self::InvalidCast { span, .. }
            | Self::InvalidRange { span, .. }
            | Self::InvalidJoinUsing { span, .. }
            | Self::Ir { span, .. }
            | Self::Law { span, .. } => *span,
            Self::UnknownDirective { span, .. }
            | Self::InvalidDirectiveSyntax { span, .. }
            | Self::UnsupportedDirectiveStyle { span }
            | Self::DirectiveAfterSql { span }
            | Self::DuplicateBoundDirective { span } => Some(*span),
            Self::EmptyCatalog
            | Self::DuplicateTableName(_)
            | Self::NoLawsDeclared
            | Self::SqlParse { .. }
            | Self::EmptyQuery => None,
        }
    }
}

pub(crate) fn law_error(error: LawError, span: Option<TextSpan>) -> FrontendError {
    match error {
        LawError::Ir(source) | LawError::Host(HostError::Ir(source)) => {
            FrontendError::Ir { source, span }
        }
        LawError::Host(HostError::UnknownTable(table)) => {
            FrontendError::Ir { source: IrError::UnknownTable(table.qualifier()), span }
        }
        source @ (LawError::UnknownLaw { .. }
        | LawError::FormNotOpen { .. }
        | LawError::UnknownField { .. }
        | LawError::MissingField { .. }
        | LawError::WrongKind { .. }
        | LawError::UnreadField { .. }
        | LawError::NotSummable { .. }
        | LawError::NotNumeric { .. }
        | LawError::FilteredRefused { .. }
        | LawError::KeyTypeMismatch { .. }
        | LawError::NotOrderable { .. }
        | LawError::BoundTypeMismatch { .. }
        | LawError::World(_)) => FrontendError::Law { source, span },
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use sqlws_ir::{ColumnName, IrError, LawName, RelationName, SqlType, TableName};
    use sqlws_laws::{FilterRefusal, Form, HostError, LawError, TableRef};

    use super::{FrontendError, law_error};
    use crate::lower::{JoinSide, JoinUsingError};
    use crate::span::TextSpan;

    #[test]
    fn invalid_bound_reports_optional_span_without_std_error_source() {
        let schema_err = FrontendError::InvalidBound { max_bound: 0, span: None };
        assert_eq!(schema_err.span(), None);
        assert!(schema_err.source().is_none());

        let span = TextSpan { offset: 3, len: 8 };
        let query_err = FrontendError::InvalidBound { max_bound: 0, span: Some(span) };
        assert_eq!(query_err.span(), Some(span));
        assert!(query_err.source().is_none());
    }

    #[test]
    fn ir_variant_chains_std_error_source_with_optional_span() {
        let unspanned = FrontendError::Ir { source: IrError::EmptyUniqueColumns, span: None };
        assert_eq!(unspanned.span(), None);
        assert!(unspanned.source().is_some());

        let span = TextSpan { offset: 7, len: 5 };
        let spanned = FrontendError::Ir {
            source: IrError::UnknownTable(TableName::public("ghost").qualifier()),
            span: Some(span),
        };
        assert_eq!(spanned.span(), Some(span));
        assert!(spanned.source().is_some());
    }

    #[test]
    fn invalid_join_using_chains_source_and_reports_span() {
        let span = TextSpan { offset: 12, len: 8 };
        let err = FrontendError::InvalidJoinUsing {
            source: JoinUsingError::MissingColumn {
                column: ColumnName::new("order_id"),
                side: JoinSide::Right,
            },
            span: Some(span),
        };
        assert_eq!(err.span(), Some(span));
        assert!(err.source().is_some());
        assert_eq!(
            err.to_string(),
            "column `order_id` specified in USING clause does not exist in right table"
        );
    }

    #[test]
    fn span_covers_directive_sql_parse_and_unspanned_variants() {
        let span = TextSpan { offset: 0, len: 10 };
        let directive_err = FrontendError::UnknownDirective { name: String::from("foo"), span };
        assert_eq!(directive_err.span(), Some(span));

        assert_eq!(FrontendError::NoLawsDeclared.span(), None);
        assert_eq!(FrontendError::SqlParse { message: String::from("syntax error") }.span(), None);
    }

    #[test]
    fn law_error_keeps_ir_values_and_wraps_registry_errors() {
        let span = Some(TextSpan { offset: 3, len: 9 });
        let ghost = TableRef { schema: None, name: RelationName::new("ghost") };
        let unknown = IrError::UnknownTable(ghost.qualifier());

        assert_eq!(
            law_error(LawError::Ir(IrError::EmptyUniqueColumns), None),
            FrontendError::Ir { source: IrError::EmptyUniqueColumns, span: None }
        );
        assert_eq!(
            law_error(LawError::Host(HostError::Ir(unknown.clone())), span),
            FrontendError::Ir { source: unknown.clone(), span }
        );
        assert_eq!(
            law_error(LawError::Host(HostError::UnknownTable(ghost)), span),
            FrontendError::Ir { source: unknown, span }
        );

        let not_open = LawError::FormNotOpen { law: LawName::new("foreign_key"), form: Form::Law };
        let err = law_error(not_open.clone(), span);
        assert_eq!(err, FrontendError::Law { source: not_open, span });
        assert_eq!(err.to_string(), "`foreign_key` has no law form");
        assert_eq!(err.span(), span);
        assert!(err.source().is_some());

        let law = LawName::new("preserves_count");
        let not_summable = LawError::NotSummable {
            law: law.clone(),
            column: ColumnName::new("label"),
            actual: SqlType::Text,
        };
        assert_eq!(
            law_error(not_summable.clone(), span),
            FrontendError::Law { source: not_summable, span }
        );

        let not_numeric = LawError::NotNumeric {
            law: LawName::new("finite"),
            column: ColumnName::new("qty"),
            actual: SqlType::Int,
        };
        assert_eq!(
            law_error(not_numeric.clone(), span),
            FrontendError::Law { source: not_numeric, span }
        );

        let refused =
            LawError::FilteredRefused { law: law.clone(), reason: FilterRefusal::InAxiom };
        assert_eq!(
            law_error(refused.clone(), None),
            FrontendError::Law { source: refused, span: None }
        );

        let mismatch = LawError::KeyTypeMismatch {
            law,
            input: ColumnName::new("block_hash"),
            input_type: SqlType::Text,
            output: ColumnName::new("number"),
            output_type: SqlType::Int,
        };
        assert_eq!(
            law_error(mismatch.clone(), span),
            FrontendError::Law { source: mismatch, span }
        );
    }

    #[test]
    fn law_error_wraps_range_bound_errors() {
        let span = Some(TextSpan { offset: 3, len: 9 });
        let no_overlap = LawName::new("no_overlap");
        let not_orderable = LawError::NotOrderable {
            law: no_overlap.clone(),
            column: ColumnName::new("token"),
            actual: SqlType::Text,
        };
        assert_eq!(
            law_error(not_orderable.clone(), span),
            FrontendError::Law { source: not_orderable, span }
        );

        let bounds = LawError::BoundTypeMismatch {
            law: no_overlap,
            start: ColumnName::new("open_date"),
            start_type: SqlType::Date,
            end: ColumnName::new("close_time"),
            end_type: SqlType::Timestamp,
        };
        assert_eq!(
            law_error(bounds.clone(), None),
            FrontendError::Law { source: bounds, span: None }
        );
    }
}
