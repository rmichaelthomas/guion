//! `set` on a path with an index in it: `set xs[i] = v`, `set m[k] += 1`,
//! `set r.items[i].count = 0`, `set grid[i][j] = v`.
//!
//! Each index is evaluated once, left to right, and then the value. An update one level deep
//! compiles to what `set xs = list_set(xs, i, v)` and `set m = map_set(m, k, v)` compile to.
//! A deeper one moves each item on the way out of its list or map, changes it and puts it back,
//! and takes a record apart into its fields, so nothing is copied that no one else holds.

use super::{
    diagnostic, mentioned_names, type_label, Diagnostic, Expr, FnCompiler, Parser, Span, Stmt, Type,
};
use crate::sets::set_update;
use guion_model::{CollectionFunction, Op};

/// The hidden call a path assignment parses to: the target, the value and, for a compound
/// form, its operator as Text.
pub(super) const SET_PATH: &str = "%set_path";
/// An expression whose value is already on the stack.
pub(super) const ON_STACK: &str = "%on_stack";

/// The functions that change a collection and can change one where it sits in another:
/// `set m[k] = list_push(m[k], v)` appends in place.
const UPDATES: [&str; 6] = [
    "list_push",
    "list_insert",
    "list_remove",
    "map_remove",
    "set_add",
    "set_remove",
];

impl Parser {
    /// The operator of `+=` and the like at this point.
    pub(super) fn compound_operator(&self) -> Option<&'static str> {
        ["+", "-", "*", "//", "/", "%"]
            .into_iter()
            .find(|operator| {
                self.cur().is(operator)
                    && self
                        .tokens
                        .get(self.at + 1)
                        .is_some_and(|next| next.is("=") && next.span.start == self.cur().span.end)
            })
    }

    /// Says to write `set` when a statement is a path followed by `=` or `+=`.
    pub(super) fn refuse_assignment_without_set(&mut self) -> Result<(), Diagnostic> {
        let start = self.at;
        if let Ok(target) = self.expr(6) {
            if matches!(target, Expr::Name(..) | Expr::Index(..) | Expr::Field(..))
                && (self.cur().is("=") || self.compound_operator().is_some())
            {
                return Err(assignment_without_set(&target));
            }
        }
        self.at = start;
        Ok(())
    }

    /// The rest of a `set` statement once its dotted name is followed by `[`.
    pub(super) fn indexed_assignment(
        &mut self,
        dotted: &str,
        name_span: Span,
        span: Span,
    ) -> Result<Stmt, Diagnostic> {
        let mut parts = dotted.split('.');
        let mut target = Expr::Name(parts.next().unwrap_or(dotted).to_owned(), name_span);
        for field in parts {
            target = Expr::Field(Box::new(target), field.to_owned(), name_span);
        }
        loop {
            if self.eat("[").is_some() {
                let slice = |span| {
                    diagnostic(
                        "E_ASSIGN_SLICE",
                        "a slice is a value of its own and cannot be assigned; set one index, or build the new list and assign it",
                        span,
                    )
                };
                if self.cur().is(":") {
                    return Err(slice(self.cur().span));
                }
                let index = self.expr(0)?;
                if self.cur().is(":") {
                    return Err(slice(self.cur().span));
                }
                self.expect("]")?;
                target = Expr::Index(Box::new(target), Box::new(index), name_span);
            } else if self.eat(".").is_some() {
                let field = self.name()?;
                target = Expr::Field(Box::new(target), field.text, field.span);
            } else {
                break;
            }
        }
        let compound = self.compound_operator();
        let mut arguments = vec![target];
        let operator_span = if compound.is_some() {
            Some(self.advance().span)
        } else {
            None
        };
        self.expect("=")?;
        arguments.push(self.expr(0)?);
        self.expect_newline()?;
        if let (Some(operator), Some(operator_span)) = (compound, operator_span) {
            arguments.push(Expr::Text(operator.to_owned(), operator_span));
        }
        Ok(Stmt::Expr(
            Expr::Call(SET_PATH.to_owned(), arguments, Vec::new(), span),
            span,
        ))
    }
}

/// `xs[0] = 5` without `set`.
fn assignment_without_set(target: &Expr) -> Diagnostic {
    let shown = written(target);
    diagnostic(
        "E_STMT_EXPR",
        format!("to change a value write `set` first: `set {shown} = ...`"),
        target.span(),
    )
}

/// A target as the source writes it, with an index that is not a name or a literal as `...`.
fn written(expression: &Expr) -> String {
    match expression {
        Expr::Name(name, _) => name.clone(),
        Expr::Field(value, field, _) => format!("{}.{field}", written(value)),
        Expr::Index(value, index, _) => {
            let index = match index.as_ref() {
                Expr::Name(name, _) => name.clone(),
                Expr::Int(number, _) => number.to_string(),
                Expr::Text(text, _) => format!("{text:?}"),
                _ => "...".to_owned(),
            };
            format!("{}[{index}]", written(value))
        }
        _ => "...".to_owned(),
    }
}

/// The dotted name of what is indexed first in `target`: `r.items` of `r.items[i].n`.
pub(super) fn indexed_container(target: &Expr) -> Option<String> {
    match target {
        Expr::Index(value, _, _) => indexed_container(value).or_else(|| super::dotted_path(value)),
        Expr::Field(value, _, _) => indexed_container(value),
        _ => None,
    }
}

/// One step of a path.
enum Access<'a> {
    Field(&'a str, Span),
    Index(&'a Expr, Span),
}

/// One step of a path once its types are known and its index evaluated.
enum Step {
    Item(Key, Type),
    Field { record: usize, field: usize },
}

/// An index of a path: written in place each time it is needed, when that reads the same value,
/// or held in a local.
#[derive(Clone)]
enum Key {
    Pure(Box<Expr>),
    Held(usize),
}

/// What is done at the end of a path.
enum Leaf<'a> {
    /// The new item is the value of this expression.
    Set(&'a Expr),
    /// The new item is in this local.
    Held(usize),
    /// The item is changed in place by a function such as `list_push`.
    Update(&'a str, &'a [Expr]),
}

fn flatten(target: &Expr) -> Option<(&str, Span, Vec<Access<'_>>)> {
    match target {
        Expr::Name(name, span) => Some((name, *span, Vec::new())),
        Expr::Field(value, field, span) => {
            let (root, root_span, mut path) = flatten(value)?;
            path.push(Access::Field(field, *span));
            Some((root, root_span, path))
        }
        Expr::Index(value, index, span) => {
            let (root, root_span, mut path) = flatten(value)?;
            path.push(Access::Index(index, *span));
            Some((root, root_span, path))
        }
        _ => None,
    }
}

/// Whether two expressions are the same path written with the same names and literals.
fn same_path(left: &Expr, right: &Expr) -> bool {
    match (left, right) {
        (Expr::Name(a, _), Expr::Name(b, _)) => a == b,
        (Expr::Int(a, _), Expr::Int(b, _)) => a == b,
        (Expr::Text(a, _), Expr::Text(b, _)) => a == b,
        (Expr::Field(a, x, _), Expr::Field(b, y, _)) => x == y && same_path(a, b),
        (Expr::Index(a, i, _), Expr::Index(b, j, _)) => same_path(a, b) && same_path(i, j),
        _ => false,
    }
}

impl FnCompiler<'_> {
    pub(super) fn hidden_slot(&mut self) -> usize {
        let slot = self.next_local;
        self.next_local += 1;
        slot
    }

    fn emit_key(&mut self, key: &Key, span: Span) -> Result<(), Diagnostic> {
        match key {
            // An `Int` literal or a name: its type was checked when the key was made.
            Key::Pure(expression) => {
                self.expr(expression)?;
            }
            Key::Held(slot) => {
                self.emit(Op::Load(*slot), span);
            }
        }
        Ok(())
    }

    /// Checks `index` against the collection `container` and settles how to read it again.
    fn path_key(&mut self, root: &str, container: &Type, index: &Expr) -> Result<Key, Diagnostic> {
        let wanted = match container {
            Type::List(_) => Type::Int,
            _ => Type::Text,
        };
        let pure = match index {
            Expr::Int(..) | Expr::Text(..) => true,
            Expr::Name(name, _) => name != root && self.locals.contains_key(name),
            _ => false,
        };
        let mark = self.code.len();
        if matches!(container, Type::IntMap(_)) {
            self.int_map_key(index, "E_TYPE_INDEX", "map index must be Int")?;
        } else {
            if self.expr_with_expected(index, Some(&wanted))? != wanted {
                let kind = if matches!(container, Type::List(_)) {
                    "list index must be Int"
                } else {
                    "map index must be Text"
                };
                return Err(diagnostic("E_TYPE_INDEX", kind, index.span()));
            }
            if pure {
                self.code.truncate(mark);
                return Ok(Key::Pure(Box::new(index.clone())));
            }
        }
        let slot = self.hidden_slot();
        self.emit(Op::Store(slot), index.span());
        Ok(Key::Held(slot))
    }

    pub(super) fn set_path(&mut self, args: &[Expr], span: Span) -> Result<(), Diagnostic> {
        let (target, value) = (&args[0], &args[1]);
        let compound = match args.get(2) {
            Some(Expr::Text(operator, operator_span)) => Some((operator.as_str(), *operator_span)),
            _ => None,
        };
        let Some((root, root_span, path)) = flatten(target) else {
            return Err(diagnostic("E_SYNTAX", "this cannot be assigned", span));
        };
        let Some(local) = self.locals.get(root).cloned() else {
            return Err(if self.visible_constants.contains_key(root) {
                diagnostic(
                    "E_ASSIGN_IMMUTABLE",
                    format!(
                        "`{root}` is a constant and cannot be assigned; assign a `var` of your own"
                    ),
                    span,
                )
            } else {
                diagnostic(
                    "E_NAME_UNKNOWN",
                    format!("unknown name `{root}`"),
                    root_span,
                )
            });
        };
        if !local.mutable {
            return Err(diagnostic(
                "E_ASSIGN_IMMUTABLE",
                format!("`{root}` is immutable; declare it with `var` to assign it"),
                span,
            ));
        }
        if self.type_has_task(&local.ty)
            && self
                .together_floors
                .last()
                .is_some_and(|floor| local.slot < *floor)
        {
            return Err(diagnostic(
                "E_SCOPE_ESCAPE",
                "a task cannot be stored in a variable declared outside its `together:` block",
                span,
            ));
        }
        // Fields of a record that is held field by field live in locals of their own.
        let mut name = root.to_owned();
        let mut local = local;
        let mut done = 0;
        while local.split.is_some() {
            let Some(Access::Field(field, field_span)) = path.get(done) else {
                break;
            };
            if let Type::Record(record) = &local.ty {
                self.check_private_field(record, field, *field_span)?;
            }
            let hidden = format!("{name}.{field}");
            let Some(next) = self.locals.get(&hidden).cloned() else {
                return Err(self.no_field(&local.ty, field, *field_span));
            };
            name = hidden;
            local = next;
            done += 1;
        }
        // `set m[k] = list_push(m[k], v)` changes the item where it is.
        let update = match value {
            Expr::Call(call, call_args, keywords, _)
                if compound.is_none()
                    && keywords.is_empty()
                    && UPDATES.contains(&call.as_str())
                    && (call == "list_push" || !self.has_own(call))
                    && call_args
                        .first()
                        .is_some_and(|first| same_path(first, target))
                    && call_args[1..].iter().all(|other| {
                        let mut names = Vec::new();
                        mentioned_names(other, &mut names);
                        !names.iter().any(|name| name == root)
                    }) =>
            {
                Some((call.as_str(), call_args.as_slice()))
            }
            _ => None,
        };
        let rest = &path[done..];
        let single = rest.len() == 1 && update.is_none();
        let mut steps = Vec::new();
        let mut ty = local.ty.clone();
        for access in rest {
            match access {
                Access::Index(index, index_span) => {
                    let item = match &ty {
                        Type::List(item) | Type::Map(item) | Type::IntMap(item) => (**item).clone(),
                        other => return Err(self.no_index(other, *index_span)),
                    };
                    // An index used once is compiled where it is needed.
                    let key = if single && compound.is_none() {
                        Key::Pure(Box::new((*index).clone()))
                    } else {
                        self.path_key(root, &ty, index)?
                    };
                    steps.push((Step::Item(key, ty.clone()), item.clone()));
                    ty = item;
                }
                Access::Field(field, field_span) => {
                    let Type::Record(record_name) = &ty else {
                        return Err(self.no_field(&ty, field, *field_span));
                    };
                    self.check_private_field(record_name, field, *field_span)?;
                    let Some((record, definition)) = self
                        .records
                        .iter()
                        .enumerate()
                        .find(|(_, record)| record.name == *record_name)
                    else {
                        return Err(self.no_field(&ty, field, *field_span));
                    };
                    let Some((index, (_, field_type, _))) = definition
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, (name, _, _))| name == field)
                    else {
                        return Err(self.no_field(&ty, field, *field_span));
                    };
                    let field_type = field_type.clone();
                    steps.push((
                        Step::Field {
                            record,
                            field: index,
                        },
                        field_type.clone(),
                    ));
                    ty = field_type;
                }
            }
        }
        let shown = written(target);

        // One index, directly on the variable: what `list_set` and `map_set` compile to.
        if single {
            let (Step::Item(key, container), item) = &steps[0] else {
                unreachable!("a path without an index is an ordinary assignment")
            };
            if !matches!(container, Type::List(_)) {
                self.emit(Op::Load(local.slot), span);
            }
            match key {
                // Not yet checked: the check is the code.
                Key::Pure(index) if compound.is_none() => match container {
                    Type::IntMap(_) => {
                        self.int_map_key(index, "E_TYPE_INDEX", "map index must be Int")?
                    }
                    _ => {
                        let (wanted, message) = if matches!(container, Type::List(_)) {
                            (Type::Int, "list index must be Int")
                        } else {
                            (Type::Text, "map index must be Text")
                        };
                        if self.expr_with_expected(index, Some(&wanted))? != wanted {
                            return Err(diagnostic("E_TYPE_INDEX", message, index.span()));
                        }
                    }
                },
                key => self.emit_key(key, span)?,
            }
            match compound {
                Some(operator) => {
                    self.emit_read(local.slot, &steps, span)?;
                    self.emit_compound(item, operator, value)?;
                }
                None => self.emit_item(value, item, &shown)?,
            }
            self.emit_put(local.slot, container, span);
            return Ok(());
        }

        let leaf = match (update, compound) {
            (Some((call, call_args)), _) => Leaf::Update(call, call_args),
            (None, None) => Leaf::Set(value),
            (None, Some(operator)) => {
                self.emit_read(local.slot, &steps, span)?;
                self.emit_compound(&ty, operator, value)?;
                let held = self.hidden_slot();
                self.emit(Op::Store(held), span);
                Leaf::Held(held)
            }
        };
        // The value is evaluated before anything is moved out, so it can read the whole path.
        let leaf = match leaf {
            Leaf::Set(value) => {
                self.emit_item(value, &ty, &shown)?;
                let held = self.hidden_slot();
                self.emit(Op::Store(held), span);
                Leaf::Held(held)
            }
            other => other,
        };
        let update_value = match &leaf {
            Leaf::Update(call, call_args) => Some(self.update_operands(call, &ty, call_args)?),
            _ => None,
        };
        self.change(local.slot, &steps, &leaf, update_value.as_ref(), span)?;
        if let Leaf::Held(held) = leaf {
            self.clear_local(held, span);
        }
        Ok(())
    }

    /// Evaluates what an in-place function takes after its collection, into locals.
    fn update_operands(
        &mut self,
        call: &str,
        collection: &Type,
        args: &[Expr],
    ) -> Result<(Op, Vec<usize>), Diagnostic> {
        let op = if call == "list_push" {
            let Type::List(item) = collection else {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    "list_push first argument must be a List",
                    args[0].span(),
                ));
            };
            if args.len() != 2 {
                return Err(diagnostic(
                    "E_CALL_ARITY",
                    "list_push expects a List and a value",
                    args[0].span(),
                ));
            }
            if self.expr_with_expected(&args[1], Some(item))? != **item {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    "list_push value must match the List item type",
                    args[1].span(),
                ));
            }
            Op::ListPushLocal(0)
        } else if let Some(function) = set_update(call) {
            self.check_builtin_call(call, 2, args, &[], args[0].span())?;
            self.set_operand(call, collection, &args[1])?;
            Op::CollectionLocal(function, 0)
        } else {
            let arity = if call == "list_insert" { 3 } else { 2 };
            self.check_builtin_call(call, arity, args, &[], args[0].span())?;
            let function = self.collection_operands(call, collection, args)?;
            Op::CollectionLocal(function, 0)
        };
        let held: Vec<usize> = (1..args.len()).map(|_| self.hidden_slot()).collect();
        for slot in held.iter().rev() {
            self.emit(Op::Store(*slot), args[0].span());
        }
        Ok((op, held))
    }

    /// Puts the value at the end of the path on the stack.
    fn emit_read(
        &mut self,
        slot: usize,
        steps: &[(Step, Type)],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.emit(Op::Load(slot), span);
        for (step, _) in steps {
            match step {
                Step::Item(key, _) => {
                    self.emit_key(key, span)?;
                    self.emit(Op::Index, span);
                }
                Step::Field { record, field } => {
                    self.emit(Op::GetField(*record, *field), span);
                }
            }
        }
        Ok(())
    }

    /// With the old value on the stack, leaves `old OP value`.
    fn emit_compound(
        &mut self,
        ty: &Type,
        (operator, span): (&str, Span),
        value: &Expr,
    ) -> Result<(), Diagnostic> {
        self.on_stack = Some(ty.clone());
        let combined = Expr::Binary(
            operator.to_owned(),
            Box::new(Expr::Call(
                ON_STACK.to_owned(),
                Vec::new(),
                Vec::new(),
                span,
            )),
            Box::new(value.clone()),
            span,
        );
        let result = self.expr_with_expected(&combined, Some(ty))?;
        if result != *ty {
            return Err(diagnostic(
                "E_TYPE_ASSIGN",
                format!(
                    "cannot assign {} to a place that holds {}",
                    type_label(&result),
                    type_label(ty)
                ),
                span,
            ));
        }
        Ok(())
    }

    fn emit_item(&mut self, value: &Expr, ty: &Type, shown: &str) -> Result<(), Diagnostic> {
        let actual = self.expr_with_expected(value, Some(ty))?;
        if actual != *ty {
            return Err(diagnostic(
                "E_TYPE_ASSIGN",
                format!(
                    "cannot assign {} to `{shown}`, which holds {}",
                    type_label(&actual),
                    type_label(ty)
                ),
                value.span(),
            ));
        }
        Ok(())
    }

    /// With the key and the new item on the stack (and the map below them), stores the item.
    fn emit_put(&mut self, slot: usize, container: &Type, span: Span) {
        if matches!(container, Type::List(_)) {
            self.emit(Op::ListSetLocal(slot), span);
        } else {
            self.emit(Op::MapSet, span);
            self.emit(Op::Store(slot), span);
        }
    }

    /// Does `leaf` at the end of `steps` from the value in local `slot`.
    fn change(
        &mut self,
        slot: usize,
        steps: &[(Step, Type)],
        leaf: &Leaf<'_>,
        update: Option<&(Op, Vec<usize>)>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(((step, _), rest)) = steps.split_first() else {
            let (op, operands) = update.expect("only an update reaches the item itself");
            for operand in operands {
                self.emit(Op::Load(*operand), span);
            }
            self.emit(
                match op {
                    Op::ListPushLocal(_) => Op::ListPushLocal(slot),
                    Op::CollectionLocal(function, _) => Op::CollectionLocal(*function, slot),
                    _ => unreachable!("update_operands gives one of the two"),
                },
                span,
            );
            for operand in operands {
                self.clear_local(*operand, span);
            }
            return Ok(());
        };
        match step {
            Step::Item(key, container) => {
                if let (true, Leaf::Held(held)) = (rest.is_empty(), leaf) {
                    if !matches!(container, Type::List(_)) {
                        self.emit(Op::Load(slot), span);
                    }
                    self.emit_key(key, span)?;
                    self.emit(Op::Load(*held), span);
                    self.emit_put(slot, container, span);
                    return Ok(());
                }
                let taken = self.hidden_slot();
                self.emit_key(key, span)?;
                self.emit(
                    Op::CollectionLocal(CollectionFunction::TakeItem, slot),
                    span,
                );
                self.emit(Op::Store(taken), span);
                self.change(taken, rest, leaf, update, span)?;
                if !matches!(container, Type::List(_)) {
                    self.emit(Op::Load(slot), span);
                }
                self.emit_key(key, span)?;
                self.emit(Op::Load(taken), span);
                self.emit_put(slot, container, span);
                self.clear_local(taken, span);
            }
            Step::Field { record, field } => {
                let count = self.records[*record].fields.len();
                let fields: Vec<usize> = (0..count).map(|_| self.hidden_slot()).collect();
                for (index, held) in fields.iter().enumerate() {
                    self.emit(Op::Load(slot), span);
                    self.emit(Op::GetField(*record, index), span);
                    self.emit(Op::Store(*held), span);
                }
                // The record lets go of its fields, so the one that changes is held once.
                self.clear_local(slot, span);
                match leaf {
                    Leaf::Held(held) if rest.is_empty() => {
                        self.emit(Op::Load(*held), span);
                        self.emit(Op::Store(fields[*field]), span);
                    }
                    _ => self.change(fields[*field], rest, leaf, update, span)?,
                }
                for held in &fields {
                    self.emit(Op::Load(*held), span);
                }
                self.emit(Op::MakeRecord(*record, count), span);
                self.emit(Op::Store(slot), span);
                for held in &fields {
                    self.clear_local(*held, span);
                }
            }
        }
        Ok(())
    }

    fn no_index(&self, ty: &Type, span: Span) -> Diagnostic {
        let message = match ty {
            Type::Record(name) if guion_model::is_tuple_name(name) => {
                "a tuple cannot be changed by index; build a new one".to_owned()
            }
            Type::Text => {
                "a Text cannot be changed by index; build a new one with `+` or text_replace"
                    .to_owned()
            }
            Type::Bytes => "Bytes cannot be changed by index; build a new value".to_owned(),
            Type::Array(_) => {
                "an Array is changed with `set xs = array_set(xs, i, value)`".to_owned()
            }
            other => format!(
                "only a List or a Map can be changed by index, not {}",
                type_label(other)
            ),
        };
        diagnostic("E_TYPE_INDEX", message, span)
    }

    fn no_field(&self, ty: &Type, field: &str, span: Span) -> Diagnostic {
        diagnostic(
            "E_FIELD_UNKNOWN",
            format!("{} has no field `{field}` to assign", type_label(ty)),
            span,
        )
    }
}
