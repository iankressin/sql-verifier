mod foreign_key;
mod not_null;
mod unique;

use sqlws_ir::{Claim, LawName, Probe, TableName};

use crate::call::{Args, Call, Value};
use crate::example::Example;
use crate::host::TableRef;
use crate::label::label;
use crate::law::{Law, LawDoc, LawError};
use crate::params::{Form, Forms, Params};
use crate::shared::world::World;
use crate::site::Site;

#[derive(Debug, Clone, Copy)]
pub(crate) struct LawDef {
    pub(crate) doc: LawDoc,
    pub(crate) params: Params,
    pub(crate) forms: Forms,
    pub(crate) probes: fn(&mut Args<'_>, &Site<'_>) -> Result<Vec<Probe>, LawError>,
    pub(crate) holds: fn(&mut Args<'_>, &Site<'_>, &World<'_>) -> Result<bool, LawError>,
    pub(crate) candidates: fn(&Site<'_>) -> Vec<Call>,
    pub(crate) examples: fn() -> Vec<Example>,
}

impl LawDef {
    pub(crate) const fn of<L: Law>(forms: Forms) -> Self {
        Self {
            doc: L::DOC,
            params: L::PARAMS,
            forms,
            probes: probes_of::<L>,
            holds: holds_of::<L>,
            candidates: L::candidates,
            examples: L::examples,
        }
    }
}

fn probes_of<L: Law>(args: &mut Args<'_>, site: &Site<'_>) -> Result<Vec<Probe>, LawError> {
    L::bind(args, site)?.probes(site)
}

fn holds_of<L: Law>(
    args: &mut Args<'_>,
    site: &Site<'_>,
    world: &World<'_>,
) -> Result<bool, LawError> {
    Ok(L::bind(args, site)?.holds(world)?)
}

pub(crate) const REGISTRY: &[LawDef] = &[
    LawDef::of::<unique::Unique>(Forms::Both),
    LawDef::of::<not_null::NotNull>(Forms::Both),
    LawDef::of::<foreign_key::ForeignKey>(Forms::Axiom),
];

pub(crate) fn bound<T>(
    def: &LawDef,
    call: &Call,
    site: &Site<'_>,
    run: impl FnOnce(&mut Args<'_>) -> Result<T, LawError>,
) -> Result<T, LawError> {
    let law = || call.law().clone();
    if !def.forms.has(site.form) {
        return Err(LawError::FormNotOpen { law: law(), form: site.form });
    }
    let fields = def.params.fields(site.form);
    if let Some((field, _)) = call.fields().find(|(field, _)| !fields.contains(field)) {
        return Err(LawError::UnknownField { law: law(), field: field.to_owned() });
    }
    let mut args = Args::new(call);
    if site.form == Form::Axiom {
        args.mark_read(def.params.subject.table);
        args.mark_read(def.params.subject.schema);
    }
    let result = run(&mut args)?;
    if let Some(field) = args.first_unread() {
        return Err(LawError::UnreadField { law: law(), field: field.to_owned() });
    }
    Ok(result)
}

#[must_use]
pub fn names() -> Vec<LawName> {
    REGISTRY.iter().map(|def| LawName::new(def.doc.name)).collect()
}

/// # Errors
/// Returns [`LawError::UnknownLaw`] when no law has that name.
pub fn params(law: &LawName) -> Result<Params, LawError> {
    Ok(entry(law)?.params)
}

/// # Errors
/// Returns [`LawError::UnknownLaw`] when no law has that name.
pub fn forms(law: &LawName) -> Result<Forms, LawError> {
    Ok(entry(law)?.forms)
}

/// # Errors
/// Returns [`LawError::UnknownLaw`] when no law has that name.
pub fn examples(law: &LawName) -> Result<Vec<Example>, LawError> {
    Ok((entry(law)?.examples)())
}

/// # Errors
/// Returns [`LawError::UnknownLaw`] when no law has that name.
pub fn candidates(law: &LawName, site: &Site<'_>) -> Result<Vec<Call>, LawError> {
    Ok((entry(law)?.candidates)(site))
}

/// # Errors
/// Returns [`LawError`] when the law is unknown or the call lacks its subject table.
pub fn axiom_subject(call: &Call) -> Result<TableRef, LawError> {
    let subject = entry(call.law())?.params.subject;
    Args::new(call).table(subject.table, subject.schema)
}

/// # Errors
/// Returns [`LawError::UnknownLaw`] when no law has that name.
pub fn as_axiom(call: &Call, table: &TableName) -> Result<Call, LawError> {
    let subject = entry(call.law())?.params.subject;
    Ok(call
        .clone()
        .with(subject.table, Value::Table(table.name().clone()))
        .with(subject.schema, Value::Schema(table.schema().clone())))
}

/// # Errors
/// Returns [`LawError`] when the call does not fit the law's parameters or its site.
pub fn bind(call: &Call, site: &Site<'_>) -> Result<Vec<Claim>, LawError> {
    let def = entry(call.law())?;
    let probes = bound(def, call, site, |args| (def.probes)(args, site))?;
    let label = label(&def.params, call, site)?;
    Ok(vec![Claim { label, probes }])
}

/// # Errors
/// Returns [`LawError`] when the call does not bind or the world lacks what the law reads.
pub fn holds(call: &Call, site: &Site<'_>, world: &World<'_>) -> Result<bool, LawError> {
    let def = entry(call.law())?;
    bound(def, call, site, |args| (def.holds)(args, site, world))
}

fn entry(law: &LawName) -> Result<&'static LawDef, LawError> {
    REGISTRY
        .iter()
        .find(|def| def.doc.name == law.as_str())
        .ok_or_else(|| LawError::UnknownLaw { law: law.clone() })
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{
        Axiom, Catalog, Claim, ClaimLabel, ColumnName, IrError, JoinKind, LawName, Message, Piece,
        Probe, RelationName, SchemaName, SqlType, TableName, validate_plan,
    };

    use super::{
        LawDef, as_axiom, axiom_subject, bind, bound, examples, forms, holds, names, params,
    };
    use crate::call::{Args, Call, Value};
    use crate::example::Example;
    use crate::host::{Host, HostError, TableRef};
    use crate::law::{Law, LawDoc, LawError};
    use crate::params::{Form, Forms, Param, Params, SubjectFields};
    use crate::relation::Relation;
    use crate::shared::logic::always;
    use crate::shared::world::{World, WorldError};
    use crate::site::Site;
    use crate::testing::{PublicHost, public_catalog};

    fn t() -> TableName {
        TableName::public("t")
    }

    fn catalog() -> Catalog {
        public_catalog(&[(
            "t",
            &[("a", SqlType::Int), ("b", SqlType::Text), ("copies", SqlType::Int)],
        )])
    }

    fn call(law: &str, values: Vec<(&str, Value)>) -> Call {
        values
            .into_iter()
            .fold(Call::new(LawName::new(law)), |call, (field, value)| call.with(field, value))
    }

    fn unique(columns: &[&str]) -> Call {
        call("unique", vec![("columns", Value::columns(columns))])
    }

    fn not_null(column: &str) -> Call {
        call("not_null", vec![("column", Value::column(column))])
    }

    fn in_form(call: &Call, form: Form) -> Call {
        match form {
            Form::Law => call.clone(),
            Form::Axiom => as_axiom(call, &t()).unwrap(),
        }
    }

    fn at_t<T>(form: Form, run: impl FnOnce(&Catalog, &Site<'_>) -> T) -> T {
        let catalog = catalog();
        let host = PublicHost { catalog: &catalog };
        let subject = match form {
            Form::Law => {
                let scan = Relation::from_table(&catalog, &t()).unwrap().into_plan();
                Relation::from_plan(&catalog, scan).unwrap()
            }
            Form::Axiom => host.relation(&TableRef::of(&t())).unwrap(),
        };
        run(&catalog, &Site { subject: &subject, host: &host, form })
    }

    fn bind_at_t(form: Form, call: &Call) -> Result<Vec<Claim>, LawError> {
        at_t(form, |_, site| bind(&in_form(call, form), site))
    }

    fn one_claim(form: Form, call: &Call) -> Claim {
        let claims = bind_at_t(form, call).unwrap();
        assert_eq!(claims.len(), 1, "{call:?}");
        claims.into_iter().next().unwrap()
    }

    fn label_text(form: Form, call: &Call) -> String {
        one_claim(form, call).label.text
    }

    fn with_nulls_distinct(call: Call) -> Call {
        call.with("nulls_distinct", Value::Flag(true))
    }

    fn column_names(names: &[&str]) -> Vec<ColumnName> {
        names.iter().copied().map(ColumnName::new).collect()
    }

    #[test]
    fn labels_equal_todays_display() {
        let flag_false = unique(&["a"]).with("nulls_distinct", Value::Flag(false));
        let law_cases = [
            (unique(&["a", "b"]), "unique(a, b)"),
            (with_nulls_distinct(unique(&["a", "b"])), "unique(a, b, nulls_distinct = true)"),
            (flag_false, "unique(a)"),
            (not_null("a"), "not_null(a)"),
        ];
        for (call, expected) in &law_cases {
            assert_eq!(label_text(Form::Law, call), *expected);
        }
        let axiom_cases = [
            (unique(&["a", "b"]), "unique(public.t.a, public.t.b)"),
            (with_nulls_distinct(unique(&["a"])), "unique(public.t.a, nulls_distinct = true)"),
            (not_null("a"), "not_null(public.t.a)"),
        ];
        for (call, expected) in &axiom_cases {
            assert_eq!(label_text(Form::Axiom, call), *expected);
        }
    }

    #[test]
    fn labels_print_as_the_ir_display_does() {
        let law =
            sqlws_ir::Law::Unique { columns: column_names(&["a", "b"]), nulls_distinct: true };
        let axiom =
            Axiom::Unique { table: t(), columns: column_names(&["a"]), nulls_distinct: true };
        let not_null_axiom = Axiom::NotNull { table: t(), column: ColumnName::new("a") };
        let not_null_law = sqlws_ir::Law::NotNull { column: ColumnName::new("a") };
        assert_eq!(
            label_text(Form::Law, &with_nulls_distinct(unique(&["a", "b"]))),
            law.to_string()
        );
        assert_eq!(
            label_text(Form::Axiom, &with_nulls_distinct(unique(&["a"]))),
            axiom.to_string()
        );
        assert_eq!(label_text(Form::Law, &not_null("a")), not_null_law.to_string());
        assert_eq!(label_text(Form::Axiom, &not_null("a")), not_null_axiom.to_string());
    }

    #[test]
    fn labels_name_the_law_and_the_subject_table_in_axiom_form() {
        let law_label = one_claim(Form::Law, &unique(&["a"])).label;
        let axiom_label = one_claim(Form::Axiom, &unique(&["a"])).label;
        let expected = |text: &str, on| ClaimLabel {
            law: LawName::new("unique"),
            text: text.to_owned(),
            part_of: None,
            on,
        };
        assert_eq!(law_label, expected("unique(a)", None));
        assert_eq!(axiom_label, expected("unique(public.t.a)", Some(t())));
    }

    #[test]
    fn bind_rejects_a_bad_call() {
        let law = |name: &str| LawName::new(name);
        assert_eq!(
            bind_at_t(Form::Law, &call("nope", vec![])),
            Err(LawError::UnknownLaw { law: law("nope") })
        );
        assert_eq!(
            bind_at_t(Form::Law, &not_null("a").with("nulls_distinct", Value::Flag(true))),
            Err(LawError::UnknownField {
                law: law("not_null"),
                field: String::from("nulls_distinct")
            })
        );
        assert_eq!(
            bind_at_t(Form::Law, &not_null("a").with("table", Value::table("t"))),
            Err(LawError::UnknownField { law: law("not_null"), field: String::from("table") })
        );
        assert_eq!(
            bind_at_t(Form::Law, &call("not_null", vec![])),
            Err(LawError::MissingField { law: law("not_null"), field: "column" })
        );
        assert_eq!(
            bind_at_t(Form::Law, &call("not_null", vec![("column", Value::Flag(true))])),
            Err(LawError::WrongKind {
                law: law("not_null"),
                field: "column",
                expected: "a column"
            })
        );
    }

    #[test]
    fn bind_rejects_values_of_another_kind() {
        let law = LawName::new("unique");
        assert_eq!(
            bind_at_t(Form::Law, &call("unique", vec![("columns", Value::column("a"))])),
            Err(LawError::WrongKind {
                law: law.clone(),
                field: "columns",
                expected: "a column list"
            })
        );
        assert_eq!(
            bind_at_t(Form::Law, &unique(&["a"]).with("nulls_distinct", Value::column("a"))),
            Err(LawError::WrongKind { law, field: "nulls_distinct", expected: "true or false" })
        );
    }

    #[derive(Debug, Clone)]
    struct ReadsNothing;

    impl Law for ReadsNothing {
        const DOC: LawDoc = LawDoc { name: "reads_nothing", meaning: "Reads no argument." };
        const PARAMS: Params = Params {
            positional: &[Param::Column("column")],
            options: &[],
            subject: SubjectFields::TABLE,
        };

        fn bind(_: &mut Args<'_>, _: &Site<'_>) -> Result<Self, LawError> {
            Ok(Self)
        }

        fn probes(&self, _: &Site<'_>) -> Result<Vec<Probe>, LawError> {
            Ok(Vec::new())
        }

        fn holds(&self, _: &World<'_>) -> Result<bool, WorldError> {
            Ok(true)
        }

        fn candidates(_: &Site<'_>) -> Vec<Call> {
            Vec::new()
        }

        fn examples() -> Vec<Example> {
            Vec::new()
        }
    }

    #[test]
    fn bind_reports_an_unread_field() {
        let def = LawDef::of::<ReadsNothing>(Forms::Both);
        let call = call("reads_nothing", vec![("column", Value::column("a"))]);
        let result =
            at_t(Form::Law, |_, site| bound(&def, &call, site, |args| (def.probes)(args, site)));
        assert_eq!(
            result,
            Err(LawError::UnreadField {
                law: LawName::new("reads_nothing"),
                field: String::from("column"),
            })
        );
    }

    #[test]
    fn bound_checks_the_form_before_the_fields() {
        let def = LawDef::of::<ReadsNothing>(Forms::Axiom);
        let call = call("reads_nothing", vec![("nope", Value::column("a"))]);
        let result =
            at_t(Form::Law, |_, site| bound(&def, &call, site, |args| (def.probes)(args, site)));
        assert_eq!(
            result,
            Err(LawError::FormNotOpen { law: LawName::new("reads_nothing"), form: Form::Law })
        );
    }

    #[test]
    fn unique_keeps_todays_validation_errors() {
        let empty = call("unique", vec![("columns", Value::Columns(Vec::new()))]);
        assert_eq!(bind_at_t(Form::Law, &empty), Err(LawError::Ir(IrError::EmptyUniqueColumns)));
        assert_eq!(
            bind_at_t(Form::Law, &unique(&["a", "zz", "a"])),
            Err(LawError::Ir(IrError::DuplicateColumnName(ColumnName::new("a"))))
        );
        for (form, expected) in [(Form::Law, "zz"), (Form::Axiom, "public.t.zz")] {
            let Err(LawError::Ir(IrError::UnknownColumn(column))) =
                bind_at_t(form, &unique(&["a", "zz"]))
            else {
                panic!("`unique(a, zz)` must name an unknown column in {form} form");
            };
            assert_eq!(column.to_string(), expected);
        }
    }

    #[test]
    fn bind_reports_an_ambiguous_output_column() {
        let catalog = catalog();
        let host = PublicHost { catalog: &catalog };
        let left = Relation::from_table(&catalog, &t()).unwrap();
        let right =
            Relation::from_table(&catalog, &t()).unwrap().rename(&RelationName::new("r")).unwrap();
        let subject = left.join(JoinKind::Inner, right, always()).unwrap();
        let site = Site { subject: &subject, host: &host, form: Form::Law };
        assert!(matches!(
            bind(&not_null("a"), &site),
            Err(LawError::Ir(IrError::AmbiguousColumn(column))) if column.as_str() == "a"
        ));
    }

    fn only_probe(form: Form, call: &Call) -> Probe {
        let claim = one_claim(form, call);
        assert_eq!(claim.probes.len(), 1, "{call:?}");
        claim.probes.into_iter().next().unwrap()
    }

    fn probe_columns(probe: &Probe) -> Vec<String> {
        let output = validate_plan(&catalog(), &probe.rows).unwrap();
        output.columns.iter().map(|column| column.name.to_string()).collect()
    }

    #[test]
    fn unique_on_a_column_named_copies() {
        for form in [Form::Law, Form::Axiom] {
            let probe = only_probe(form, &unique(&["copies"]));
            assert_eq!(probe_columns(&probe), ["copies", "copies_1"]);
            let copies = ColumnName::new("copies");
            let count = ColumnName::new("copies_1");
            let says = Message(vec![
                Piece::Text(String::from("copies = ")),
                Piece::Value(copies),
                Piece::Text(String::from(": ")),
                Piece::Count(count),
                Piece::Text(String::from(" rows")),
            ]);
            assert_eq!(probe.says, says);
        }
    }

    fn text(piece: &str) -> Piece {
        Piece::Text(piece.to_owned())
    }

    #[test]
    fn probes_validate_and_say_what_decisions_fixes() {
        let column = |name: &str| ColumnName::new(name);
        let unique_says = Message(vec![
            text("a = "),
            Piece::Value(column("a")),
            text(", b = "),
            Piece::Value(column("b")),
            text(": "),
            Piece::Count(column("copies")),
            text(" rows"),
        ]);
        for form in [Form::Law, Form::Axiom] {
            let not_null_probe = only_probe(form, &not_null("a"));
            assert_eq!(probe_columns(&not_null_probe), ["a", "b", "copies"]);
            assert_eq!(not_null_probe.says, Message(vec![text("a is NULL")]));
            let unique_probe = only_probe(form, &unique(&["a", "b"]));
            assert_eq!(probe_columns(&unique_probe), ["a", "b", "copies"]);
            assert_eq!(unique_probe.says, unique_says);
            let distinct_probe = only_probe(form, &with_nulls_distinct(unique(&["a", "b"])));
            assert_eq!(probe_columns(&distinct_probe), ["a", "b", "copies"]);
            assert_eq!(distinct_probe.says, unique_says);
        }
    }

    #[test]
    fn axiom_subject_and_as_axiom_round_trip() {
        for table in [t(), TableName::qualified("Billing", "Order Items")] {
            let axiom = as_axiom(&not_null("a"), &table).unwrap();
            assert_eq!(axiom.get("table"), Some(&Value::Table(table.name().clone())));
            assert_eq!(axiom.get("schema"), Some(&Value::Schema(table.schema().clone())));
            assert_eq!(axiom.get("column"), Some(&Value::column("a")));
            assert_eq!(axiom_subject(&axiom), Ok(TableRef::of(&table)));
        }
    }

    #[test]
    fn axiom_subject_reads_an_absent_schema_as_none() {
        let axiom = not_null("a").with("table", Value::table("t"));
        let expected = TableRef { schema: None, name: RelationName::new("t") };
        assert_eq!(axiom_subject(&axiom), Ok(expected));
        assert_eq!(
            axiom_subject(&not_null("a")),
            Err(LawError::MissingField { law: LawName::new("not_null"), field: "table" })
        );
        let schema_only = not_null("a").with("schema", Value::Schema(SchemaName::public()));
        assert_eq!(
            axiom_subject(&schema_only),
            Err(LawError::MissingField { law: LawName::new("not_null"), field: "table" })
        );
        let wrong_schema = axiom.with("schema", Value::column("public"));
        assert_eq!(
            axiom_subject(&wrong_schema),
            Err(LawError::WrongKind {
                law: LawName::new("not_null"),
                field: "schema",
                expected: "a schema",
            })
        );
    }

    fn first_form(law: &LawName) -> Form {
        match forms(law).unwrap() {
            Forms::Law | Forms::Both => Form::Law,
            Forms::Axiom => Form::Axiom,
        }
    }

    fn verdict_from_holds(law: &LawName, example: &Example) -> Result<bool, LawError> {
        let catalog = example.catalog();
        let host = PublicHost { catalog: &catalog };
        let subject = host.relation(&TableRef::of(&example.subject)).unwrap();
        let form = first_form(law);
        let call = match form {
            Form::Law => example.call.clone(),
            Form::Axiom => as_axiom(&example.call, &example.subject).unwrap(),
        };
        let dataset = example.dataset();
        let world = World::new(&dataset[&example.subject], &dataset);
        holds(&call, &Site { subject: &subject, host: &host, form }, &world)
    }

    #[test]
    fn every_example_gets_its_verdict_from_holds() {
        for law in names() {
            let examples = examples(&law).unwrap();
            assert!(!examples.is_empty(), "`{law}` has no example");
            for example in &examples {
                assert_eq!(example.call.law(), &law, "{}", example.name);
                let verdict = verdict_from_holds(&law, example);
                assert_eq!(verdict, Ok(example.holds), "`{law}` example `{}`", example.name);
            }
        }
    }

    #[test]
    fn names_follow_the_registry() {
        let names = names();
        assert_eq!(names[..2], [LawName::new("unique"), LawName::new("not_null")]);
        for law in &names {
            assert_eq!(params(law).unwrap(), super::entry(law).unwrap().params);
        }
        assert_eq!(
            params(&LawName::new("nope")),
            Err(LawError::UnknownLaw { law: LawName::new("nope") })
        );
    }

    fn bind_at(
        catalog: &Catalog,
        subject: &TableName,
        form: Form,
        call: &Call,
    ) -> Result<Vec<Claim>, LawError> {
        let relation = Relation::from_table(catalog, subject)?;
        let host = PublicHost { catalog };
        let site = Site { subject: &relation, host: &host, form };
        match form {
            Form::Law => bind(call, &site),
            Form::Axiom => bind(&as_axiom(call, subject)?, &site),
        }
    }

    fn claim_at(catalog: &Catalog, subject: &TableName, form: Form, call: &Call) -> Claim {
        let claims = bind_at(catalog, subject, form, call).unwrap();
        let [claim] = <[Claim; 1]>::try_from(claims).expect("one claim");
        claim
    }

    fn foreign_key_call(child: &str, parent: &str, column: &str) -> Call {
        Call::new(LawName::new("foreign_key"))
            .with("child_column", Value::column(child))
            .with("parent_table", Value::table(parent))
            .with("parent_column", Value::column(column))
    }

    fn family() -> Catalog {
        public_catalog(&[
            ("child", &[("parent_id", SqlType::Int)]),
            ("parent", &[("id", SqlType::Int)]),
        ])
    }

    fn output_names(catalog: &Catalog, claim: &Claim) -> Vec<String> {
        assert_eq!(claim.probes.len(), 1);
        let output = validate_plan(catalog, &claim.probes[0].rows).expect("the probe validates");
        output.columns.iter().map(|column| column.name.as_str().to_owned()).collect()
    }

    #[test]
    fn foreign_key_label_equals_todays_display() {
        let child = TableName::public("child");
        let call = foreign_key_call("parent_id", "parent", "id");
        let claim = claim_at(&family(), &child, Form::Axiom, &call);
        assert_eq!(claim.label.text, "foreign_key(public.child.parent_id -> public.parent.id)");
        assert_eq!(claim.label.law, LawName::new("foreign_key"));
        assert_eq!(claim.label.on, Some(child));
        assert_eq!(claim.label.part_of, None);
    }

    #[test]
    fn foreign_key_has_no_law_form_yet() {
        let call = foreign_key_call("parent_id", "parent", "id");
        let bound = bind_at(&family(), &TableName::public("child"), Form::Law, &call);
        assert!(matches!(bound, Err(LawError::FormNotOpen { form: Form::Law, .. })), "{bound:?}");
    }

    #[test]
    fn foreign_key_rejects_mixed_types() {
        let catalog = public_catalog(&[
            ("child", &[("parent_id", SqlType::Int)]),
            ("parent", &[("id", SqlType::Text)]),
        ]);
        let call = foreign_key_call("parent_id", "parent", "id");
        assert_eq!(
            bind_at(&catalog, &TableName::public("child"), Form::Axiom, &call),
            Err(LawError::Ir(IrError::ForeignKeyTypeMismatch {
                child: SqlType::Int,
                parent: SqlType::Text,
            }))
        );
    }

    #[test]
    fn foreign_key_reports_an_unknown_parent() {
        let call = foreign_key_call("parent_id", "nope", "id");
        let bound = bind_at(&family(), &TableName::public("child"), Form::Axiom, &call);
        assert!(matches!(bound, Err(LawError::Host(HostError::UnknownTable(_)))), "{bound:?}");
    }

    #[test]
    fn foreign_key_checks_the_child_column_before_the_parent_table() {
        let call = foreign_key_call("zz", "nope", "id");
        let bound = bind_at(&family(), &TableName::public("child"), Form::Axiom, &call);
        assert!(matches!(bound, Err(LawError::Ir(IrError::UnknownColumn(_)))), "{bound:?}");
    }

    #[test]
    fn probe_validates_for_a_self_reference() {
        let catalog = public_catalog(&[("t", &[("id", SqlType::Int), ("boss_id", SqlType::Int)])]);
        let call = foreign_key_call("boss_id", "t", "id");
        let claim = claim_at(&catalog, &TableName::public("t"), Form::Axiom, &call);
        assert_eq!(output_names(&catalog, &claim), ["key"]);
    }
}
