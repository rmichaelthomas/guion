//! The core reference an agent reads first: every program in it runs, and the commands it sends
//! the reader to work.

use std::process::Command;

const CORE: &str = include_str!("../../../docs/agents/guion-core.md");

#[test]
fn every_program_in_the_core_reference_runs_and_passes_its_tests() {
    let programs = CORE
        .split("```guion\n")
        .skip(1)
        .map(|rest| rest.split("\n```").next().unwrap())
        .collect::<Vec<_>>();
    assert!(programs.len() >= 5);
    for (number, program) in programs.iter().enumerate() {
        let dir = std::env::temp_dir().join(format!("guion-core-{number}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("guion.toml"),
            "[project]\nname = \"core\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("main.gu"), format!("{program}\n")).unwrap();
        for command in ["run", "test"] {
            let output = Command::new(env!("CARGO_BIN_EXE_guion"))
                .args([command, "main.gu"])
                .current_dir(&dir)
                .env("GUION_NO_PROMPT", "1")
                .output()
                .expect("guion starts");
            let said = String::from_utf8_lossy(&output.stderr);
            // `run` ends with the number `main` returns; a diagnostic is what must not be there.
            assert!(!said.contains("error["), "program {number}: {said}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_commands_it_points_to_answer() {
    let guion = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .output()
            .expect("guion starts");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let list = guion(&["doc", "--list"]);
    for line in list.lines() {
        let module = line.split_whitespace().next().unwrap();
        assert!(CORE.contains(module.trim_start_matches("std:")), "{module}");
    }
    assert!(list.contains("std:json  parse, build, read and write JSON."));
    let one = guion(&["doc", "json_parse"]);
    assert!(
        one.contains("json_parse(Text)") && one.contains("Reads JSON text."),
        "{one}"
    );
    let dotted = guion(&["doc", "std:csv.csv_list"]);
    assert!(
        dotted.contains("fn csv_list(") && !dotted.contains("csv_next"),
        "{dotted}"
    );
    // Every function of the modules a program most often needs says what it does.
    for module in ["csv", "toml", "json", "sqlite", "http"] {
        let text = guion(&["doc", &format!("std:{module}")]);
        let lines = text.lines().collect::<Vec<_>>();
        for (at, line) in lines.iter().enumerate() {
            if line.starts_with("fn ") || line.starts_with("built in: ") {
                assert!(
                    lines
                        .get(at + 1)
                        .is_some_and(|next| next.starts_with("    ")),
                    "std:{module}: no description for {line}"
                );
            }
        }
    }
}

#[test]
fn a_name_or_a_word_is_found_in_one_command() {
    let guion = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .output()
            .expect("guion starts");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let found = guion(&["doc", "--search", "collapse", "whitespace"]);
    assert!(
        found.contains("std:text: text_collapse_whitespace(value: Text) -> Text"),
        "{found}"
    );
    assert!(guion(&["doc", "--search", "array"]).contains("add a word to narrow the search"));
    // An enum answers to its name and to a variant's, and its module lists it.
    for name in ["CellValue", "NumberCell"] {
        let text = guion(&["doc", name]);
        assert!(
            text.contains("enum CellValue:\n    EmptyCell\n    NumberCell(number: Float64)\n")
                && text.contains("\nmake one: NumberCell(number), or another variant\n"),
            "{text}"
        );
    }
    assert!(guion(&["doc", "std:workbook", "--all"]).contains("enum CellValue:"));
    assert!(guion(&["doc", "FileError"]).contains("`.code`, `.message`"));
}

#[test]
fn the_manifest_it_shows_is_one_a_project_can_have() {
    let manifest = CORE
        .split("```toml\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .expect("a guion.toml is shown");
    let dir = std::env::temp_dir().join(format!("guion-core-manifest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("guion.toml"), format!("{manifest}\n")).unwrap();
    std::fs::write(
        dir.join("src/main.gu"),
        "fn main() -> Unit:\n    print(1)\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "."])
        .current_dir(&dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1\n");
}

/// The list of modules is long and the core reference already has it, so what an agent is told to
/// run first is a search or one module.
#[test]
fn agents_are_sent_to_a_search_before_the_full_list() {
    for (name, text) in [
        ("core", CORE),
        (
            "start-here",
            include_str!("../../../docs/agents/start-here.md"),
        ),
        (
            "skill",
            include_str!("../../../distribution/agents/claude-skill/guion/SKILL.md"),
        ),
        (
            "trial",
            include_str!("../../../evaluation/agent-trial/run_trial.py")
                .split("REFERENCES = {")
                .nth(1)
                .unwrap(),
        ),
    ] {
        let search = text.find("guion doc --search").expect(name);
        let list = text.find("guion doc --list").expect(name);
        assert!(search < list, "{name}");
    }
}

fn said(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .output()
        .expect("guion starts");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn guion_doc_says_which_import_a_name_needs() {
    let keys = said(&["doc", "json_keys"]);
    assert!(keys.ends_with("\n    import \"std:json\"\n"), "{keys}");
    for name in ["json_len", "len"] {
        let built_in = said(&["doc", name]);
        assert!(built_in.ends_with("\n    no import needed\n"), "{built_in}");
    }
    assert!(said(&["doc", "TcpConn"]).contains("\n    import \"std:net\"\n"));
    assert!(said(&["doc", "std:csv"]).contains("\nTo use it: import \"std:csv\""));
    let found = said(&["doc", "--search", "json", "keys"]);
    assert!(
        found.contains("JsonError]  (import \"std:json\")  The keys of a JSON object"),
        "{found}"
    );
    assert!(found.contains("built in: json_stringify(Json) -> Text  Compact"));
}

#[test]
fn a_search_shows_the_fields_of_a_record_and_the_variants_of_an_enum() {
    let record = said(&["doc", "--search", "RegexMatch"]);
    assert!(
        record.contains(
            "std:regex: record RegexMatch with fields text: Text, start: Int, end: Int, groups: "
        ),
        "{record}"
    );
    assert!(said(&["doc", "--search", "first_ready"]).contains(
        "record Ready[T] with fields index: Int, value: T; make one: Ready(index, value)"
    ));
    assert!(said(&["doc", "--search", "CellValue"])
        .contains("enum CellValue with variants EmptyCell, NumberCell(number: Float64)"));
}

#[test]
fn range_and_enumerate_are_documented() {
    let range = said(&["doc", "range"]);
    assert!(
        range.contains("range(start, end, step)") && range.contains("list_range(start, end)"),
        "{range}"
    );
    assert!(said(&["doc", "enumerate"]).contains("for index, item in enumerate(items):"));
    assert!(said(&["doc", "--search", "range"]).contains("\nrange: built in"));
}

/// The server in the core reference answers, on a port that is free.
#[test]
fn the_server_it_shows_answers() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    let program = CORE
        .split("```guion\n")
        .find(|block| block.starts_with("import \"std:http_server\""))
        .and_then(|rest| rest.split("\n```").next())
        .expect("a server is shown");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = std::env::temp_dir().join(format!("guion-core-server-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = program.replace("8080", &port.to_string());
    std::fs::write(dir.join("main.gu"), format!("{program}\n")).unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--no-prompt", "--allow-bind"])
        .arg(format!("127.0.0.1:{port}"))
        .arg("main.gu")
        .current_dir(&dir)
        .spawn()
        .expect("guion starts");
    let ask = |request: &str| {
        for _ in 0..200 {
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
                let limit = Some(std::time::Duration::from_secs(20));
                stream.set_read_timeout(limit).unwrap();
                stream.write_all(request.as_bytes()).unwrap();
                let mut answer = String::new();
                let _ = stream.read_to_string(&mut answer);
                return answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        String::new()
    };
    let get = |path: &str| {
        ask(&format!(
            "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        ))
    };
    let answers = [get("/health"), ask("nonsense\r\n\r\n"), get("/other")];
    let _ = server.kill();
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        answers[0].starts_with("HTTP/1.1 200") && answers[0].ends_with("{\"status\":\"ok\"}"),
        "{answers:?}"
    );
    assert!(
        answers[2].starts_with("HTTP/1.1 404") && answers[2].ends_with("not found"),
        "{answers:?}"
    );
}
