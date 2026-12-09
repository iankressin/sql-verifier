use sqlws_ir::{ClaimLabel, ColumnName, TableName};

use crate::call::{Args, Call, Value};
use crate::law::LawError;
use crate::params::{Form, Param, Params};
use crate::site::Site;

pub(crate) fn label(params: &Params, call: &Call, site: &Site<'_>) -> Result<ClaimLabel, LawError> {
    let mut printer = Printer { args: Args::new(call), call, site: *site };
    let mut parts = Vec::new();
    for param in params.positional.iter().chain(params.options) {
        parts.extend(printer.part(param)?);
    }
    Ok(ClaimLabel {
        law: call.law().clone(),
        text: format!("{}({})", call.law(), parts.join(", ")),
        part_of: None,
        on: printer.on().cloned(),
    })
}

struct Printer<'a, 's> {
    args: Args<'a>,
    call: &'a Call,
    site: Site<'s>,
}

impl Printer<'_, '_> {
    fn part(&mut self, param: &Param) -> Result<Option<String>, LawError> {
        match *param {
            Param::Column(field) => {
                let column = self.args.column(field)?;
                Ok(Some(self.subject_column(&column)))
            }
            Param::Columns(field) => {
                let columns = self.args.columns(field)?;
                let printed: Vec<String> =
                    columns.iter().map(|column| self.subject_column(column)).collect();
                Ok(Some(printed.join(", ")))
            }
            Param::Flag(field) => Ok(self.args.flag(field)?.then(|| format!("{field} = true"))),
            Param::KeyMap(field) => self.key_map(field),
            Param::Table { table, schema } => self.table(table, schema).map(Some),
            Param::TableColumn { table, schema, column } => {
                let table = self.table(table, schema)?;
                Ok(Some(format!("{table}.{}", self.args.column(column)?)))
            }
            Param::Arrow(left, right) => {
                let left = self.part(left)?.unwrap_or_default();
                let right = self.part(right)?.unwrap_or_default();
                Ok(Some(format!("{left} -> {right}")))
            }
            Param::OptionalArrow(left, right) => {
                let left = self.part(left)?.unwrap_or_default();
                if !self.sets_any(right) {
                    return Ok(Some(left));
                }
                let right = self.part(right)?.unwrap_or_default();
                Ok(Some(format!("{left} -> {right}")))
            }
        }
    }

    fn sets_any(&self, param: &Param) -> bool {
        param.fields().iter().any(|field| self.call.get(field).is_some())
    }

    fn subject_column(&self, column: &ColumnName) -> String {
        match self.on() {
            Some(table) => format!("{table}.{column}"),
            None => column.to_string(),
        }
    }

    fn table(&mut self, table: &'static str, schema: &'static str) -> Result<String, LawError> {
        let reference = self.args.table(table, schema)?;
        let relation = self.site.host.relation(&reference)?;
        Ok(relation.table().map_or_else(|| reference.to_string(), ToString::to_string))
    }

    fn key_map(&self, field: &'static str) -> Result<Option<String>, LawError> {
        let Some(value) = self.call.get(field) else {
            return Ok(None);
        };
        let Value::Pairs(pairs) = value else {
            return Err(LawError::WrongKind {
                law: self.call.law().clone(),
                field,
                expected: "a key map",
            });
        };
        Ok(key_list(pairs).map(|keys| format!("{field} = {keys}")))
    }

    fn on(&self) -> Option<&TableName> {
        match self.site.form {
            Form::Law => None,
            Form::Axiom => self.site.subject.table(),
        }
    }
}

fn key_list(pairs: &[(ColumnName, ColumnName)]) -> Option<String> {
    let keys: Vec<String> = pairs.iter().map(|(input, output)| key(input, output)).collect();
    match pairs {
        [] => None,
        [(input, output)] if input == output => Some(input.to_string()),
        [..] => Some(format!("({})", keys.join(", "))),
    }
}

fn key(input: &ColumnName, output: &ColumnName) -> String {
    if input == output {
        return input.to_string();
    }
    format!("{input} -> {output}")
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{ColumnName, LawName, SqlType, TableName};

    use super::label;
    use crate::call::{Call, Value};
    use crate::host::{Host, TableRef};
    use crate::params::{Form, Param, Params, SubjectFields};
    use crate::site::Site;
    use crate::testing::{PublicHost, public_catalog};

    const MAPPED: Params = Params {
        positional: &[Param::Arrow(&Param::Column("from"), &Param::Column("to"))],
        options: &[Param::Flag("flag"), Param::KeyMap("by")],
        subject: SubjectFields::TABLE,
    };

    fn pairs(names: &[(&str, &str)]) -> Value {
        Value::Pairs(names.iter().map(|&(a, b)| (ColumnName::new(a), ColumnName::new(b))).collect())
    }

    fn mapped(by: Option<Value>) -> Call {
        let call = Call::new(LawName::new("mapped"))
            .with("from", Value::column("a"))
            .with("to", Value::column("b"));
        match by {
            Some(by) => call.with("by", by),
            None => call,
        }
    }

    fn text_at(form: Form, call: &Call) -> String {
        let catalog = public_catalog(&[("t", &[("a", SqlType::Int), ("b", SqlType::Int)])]);
        let host = PublicHost { catalog: &catalog };
        let subject = host.relation(&TableRef::of(&TableName::public("t"))).unwrap();
        label(&MAPPED, call, &Site { subject: &subject, host: &host, form }).unwrap().text
    }

    #[test]
    fn label_prints_arrows_flags_and_key_maps() {
        let by = pairs(&[("a", "x"), ("b", "b")]);
        let cases = [
            (mapped(None), "mapped(a -> b)"),
            (mapped(Some(pairs(&[]))), "mapped(a -> b)"),
            (mapped(Some(by.clone())), "mapped(a -> b, by = (a -> x, b))"),
            (mapped(Some(pairs(&[("a", "x")]))), "mapped(a -> b, by = (a -> x))"),
            (mapped(Some(pairs(&[("b", "b")]))), "mapped(a -> b, by = b)"),
            (mapped(None).with("flag", Value::Flag(true)), "mapped(a -> b, flag = true)"),
            (
                mapped(Some(by)).with("flag", Value::Flag(true)),
                "mapped(a -> b, flag = true, by = (a -> x, b))",
            ),
        ];
        for (call, expected) in &cases {
            assert_eq!(text_at(Form::Law, call), *expected);
        }
    }

    const COUNTED: Params = Params {
        positional: &[Param::OptionalArrow(
            &Param::Table { table: "input_table", schema: "input_schema" },
            &Param::Column("output_column"),
        )],
        options: &[Param::Flag("filtered")],
        subject: SubjectFields::TABLE,
    };

    fn counted_text(form: Form, call: &Call) -> String {
        let catalog = public_catalog(&[("t", &[("a", SqlType::Int), ("b", SqlType::Int)])]);
        let host = PublicHost { catalog: &catalog };
        let subject = host.relation(&TableRef::of(&TableName::public("t"))).unwrap();
        label(&COUNTED, call, &Site { subject: &subject, host: &host, form }).unwrap().text
    }

    #[test]
    fn label_prints_an_optional_arrow_with_and_without_its_target() {
        let bare = Call::new(LawName::new("law")).with("input_table", Value::table("t"));
        let targeted = bare.clone().with("output_column", Value::column("b"));
        let flagged = bare.clone().with("filtered", Value::Flag(true));
        assert_eq!(counted_text(Form::Law, &bare), "law(public.t)");
        assert_eq!(counted_text(Form::Law, &targeted), "law(public.t -> b)");
        assert_eq!(counted_text(Form::Law, &flagged), "law(public.t, filtered = true)");
        assert_eq!(counted_text(Form::Axiom, &targeted), "law(public.t -> public.t.b)");
    }

    #[test]
    fn axiom_labels_qualify_columns_but_not_keys() {
        let call = mapped(Some(pairs(&[("a", "x")]))).with("flag", Value::Flag(true));
        assert_eq!(
            text_at(Form::Axiom, &call),
            "mapped(public.t.a -> public.t.b, flag = true, by = (a -> x))"
        );
    }
}
