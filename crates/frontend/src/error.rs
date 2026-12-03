use miette::{NamedSource, Report};
use sqlws_ir::{IrError, TableName};

use crate::span::TextSpan;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ErrorSource {
    Schema,
    Query,
}

#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub enum FrontendError {
    #[error("TOML parse error: {message}")]
    TomlParse { message: String, span: Option<TextSpan> },

    #[error("schema must define at least one table")]
    EmptyCatalog,

    #[error("duplicate table name `{0}`")]
    DuplicateTableName(TableName),

    #[error("{0}")]
    SchemaIr(#[source] IrError),

    #[error("invalid verification bound {max_bound}: bound must be at least 1")]
    InvalidBound { max_bound: usize, r#source: ErrorSource, span: Option<TextSpan> },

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
    SqlParse { message: String, span: Option<TextSpan> },

    #[error("query contains no SQL statement")]
    EmptyQuery,

    #[error("expected a single SQL statement, found {count}")]
    MultipleStatements { count: usize, span: Option<TextSpan> },

    #[error("unsupported SQL construct: {construct}")]
    UnsupportedConstruct { construct: String, span: Option<TextSpan> },

    #[error("expression `{expr}` in SELECT list requires an explicit AS alias")]
    MissingAlias { expr: String, span: Option<TextSpan> },

    #[error("invalid 64-bit integer literal `{raw}`")]
    InvalidIntegerLiteral { raw: String, span: Option<TextSpan> },

    #[error("{source}")]
    SpannedIr {
        #[source]
        source: IrError,
        span: Option<TextSpan>,
    },
}

impl FrontendError {
    #[must_use]
    pub fn error_source(&self) -> ErrorSource {
        match self {
            Self::TomlParse { .. }
            | Self::EmptyCatalog
            | Self::DuplicateTableName(_)
            | Self::SchemaIr(_) => ErrorSource::Schema,
            Self::InvalidBound { source, .. } => *source,
            Self::UnknownDirective { .. }
            | Self::InvalidDirectiveSyntax { .. }
            | Self::UnsupportedDirectiveStyle { .. }
            | Self::DirectiveAfterSql { .. }
            | Self::DuplicateBoundDirective { .. }
            | Self::NoLawsDeclared
            | Self::SqlParse { .. }
            | Self::EmptyQuery
            | Self::MultipleStatements { .. }
            | Self::UnsupportedConstruct { .. }
            | Self::MissingAlias { .. }
            | Self::InvalidIntegerLiteral { .. }
            | Self::SpannedIr { .. } => ErrorSource::Query,
        }
    }

    #[must_use]
    pub fn span(&self) -> Option<TextSpan> {
        match self {
            Self::TomlParse { span, .. }
            | Self::InvalidBound { span, .. }
            | Self::SqlParse { span, .. }
            | Self::MultipleStatements { span, .. }
            | Self::UnsupportedConstruct { span, .. }
            | Self::MissingAlias { span, .. }
            | Self::InvalidIntegerLiteral { span, .. }
            | Self::SpannedIr { span, .. } => *span,
            Self::UnknownDirective { span, .. }
            | Self::InvalidDirectiveSyntax { span, .. }
            | Self::UnsupportedDirectiveStyle { span }
            | Self::DirectiveAfterSql { span }
            | Self::DuplicateBoundDirective { span } => Some(*span),
            Self::EmptyCatalog
            | Self::DuplicateTableName(_)
            | Self::SchemaIr(_)
            | Self::NoLawsDeclared
            | Self::EmptyQuery => None,
        }
    }

    #[must_use]
    pub fn into_miette_report(
        self,
        source_name: impl Into<String>,
        source_text: impl Into<String>,
    ) -> Report {
        let span = self.span().map(Into::into);
        let source_name: String = source_name.into();
        let source_text: String = source_text.into();
        Report::new(FrontendDiagnostic(self, NamedSource::new(source_name, source_text), span))
    }
}

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("{0}")]
struct FrontendDiagnostic(
    FrontendError,
    #[source_code] NamedSource<String>,
    #[label] Option<miette::SourceSpan>,
);

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use miette::NarratableReportHandler;
    use sqlws_ir::{IrError, TableName};

    use super::{ErrorSource, FrontendError};
    use crate::span::TextSpan;

    #[test]
    fn invalid_bound_exposes_source_field_without_std_error_source() {
        let schema_err =
            FrontendError::InvalidBound { max_bound: 0, source: ErrorSource::Schema, span: None };
        assert_eq!(schema_err.error_source(), ErrorSource::Schema);
        assert_eq!(schema_err.span(), None);
        assert!(schema_err.source().is_none());

        let span = TextSpan { offset: 3, len: 8 };
        let query_err = FrontendError::InvalidBound {
            max_bound: 0,
            source: ErrorSource::Query,
            span: Some(span),
        };
        assert_eq!(query_err.error_source(), ErrorSource::Query);
        assert_eq!(query_err.span(), Some(span));
        assert!(query_err.source().is_none());
    }

    #[test]
    fn ir_variants_chain_std_error_source() {
        let schema_ir = FrontendError::SchemaIr(IrError::EmptyUniqueColumns);
        assert_eq!(schema_ir.error_source(), ErrorSource::Schema);
        assert_eq!(schema_ir.span(), None);
        assert!(schema_ir.source().is_some());

        let span = TextSpan { offset: 7, len: 5 };
        let spanned_ir = FrontendError::SpannedIr {
            source: IrError::UnknownTable(TableName::new("ghost")),
            span: Some(span),
        };
        assert_eq!(spanned_ir.error_source(), ErrorSource::Query);
        assert_eq!(spanned_ir.span(), Some(span));
        assert!(spanned_ir.source().is_some());
    }

    #[test]
    fn error_source_and_span_cover_directive_and_query_variants() {
        let span = TextSpan { offset: 0, len: 10 };
        let directive_err = FrontendError::UnknownDirective { name: String::from("foo"), span };
        assert_eq!(directive_err.error_source(), ErrorSource::Query);
        assert_eq!(directive_err.span(), Some(span));

        let unspanned = FrontendError::NoLawsDeclared;
        assert_eq!(unspanned.error_source(), ErrorSource::Query);
        assert_eq!(unspanned.span(), None);
    }

    #[test]
    fn into_miette_report_attaches_label_only_when_span_is_present() {
        let sql = "-- @bogus\nSELECT 1";
        let span = TextSpan { offset: 3, len: 6 };
        let spanned = FrontendError::UnknownDirective { name: String::from("bogus"), span };
        let report = spanned.into_miette_report("query.sql", sql);
        assert_eq!(report.to_string(), "unknown directive `@bogus`");
        assert!(report.source_code().is_some());
        let labels: Vec<_> =
            report.labels().expect("spanned report should expose labels").collect();
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].offset(), span.offset);
        assert_eq!(labels[0].len(), span.len);

        let mut rendered = String::new();
        NarratableReportHandler::new()
            .render_report(&mut rendered, &*report)
            .expect("narratable handler should render spanned report");
        assert!(rendered.contains("Begin snippet for query.sql"));
        assert!(!rendered.contains("Caused by:"), "unexpected duplicate cause:\n{rendered}");

        let unspanned_report = FrontendError::EmptyQuery.into_miette_report("empty.sql", "");
        assert_eq!(unspanned_report.labels().map_or(0, Iterator::count), 0);
        let mut unspanned_rendered = String::new();
        NarratableReportHandler::new()
            .render_report(&mut unspanned_rendered, &*unspanned_report)
            .expect("narratable handler should render unspanned report");
        assert!(!unspanned_rendered.contains("Begin snippet"));
    }
}
