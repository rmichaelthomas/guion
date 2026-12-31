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
            text.contains("enum CellValue: EmptyCell | NumberCell(number: Float64)"),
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
