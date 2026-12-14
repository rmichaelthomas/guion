use guion_compiler::{
    compile, compile_project, compile_project_with_roots, compile_project_with_roots_profiled,
    Diagnostic,
};

#[test]
fn compiles_a_general_function_and_rejects_unknown_names_with_a_span() {
    let source =
        "fn main() -> Int:\n    let answer = 40 + 2\n    print(answer)\n    return answer\n";
    let artifact = compile("hello.gu", source).expect("valid source should compile");
    assert_eq!(artifact.entry(), "main");

    let error = compile("broken.gu", "fn main() -> Int:\n    return missing\n")
        .expect_err("unknown names must be rejected during checking");
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert_eq!(error.span.line, 2);
    assert_eq!(error.span.column, 12);
}

#[test]
fn local_resolver_has_the_public_typed_signature_and_rejects_wrong_arguments() {
    use std::{collections::HashMap, fs, path::PathBuf};

    let root = std::env::temp_dir().join(format!(
        "guion-temporal-signature-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    fs::write(
        &entry,
        "import \"std:time\"\nfn main() -> Int:\n    let resolution = resolve_local(LocalDateTime(2026, 11, 1, 1, 30, 0, 0), \"America/Los_Angeles\")\n    return 0\n",
    )
    .unwrap();
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact = compile_project_with_roots(&entry, &root, Some(&stdlib), &HashMap::new())
        .expect("the public local resolver signature type-checks");
    assert_eq!(
        artifact.format_version,
        guion_model::Artifact::CURRENT_VERSION
    );

    let bad_entry = root.join("bad.gu");
    fs::write(
        &bad_entry,
        "import \"std:time\"\nfn main() -> Int:\n    let resolution = resolve_local(42, \"America/Los_Angeles\")\n    return 0\n",
    )
    .unwrap();
    let error = compile_project_with_roots(&bad_entry, &root, Some(&stdlib), &HashMap::new())
        .expect_err("an integer is not a LocalDateTime");
    assert_eq!(error.code, "E_TYPE_ARGUMENT");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn public_import_reexports_public_functions_and_records() {
    use std::fs;

    let root = std::env::temp_dir().join(format!(
        "guion-public-import-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("main.gu"),
        "import \"facade.gu\"\nfn main() -> Int:\n    let token = Token(41)\n    let incremented = increment(token)\n    assert(incremented.value == 42)\n    return 0\n",
    )
    .unwrap();
    fs::write(
        root.join("facade.gu"),
        "pub import \"inner.gu\"\npub fn facade_value() -> Int:\n    return 0\n",
    )
    .unwrap();
    fs::write(
        root.join("inner.gu"),
        "pub record Token:\n    value: Int\n\npub fn increment(token: Token) -> Token:\n    return Token(token.value + 1)\n",
    )
    .unwrap();

    compile_project(&root.join("main.gu"), &root)
        .expect("public imports re-export declarations to downstream modules");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn http_response_helper_exports_its_minimal_types_without_loading_time_modules() {
    use std::{collections::HashMap, fs, path::PathBuf};

    let root = std::env::temp_dir().join(format!(
        "guion-http-types-profile-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    fs::write(
        &entry,
        "import \"std:http\"\nfn decode(response: HttpResponse) -> Result[Json, StdError]:\n    return http_response_json(response)\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");

    let (artifact, profile) =
        compile_project_with_roots_profiled(&entry, &root, Some(&stdlib), &HashMap::new())
            .expect("std:http exports the types in its public typed HTTP signature");

    assert_eq!(artifact.sources.len(), 3);
    assert_eq!(
        profile
            .modules
            .iter()
            .map(|module| module.source_name.as_str())
            .collect::<std::collections::HashSet<_>>(),
        std::collections::HashSet::from(["main.gu", "std:http", "std:http_types"]),
        "the typed HTTP helper should share its small record module without pulling in std:types or std:time"
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn typed_http_helper_remains_compatible_when_std_types_is_also_imported() {
    use std::{collections::HashMap, fs, path::PathBuf};

    let root = std::env::temp_dir().join(format!(
        "guion-http-types-compat-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    fs::write(
        &entry,
        "import \"std:http\"\nimport \"std:types\"\nfn decode(response: HttpResponse) -> Result[Json, StdError]:\n    return http_response_json(response)\n\nfn main() -> Int:\n    let response = HttpResponse(200, {}, bytes_from_text(\"{}\"))\n    let parsed = unwrap(http_response_json(response))\n    assert(json_as_int(json_get(parsed, \"answer\")) == 42)\n    return 0\n",
    )
    .unwrap();
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");

    compile_project_with_roots(&entry, &root, Some(&stdlib), &HashMap::new())
        .expect("the existing combined std:http and std:types import pattern remains valid");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn profiled_compile_attributes_each_standard_library_module_once() {
    use std::{collections::HashMap, fs, path::PathBuf};

    let root = std::env::temp_dir().join(format!(
        "guion-compiler-profile-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    fs::write(
        &entry,
        "import \"std:http\"\nimport \"std:types\"\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");

    let (artifact, profile) =
        compile_project_with_roots_profiled(&entry, &root, Some(&stdlib), &HashMap::new())
            .expect("typed HTTP import graph compiles");

    assert_eq!(artifact.sources.len(), profile.modules.len());
    for expected in [
        "main.gu",
        "std:http",
        "std:types",
        "std:time",
        "std:http_types",
    ] {
        assert_eq!(
            profile
                .modules
                .iter()
                .filter(|module| module.source_name == expected)
                .count(),
            1,
            "profile includes exactly one timing record for {expected}"
        );
    }
    assert!(profile.compile_program_ns > 0);
    assert!(profile.modules.iter().all(|module| {
        module.source_bytes > 0
            && module.path_validation_ns > 0
            && module.source_read_ns > 0
            && module.parse_ns > 0
    }));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_incomplete_source_instead_of_ignoring_trailing_tokens() {
    let error: Diagnostic = compile("broken.gu", "fn main() -> Int:\n    return 1 @ 2\n")
        .expect_err("unsupported syntax must be rejected");
    assert_eq!(error.code, "E_SYNTAX");
    assert_eq!(error.span.line, 2);
}

#[test]
fn accepts_a_value_function_when_every_if_branch_returns() {
    let source = "fn main() -> Int:\n    if true:\n        return 1\n    else:\n        return 2\n";
    compile("branches.gu", source).expect("both control-flow branches return");
}

#[test]
fn source_columns_count_unicode_characters_while_spans_keep_byte_offsets() {
    let source = "fn main() -> Int:\n    print(\"é\") @\n";
    let error = compile("unicode.gu", source).unwrap_err();
    assert_eq!(error.code, "E_SYNTAX");
    assert_eq!(error.span.column, 16);
    assert_eq!(&source[error.span.start..error.span.end], "@");
}

#[test]
fn compiles_typed_python_declarations_and_rejects_signature_mismatches() {
    let source = "extern python \"math:factorial\" fn factorial(value: Int) -> Int\n\nfn main() -> Int:\n    return factorial(6)\n";
    let artifact = compile("python.gu", source).expect("typed Python declaration compiles");
    assert_eq!(artifact.externals.len(), 1);
    assert_eq!(artifact.externals[0].module, "math");
    assert!(artifact.functions[0]
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, guion_model::Op::PythonCall(0, 1))));

    let mismatch = compile("python-bad.gu", "extern python \"math:factorial\" fn factorial(value: Int) -> Int\n\nfn main() -> Int:\n    return factorial(\"six\")\n").unwrap_err();
    assert_eq!(mismatch.code, "E_TYPE_ARGUMENT");
}

fn compile_host(
    declaration: &str,
    body: &str,
) -> Result<guion_model::Artifact, guion_model::Diagnostic> {
    compile(
        "host.gu",
        &format!("{declaration}\n\nfn main() -> Int:\n{body}\n"),
    )
}

#[test]
fn compiles_host_declarations_to_host_calls() {
    use guion_model::{ExternalKind, Op};
    let artifact = compile_host(
        "extern host \"app.store:load_count\" fn load_count(key: Text) -> Int",
        "    return load_count(\"a\")",
    )
    .expect("host declaration compiles");
    assert_eq!(
        artifact.format_version,
        guion_model::Artifact::CURRENT_VERSION
    );
    assert_eq!(artifact.externals.len(), 1);
    assert_eq!(artifact.externals[0].kind, ExternalKind::Host);
    assert_eq!(artifact.externals[0].module, "app.store");
    assert_eq!(artifact.externals[0].callable, "load_count");
    assert!(artifact.functions[0]
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::HostCall(0, 1))));
    assert!(!artifact.functions[0]
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::PythonCall(..) | Op::PythonCallKw(..))));
    let bytes = artifact.to_bytes().unwrap();
    let mut decoded = guion_model::Artifact::from_bytes(&bytes).unwrap();
    decoded.compiled_source_sha256 = artifact.compiled_source_sha256.clone();
    assert_eq!(decoded, artifact);

    // Every D4 type is accepted, records included.
    compile(
        "host-types.gu",
        "record Point:\n    x: Int\n    tags: List[Text]\n\nextern host \"app:all\" fn all(a: Int, b: Float64, c: Bool, d: Text, e: Bytes, f: List[Int], g: Map[Text, Int], h: Point, i: Option[Int], j: Result[Int, Text], k: Json) -> Unit\n\nfn main() -> Int:\n    return 0\n",
    )
    .expect("every wire type is accepted");
}

#[test]
fn a_sort_key_that_reaches_a_host_call_is_effectful() {
    let error = compile(
        "host-sort.gu",
        "extern host \"ns:rank\" fn rank(value: Int) -> Int\n\nfn key(value: Int) -> Int:\n    return rank(value)\n\nfn main() -> Int:\n    return len(sort_by_int_key([3, 1], key))\n",
    )
    .unwrap_err();
    assert_eq!(error.code, "E_SORT_EFFECT", "{}", error.message);
}

#[test]
fn host_declaration_errors() {
    // Other languages still name both supported forms.
    let language = compile_host("extern ruby \"a:b\" fn f() -> Int", "    return 0").unwrap_err();
    assert_eq!(language.code, "E_EXTERN_LANGUAGE");
    assert!(
        language.message.contains("extern host"),
        "{}",
        language.message
    );
    assert!(
        language.message.contains("extern python"),
        "{}",
        language.message
    );

    for target in [
        "nocolon", ":f", "ns:", "Ns:f", "ns:Fn", "1ns:f", "ns..x:f", "ns.:f", "ns:f.g", "ns:f-g",
    ] {
        let error = compile_host(
            &format!("extern host \"{target}\" fn f() -> Int"),
            "    return 0",
        )
        .unwrap_err();
        assert_eq!(error.code, "E_EXTERN_TARGET", "{target}");
        assert!(
            error.message.contains("host"),
            "{target}: {}",
            error.message
        );
    }
    let unquoted = compile_host("extern host ns fn f() -> Int", "    return 0").unwrap_err();
    assert_eq!(unquoted.code, "E_EXTERN_TARGET");

    for ty in [
        "Task[Int]",
        "JsonError",
        "FileError",
        "HttpError",
        "TaskError",
        "FileReader",
        "Map[Int, Int]",
    ] {
        let error = compile_host(
            &format!("extern host \"ns:f\" fn f(value: {ty}) -> Int"),
            "    return 0",
        )
        .unwrap_err();
        assert!(
            error.code == "E_EXTERN_HOST_TYPE"
                || error.code == "E_SYNTAX"
                || error.code == "E_TYPE_UNKNOWN",
            "{ty}: {} {}",
            error.code,
            error.message
        );
    }
    let parameter = compile_host(
        "extern host \"ns:f\" fn f(first: Int, second: JsonError) -> Int",
        "    return 0",
    )
    .unwrap_err();
    assert_eq!(parameter.code, "E_EXTERN_HOST_TYPE");
    assert!(
        parameter.message.contains("`second`"),
        "{}",
        parameter.message
    );
    assert!(
        parameter.message.contains("JsonError"),
        "{}",
        parameter.message
    );
    let result =
        compile_host("extern host \"ns:f\" fn f() -> FileError", "    return 0").unwrap_err();
    assert_eq!(result.code, "E_EXTERN_HOST_TYPE");
    assert!(result.message.contains("result"), "{}", result.message);
    let nested = compile_host(
        "extern host \"ns:f\" fn f() -> Result[Int, HttpError]",
        "    return 0",
    )
    .unwrap_err();
    assert_eq!(nested.code, "E_EXTERN_HOST_TYPE");
    let record = compile(
        "host-record.gu",
        "record Holder:\n    error: JsonError\n\nextern host \"ns:f\" fn f(h: Holder) -> Int\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap_err();
    assert_eq!(record.code, "E_EXTERN_HOST_TYPE");
    assert!(record.message.contains("Holder"), "{}", record.message);

    let keyword = compile_host(
        "extern host \"ns:f\" fn f(value: Int) -> Int",
        "    return f(value=1)",
    )
    .unwrap_err();
    assert_eq!(keyword.code, "E_EXTERN_HOST_KEYWORD");
    let arity = compile_host(
        "extern host \"ns:f\" fn f(value: Int) -> Int",
        "    return f()",
    )
    .unwrap_err();
    assert_eq!(arity.code, "E_CALL_ARITY");
    let mismatch = compile_host(
        "extern host \"ns:f\" fn f(value: Int) -> Int",
        "    return f(\"x\")",
    )
    .unwrap_err();
    assert_eq!(mismatch.code, "E_TYPE_ARGUMENT");

    for language in ["python", "host"] {
        let public = compile(
            "pub-extern.gu",
            &format!(
                "pub extern {language} \"a:b\" fn f() -> Int\n\nfn main() -> Int:\n    return 0\n"
            ),
        )
        .unwrap_err();
        assert_eq!(public.code, "E_EXTERN_PUBLIC");
        assert!(!public.message.contains("Python"), "{}", public.message);
    }
}

#[test]
fn imported_module_instruction_keeps_its_own_source_id() {
    use guion_model::Op;
    use std::fs;

    let root = std::env::temp_dir().join(format!(
        "guion-compiler-source-id-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/main.gu"),
        "import \"math.gu\"\n\nfn main() -> Int:\n    return divide()\n",
    )
    .unwrap();
    fs::write(
        root.join("src/math.gu"),
        "pub fn divide() -> Int:\n    return 1 / 0\n",
    )
    .unwrap();

    let artifact = compile_project(&root.join("src/main.gu"), &root).unwrap();
    let math_source_id = artifact
        .sources
        .iter()
        .position(|source| source == "src/math.gu")
        .unwrap() as u32;
    let divide = artifact
        .functions
        .iter()
        .find(|function| function.name == "divide")
        .unwrap();
    let divide_by_zero = divide
        .code
        .iter()
        .find(|instruction| matches!(instruction.op, Op::IntegerDivide))
        .unwrap();
    assert_eq!(divide_by_zero.span.source_id, math_source_id);
    assert_eq!(divide_by_zero.span.line, 2);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn http_response_text_is_typechecked_for_http_response_only() {
    let valid = "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn decode(response: HttpResponse) -> Result[Text, HttpError]:\n    return http_response_text(response)\n\nfn main() -> Int:\n    return 0\n";
    compile("http-response-text.gu", valid)
        .expect("HttpResponse is accepted by http_response_text");

    let invalid = "fn decode(response: Text) -> Result[Text, HttpError]:\n    return http_response_text(response)\n\nfn main() -> Int:\n    return 0\n";
    let error = compile("http-response-text-wrong-type.gu", invalid)
        .expect_err("http_response_text rejects non-HttpResponse values");
    assert_eq!(error.code, "E_TYPE_ARGUMENT");
}

#[test]
fn text_slice_is_typechecked_for_text_and_int_bounds() {
    let valid = "fn main() -> Int:\n    let selected = text_slice(\"a🙂é\", 1, 3)\n    assert(selected == \"🙂é\")\n    return 0\n";
    compile("text-slice.gu", valid).expect("text_slice accepts Text and Int bounds");

    let invalid =
        "fn main() -> Int:\n    let selected = text_slice(\"abc\", 0, \"2\")\n    return 0\n";
    let error = compile("text-slice-wrong-type.gu", invalid)
        .expect_err("text_slice rejects a non-Int bound");
    assert_eq!(error.code, "E_TYPE_ARGUMENT");
}

#[test]
fn break_and_continue_compile_inside_while_and_for_loops() {
    let sources = [
        "fn main() -> Int:\n    var i = 0\n    while true:\n        if i == 5:\n            break\n        set i = i + 1\n    return i\n",
        "fn main() -> Int:\n    var total = 0\n    for n in [1, 2, 3]:\n        if n == 2:\n            continue\n        set total = total + n\n    return total\n",
        "fn main() -> Int:\n    var count = 0\n    for a in [1, 2]:\n        for b in [1, 2, 3]:\n            if b == 2:\n                break\n            set count = count + 1\n    return count\n",
        "fn work(limit: Int) -> Int:\n    var i = 0\n    while true:\n        set i = i + 1\n        if i > limit:\n            break\n        if i == 2:\n            continue\n    return i\n\nfn run() -> Result[List[Int], TaskError]:\n    return parallel_map([4, 6], work, 2)\n\nfn main() -> Int:\n    return 0\n",
    ];
    for source in sources {
        let artifact = compile("loops.gu", source).expect("break and continue are statements");
        // They lower to the existing jump instructions: the format does not move.
        assert_eq!(
            artifact.format_version,
            guion_model::Artifact::CURRENT_VERSION
        );
    }
}

#[test]
fn break_and_continue_outside_a_loop_report_e_no_loop() {
    for (keyword, message) in [
        ("break", "`break` outside a loop"),
        ("continue", "`continue` outside a loop"),
    ] {
        let source = format!("fn main() -> Int:\n    {keyword}\n    return 0\n");
        let error = compile("no_loop.gu", &source).expect_err("no enclosing loop");
        assert_eq!(error.code, "E_NO_LOOP", "{keyword}");
        assert_eq!(error.message, message);
        assert_eq!((error.span.line, error.span.column), (2, 5));
    }
    // A loop that has already ended does not count, and neither does an `if` around the jump.
    let source = "fn main() -> Int:\n    var i = 0\n    while i < 3:\n        set i = i + 1\n    if i == 3:\n        break\n    return i\n";
    let error = compile("after.gu", source).expect_err("the loop is over");
    assert_eq!(error.code, "E_NO_LOOP");
    assert_eq!((error.span.line, error.span.column), (6, 9));
}

fn unknown_call_error(source: &str) -> guion_model::Diagnostic {
    compile("suggest.gu", source).expect_err("the call name is unknown")
}

#[test]
fn unknown_call_suggests_the_nearest_builtin_and_keeps_the_code() {
    let error = unknown_call_error("fn main() -> Int:\n    return sortt(3)\n");
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert_eq!(error.message, "unknown function `sortt`");
    // `sort` is one edit away and `sqrt` two; `sort_by_int_key` is far outside the threshold.
    assert_eq!(
        error.suggestions(),
        vec!["sort".to_string(), "sqrt".to_string()]
    );
}

#[test]
fn unknown_call_suggests_functions_from_the_module() {
    let source =
        "fn iterate(n: Int) -> Int:\n    return n\n\nfn main() -> Int:\n    return iterat(3)\n";
    let error = unknown_call_error(source);
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert_eq!(error.suggestions(), vec!["iterate".to_string()]);
}

#[test]
fn unknown_call_with_no_near_candidate_gets_none() {
    let error = unknown_call_error("fn main() -> Int:\n    return qzxwv(3)\n");
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert!(error.suggestions().is_empty(), "{:?}", error.suggestions());
}

#[test]
fn unknown_map_call_offers_main_and_the_list_builtin() {
    // `main` is one edit from `map`... two, and `map_list` is the list-taking form of the name.
    let error = unknown_call_error("fn main() -> Int:\n    return map(3)\n");
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert_eq!(
        error.suggestions(),
        vec!["main".to_string(), "map_list".to_string()]
    );
}

#[test]
fn unknown_filter_call_suggests_filter_list() {
    let error = unknown_call_error("fn main() -> Int:\n    return filter(3)\n");
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert_eq!(error.suggestions(), vec!["filter_list".to_string()]);
}

#[test]
fn the_list_form_suggestion_is_exact_and_needs_three_characters() {
    // `fold` is within the threshold of nothing; its list form is `fold_list`.
    let error = unknown_call_error("fn main() -> Int:\n    return fold(3)\n");
    assert_eq!(error.suggestions(), vec!["fold_list".to_string()]);
    // A two-character name has no list form, and `any_lis` is close to `any_list` anyway.
    let error = unknown_call_error("fn main() -> Int:\n    return an(3)\n");
    assert!(
        !error.suggestions().contains(&"an_list".to_string()),
        "{:?}",
        error.suggestions()
    );
    let error = unknown_call_error("fn main() -> Int:\n    return any_lis(3)\n");
    assert_eq!(error.suggestions(), vec!["any_list".to_string()]);
}

#[test]
fn unknown_call_suggestions_are_capped_at_three_and_ordered() {
    let source = "fn tab1() -> Int:\n    return 1\n\nfn tab2() -> Int:\n    return 1\n\nfn tab3() -> Int:\n    return 1\n\nfn tab() -> Int:\n    return 1\n\nfn tabs() -> Int:\n    return 1\n\nfn main() -> Int:\n    return tabb()\n";
    let error = unknown_call_error(source);
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert_eq!(error.suggestions(), vec!["tab", "tab1", "tab2"]);
}

#[test]
fn unknown_local_variable_gets_no_suggestion() {
    let source = "fn main() -> Int:\n    let total = 1\n    return totl\n";
    let error = unknown_call_error(source);
    assert_eq!(error.code, "E_NAME_UNKNOWN");
    assert!(error.suggestions().is_empty());
}

#[test]
fn single_file_compile_expands_enums_for_the_browser_playground() {
    let source = "enum Shape:\n    Square(side: Int)\n    Dot\n\nfn area(shape: Shape) -> Int:\n    match shape:\n        Square(s):\n            return s * s\n        Dot:\n            return 0\n\nfn main() -> Int:\n    return area(Square(4))\n";
    assert!(guion_compiler::compile("playground.gu", source).is_ok());
    let missing = "enum Shape:\n    Square(side: Int)\n    Dot\n\nfn area(shape: Shape) -> Int:\n    match shape:\n        Square(s):\n            return s * s\n\nfn main() -> Int:\n    return 0\n";
    let error = guion_compiler::compile("playground.gu", missing).unwrap_err();
    assert_eq!(error.code, "E_MATCH_MISSING_VARIANT");
}

#[test]
fn sorts_and_parallel_map_accept_a_capturing_function_literal() {
    for call in [
        "sort_by([3, 1, 2], fn(x: Int) -> Int: x * k)",
        "sort_by([3, 1, 2], fn(a: Int, b: Int) -> Int: a * k - b)",
        "sort_by_int_key([3, 1, 2], fn(x: Int) -> Int: x * k)",
        "merge_sorted_by_int_key([[1, 2], [3]], fn(x: Int) -> Int: x * k)",
        "parallel_map([3, 1, 2], fn(x: Int) -> Int: x * k, 2)",
    ] {
        let source =
            format!("fn main() -> Int:\n    let k = 2\n    let r = {call}\n    return 0\n");
        compile("capture.gu", &source).unwrap_or_else(|e| panic!("{call}: {}", e.message));
    }
}

#[test]
fn start_takes_a_capturing_function_literal_and_refuses_an_unsendable_capture() {
    let source = "fn main() -> Int:\n    let k = 2\n    together:\n        let t = start(fn(x: Int) -> Int: x * k, 1)\n        print(wait(t))\n    return 0\n";
    compile("capture.gu", source).expect("a capturing literal is accepted");
    let source = "fn work(n: Int) -> Int:\n    return n\n\nfn main() -> Int:\n    together:\n        let t = start(work, 1)\n        let u = start(fn(x: Int) -> Int: x + len([t]), 1)\n        print(wait(u))\n    return 0\n";
    let error = compile("capture.gu", source).expect_err("a captured task is refused");
    assert_eq!(error.code, "E_FN_CLOSURE", "{}", error.message);
    assert!(error.message.contains("`t`"), "{}", error.message);
    assert!(error.message.contains("start"), "{}", error.message);
}

#[test]
fn a_nested_function_may_call_itself_and_a_sibling_that_calls_it_back() {
    let direct = "fn main() -> Int:\n    fn fact(n: Int) -> Int:\n        if n < 2:\n            return 1\n        return n * fact(n - 1)\n    return fact(5)\n";
    compile("nested.gu", direct).expect("a nested function calls itself");
    let mutual = "fn main() -> Int:\n    let k = 1\n    fn even(n: Int) -> Bool:\n        if n == 0:\n            return true\n        return odd(n - k)\n    fn odd(n: Int) -> Bool:\n        if n == 0:\n            return false\n        return even(n - k)\n    if even(4):\n        return 1\n    return 0\n";
    compile("nested.gu", mutual).expect("nested functions call each other");
    let wrong_type =
        "fn main() -> Int:\n    fn f(n: Int) -> Int:\n        return f(\"x\")\n    return f(1)\n";
    let error = compile("nested.gu", wrong_type).expect_err("the argument type is checked");
    assert_eq!(error.code, "E_TYPE_ARGUMENT", "{}", error.message);
    let forward = "fn main() -> Int:\n    fn first(n: Int) -> Int:\n        return second(n)\n    fn second(n: Int) -> Int:\n        return n\n    return first(1)\n";
    compile("nested.gu", forward).expect("a later sibling that does not call back is seen");
    let apart = "fn main() -> Int:\n    fn first(n: Int) -> Int:\n        return second(n)\n    let k = 5\n    fn second(n: Int) -> Int:\n        return n + k\n    return first(1)\n";
    let error = compile("nested.gu", apart)
        .expect_err("a sibling after a statement between them is not adjacent");
    assert_eq!(error.code, "E_NAME_UNKNOWN", "{}", error.message);
}

#[test]
fn a_text_literal_that_looks_like_punctuation_is_not_punctuation() {
    // A text token keeps its decoded content in `text`, so `")"`, `"]"`, `"}"` and `"("` used to be
    // taken for the punctuation they spell: `f(")", 1)` failed with "expected end of line".
    let source = "fn f(a: Text, b: Int) -> Text:\n    return a\n\nfn g(a: Text) -> Text:\n    return a\n\nfn main() -> Int:\n    let a = f(\")\", 1)\n    let b = g(\")\")\n    let c = [\"]\"]\n    let d = {\"}\": \"}\"}\n    let e = f(\"(\", 1)\n    print(a + b + c[0] + e)\n    return 0\n";
    compile("punctuation.gu", source).expect("text literals that spell punctuation compile");
}

#[test]
fn bool_values_order_with_false_below_true_and_mixed_operands_are_refused() {
    let source = "fn main() -> Int:\n    let a = false\n    let b = true\n    assert(a < b)\n    assert(a <= b)\n    assert(b > a)\n    assert(b >= a)\n    assert(not (b < a))\n    return 0\n";
    compile("bool-order.gu", source).expect("two Bool values order");

    for source in [
        "fn main() -> Int:\n    let x = true < 1\n    return 0\n",
        "fn main() -> Int:\n    let x = 1 >= false\n    return 0\n",
        "fn main() -> Int:\n    let x = true <= \"a\"\n    return 0\n",
    ] {
        let error = compile("bool-mixed.gu", source).expect_err("a mixed pair is refused");
        assert_eq!(error.code, "E_TYPE_OPERATOR", "{source}");
    }
}
