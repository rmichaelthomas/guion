//! Compiling the built-ins that work on collections: what each takes, what it gives, and the
//! form of one that updates a variable in place.

use super::{
    builtin_catalog, diagnostic, type_label, Diagnostic, Expr, FnCompiler, Local, Parser, Span,
    Type,
};
use crate::sets::{set_item, set_update};
use guion_model::{BigInt, CollectionFunction, Op, Value};

/// The hidden call `xs[a:b]` parses to: the value, the start and, when written, the end.
pub(super) const SLICE: &str = "%slice";

impl Parser {
    /// What follows `value[`: an index, or the bounds of a slice.
    pub(super) fn index_or_slice(&mut self, value: Expr) -> Result<Expr, Diagnostic> {
        let span = value.span();
        let start = if self.cur().is(":") {
            Expr::Int(BigInt::from_i64(0), self.cur().span)
        } else {
            self.expr(0)?
        };
        if self.eat(":").is_none() {
            self.expect("]")?;
            return Ok(Expr::Index(Box::new(value), Box::new(start), span));
        }
        let mut arguments = vec![value, start];
        if !self.cur().is("]") {
            arguments.push(self.expr(0)?);
        }
        self.expect("]")?;
        Ok(Expr::Call(SLICE.to_owned(), arguments, Vec::new(), span))
    }
}

impl FnCompiler<'_> {
    /// Whether the program has something of its own called `name`, which wins over a built-in
    /// added after programs could already use the name.
    pub(super) fn has_own(&self, name: &str) -> bool {
        self.locals.contains_key(name)
            || self.visible_functions.contains_key(name)
            || self.visible_externals.contains_key(name)
            || self.visible_constants.contains_key(name)
            || (self.visible_records.contains(name)
                && (self.records.iter().any(|record| record.name == name)
                    || self.record_generics.contains_key(name)))
    }

    pub(super) fn check_builtin_call(
        &self,
        name: &str,
        arity: usize,
        args: &[Expr],
        keywords: &[(String, Expr, Span)],
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some((_, _, keyword_span)) = keywords.first() {
            return Err(diagnostic(
                "E_CALL_KEYWORD",
                format!("builtin `{name}` takes its arguments by position"),
                *keyword_span,
            ));
        }
        if args.len() != arity {
            return Err(diagnostic(
                "E_CALL_ARITY",
                format!(
                    "builtin `{name}` expects {arity} argument{}, got {}",
                    if arity == 1 { "" } else { "s" },
                    args.len()
                ),
                span,
            ));
        }
        Ok(())
    }

    /// A call to a collection built-in; `Ok(None)` when `name` is not one here.
    /// `value[start:end]` of a List, Text or Bytes, with the bounds `list_slice` has.
    fn slice(&mut self, args: &[Expr], span: Span) -> Result<Type, Diagnostic> {
        let ty = self.expr(&args[0])?;
        let slice = match &ty {
            Type::List(_) => Op::List(guion_model::ListFunction::Slice),
            Type::Text => Op::TextSlice,
            Type::Bytes => builtin_catalog::operation("CodecBytesSlice")
                .expect("the catalog names bytes_slice"),
            other => {
                return Err(diagnostic(
                    "E_TYPE_INDEX",
                    format!(
                        "only a List, a Text or Bytes can be sliced, not {}",
                        type_label(other)
                    ),
                    args[0].span(),
                ))
            }
        };
        // Without an end the value is read twice: once to slice and once for its length.
        let held = if args.len() == 2 {
            let held = self.hidden_slot();
            self.emit(Op::Store(held), span);
            self.emit(Op::Load(held), span);
            Some(held)
        } else {
            None
        };
        for bound in &args[1..] {
            if self.expr_with_expected(bound, Some(&Type::Int))? != Type::Int {
                return Err(diagnostic(
                    "E_TYPE_INDEX",
                    "slice bounds must be Int",
                    bound.span(),
                ));
            }
        }
        if let Some(held) = held {
            self.emit(Op::Load(held), span);
            self.emit(Op::Length, span);
        }
        self.emit(slice, span);
        if let Some(held) = held {
            self.clear_local(held, span);
        }
        Ok(ty)
    }

    /// `item in container`: an item of a list, a key of a map or a text within a text.
    pub(super) fn membership(
        &mut self,
        item: &Expr,
        container: &Expr,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        // A literal or a name reads the same after the container as before it, so it can be
        // compiled there, with the item type expected. Anything else runs first.
        let pure = match item {
            Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) => true,
            Expr::Name(name, _) => name == "None" || self.locals.contains_key(name),
            _ => false,
        };
        let held = if pure {
            None
        } else {
            let ty = self.expr(item)?;
            let slot = self.hidden_slot();
            self.emit(Op::Store(slot), span);
            Some((slot, ty))
        };
        let mut ty = self.expr(container)?;
        if let Some(item) = set_item(&ty) {
            self.set_keys(&ty, span);
            let keys = Box::new(Type::Bool);
            ty = if item == Type::Int {
                Type::IntMap(keys)
            } else {
                Type::Map(keys)
            };
        }
        let (wanted, what) = match &ty {
            Type::List(item) => ((**item).clone(), "an item of the list's type"),
            Type::Map(_) => (Type::Text, "a Text key"),
            Type::IntMap(_) => (Type::Int, "an Int key"),
            Type::Text => (Type::Text, "a Text"),
            other => {
                return Err(diagnostic(
                    "E_TYPE_OPERATOR",
                    format!(
                        "`in` looks in a List, a Set, the keys of a Map or a Text, not {}",
                        type_label(other)
                    ),
                    container.span(),
                ))
            }
        };
        if matches!(ty, Type::List(_)) && self.type_has_fn(&wanted) {
            return Err(diagnostic(
                "E_FN_COMPARE",
                "function values cannot be compared",
                item.span(),
            ));
        }
        let actual = match &held {
            Some((slot, actual)) => {
                self.emit(Op::Load(*slot), span);
                actual.clone()
            }
            None => self.expr_with_expected(item, Some(&wanted))?,
        };
        if actual != wanted {
            return Err(diagnostic(
                "E_TYPE_OPERATOR",
                format!("`in` here needs {what}, not {}", type_label(&actual)),
                item.span(),
            ));
        }
        match ty {
            Type::List(_) => {
                self.emit(Op::List(guion_model::ListFunction::Contains), span);
            }
            Type::Map(_) => {
                self.emit(Op::MapHas, span);
            }
            Type::IntMap(_) => {
                self.emit(Op::NumberToText, span);
                self.emit(Op::MapHas, span);
            }
            _ => {
                self.emit(Op::Const(Value::Int(BigInt::from_i64(0))), span);
                self.emit(Op::TextFind, span);
                self.emit(Op::Const(Value::Int(BigInt::from_i64(-1))), span);
                self.emit(Op::NotEqual, span);
            }
        }
        if let Some((slot, _)) = held {
            self.clear_local(slot, span);
        }
        Ok(Type::Bool)
    }

    pub(super) fn collection_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        keywords: &[(String, Expr, Span)],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        if name == SLICE {
            return self.slice(args, span).map(Some);
        }
        if let Some(tuple) = self.tuple_builtin(name, args, expected, span)? {
            return Ok(Some(tuple));
        }
        if let Some(set) = self.set_builtin(name, args, keywords, None, expected, span)? {
            return Ok(Some(set));
        }
        let arity = match name {
            "list_insert" => 3,
            "list_remove" | "map_remove" => 2,
            "map_keys" | "map_values" => 1,
            _ => return Ok(None),
        };
        if self.has_own(name) {
            return Ok(None);
        }
        self.check_builtin_call(name, arity, args, keywords, span)?;
        if matches!(name, "map_keys" | "map_values") {
            let map = self.expr(&args[0])?;
            let (function, result) = match (name, map) {
                ("map_keys", Type::Map(_)) => {
                    self.emit(Op::MapKeys, span);
                    return Ok(Some(Type::List(Box::new(Type::Text))));
                }
                ("map_keys", Type::IntMap(_)) => (
                    CollectionFunction::IntMapKeys,
                    Type::List(Box::new(Type::Int)),
                ),
                ("map_values", Type::Map(item)) => {
                    (CollectionFunction::MapValues, Type::List(item))
                }
                ("map_values", Type::IntMap(item)) => {
                    (CollectionFunction::IntMapValues, Type::List(item))
                }
                _ => {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!("{name} argument must be a Map"),
                        args[0].span(),
                    ))
                }
            };
            self.emit(Op::Collection(function), span);
            return Ok(Some(result));
        }
        let wanted = expected.filter(|ty| match name {
            "map_remove" => matches!(ty, Type::Map(_) | Type::IntMap(_)),
            _ => matches!(ty, Type::List(_)),
        });
        let collection = self.expr_with_expected(&args[0], wanted)?;
        let function = self.collection_operands(name, &collection, args)?;
        self.emit(Op::Collection(function), span);
        Ok(Some(collection))
    }

    /// Puts on the stack what a function that changes a collection of type `collection` takes
    /// after it: `args[1..]`.
    pub(super) fn collection_operands(
        &mut self,
        name: &str,
        collection: &Type,
        args: &[Expr],
    ) -> Result<CollectionFunction, Diagnostic> {
        let needs = |wanted: &str| {
            diagnostic(
                "E_TYPE_ARGUMENT",
                format!("{name} first argument must be a {wanted}"),
                args[0].span(),
            )
        };
        let index = |compiler: &mut Self, argument: &Expr| {
            if compiler.expr_with_expected(argument, Some(&Type::Int))? != Type::Int {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!("{name} index must be Int"),
                    argument.span(),
                ));
            }
            Ok(())
        };
        match name {
            "list_insert" => {
                let Type::List(item) = collection else {
                    return Err(needs("List"));
                };
                index(self, &args[1])?;
                if self.expr_with_expected(&args[2], Some(item))? != **item {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        "list_insert value must match the List item type",
                        args[2].span(),
                    ));
                }
                Ok(CollectionFunction::ListInsert)
            }
            "list_remove" => {
                if !matches!(collection, Type::List(_)) {
                    return Err(needs("List"));
                }
                index(self, &args[1])?;
                Ok(CollectionFunction::ListRemove)
            }
            _ => {
                match collection {
                    Type::Map(_) => {
                        if self.expr(&args[1])? != Type::Text {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "map_remove key must be Text",
                                args[1].span(),
                            ));
                        }
                    }
                    Type::IntMap(_) => {
                        self.int_map_key(&args[1], "E_TYPE_ARGUMENT", "map_remove key must be Int")?
                    }
                    _ => return Err(needs("Map")),
                }
                Ok(CollectionFunction::MapRemove)
            }
        }
    }

    /// `set x = f(x, ...)` for a function that changes a collection: the change is made to the
    /// variable itself, so nothing is copied when nothing else holds the collection. `Ok(None)`
    /// when `value` is not such a call; otherwise the instruction to emit, with the call's other
    /// operands already on the stack.
    pub(super) fn update_in_place(
        &mut self,
        target: &str,
        local: &Local,
        value: &Expr,
    ) -> Result<Option<Op>, Diagnostic> {
        let Expr::Call(name, args, keywords, span) = value else {
            return Ok(None);
        };
        let arity = match name.as_str() {
            "list_insert" => 3,
            "list_remove" | "map_remove" => 2,
            other if set_update(other).is_some() => 2,
            _ => return Ok(None),
        };
        if self.has_own(name)
            || !matches!(args.first(), Some(Expr::Name(source, _)) if source == target)
        {
            return Ok(None);
        }
        self.check_builtin_call(name, arity, args, keywords, *span)?;
        let function = match set_update(name) {
            Some(function) => {
                self.set_operand(name, &local.ty, &args[1])?;
                function
            }
            None => self.collection_operands(name, &local.ty, args)?,
        };
        Ok(Some(Op::CollectionLocal(function, local.slot)))
    }
}
