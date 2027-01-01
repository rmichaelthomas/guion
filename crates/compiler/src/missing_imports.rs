//! What to say when a program uses a standard-library name without importing its module, for every
//! such name at once, so that one check is enough to find them all.

use super::{
    builtin_catalog, familiar_names, Diagnostic, Expr, FormatPart, FunctionAst, HashMap, HashSet,
    MatchPattern, ModuleNode, ModuleScope, Path, Pattern, Span, Stmt, Type,
};

/// The source of each standard-library module, by name.
struct Library(Vec<(String, String)>);

impl Library {
    fn read(root: &Path) -> Option<Self> {
        let mut modules: Vec<(String, String)> = std::fs::read_dir(root)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "gu"))
            .filter_map(|path| {
                let stem = path.file_stem()?.to_string_lossy().into_owned();
                Some((stem, std::fs::read_to_string(&path).ok()?))
            })
            .collect();
        modules.sort();
        Some(Self(modules))
    }

    /// The first module with a line that starts as one of `declared`.
    fn module_with(&self, declared: &[String]) -> Option<&str> {
        self.0
            .iter()
            .find(|(_, text)| {
                text.lines().any(|line| {
                    declared
                        .iter()
                        .any(|start| line.starts_with(start.as_str()))
                })
            })
            .map(|(module, _)| module.as_str())
    }

    /// The module a called or read name is public in.
    fn of_value(&self, name: &str) -> Option<&str> {
        self.module_with(&[format!("pub fn {name}("), format!("pub fn {name}[")])
            .or_else(|| self.module_with(&[format!("pub let {name}:"), format!("pub let {name} ")]))
            .or_else(|| self.of_type(name))
    }

    /// The module a record or enum is public in.
    fn of_type(&self, name: &str) -> Option<&str> {
        let declared: Vec<String> = ["record", "enum"]
            .iter()
            .flat_map(|kind| ["[", ":"].map(|end| format!("pub {kind} {name}{end}")))
            .collect();
        self.module_with(&declared)
    }

    /// Whether importing a module brings in `StdError` and the other records of `SHARED`.
    fn brings_shared_types(&self, module: &str) -> bool {
        self.0.iter().any(|(name, text)| {
            name == module
                && text
                    .lines()
                    .any(|line| line == "pub import \"std:http_types\"")
        })
    }
}

/// The records that most modules export again; a program gets them alone from `std:types`.
const SHARED: &str = "http_types";

fn add_import(module: &str) -> String {
    let module = if module == SHARED { "types" } else { module };
    format!("in `std:{module}`, add `import \"std:{module}\"`")
}

fn import_it(said: &str, module: &str) -> String {
    format!("{said}; it is {}", add_import(module))
}

/// An unknown call, name or type that a standard-library module exports is a missing import, not
/// a typo: say which module to import and drop the lexical near-misses, which would point at an
/// unrelated name (`text_join` is two edits from `text_find`, but it lives in `std:text`). The
/// other missing imports of the project go with it, in `Diagnostic::others`.
pub(super) fn std_import_hint(
    error: Diagnostic,
    stdlib_root: Option<&Path>,
    nodes: &[ModuleNode],
    scopes: &HashMap<usize, ModuleScope>,
) -> Diagnostic {
    if error.code != "E_NAME_UNKNOWN" && error.code != "E_TYPE_UNKNOWN" {
        return error;
    }
    // What the message names.
    let quoted = |before: &str, after: &str| {
        error
            .message
            .strip_prefix(before)
            .and_then(|rest| rest.strip_suffix(after))
            .map(str::to_owned)
    };
    let called = quoted("unknown function `", "`");
    let value = called.clone().or_else(|| quoted("unknown name `", "`"));
    let Some(name) = value
        .clone()
        .or_else(|| quoted("record type `", "` is not imported into this module"))
        .or_else(|| quoted("unknown type `", "`"))
    else {
        return error;
    };
    let Some(library) = stdlib_root.and_then(Library::read) else {
        return error;
    };
    // `Result[Int, StdError]` is unknown because of a name in it that is not in scope.
    let visible = scopes.get(&(error.span.source_id as usize));
    let inner = (value.is_none() && name.contains(['[', '(']))
        .then(|| {
            name.split(|character: char| !character.is_alphanumeric() && character != '_')
                .find(|word| {
                    !word.is_empty()
                        && visible.is_none_or(|scope| !scope.records.contains(*word))
                        && library.of_type(word).is_some()
                })
                .map(str::to_owned)
        })
        .flatten();
    let whole = inner.is_none();
    let name = inner.unwrap_or(name);
    let module = if value.is_some() {
        library.of_value(&name)
    } else {
        library.of_type(&name)
    };
    let Some(module) = module else {
        if called.is_none() {
            return error;
        }
        // Not a name of ours: what it is called here may be in a module that is not imported.
        let familiar = familiar_names(&name, &|wanted| {
            let start = format!("pub fn {wanted}(");
            error.suggestions().iter().any(|known| known == wanted)
                || library
                    .0
                    .iter()
                    .any(|(_, text)| text.lines().any(|line| line.starts_with(&start)))
        });
        return if familiar.is_empty() {
            error
        } else {
            error.with_suggestions(familiar)
        };
    };
    let mut others = others(&library, &name, error.span, nodes, scopes);
    // `StdError` comes with most modules: beside a missing import of one of those, a file needs
    // no other import for it.
    let mut bringing: HashMap<u32, String> = HashMap::new();
    if library.brings_shared_types(module) {
        bringing.insert(error.span.source_id, module.to_owned());
    }
    for (module, other) in &others {
        if library.brings_shared_types(module) {
            bringing
                .entry(other.span.source_id)
                .or_insert_with(|| module.clone());
        }
    }
    others.retain(|(module, other)| {
        module != SHARED || !bringing.contains_key(&other.span.source_id)
    });
    let module = match bringing.get(&error.span.source_id) {
        Some(bringing) if module == SHARED => bringing,
        _ => module,
    };
    let message = if whole {
        import_it(&error.message, module)
    } else {
        format!("{}; `{name}` is {}", error.message, add_import(module))
    };
    let mut hinted = Diagnostic::new(error.code.clone(), message, error.span);
    hinted.source_name = error.source_name.clone();
    let others = others.into_iter().map(|(_, other)| other).collect();
    hinted.with_others(others)
}

/// The first use of every other standard-library name that a module of the project uses without
/// its import, in source order, with the module it is in.
fn others(
    library: &Library,
    reported: &str,
    at: Span,
    nodes: &[ModuleNode],
    scopes: &HashMap<usize, ModuleScope>,
) -> Vec<(String, Diagnostic)> {
    let mut found = Vec::new();
    for (module_id, node) in nodes.iter().enumerate() {
        // Only the project's own files: nobody edits a module of the library or of a package.
        if !node.root_label.is_empty() {
            continue;
        }
        let Some(scope) = scopes.get(&module_id) else {
            continue;
        };
        let mut uses = Uses::default();
        for function in &node.program.functions {
            uses.function(function);
        }
        for constant in &node.program.constants {
            if let Some(ty) = &constant.ty {
                uses.ty(ty, constant.span);
            }
            uses.expr(&constant.value);
        }
        uses.end_function();
        for record in &node.program.records {
            uses.own_types.extend(record.type_params.iter().cloned());
            for (_, ty, span) in &record.fields {
                uses.ty(ty, *span);
            }
            uses.end_function();
        }
        for declared in &node.program.enums {
            for variant in &declared.variants {
                for (_, ty, span) in &variant.fields {
                    uses.ty(ty, *span);
                }
            }
        }
        uses.end_function();
        let mut seen = HashSet::new();
        if at.source_id as usize == module_id {
            seen.insert(reported.to_owned());
        }
        uses.found
            .sort_by_key(|used| (used.span.line, used.span.column));
        for used in uses.found {
            if seen.contains(&used.name) {
                continue;
            }
            let (code, said, module) = if used.kind == Kind::Type {
                if scope.records.contains(&used.name) {
                    continue;
                }
                (
                    "E_TYPE_UNKNOWN",
                    format!("unknown type `{}`", used.name),
                    library.of_type(&used.name),
                )
            } else {
                if scope.functions.contains_key(&used.name)
                    || scope.externals.contains_key(&used.name)
                    || scope.constants.contains_key(&used.name)
                    || scope.records.contains(&used.name)
                    || builtin_catalog::get(&used.name).is_some()
                {
                    continue;
                }
                let what = if used.kind == Kind::Call {
                    "function"
                } else {
                    "name"
                };
                (
                    "E_NAME_UNKNOWN",
                    format!("unknown {what} `{}`", used.name),
                    library.of_value(&used.name),
                )
            };
            seen.insert(used.name);
            if let Some(module) = module {
                found.push((
                    module.to_owned(),
                    Diagnostic::new(code, import_it(&said, module), used.span)
                        .with_source_name(node.source_name.clone()),
                ));
            }
        }
    }
    found
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Call,
    Name,
    Type,
}

struct Used {
    name: String,
    kind: Kind,
    span: Span,
}

/// The names a module's code calls, reads and writes as types. A name that a function binds
/// anywhere (a parameter, a local, a match binding) is left out of that function's uses, so that
/// nothing is reported that may be a local.
#[derive(Default)]
struct Uses {
    found: Vec<Used>,
    /// The uses of the function being read, until all of its own names are known.
    pending: Vec<Used>,
    own_values: HashSet<String>,
    own_types: HashSet<String>,
}

impl Uses {
    fn end_function(&mut self) {
        for used in self.pending.drain(..) {
            let own = if used.kind == Kind::Type {
                &self.own_types
            } else {
                &self.own_values
            };
            if !own.contains(&used.name) {
                self.found.push(used);
            }
        }
        self.own_values.clear();
        self.own_types.clear();
    }

    fn function(&mut self, function: &FunctionAst) {
        self.own_types.extend(function.type_params.iter().cloned());
        for (name, ty, span) in &function.params {
            self.own_values.insert(name.clone());
            self.ty(ty, *span);
        }
        for default in function.defaults.iter().flatten() {
            self.expr(default);
        }
        self.ty(&function.result, function.span);
        self.block(&function.body);
        self.end_function();
    }

    fn add(&mut self, name: &str, kind: Kind, span: Span) {
        self.pending.push(Used {
            name: name.to_owned(),
            kind,
            span,
        });
    }

    fn ty(&mut self, ty: &Type, span: Span) {
        match ty {
            Type::Record(name) => self.add(name, Kind::Type, span),
            Type::RecordApp(name, arguments) => {
                self.add(name, Kind::Type, span);
                arguments.iter().for_each(|ty| self.ty(ty, span));
            }
            Type::List(item)
            | Type::Map(item)
            | Type::IntMap(item)
            | Type::Option(item)
            | Type::Task(item)
            | Type::Channel(item) => self.ty(item, span),
            Type::Result(ok, err) => {
                self.ty(ok, span);
                self.ty(err, span);
            }
            Type::Fn(parameters, result) => {
                parameters.iter().for_each(|ty| self.ty(ty, span));
                self.ty(result, span);
            }
            _ => {}
        }
    }

    fn block(&mut self, body: &[Stmt]) {
        for statement in body {
            match statement {
                Stmt::Let(name, _, annotation, value, span) => {
                    self.own_values.insert(name.clone());
                    if let Some(ty) = annotation {
                        self.ty(ty, *span);
                    }
                    self.expr(value);
                }
                Stmt::Set(_, value, _) | Stmt::Return(Some(value), _) | Stmt::Expr(value, _) => {
                    self.expr(value)
                }
                Stmt::If(condition, yes, no, _) => {
                    self.expr(condition);
                    self.block(yes);
                    self.block(no);
                }
                Stmt::While(condition, inner, _) => {
                    self.expr(condition);
                    self.block(inner);
                }
                Stmt::For(name, values, inner, _) => {
                    self.own_values.insert(name.clone());
                    self.expr(values);
                    self.block(inner);
                }
                Stmt::Together(inner, _) => self.block(inner),
                Stmt::Match(value, arms, _) => {
                    self.expr(value);
                    for arm in arms {
                        match &arm.pattern {
                            MatchPattern::Some(name, _)
                            | MatchPattern::Ok(name, _)
                            | MatchPattern::Err(name, _) => {
                                self.own_values.insert(name.clone());
                            }
                            MatchPattern::Variant(_, names, _) => {
                                let names = names.iter().map(|(name, _)| name.clone());
                                self.own_values.extend(names);
                            }
                            MatchPattern::Nested(pattern) => self.pattern(pattern),
                            MatchPattern::None(_) => {}
                        }
                        self.block(&arm.body);
                    }
                }
                Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
            }
        }
    }

    fn pattern(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Name(name, _) => {
                self.own_values.insert(name.clone());
            }
            Pattern::Constructor(_, parts, _) => parts.iter().for_each(|part| self.pattern(part)),
            Pattern::Literal(..) => {}
        }
    }

    fn arguments(&mut self, args: &[Expr], keywords: &[(String, Expr, Span)]) {
        args.iter().for_each(|arg| self.expr(arg));
        keywords.iter().for_each(|(_, value, _)| self.expr(value));
    }

    fn expr(&mut self, expression: &Expr) {
        match expression {
            Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) => {}
            Expr::Name(name, span) => self.add(name, Kind::Name, *span),
            Expr::Unary(_, inner, _) | Expr::Try(inner, _) | Expr::Field(inner, _, _) => {
                self.expr(inner)
            }
            Expr::Binary(_, left, right, _) | Expr::Index(left, right, _) => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Call(name, args, keywords, span) => {
                self.add(name, Kind::Call, *span);
                self.arguments(args, keywords);
            }
            Expr::GenericCall(name, types, args, keywords, span) => {
                self.add(name, Kind::Call, *span);
                types.iter().for_each(|ty| self.ty(ty, *span));
                self.arguments(args, keywords);
            }
            Expr::List(items, _) => items.iter().for_each(|item| self.expr(item)),
            Expr::Map(pairs, _) => pairs.iter().for_each(|(key, value)| {
                self.expr(key);
                self.expr(value);
            }),
            Expr::Interpolated(parts, _) => parts.iter().for_each(|part| {
                if let FormatPart::Hole(inner) = part {
                    self.expr(inner);
                }
            }),
            Expr::Lambda(params, result, body, span, _) => {
                for (name, ty, span) in params {
                    self.own_values.insert(name.clone());
                    self.ty(ty, *span);
                }
                self.ty(result, *span);
                self.block(body);
            }
        }
    }
}
