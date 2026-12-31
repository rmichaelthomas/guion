//! `Set[Int]` and `Set[Text]`. A set is compiled as a record with one field, a map from each
//! item's text to `true`, so it compares, is passed and is stored as any record is. The record
//! is named `Set[Int]` or `Set[Text]`, names no source can declare.
//!
//! A record named `Set` in the program wins over this type, and a function, constant or record
//! named like one of the functions wins over that function.

use super::{diagnostic, type_label, Diagnostic, Expr, FnCompiler, RecordAst, Span, Type};
use guion_model::{is_set_name, is_tuple_name, CollectionFunction, Op};
use std::cell::Cell;

thread_local! {
    /// Whether the program being compiled declares a record named `Set` of its own.
    static OWN_SET: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn declare_own_set(own: bool) {
    OWN_SET.with(|flag| flag.set(own));
}

/// The name of the record a generic record, a set or a tuple is for one set of type arguments.
pub(super) fn instance_name(base: &str, labels: &[String]) -> String {
    let labels = labels.join(", ");
    match base {
        "()" => format!("({labels})"),
        "Set" if !OWN_SET.with(Cell::get) => format!("Set[{labels}]"),
        _ => format!("{base}<{labels}>"),
    }
}

/// Whether `name` is that of a record the compiler makes, which every module can name.
pub(super) fn is_instance_name(name: &str) -> bool {
    name.contains('<') || is_set_name(name) || is_tuple_name(name)
}

/// `message` with `Record("Set[Int]")` and `Record("(Int, Text)")`, as a type prints for
/// debugging, written as the types they are.
pub(super) fn spell_instances(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find("Record(\"") {
        let name = &rest[at + 8..];
        let end = name
            .find("\")")
            .filter(|_| is_set_name(name) || is_tuple_name(name));
        match end {
            Some(end) => {
                out.push_str(&rest[..at]);
                out.push_str(&name[..end].replace("Record(\"", "").replace("\")", ""));
                rest = &name[end + 2..];
            }
            None => {
                out.push_str(&rest[..at + 8]);
                rest = name;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The template `base[arguments]` is made from when it is a type of the language's own.
pub(super) fn builtin_template(
    base: &str,
    arguments: &[Type],
) -> Option<Result<RecordAst, (&'static str, String)>> {
    let own = OWN_SET.with(Cell::get);
    let (type_params, fields) = match base {
        "Set" if !own => {
            let value = Box::new(Type::Bool);
            let items = match arguments {
                [Type::Int] => Type::IntMap(value),
                [Type::Text] | [] => Type::Map(value),
                [other] => {
                    return Some(Err((
                        "E_TYPE_SET",
                        format!("a Set holds Int or Text, not {}", type_label(other)),
                    )))
                }
                _ => Type::Map(value),
            };
            (vec!["%T".to_owned()], vec![("items".to_owned(), items)])
        }
        "()" => {
            let parameters: Vec<String> = (0..arguments.len()).map(|at| format!("%{at}")).collect();
            let fields = parameters
                .iter()
                .enumerate()
                .map(|(at, parameter)| (at.to_string(), Type::Record(parameter.clone())))
                .collect();
            (parameters, fields)
        }
        _ => return None,
    };
    Some(Ok(RecordAst {
        name: base.to_owned(),
        type_params,
        field_labels: vec![Vec::new(); fields.len()],
        fields: fields
            .into_iter()
            .map(|(name, ty)| (name, ty, Span::default()))
            .collect(),
        private_fields: Vec::new(),
        variants: Vec::new(),
        span: Span::default(),
        public: false,
        module_id: 0,
    }))
}

/// The type of the items of a set of type `ty`.
pub(super) fn set_item(ty: &Type) -> Option<Type> {
    match ty {
        Type::Record(name) if name == "Set[Int]" => Some(Type::Int),
        Type::Record(name) if name == "Set[Text]" => Some(Type::Text),
        _ => None,
    }
}

/// What a set function takes: its arguments after the first are of the set's item type or are
/// sets of its type.
fn arity(name: &str) -> Option<usize> {
    Some(match name {
        "set_new" => 0,
        "set_of" | "set_to_list" => 1,
        "set_add" | "set_remove" | "set_has" | "set_union" | "set_intersection"
        | "set_difference" => 2,
        _ => return None,
    })
}

/// The instruction family of a set function that gives back a changed set.
pub(super) fn set_update(name: &str) -> Option<CollectionFunction> {
    Some(match name {
        "set_add" => CollectionFunction::SetAdd,
        "set_remove" => CollectionFunction::SetRemove,
        "set_union" => CollectionFunction::SetUnion,
        "set_intersection" => CollectionFunction::SetIntersection,
        "set_difference" => CollectionFunction::SetDifference,
        _ => return None,
    })
}

impl FnCompiler<'_> {
    /// The record index of the set of `item`s.
    fn set_record(&self, item: &Type) -> (Type, usize) {
        let (name, index) = self.generic_record_instance("Set", vec![item.clone()]);
        (Type::Record(name), index)
    }

    /// With a set on the stack, leaves the list of its items in order.
    pub(super) fn set_list(
        &mut self,
        set: &Type,
        item: &Type,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.set_keys(set, span);
        if *item == Type::Int {
            self.int_map_keys(span);
        } else {
            self.emit(Op::MapKeys, span);
        }
        Ok(())
    }

    /// With a set on the stack, leaves the map that holds its items.
    pub(super) fn set_keys(&mut self, set: &Type, span: Span) {
        let index = match set {
            Type::Record(name) => self.record_index_of(name).unwrap_or(0),
            _ => 0,
        };
        self.emit(Op::GetField(index, 0), span);
    }

    /// The items of a set a function takes: the operand after it, for `set_add` and its kin.
    pub(super) fn set_operand(
        &mut self,
        name: &str,
        set: &Type,
        argument: &Expr,
    ) -> Result<(), Diagnostic> {
        let Some(item) = set_item(set) else {
            return Err(diagnostic(
                "E_TYPE_ARGUMENT",
                format!("{name} first argument must be a Set"),
                argument.span(),
            ));
        };
        let (wanted, what) = if matches!(name, "set_add" | "set_remove" | "set_has") {
            (item, "value")
        } else {
            (set.clone(), "second argument")
        };
        let actual = self.expr_with_expected(argument, Some(&wanted))?;
        if actual != wanted {
            return Err(diagnostic(
                "E_TYPE_ARGUMENT",
                format!(
                    "{name} {what} must be {}, not {}",
                    type_label(&wanted),
                    type_label(&actual)
                ),
                argument.span(),
            ));
        }
        Ok(())
    }

    /// A `set_` function, when `name` is one and the program declares nothing of that name.
    pub(super) fn set_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        keywords: &[(String, Expr, Span)],
        explicit: Option<&[Type]>,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        let Some(arity) = arity(name) else {
            return Ok(None);
        };
        if self.has_own(name) {
            return Ok(None);
        }
        self.check_builtin_call(name, arity, args, keywords, span)?;
        let named = match explicit {
            Some([item]) if matches!(name, "set_new" | "set_of") => Some(item.clone()),
            Some(_) => {
                return Err(diagnostic(
                    "E_GENERIC_CALL",
                    format!("only `set_new` and `set_of` take a type, one: `{name}[Int]`"),
                    span,
                ))
            }
            None => None,
        };
        if let Some(item) = &named {
            if !matches!(item, Type::Int | Type::Text) {
                return Err(diagnostic(
                    "E_TYPE_SET",
                    format!("a Set holds Int or Text, not {}", type_label(item)),
                    span,
                ));
            }
        }
        let wanted = named.or_else(|| expected.and_then(set_item));
        match name {
            "set_new" => {
                let Some(item) = wanted else {
                    return Err(diagnostic(
                        "E_GENERIC_INFER",
                        "cannot tell what the set holds; write `set_new[Int]()` or `set_new[Text]()`, or give the variable a type",
                        span,
                    ));
                };
                let (set, index) = self.set_record(&item);
                let empty = Type::Map(Box::new(Type::Bool));
                self.expr_with_expected(&Expr::Map(Vec::new(), span), Some(&empty))?;
                self.emit(Op::MakeRecord(index, 1), span);
                Ok(Some(set))
            }
            "set_of" => {
                let list = wanted.clone().map(|item| Type::List(Box::new(item)));
                let item = match self.expr_with_expected(&args[0], list.as_ref())? {
                    Type::List(item) => *item,
                    other => {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("set_of takes a List, not {}", type_label(&other)),
                            args[0].span(),
                        ))
                    }
                };
                if !matches!(item, Type::Int | Type::Text) {
                    return Err(diagnostic(
                        "E_TYPE_SET",
                        format!("a Set holds Int or Text, not {}", type_label(&item)),
                        args[0].span(),
                    ));
                }
                if wanted.as_ref().is_some_and(|wanted| *wanted != item) && explicit.is_some() {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!("set_of was given a List of {}", type_label(&item)),
                        args[0].span(),
                    ));
                }
                let (set, index) = self.set_record(&item);
                self.emit(Op::Collection(CollectionFunction::SetFromList), span);
                self.emit(Op::MakeRecord(index, 1), span);
                Ok(Some(set))
            }
            _ => {
                let set = self
                    .expr_with_expected(&args[0], expected.filter(|ty| set_item(ty).is_some()))?;
                let Some(item) = set_item(&set) else {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!(
                            "{name} {} must be a Set, not {}",
                            if arity == 1 {
                                "argument"
                            } else {
                                "first argument"
                            },
                            type_label(&set)
                        ),
                        args[0].span(),
                    ));
                };
                match name {
                    "set_to_list" => {
                        self.set_list(&set, &item, span)?;
                        Ok(Some(Type::List(Box::new(item))))
                    }
                    "set_has" => {
                        self.set_keys(&set, span);
                        self.set_operand(name, &set, &args[1])?;
                        if item == Type::Int {
                            self.emit(Op::NumberToText, span);
                        }
                        self.emit(Op::MapHas, span);
                        Ok(Some(Type::Bool))
                    }
                    _ => {
                        self.set_operand(name, &set, &args[1])?;
                        let function = set_update(name).expect("the other names are above");
                        self.emit(Op::Collection(function), span);
                        Ok(Some(set))
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::spell_instances;

    #[test]
    fn a_set_or_tuple_in_a_message_is_written_as_its_type() {
        assert_eq!(
            spell_instances("List(Record(\"Set[Int]\")) is not Record(\"Point\")"),
            "List(Set[Int]) is not Record(\"Point\")"
        );
        assert_eq!(
            spell_instances("got Record(\"(Int, Text)\") here"),
            "got (Int, Text) here"
        );
    }
}
