use std::fmt;

use serde::de;
use sqlws_ir::{Catalog, Claim, ColumnName, LawName, RelationName, SchemaName};
use sqlws_laws::{
    Call, Form, Host, LawError, Param, Params, Site, Value, axiom_subject, bind, forms, names,
    params,
};

use crate::error::{FrontendError, law_error};
use crate::host::SessionHost;
use crate::schema::validate_identifier;
use crate::temporal::SessionSettings;

const KIND: &str = "kind";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FieldKind {
    Table,
    Schema,
    Column,
    Columns,
    Flag,
    KeyMap,
}

#[derive(Clone, Copy, Debug)]
struct Field {
    name: &'static str,
    kind: FieldKind,
    required: bool,
}

const fn field(name: &'static str, kind: FieldKind, required: bool) -> Field {
    Field { name, kind, required }
}

pub(crate) fn axiom_call<E: de::Error>(entry: toml::Table) -> Result<Call, E> {
    let (law, params) = axiom_law(entry.get(KIND))?;
    read_call(law, &params, entry)
}

pub(crate) fn bind_axioms(
    calls: &[Call],
    catalog: &Catalog,
    session: &SessionSettings,
) -> Result<Vec<Claim>, FrontendError> {
    let host = SessionHost { catalog, session };
    let mut claims = Vec::with_capacity(calls.len());
    for call in calls {
        claims.extend(bind_axiom(call, &host).map_err(|error| law_error(error, None))?);
    }
    Ok(claims)
}

fn bind_axiom(call: &Call, host: &SessionHost<'_>) -> Result<Vec<Claim>, LawError> {
    let subject = host.relation(&axiom_subject(call)?)?;
    bind(call, &Site { subject: &subject, host, form: Form::Axiom })
}

fn axiom_law<E: de::Error>(kind: Option<&toml::Value>) -> Result<(LawName, Params), E> {
    let Some(kind) = kind else {
        return Err(E::missing_field(KIND));
    };
    let Some(name) = kind.as_str() else {
        return Err(E::custom(format!("invalid type for `{KIND}`: expected a string")));
    };
    let law = LawName::new(name);
    let has_axiom_form = forms(&law).is_ok_and(|forms| forms.has(Form::Axiom));
    let Some(params) = params(&law).ok().filter(|_| has_axiom_form) else {
        let laws: Vec<LawName> = names()
            .into_iter()
            .filter(|law| forms(law).is_ok_and(|forms| forms.has(Form::Axiom)))
            .collect();
        return Err(E::custom(format!("unknown variant `{name}`, {}", one_of(&laws, "variants"))));
    };
    Ok((law, params))
}

fn read_call<E: de::Error>(law: LawName, params: &Params, entry: toml::Table) -> Result<Call, E> {
    let fields = axiom_fields(params);
    let mut call = Call::new(law);
    for (key, value) in entry.into_iter().filter(|(key, _)| key != KIND) {
        let Some(field) = fields.iter().find(|field| field.name == key) else {
            let known = params.fields(Form::Axiom);
            return Err(E::custom(format!("unknown field `{key}`, {}", one_of(&known, "fields"))));
        };
        call = call.with(field.name, field_value(field, &value)?);
    }
    for field in &fields {
        if call.get(field.name).is_some() {
            continue;
        }
        if let Some(value) = absent_value(field)? {
            call = call.with(field.name, value);
        }
    }
    Ok(call)
}

fn one_of<T: fmt::Display>(names: &[T], nothing: &str) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match quoted.as_slice() {
        [] => format!("there are no {nothing}"),
        [only] => format!("expected {only}"),
        [first, second] => format!("expected {first} or {second}"),
        [..] => format!("expected one of {}", quoted.join(", ")),
    }
}

fn axiom_fields(params: &Params) -> Vec<Field> {
    let mut fields = vec![
        field(params.subject.table, FieldKind::Table, true),
        field(params.subject.schema, FieldKind::Schema, false),
    ];
    for param in params.positional {
        push_fields(param, true, &mut fields);
    }
    for param in params.options {
        push_fields(param, false, &mut fields);
    }
    fields
}

fn push_fields(param: &Param, positional: bool, fields: &mut Vec<Field>) {
    match *param {
        Param::Table { table, schema } => fields.extend([
            field(table, FieldKind::Table, positional),
            field(schema, FieldKind::Schema, false),
        ]),
        Param::TableColumn { table, schema, column } => fields.extend([
            field(table, FieldKind::Table, positional),
            field(schema, FieldKind::Schema, false),
            field(column, FieldKind::Column, positional),
        ]),
        Param::Column(name) => fields.push(field(name, FieldKind::Column, positional)),
        Param::Columns(name) => fields.push(field(name, FieldKind::Columns, positional)),
        Param::Flag(name) => fields.push(field(name, FieldKind::Flag, false)),
        Param::KeyMap(name) => fields.push(field(name, FieldKind::KeyMap, false)),
        Param::Arrow(from, to) => {
            push_fields(from, positional, fields);
            push_fields(to, positional, fields);
        }
        Param::OptionalArrow(from, to) => {
            push_fields(from, positional, fields);
            push_fields(to, false, fields);
        }
    }
}

fn field_value<E: de::Error>(field: &Field, value: &toml::Value) -> Result<Value, E> {
    match field.kind {
        FieldKind::Table => Ok(Value::Table(RelationName::new(name(field, value, "table name")?))),
        FieldKind::Schema => Ok(Value::Schema(SchemaName::new(name(field, value, "schema name")?))),
        FieldKind::Column => Ok(Value::Column(ColumnName::new(name(field, value, "column name")?))),
        FieldKind::Columns => {
            let names = strings(value).ok_or_else(|| invalid_type(field, "an array of strings"))?;
            names.into_iter().map(column_name).collect::<Result<_, _>>().map(Value::Columns)
        }
        FieldKind::Flag => {
            value.as_bool().map(Value::Flag).ok_or_else(|| invalid_type(field, "a boolean"))
        }
        FieldKind::KeyMap => {
            let pairs = string_pairs(value)
                .ok_or_else(|| invalid_type(field, "an array of [from, to] string pairs"))?;
            let columns =
                pairs.into_iter().map(|[from, to]| Ok((column_name(from)?, column_name(to)?)));
            columns.collect::<Result<_, _>>().map(Value::Pairs)
        }
    }
}

fn absent_value<E: de::Error>(field: &Field) -> Result<Option<Value>, E> {
    if field.required {
        return Err(E::missing_field(field.name));
    }
    match field.kind {
        FieldKind::Schema => Ok(Some(Value::Schema(SchemaName::public()))),
        FieldKind::Table
        | FieldKind::Column
        | FieldKind::Columns
        | FieldKind::Flag
        | FieldKind::KeyMap => Ok(None),
    }
}

fn name<'v, E: de::Error>(field: &Field, value: &'v toml::Value, kind: &str) -> Result<&'v str, E> {
    let text = value.as_str().ok_or_else(|| invalid_type(field, "a string"))?;
    validate_identifier(kind, text)?;
    Ok(text)
}

fn column_name<E: de::Error>(name: &str) -> Result<ColumnName, E> {
    validate_identifier("column name", name)?;
    Ok(ColumnName::new(name))
}

fn strings(value: &toml::Value) -> Option<Vec<&str>> {
    value.as_array()?.iter().map(toml::Value::as_str).collect()
}

fn string_pairs(value: &toml::Value) -> Option<Vec<[&str; 2]>> {
    value.as_array()?.iter().map(|pair| strings(pair)?.try_into().ok()).collect()
}

fn invalid_type<E: de::Error>(field: &Field, expected: &str) -> E {
    E::custom(format!("invalid type for `{}`: expected {expected}", field.name))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde::de::value::Error;
    use sqlws_ir::{ColumnName, LawName};
    use sqlws_laws::{Call, Form, Param, Params, SubjectFields, Value, forms, names, params};

    use super::{axiom_call, axiom_fields, read_call};

    const KEYED: Params =
        Params { positional: &[], options: &[Param::KeyMap("by")], subject: SubjectFields::TABLE };

    const INTERVAL: Params = Params {
        positional: &[Param::Column("start"), Param::Column("end")],
        options: &[Param::Columns("by")],
        subject: SubjectFields::TABLE,
    };

    const COUNTED: Params = Params {
        positional: &[Param::OptionalArrow(
            &Param::Table { table: "input_table", schema: "input_schema" },
            &Param::Column("output_column"),
        )],
        options: &[Param::Flag("filtered")],
        subject: SubjectFields::OUTPUT,
    };

    fn entry(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    fn pairs(names: &[(&str, &str)]) -> Value {
        Value::Pairs(names.iter().map(|&(a, b)| (ColumnName::new(a), ColumnName::new(b))).collect())
    }

    #[test]
    fn axiom_fields_are_the_registry_fields() {
        let axiom_laws = names().into_iter().filter(|law| forms(law).unwrap().has(Form::Axiom));
        for law in axiom_laws {
            let law_params = params(&law).unwrap();
            let read: BTreeSet<&str> =
                axiom_fields(&law_params).iter().map(|field| field.name).collect();
            let registry: BTreeSet<&str> = law_params.fields(Form::Axiom).into_iter().collect();
            assert_eq!(read, registry, "{law}");
        }
    }

    #[test]
    fn axiom_key_map_and_flag_kinds() {
        let flag = entry("kind = 'unique'\ntable = 't'\ncolumns = ['a']\nnulls_distinct = 'yes'");
        let err = axiom_call::<Error>(flag).unwrap_err();
        assert_eq!(err.to_string(), "invalid type for `nulls_distinct`: expected a boolean");

        let law = LawName::new("keyed");
        let call = read_call::<Error>(law.clone(), &KEYED, entry("table = 't'\nby = [['a', 'x']]"))
            .unwrap();
        let expected = Call::new(law.clone())
            .with("table", Value::table("t"))
            .with("schema", Value::schema("public"))
            .with("by", pairs(&[("a", "x")]));
        assert_eq!(call, expected);

        let absent = read_call::<Error>(law.clone(), &KEYED, entry("table = 't'")).unwrap();
        assert_eq!(absent.get("by"), None);

        let err = read_call::<Error>(law, &KEYED, entry("table = 't'\nby = [['a']]")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid type for `by`: expected an array of [from, to] string pairs"
        );
    }

    #[test]
    fn axiom_columns_option_is_optional_string_list() {
        let law = LawName::new("interval");
        let bounds = "table = 't'\nstart = 'a'\nend = 'b'";
        let expected = Call::new(law.clone())
            .with("table", Value::table("t"))
            .with("schema", Value::schema("public"))
            .with("start", Value::column("a"))
            .with("end", Value::column("b"));

        let absent = read_call::<Error>(law.clone(), &INTERVAL, entry(bounds)).unwrap();
        assert_eq!(absent.get("by"), None);
        assert_eq!(absent, expected);

        let listed = entry(&format!("{bounds}\nby = ['token', 'interval']"));
        let call = read_call::<Error>(law.clone(), &INTERVAL, listed).unwrap();
        assert_eq!(call, expected.clone().with("by", Value::columns(&["token", "interval"])));

        let empty = entry(&format!("{bounds}\nby = []"));
        let call = read_call::<Error>(law.clone(), &INTERVAL, empty).unwrap();
        assert_eq!(call, expected.with("by", Value::columns(&[])));

        let nested = entry(&format!("{bounds}\nby = [['token', 'token']]"));
        let err = read_call::<Error>(law, &INTERVAL, nested).unwrap_err();
        assert_eq!(err.to_string(), "invalid type for `by`: expected an array of strings");
    }

    #[test]
    fn axiom_call_keeps_raw_names_and_fills_public_schemas() {
        let fk = entry(
            "kind = 'foreign_key'\nchild_table = 'Line.Items'\nchild_column = 'Order ID'\n\
             parent_schema = 'Billing'\nparent_table = 'orders'\nparent_column = 'id'",
        );
        let call = axiom_call::<Error>(fk).unwrap();
        let expected = Call::new(LawName::new("foreign_key"))
            .with("child_table", Value::table("Line.Items"))
            .with("child_schema", Value::schema("public"))
            .with("child_column", Value::column("Order ID"))
            .with("parent_schema", Value::schema("Billing"))
            .with("parent_table", Value::table("orders"))
            .with("parent_column", Value::column("id"));
        assert_eq!(call, expected);

        let unique = axiom_call::<Error>(entry("kind = 'unique'\ntable = 't'\ncolumns = ['a']"));
        assert_eq!(unique.unwrap().get("nulls_distinct"), None);
    }

    #[test]
    fn optional_arrow_target_is_an_optional_field() {
        let law = LawName::new("counted");
        let tables = "output_table = 'blocks'\ninput_table = 'transactions'";
        let bare = read_call::<Error>(law.clone(), &COUNTED, entry(tables)).unwrap();
        let expected = Call::new(law.clone())
            .with("output_table", Value::table("blocks"))
            .with("output_schema", Value::schema("public"))
            .with("input_table", Value::table("transactions"))
            .with("input_schema", Value::schema("public"));
        assert_eq!(bare, expected);

        let named = entry(&format!("{tables}\noutput_column = 'n'"));
        let target = read_call::<Error>(law.clone(), &COUNTED, named).unwrap();
        assert_eq!(target, expected.with("output_column", Value::column("n")));

        let number = entry(&format!("{tables}\noutput_column = 1"));
        let err = read_call::<Error>(law.clone(), &COUNTED, number).unwrap_err();
        assert_eq!(err.to_string(), "invalid type for `output_column`: expected a string");

        let no_input = entry("output_table = 'blocks'\noutput_column = 'n'");
        let err = read_call::<Error>(law, &COUNTED, no_input).unwrap_err();
        assert_eq!(err.to_string(), "missing field `input_table`");
    }
}
