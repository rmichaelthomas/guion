//! Compiling the built-ins that work on collections: what each takes, what it gives, and the
//! form of one that updates a variable in place.

use super::{diagnostic, Diagnostic, Expr, FnCompiler, Local, Span, Type};
use guion_model::{CollectionFunction, Op};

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
    pub(super) fn collection_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        keywords: &[(String, Expr, Span)],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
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
            _ => return Ok(None),
        };
        if self.has_own(name)
            || !matches!(args.first(), Some(Expr::Name(source, _)) if source == target)
        {
            return Ok(None);
        }
        self.check_builtin_call(name, arity, args, keywords, *span)?;
        let function = self.collection_operands(name, &local.ty, args)?;
        Ok(Some(Op::CollectionLocal(function, local.slot)))
    }
}
