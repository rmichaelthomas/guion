//! Tuples: `(Int, Text)`, `(1, "a")`, `let a, b = t`, `for k, v in m`,
//! `for i, x in enumerate(xs)` and tuple patterns in `match`.
//!
//! A tuple is compiled as a record with one field for each item, named `0`, `1` and so on, which
//! no source can write. The record is named by the types in it, `(Int, Text)`.

use super::{
    diagnostic, type_label, BigInt, Diagnostic, Expr, FnCompiler, Kind, Local, LoopFrame, MatchArm,
    MatchPattern, Parser, Pattern, PatternLiteral, Span, Stmt, Type, LITERAL_MATCH_CHECK,
};
use guion_model::{is_tuple_name, CollectionFunction, Op, Value};
use std::collections::{HashMap, HashSet};

/// The hidden call a tuple written in the source parses to.
pub(super) const TUPLE: &str = "%tuple";
/// The value of type `Unit`, written `()`.
pub(super) const UNIT_VALUE: &str = "%unit";
/// Item `i` of a tuple of `n`, as `let a, b = t` reads it: the tuple, `i` and `n`.
const ITEM: &str = "%item";
/// The same for a tuple pattern of a `match`, which words a wrong type as a match does.
const MATCH_ITEM: &str = "%match_item";
/// What `for a, b in values` walks: the values and the number of names.
pub(super) const FOR_UNPACKED: &str = "%for_unpacked";

fn number(value: usize, span: Span) -> Expr {
    Expr::Int(BigInt::from_i64(value as i64), span)
}

fn item_of(call: &str, tuple: &str, at: usize, count: usize, span: Span) -> Expr {
    Expr::Call(
        call.to_owned(),
        vec![
            Expr::Name(tuple.to_owned(), span),
            number(at, span),
            number(count, span),
        ],
        Vec::new(),
        span,
    )
}

impl Parser {
    /// What follows a `(` in an expression: a grouped expression, or the items of a tuple.
    pub(super) fn group_or_tuple(&mut self, span: Span) -> Result<Expr, Diagnostic> {
        if self.eat(")").is_some() {
            return Ok(Expr::Call(
                UNIT_VALUE.to_owned(),
                Vec::new(),
                Vec::new(),
                span,
            ));
        }
        let first = self.expr(0)?;
        if !self.cur().is(",") {
            self.expect(")")?;
            return Ok(first);
        }
        let mut items = vec![first];
        while self.another(")") {
            items.push(self.expr(0)?);
        }
        self.expect(")")?;
        if items.len() < 2 {
            return Err(diagnostic(
                "E_SYNTAX",
                "a tuple holds two values or more; write `(a)` without the comma for one value",
                span,
            ));
        }
        Ok(Expr::Call(TUPLE.to_owned(), items, Vec::new(), span))
    }

    /// What follows a `(` where a type is written.
    pub(super) fn tuple_type(&mut self, span: Span) -> Result<Type, Diagnostic> {
        if self.cur().is(")") {
            return Err(diagnostic(
                "E_SYNTAX",
                "expected a type; the type with one value is written `Unit`, and `()` is that value",
                span,
            ));
        }
        let mut items = vec![self.ty()?];
        while self.another(")") {
            items.push(self.ty()?);
        }
        self.expect(")")?;
        if items.len() == 1 {
            return Ok(items.remove(0));
        }
        Ok(Type::RecordApp("()".to_owned(), items))
    }

    /// The names after the first of `let a, b` or `for a, b`. `_` skips a value.
    pub(super) fn more_names(
        &mut self,
        first: (String, Span),
    ) -> Result<Vec<(String, Span)>, Diagnostic> {
        let mut names = vec![first];
        while self.eat(",").is_some() {
            let name = self.name()?;
            names.push((name.text, name.span));
        }
        for (at, (name, span)) in names.iter_mut().enumerate() {
            if name == "_" {
                // `%` cannot start a name in source.
                *name = format!("%skip_{}_{at}", span.start);
            }
        }
        Ok(names)
    }

    /// The rest of `let a, b = value` (or `var`) once its names are read. The first statement is
    /// returned and the others wait to follow it in the block.
    pub(super) fn unpacking_let(
        &mut self,
        names: Vec<(String, Span)>,
        mutable: bool,
        span: Span,
    ) -> Result<Stmt, Diagnostic> {
        if self.cur().is(":") {
            return Err(diagnostic(
                "E_SYNTAX",
                "a type cannot be written when a tuple is taken apart; the names take the tuple's types",
                self.cur().span,
            ));
        }
        self.expect("=")?;
        let value = self.expr(0)?;
        self.expect_newline()?;
        let held = format!("%unpack_{}", span.start);
        let count = names.len();
        for (at, (name, name_span)) in names.into_iter().enumerate() {
            let item = item_of(ITEM, &held, at, count, name_span);
            self.queued
                .push(Stmt::Let(name, mutable, None, item, name_span));
        }
        Ok(Stmt::Let(held, false, None, value, span))
    }

    /// `for a, b in values:` once its names are read: a loop over a hidden name whose body
    /// begins by taking it apart.
    pub(super) fn unpacking_for(
        &mut self,
        names: Vec<(String, Span)>,
        span: Span,
    ) -> Result<Stmt, Diagnostic> {
        self.expect("in")?;
        let values = self.expr(0)?;
        self.expect(":")?;
        self.expect_newline()?;
        let body = self.block()?;
        let held = format!("%for_{}", span.start);
        let count = names.len();
        let mut inner: Vec<Stmt> = names
            .into_iter()
            .enumerate()
            .map(|(at, (name, name_span))| {
                let item = item_of(ITEM, &held, at, count, name_span);
                Stmt::Let(name, false, None, item, name_span)
            })
            .collect();
        inner.extend(body);
        let values = Expr::Call(
            FOR_UNPACKED.to_owned(),
            vec![values, number(count, span)],
            Vec::new(),
            span,
        );
        Ok(Stmt::For(held, values, inner, span))
    }

    /// What follows a `(` in a pattern.
    pub(super) fn tuple_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let span = self.expect("(")?.span;
        let mut parts = vec![self.match_pattern()?];
        while self.another(")") {
            parts.push(self.match_pattern()?);
        }
        self.expect(")")?;
        if parts.len() == 1 {
            return Ok(parts.remove(0));
        }
        Ok(Pattern::Constructor(TUPLE.to_owned(), parts, span))
    }

    /// Whether what follows is `a, b =`, to say how a tuple is taken apart.
    pub(super) fn refuse_unpacking_without_let(&mut self) -> Result<(), Diagnostic> {
        let start = self.at;
        let span = self.cur().span;
        let mut names = Vec::new();
        while self.cur().kind == Kind::Name {
            names.push(self.advance().text);
            if self.eat(",").is_none() {
                break;
            }
        }
        if names.len() > 1 && self.cur().is("=") {
            return Err(diagnostic(
                "E_STMT_EXPR",
                format!(
                    "to take a tuple apart write `let {} = ...`",
                    names.join(", ")
                ),
                span,
            ));
        }
        self.at = start;
        Ok(())
    }
}

/// Whether a pattern has a tuple in it, which is matched column by column.
pub(super) fn has_tuple(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Constructor(name, parts, _) => name == TUPLE || parts.iter().any(has_tuple),
        Pattern::Name(..) | Pattern::Literal(..) => false,
    }
}

/// One arm on its way through the columns of a tuple match.
#[derive(Clone)]
struct Row {
    patterns: Vec<Pattern>,
    arm: usize,
    /// The names bound so far, each with the temporary that holds its value.
    bound: Vec<(String, String, Span)>,
}

struct Matrix<'a> {
    bodies: Vec<(Vec<Stmt>, Span)>,
    used: HashSet<usize>,
    span: Span,
    enums: &'a [super::EnumAst],
    variants: &'a HashMap<String, (usize, usize)>,
    counter: &'a mut usize,
    /// The statements made so far, so that arms that multiply into too much code are refused.
    made: usize,
}

const MAX_MATCH_STATEMENTS: usize = 20_000;

/// Lowers a match with tuple patterns to single-level matches and `if`s. The arms are tried in
/// order and the first that matches runs; an arm that can never run is `E_MATCH_DUPLICATE` and
/// values no arm takes are `E_MATCH_NONEXHAUSTIVE`.
#[allow(clippy::too_many_arguments)]
pub(super) fn lower_tuple_match(
    out: &mut Vec<Stmt>,
    scrutinee: Expr,
    rows: Vec<(Pattern, Vec<Stmt>, Span)>,
    span: Span,
    enums: &[super::EnumAst],
    variants: &HashMap<String, (usize, usize)>,
    counter: &mut usize,
) -> Result<(), Diagnostic> {
    let mut matrix = Matrix {
        bodies: Vec::new(),
        used: HashSet::new(),
        span,
        enums,
        variants,
        counter,
        made: 0,
    };
    let rows: Vec<Row> = rows
        .into_iter()
        .enumerate()
        .map(|(arm, (pattern, body, arm_span))| {
            matrix.bodies.push((body, arm_span));
            // A bare name or `_` as a whole arm arrives spelled as a variant with no values.
            let pattern = match pattern {
                Pattern::Constructor(name, parts, span)
                    if parts.is_empty() && name != "None" && !variants.contains_key(&name) =>
                {
                    Pattern::Name(name, span)
                }
                other => other,
            };
            Row {
                patterns: vec![pattern],
                arm,
                bound: Vec::new(),
            }
        })
        .collect();
    let held = matrix.temporary();
    out.push(Stmt::Let(held.clone(), false, None, scrutinee, span));
    matrix.lower(out, vec![held], rows)?;
    if let Some((_, (_, arm_span))) = matrix
        .bodies
        .iter()
        .enumerate()
        .find(|(arm, _)| !matrix.used.contains(arm))
    {
        return Err(diagnostic(
            "E_MATCH_DUPLICATE",
            "this arm can never match: the arms above it take all its values",
            *arm_span,
        ));
    }
    Ok(())
}

impl Matrix<'_> {
    fn temporary(&mut self) -> String {
        *self.counter += 1;
        format!("%match_tuple_{}", self.counter)
    }

    fn missing(&self) -> Diagnostic {
        diagnostic(
            "E_MATCH_NONEXHAUSTIVE",
            "match does not handle every value of this tuple; add a `_` arm for the others",
            self.span,
        )
    }

    /// The rows that stay when column `at` is found to be `keep`: a row whose pattern there is a
    /// name takes any value, and binds it.
    fn specialize(
        &self,
        columns: &[String],
        rows: &[Row],
        at: usize,
        width: usize,
        keep: impl Fn(&Pattern) -> Option<Vec<Pattern>>,
    ) -> Vec<Row> {
        rows.iter()
            .filter_map(|row| {
                // Only a row that stays is copied.
                let (parts, name) = match &row.patterns[at] {
                    Pattern::Name(name, span) => {
                        let parts = vec![Pattern::Name("_".to_owned(), *span); width];
                        (parts, (name != "_").then(|| (name.clone(), *span)))
                    }
                    other => (keep(other)?, None),
                };
                let mut row = row.clone();
                if let Some((name, span)) = name {
                    row.bound.push((name, columns[at].clone(), span));
                }
                row.patterns.splice(at..=at, parts);
                Some(row)
            })
            .collect()
    }

    fn lower(
        &mut self,
        out: &mut Vec<Stmt>,
        columns: Vec<String>,
        rows: Vec<Row>,
    ) -> Result<(), Diagnostic> {
        self.made += 1;
        if self.made > MAX_MATCH_STATEMENTS {
            return Err(diagnostic(
                "E_MATCH_PATTERN",
                "these arms combine into too many cases; match the values one at a time",
                self.span,
            ));
        }
        let Some(first) = rows.first() else {
            return Err(self.missing());
        };
        let Some(at) = first
            .patterns
            .iter()
            .position(|pattern| !matches!(pattern, Pattern::Name(..)))
        else {
            self.used.insert(first.arm);
            for (name, held, span) in &first.bound {
                out.push(Stmt::Let(
                    name.clone(),
                    false,
                    None,
                    Expr::Name(held.clone(), *span),
                    *span,
                ));
            }
            for (column, pattern) in columns.iter().zip(&first.patterns) {
                if let Pattern::Name(name, span) = pattern {
                    if name != "_" {
                        out.push(Stmt::Let(
                            name.clone(),
                            false,
                            None,
                            Expr::Name(column.clone(), *span),
                            *span,
                        ));
                    }
                }
            }
            out.extend(self.bodies[first.arm].0.iter().cloned());
            return Ok(());
        };
        match first.patterns[at].clone() {
            Pattern::Name(..) => unreachable!("chosen as not a name"),
            Pattern::Literal(literal, span) => {
                self.literals(out, columns, rows, at, literal, span)
            }
            Pattern::Constructor(name, parts, span) => match name.as_str() {
                TUPLE => self.tuple(out, columns, rows, at, parts.len(), span),
                "Some" | "None" => self.wrapped(out, columns, rows, at, ["Some", "None"], span),
                "Ok" | "Err" => self.wrapped(out, columns, rows, at, ["Ok", "Err"], span),
                other if self.variants.contains_key(other) => {
                    self.variant(out, columns, rows, at, other, span)
                }
                other => Err(diagnostic(
                    "E_MATCH_PATTERN",
                    format!("`{other}` is not a variant of any enum; expected Some, None, Ok, Err or an enum variant"),
                    span,
                )),
            },
        }
    }

    fn tuple(
        &mut self,
        out: &mut Vec<Stmt>,
        mut columns: Vec<String>,
        rows: Vec<Row>,
        at: usize,
        width: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for row in &rows {
            match &row.patterns[at] {
                Pattern::Constructor(name, parts, _) if name == TUPLE && parts.len() == width => {}
                Pattern::Name(..) => {}
                other => {
                    return Err(diagnostic(
                        "E_MATCH_PATTERN",
                        format!("the arms here match a tuple of {width} values"),
                        other.span(),
                    ))
                }
            }
        }
        let held = columns[at].clone();
        let items: Vec<String> = (0..width).map(|_| self.temporary()).collect();
        for (index, item) in items.iter().enumerate() {
            out.push(Stmt::Let(
                item.clone(),
                false,
                None,
                item_of(MATCH_ITEM, &held, index, width, span),
                span,
            ));
        }
        let rows = self.specialize(&columns, &rows, at, width, |pattern| match pattern {
            Pattern::Constructor(_, parts, _) => Some(parts.clone()),
            _ => None,
        });
        columns.splice(at..=at, items);
        self.lower(out, columns, rows)
    }

    fn literals(
        &mut self,
        out: &mut Vec<Stmt>,
        mut columns: Vec<String>,
        rows: Vec<Row>,
        at: usize,
        first: PatternLiteral,
        first_span: Span,
    ) -> Result<(), Diagnostic> {
        let mut literals: Vec<(PatternLiteral, Span)> = Vec::new();
        for row in &rows {
            match &row.patterns[at] {
                Pattern::Name(..) => {}
                Pattern::Literal(literal, span) if literal.kind() == first.kind() => {
                    if !literals.iter().any(|(seen, _)| seen == literal) {
                        literals.push((literal.clone(), *span));
                    }
                }
                other => {
                    return Err(diagnostic(
                        "E_MATCH_TYPE",
                        format!(
                            "the arms match a {} (`{}`) here, and this one does not",
                            first.kind(),
                            first.spelled()
                        ),
                        other.span(),
                    ))
                }
            }
        }
        let held = columns[at].clone();
        out.push(Stmt::Expr(
            Expr::Call(
                LITERAL_MATCH_CHECK.to_owned(),
                vec![
                    Expr::Name(held.clone(), first_span),
                    Expr::Text(first.kind().to_owned(), first_span),
                    Expr::Text(first.spelled(), first_span),
                ],
                Vec::new(),
                self.span,
            ),
            self.span,
        ));
        let mut blocks = Vec::new();
        for (literal, span) in &literals {
            let chosen = self.specialize(&columns, &rows, at, 0, |pattern| match pattern {
                Pattern::Literal(other, _) if other == literal => Some(Vec::new()),
                _ => None,
            });
            let mut rest = columns.clone();
            rest.remove(at);
            let mut block = Vec::new();
            self.lower(&mut block, rest, chosen)?;
            blocks.push((literal.clone(), *span, block));
        }
        // Every value of `Bool` written leaves nothing for the names to take.
        let complete = first.kind() == "Bool" && literals.len() == 2;
        let mut chain = if complete {
            blocks.pop().expect("two literals").2
        } else {
            let others = self.specialize(&columns, &rows, at, 0, |_| None);
            columns.remove(at);
            let mut block = Vec::new();
            self.lower(&mut block, columns, others)?;
            block
        };
        for (literal, span, block) in blocks.into_iter().rev() {
            let value = match literal {
                PatternLiteral::Int(value) => Expr::Int(value, span),
                PatternLiteral::Text(value) => Expr::Text(value, span),
                PatternLiteral::Bool(value) => Expr::Bool(value, span),
            };
            chain = vec![Stmt::If(
                Expr::Binary(
                    "==".to_owned(),
                    Box::new(Expr::Name(held.clone(), span)),
                    Box::new(value),
                    span,
                ),
                block,
                chain,
                span,
            )];
        }
        out.extend(chain);
        Ok(())
    }

    /// An `Option` or a `Result` column.
    fn wrapped(
        &mut self,
        out: &mut Vec<Stmt>,
        columns: Vec<String>,
        rows: Vec<Row>,
        at: usize,
        family: [&str; 2],
        span: Span,
    ) -> Result<(), Diagnostic> {
        for row in &rows {
            match &row.patterns[at] {
                Pattern::Name(..) => {}
                Pattern::Constructor(name, _, _) if family.contains(&name.as_str()) => {}
                other => {
                    return Err(diagnostic(
                        "E_MATCH_PATTERN",
                        format!(
                            "the arms here match `{}` and `{}`, and this one does not",
                            family[0], family[1]
                        ),
                        other.span(),
                    ))
                }
            }
        }
        let held = columns[at].clone();
        let mut arms = Vec::new();
        for member in family {
            let width = usize::from(member != "None");
            let chosen = self.specialize(&columns, &rows, at, width, |pattern| match pattern {
                Pattern::Constructor(name, parts, _) if name == member => Some(parts.clone()),
                _ => None,
            });
            let mut inner = columns.clone();
            let binding = self.temporary();
            inner.splice(at..=at, (0..width).map(|_| binding.clone()));
            let mut body = Vec::new();
            self.lower(&mut body, inner, chosen)?;
            arms.push(MatchArm {
                pattern: match member {
                    "Some" => MatchPattern::Some(binding, span),
                    "Ok" => MatchPattern::Ok(binding, span),
                    "Err" => MatchPattern::Err(binding, span),
                    _ => MatchPattern::None(span),
                },
                body,
                span,
            });
        }
        out.push(Stmt::Match(Expr::Name(held, span), arms, self.span));
        Ok(())
    }

    /// An enum column: one arm for each variant of the enum.
    fn variant(
        &mut self,
        out: &mut Vec<Stmt>,
        columns: Vec<String>,
        rows: Vec<Row>,
        at: usize,
        first: &str,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let owner = self.variants[first].0;
        for row in &rows {
            match &row.patterns[at] {
                Pattern::Name(..) => {}
                Pattern::Constructor(name, parts, name_span)
                    if self.variants.get(name).is_some_and(|(of, _)| *of == owner) =>
                {
                    let (_, index) = self.variants[name];
                    let fields = self.enums[owner].variants[index].fields.len();
                    if parts.len() != fields {
                        return Err(diagnostic(
                            "E_ENUM_ARITY",
                            format!(
                                "variant `{name}` has {fields} value(s); the pattern binds {}",
                                parts.len()
                            ),
                            *name_span,
                        ));
                    }
                }
                other => {
                    return Err(diagnostic(
                        "E_MATCH_PATTERN",
                        format!(
                            "the arms here match the enum `{}`, and this one does not",
                            self.enums[owner].name
                        ),
                        other.span(),
                    ))
                }
            }
        }
        let held = columns[at].clone();
        let members: Vec<(String, usize)> = self.enums[owner]
            .variants
            .iter()
            .map(|variant| (variant.name.clone(), variant.fields.len()))
            .collect();
        let mut arms = Vec::new();
        for (member, width) in members {
            let chosen = self.specialize(&columns, &rows, at, width, |pattern| match pattern {
                Pattern::Constructor(name, parts, _) if *name == member => Some(parts.clone()),
                _ => None,
            });
            let bindings: Vec<String> = (0..width).map(|_| self.temporary()).collect();
            let mut inner = columns.clone();
            inner.splice(at..=at, bindings.iter().cloned());
            let mut body = Vec::new();
            self.lower(&mut body, inner, chosen)?;
            arms.push(MatchArm {
                pattern: MatchPattern::Variant(
                    member,
                    bindings.into_iter().map(|name| (name, span)).collect(),
                    span,
                ),
                body,
                span,
            });
        }
        super::lower_enum_match(
            out,
            Expr::Name(held, span),
            arms,
            self.span,
            self.enums,
            self.variants,
            self.counter,
        )
    }
}

impl FnCompiler<'_> {
    /// The types of the items of a tuple of type `ty`.
    pub(super) fn tuple_items(&self, ty: &Type) -> Option<Vec<Type>> {
        let Type::Record(name) = ty else {
            return None;
        };
        if !is_tuple_name(name) {
            return None;
        }
        let record = self.records.iter().find(|record| record.name == *name)?;
        Some(record.fields.iter().map(|(_, ty, _)| ty.clone()).collect())
    }

    /// A tuple written in the source.
    fn tuple(
        &mut self,
        items: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let wanted = expected
            .and_then(|ty| self.tuple_items(ty))
            .filter(|wanted| wanted.len() == items.len());
        let mut types = Vec::with_capacity(items.len());
        for (at, item) in items.iter().enumerate() {
            types.push(self.expr_with_expected(item, wanted.as_ref().map(|types| &types[at]))?);
        }
        let (name, index) = self.generic_record_instance("()", types);
        self.emit(Op::MakeRecord(index, items.len()), span);
        Ok(Type::Record(name))
    }

    /// The error for a value that was to be taken apart into `count` and cannot be.
    fn not_a_tuple(&self, ty: &Type, count: usize, matched: bool, span: Span) -> Diagnostic {
        if matched {
            diagnostic(
                "E_MATCH_TYPE",
                format!(
                    "the arms match a tuple of {count} values, but this value is {}",
                    type_label(ty)
                ),
                span,
            )
        } else {
            diagnostic(
                "E_TYPE_ARGUMENT",
                format!(
                    "{count} names take apart a tuple of {count} values, not {}",
                    type_label(ty)
                ),
                span,
            )
        }
    }

    /// The index of the tuple record `ty` and the types of its items, when it has `count`.
    fn tuple_of(
        &self,
        ty: &Type,
        count: usize,
        matched: bool,
        span: Span,
    ) -> Result<(usize, Vec<Type>), Diagnostic> {
        match (self.tuple_items(ty), ty) {
            (Some(items), Type::Record(name)) if items.len() == count => {
                Ok((self.record_index_of(name).unwrap_or(0), items))
            }
            _ => Err(self.not_a_tuple(ty, count, matched, span)),
        }
    }

    /// The hidden calls of tuples. `Ok(None)` for any other name, and for `enumerate` when the
    /// program has one of its own.
    pub(super) fn tuple_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        match name {
            TUPLE => self.tuple(args, expected, span).map(Some),
            UNIT_VALUE => {
                self.emit(Op::Const(Value::Unit), span);
                Ok(Some(Type::Unit))
            }
            ITEM | MATCH_ITEM => {
                let [value, Expr::Int(at, _), Expr::Int(count, _)] = args else {
                    unreachable!("the parser and the match lowering give three arguments");
                };
                let at = at.to_usize().unwrap_or(0);
                let count = count.to_usize().unwrap_or(0);
                let ty = self.expr(value)?;
                let (record, mut items) = self.tuple_of(&ty, count, name == MATCH_ITEM, span)?;
                self.emit(Op::GetField(record, at), span);
                Ok(Some(items.swap_remove(at)))
            }
            "enumerate" if !self.has_own(name) => Err(diagnostic(
                "E_ENUMERATE_CONTEXT",
                "enumerate is only for a `for` header: `for i, x in enumerate(xs):`",
                span,
            )),
            _ => Ok(None),
        }
    }

    /// Stores the value on the stack in a new immutable local named `name`.
    fn loop_name(&mut self, name: &str, ty: Type, span: Span) -> Result<(), Diagnostic> {
        if self.locals.contains_key(name) {
            return Err(diagnostic(
                "E_NAME_DUPLICATE",
                format!("`{name}` is already defined in this function"),
                span,
            ));
        }
        let slot = self.hidden_slot();
        self.emit(Op::Store(slot), span);
        self.locals.insert(
            name.to_owned(),
            Local {
                slot,
                ty,
                mutable: false,
                split: None,
            },
        );
        Ok(())
    }

    /// `for a, b in values:`. A map gives each key and its value, and `enumerate(xs)` each index
    /// and item, without building a list of pairs; anything else gives tuples to take apart.
    pub(super) fn for_unpacked(
        &mut self,
        arguments: &[Expr],
        body: &[Stmt],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let [values, Expr::Int(count, _)] = arguments else {
            unreachable!("the parser gives the values and the number of names");
        };
        let count = count.to_usize().unwrap_or(0);
        let (takes, body) = body.split_at(count.min(body.len()));
        let names: Vec<(&str, Span)> = takes
            .iter()
            .filter_map(|statement| match statement {
                Stmt::Let(name, _, _, _, name_span) => Some((name.as_str(), *name_span)),
                _ => None,
            })
            .collect();
        let pair = |span| {
            diagnostic(
                "E_TYPE_ITERATION",
                "a map and enumerate give two things at each step: `for k, v in m`, `for i, x in enumerate(xs)`",
                span,
            )
        };
        let (values, numbered) = match values {
            Expr::Call(name, args, keywords, call_span)
                if name == "enumerate" && !self.has_own(name) =>
            {
                if count != 2 {
                    return Err(pair(span));
                }
                self.check_builtin_call(name, 1, args, keywords, *call_span)?;
                (&args[0], true)
            }
            other => (other, false),
        };
        let ty = self.expr(values)?;
        let walked = self.hidden_slot();
        let position = self.hidden_slot();
        // A map walked for its keys and values: the map and the keys it had on entry.
        let mut map = None;
        let item_type = if let Some(item) = super::set_item(&ty) {
            self.set_list(&ty, &item, span)?;
            item
        } else {
            match ty.clone() {
                Type::List(item) => *item,
                Type::Map(value) | Type::IntMap(value) if !numbered => {
                    if count != 2 {
                        return Err(pair(span));
                    }
                    let held = self.hidden_slot();
                    self.emit(Op::Store(held), span);
                    self.emit(Op::Load(held), span);
                    let numbers = matches!(ty, Type::IntMap(_));
                    if numbers {
                        self.emit(Op::Collection(CollectionFunction::IntMapKeys), span);
                    } else {
                        self.emit(Op::MapKeys, span);
                    }
                    map = Some((held, *value, numbers));
                    if numbers {
                        Type::Int
                    } else {
                        Type::Text
                    }
                }
                Type::Map(_) => {
                    self.emit(Op::MapKeys, span);
                    Type::Text
                }
                Type::IntMap(_) => {
                    self.int_map_keys(span);
                    Type::Int
                }
                _ => {
                    return Err(diagnostic(
                        "E_TYPE_ITERATION",
                        "for loops iterate over a List",
                        values.span(),
                    ))
                }
            }
        };
        // Which items the names take apart, checked before any code that relies on it.
        let parts = if numbered || map.is_some() {
            None
        } else {
            Some(self.tuple_of(&item_type, count, false, span)?)
        };
        self.emit(Op::Store(walked), span);
        self.emit(Op::Const(Value::Int(BigInt::zero())), span);
        self.emit(Op::Store(position), span);
        let start = self.code.len();
        self.emit(Op::Load(position), span);
        self.emit(Op::Load(walked), span);
        self.emit(Op::Length, span);
        self.emit(Op::Less, span);
        let exit = self.emit(Op::JumpIfFalse(0), span);
        let old_locals = self.locals.mark();
        let current = |compiler: &mut Self| {
            compiler.emit(Op::Load(walked), span);
            compiler.emit(Op::Load(position), span);
            compiler.emit(Op::Index, span);
        };
        if let Some((held, value, numbers)) = map {
            current(self);
            self.loop_name(names[0].0, item_type, names[0].1)?;
            let key = self.locals[names[0].0].slot;
            self.emit(Op::Load(held), span);
            self.emit(Op::Load(key), span);
            if numbers {
                self.emit(Op::NumberToText, span);
            }
            self.emit(Op::Index, span);
            self.loop_name(names[1].0, value, names[1].1)?;
        } else if numbered {
            self.emit(Op::Load(position), span);
            self.loop_name(names[0].0, Type::Int, names[0].1)?;
            current(self);
            self.loop_name(names[1].0, item_type, names[1].1)?;
        } else if let Some((record, items)) = parts {
            let held = self.hidden_slot();
            current(self);
            self.emit(Op::Store(held), span);
            for (at, ((name, name_span), ty)) in names.iter().zip(items).enumerate() {
                self.emit(Op::Load(held), *name_span);
                self.emit(Op::GetField(record, at), *name_span);
                self.loop_name(name, ty, *name_span)?;
            }
        }
        self.loops.push(LoopFrame {
            together_depth: self.together_floors.len(),
            ..LoopFrame::default()
        });
        self.stmts(body)?;
        let frame = self.loops.pop().expect("loop frame was pushed above");
        self.locals.restore(old_locals);
        let advance = self.code.len();
        self.emit(Op::Load(position), span);
        self.emit(Op::Const(Value::Int(BigInt::one())), span);
        self.emit(Op::Add, span);
        self.emit(Op::Store(position), span);
        self.emit(Op::Jump(start), span);
        let end = self.code.len();
        self.patch(exit, end);
        for jump in frame.breaks {
            self.patch(jump, end);
        }
        for jump in frame.continues {
            self.patch(jump, advance);
        }
        Ok(())
    }
}
