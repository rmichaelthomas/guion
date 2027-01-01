//! `guion run --terms` and `guion test --terms`: labelled data is stopped before it reaches a place
//! the data terms do not let it go, whatever road it takes there, and nothing the run says about
//! itself shows it. Every place a run refuses is one `guion terms check` reports.

#[path = "../../runtime/tests/label_programs/mod.rs"]
mod label_programs;

#[path = "common/links.rs"]
mod links;

use std::{
    fs,
    io::Read,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

/// The labelled data of every program here. It must never be seen where a rule refuses it.
const SECRET: &str = "Zephyrine";

const HEAD: &str = r#"import "std:json"
import "std:text"

label youth_record

record Participant:
    id: Int
    first_name: Text labelled youth_record
    minutes: Int labelled youth_record
    cohort: Text

record Family:
    name: Text
    members: List[Participant]

enum Entry:
    Known(name: Text)
    Missing

fn sample() -> Participant:
    return Participant(7, "Zephyrine", 41, "blue")

"#;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "guion-labels-run-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn guion(folder: &Folder, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(&folder.0)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A terms file with these rules: (`permit` or `forbid`, data, `to`).
fn terms(rules: &[(&str, &str, &str)]) -> String {
    let mut out =
        String::from("[terms]\nformat = 1\nowner = \"Riverside Youth League\"\nversion = 1\n");
    for (kind, data, to) in rules {
        out.push_str(&format!(
            "\n[[{kind}]]\ndata = \"{data}\"\nto = {{ {to} }}\nbecause = \"rule about {data}\"\n"
        ));
    }
    out
}

struct Run {
    stdout: String,
    stderr: String,
    success: bool,
    folder: Folder,
    checked: guion_json::Value,
}

/// Run a program under terms, and check it statically under the same ones.
fn run_with(source: &str, rules: &[(&str, &str, &str)], flags: &[&str]) -> Run {
    let folder = Folder::new();
    folder.write("main.gu", source);
    folder.write("terms.toml", &terms(rules));
    let mut args = vec!["run", "--no-prompt", "--terms", "terms.toml"];
    args.extend_from_slice(flags);
    args.push("main.gu");
    let output = guion(&folder, &args);
    let check = guion(
        &folder,
        &[
            "terms",
            "check",
            "--json",
            "--terms",
            "terms.toml",
            "main.gu",
        ],
    );
    let checked = guion_json::from_str(&text(&check.stdout)).unwrap_or_else(|error| {
        panic!("{error}: {}\n{source}", text(&check.stderr));
    });
    Run {
        stdout: text(&output.stdout),
        stderr: text(&output.stderr),
        success: output.status.success(),
        folder,
        checked,
    }
}

impl Run {
    /// The run was refused at a place of `kind`, the static check had reported it, and neither
    /// stream holds the data.
    fn refused(&self, what: &str, kind: &str) {
        assert!(
            !self.success && self.stderr.contains("R_LABEL_DENIED"),
            "{what}: not refused\nstdout: {}\nstderr: {}",
            self.stdout,
            self.stderr
        );
        assert!(self.stderr.contains(kind), "{what}: {}", self.stderr);
        assert!(
            !self.stdout.contains(SECRET) && !self.stderr.contains(SECRET),
            "{what}: the data got out\nstdout: {}\nstderr: {}",
            self.stdout,
            self.stderr
        );
        let reported = self.checked["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|finding| {
                finding["sink"]["kind"] == kind && finding["outcome"].as_str() != Some("permitted")
            });
        assert!(
            reported,
            "{what}: the static check says nothing: {}",
            self.checked
        );
    }

    fn allowed(&self, what: &str) {
        assert!(
            self.success,
            "{what}: refused\nstdout: {}\nstderr: {}",
            self.stdout, self.stderr
        );
    }

    fn exists(&self, name: &str) -> bool {
        self.folder.0.join(name).exists()
    }
}

fn program(body: &str) -> String {
    format!("{HEAD}{body}")
}

/// `main` printing `out`, made by these lines from `p`, the labelled record.
fn printing(functions: &str, lines: &str) -> String {
    let mut body = format!("{functions}\nfn main() -> Unit:\n    let p = sample()\n");
    for line in lines.trim_matches('\n').lines() {
        body.push_str("    ");
        body.push_str(line);
        body.push('\n');
    }
    body.push_str("    print(out)\n");
    program(&body)
}

/// Every road from a labelled field to a value that is printed: (name, functions, lines).
const ROADS: &[(&str, &str, &str)] = &[
    ("a field", "", "let out = p.first_name"),
    ("text building", "", "let out = \"Hello \" + p.first_name + \"!\""),
    ("an f-text hole", "", "let out = f\"Hello {p.first_name}\""),
    ("a number as text", "", "let out = to_text(p.minutes + 1)"),
    ("a slice", "", "let out = text_slice(p.first_name, 0, 3)"),
    ("upper case", "", "let out = text_upper(p.first_name)"),
    ("json text", "", "let out = json_stringify(json_text(p.first_name))"),
    (
        "json object",
        "",
        "var row = json_object()\nset row = json_set(row, \"name\", json_text(p.first_name))\nlet out = json_stringify(row)",
    ),
    (
        "json read back",
        "",
        "let row = unwrap(json_parse(\"{\\\"n\\\": \\\"\" + p.first_name + \"\\\"}\"))\nlet out = json_as_text(json_get(row, \"n\"))",
    ),
    (
        "bytes and base64",
        "import \"std:encoding\"\nimport \"std:bytes\"\n",
        "let out = base64_encode(bytes_from_text(p.first_name))",
    ),
    (
        "a regex",
        "import \"std:regex\"\n",
        "let out = unwrap(regex_replace(\"e\", p.first_name, \"E\"))",
    ),
    (
        "a list item",
        "",
        "let names = [\"a\", p.first_name, \"b\"]\nlet out = names[1]",
    ),
    (
        "a list updated in place",
        "",
        "var names: List[Text] = []\nset names = list_push(names, \"a\")\nset names = list_push(names, p.first_name)\nlet out = names[1]",
    ),
    (
        "a slot set in place",
        "",
        "var names = [\"a\", \"b\"]\nset names[1] = p.first_name\nlet out = names[1]",
    ),
    (
        "a list index",
        "",
        "let letters = text_chars(\"abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz\")\nlet out = letters[p.minutes]",
    ),
    (
        "a map value",
        "",
        "var ages: Map[Text, Text] = {}\nset ages = map_set(ages, \"k\", p.first_name)\nlet out = unwrap(map_get(ages, \"k\"))",
    ),
    (
        "a map key",
        "",
        "var ages: Map[Text, Int] = {}\nset ages = map_set(ages, p.first_name, 1)\nlet out = map_keys(ages)[0]",
    ),
    (
        "an Option",
        "fn found(p: Participant) -> Option[Text]:\n    return Some(p.first_name)\n",
        "let out = unwrap(found(p))",
    ),
    (
        "a match on an Option",
        "fn found(p: Participant) -> Option[Text]:\n    return Some(p.first_name)\n",
        "var out = \"\"\nmatch found(p):\n    Some(name):\n        set out = name\n    None:\n        pass",
    ),
    (
        "the error of a Result",
        "fn refused(p: Participant) -> Result[Text, Text]:\n    return Err(\"no \" + p.first_name)\n",
        "var out = \"\"\nmatch refused(p):\n    Ok(_):\n        pass\n    Err(message):\n        set out = message",
    ),
    (
        "an error passed on with ?",
        "fn refused(p: Participant) -> Result[Text, Text]:\n    return Err(\"no \" + p.first_name)\n\nfn passed(p: Participant) -> Result[Text, Text]:\n    let text = refused(p)?\n    return Ok(text)\n",
        "var out = \"\"\nmatch passed(p):\n    Ok(_):\n        pass\n    Err(message):\n        set out = message",
    ),
    (
        "a call",
        "fn shout(text: Text) -> Text:\n    return text_upper(text)\n",
        "let out = shout(p.first_name)",
    ),
    (
        "a tail call",
        "fn inner(text: Text) -> Text:\n    return text + \"!\"\n\nfn outer(text: Text) -> Text:\n    return inner(text)\n",
        "let out = outer(p.first_name)",
    ),
    (
        "a recursive call",
        "fn again(text: Text, n: Int) -> Text:\n    if n == 0:\n        return text\n    return again(text + \".\", n - 1)\n",
        "let out = again(p.first_name, 3)",
    ),
    (
        "a closure's capture",
        "",
        "let name = p.first_name\nlet greet = fn(word: Text) -> Text: word + name\nlet out = greet(\"hi \")",
    ),
    (
        "a function handed over",
        "fn apply(f: fn(Text) -> Text, x: Text) -> Text:\n    return f(x)\n",
        "let out = apply(fn(x: Text) -> Text: x + \"!\", p.first_name)",
    ),
    (
        "map_list",
        "fn name(p: Participant) -> Text:\n    return p.first_name\n",
        "let out = map_list([p], name)[0]",
    ),
    (
        "filter_list",
        "",
        "let out = filter_list([p.first_name], fn(x: Text) -> Bool: true)[0]",
    ),
    (
        "fold_list",
        "",
        "let out = fold_list([p, p], \"\", fn(so_far: Text, q: Participant) -> Text: so_far + q.first_name)",
    ),
    (
        "a sort with a comparison",
        "",
        "let out = sort_by([\"b\", p.first_name], fn(l: Text, r: Text) -> Int: len(l) - len(r))[1]",
    ),
    (
        "a sort by a labelled key",
        "fn key(p: Participant) -> Text:\n    return p.first_name\n",
        "let out = sort_by([p, p], key)[0].first_name",
    ),
    (
        "parallel_map",
        "fn name(p: Participant) -> Text:\n    return p.first_name\n",
        "let out = unwrap(parallel_map([p, p], name, 2))[1]",
    ),
    (
        "try_map_list",
        "fn name(p: Participant) -> Text:\n    return p.first_name\n",
        "let out = unwrap(try_map_list([p], name)[0])",
    ),
    (
        "a task",
        "fn name(p: Participant) -> Text:\n    return p.first_name\n",
        "var out = \"\"\ntogether:\n    let job = start(name, p)\n    set out = unwrap(wait(job))",
    ),
    (
        "a channel",
        "fn put(to: Channel[Text]) -> Unit:\n    let sent = send(to, sample().first_name)\n    close(to)\n",
        "var out = \"\"\ntogether:\n    let names: Channel[Text] = channel(2)\n    let job = start(put, names)\n    match receive(names):\n        Some(name):\n            set out = name\n        None:\n            pass",
    ),
    ("a whole record", "", "let out = p"),
    ("a whole record as text", "", "let out = to_text(p)"),
    ("a record in a record", "", "let out = Family(\"F\", [p])"),
    ("an enum value", "", "let out = Known(p.first_name)"),
    (
        "a field of a changed record",
        "",
        "var q = Participant(1, \"\", 0, \"\")\nset q.first_name = p.first_name\nlet out = q.cohort + q.first_name",
    ),
    ("a comparison", "", "let out = p.first_name == \"Zephyrine\""),
    ("a hash", "import \"std:crypto\"\nimport \"std:encoding\"\n", "let out = hex_encode(crypto_sha256(bytes_from_text(p.first_name)))"),
];

#[test]
fn every_road_from_a_label_to_print_is_stopped() {
    let open = std::sync::Mutex::new(Vec::new());
    let open = &open;
    std::thread::scope(|scope| {
        for part in ROADS.chunks(ROADS.len().div_ceil(4)) {
            scope.spawn(move || {
                for (what, functions, lines) in part {
                    // Every road is tried, so one run of the test names each that is open.
                    let tried = std::panic::catch_unwind(|| {
                        let source = printing(functions, lines);
                        let workers = ("permit", "youth_record", "kind = \"concurrency.parallel\"");
                        run_with(&source, &[workers], &[]).refused(what, "output.write");
                        // Permitted, the same program runs to its end.
                        let permitted = [
                            workers,
                            ("permit", "youth_record", "kind = \"output.write\""),
                        ];
                        let run = run_with(&source, &permitted, &[]);
                        run.allowed(what);
                        assert!(!run.stdout.is_empty(), "{what}");
                    });
                    if tried.is_err() {
                        open.lock().unwrap().push(*what);
                    }
                }
            });
        }
    });
    assert!(
        open.lock().unwrap().is_empty(),
        "{:?}",
        open.lock().unwrap()
    );
}

#[test]
fn data_without_a_label_goes_where_it_went() {
    for (what, lines) in [
        ("an unlabelled field", "let out = p.cohort"),
        ("a constant", "let out = \"hello\""),
        ("how long a list of records is", "let out = len([p, p])"),
        ("whether an Option has a value", "let out = is_some(Some(p))"),
        ("a list of records asked for an unlabelled field", "var all: List[Participant] = []\nset all = list_push(all, p)\nlet out = all[0].cohort"),
        ("the keys of a map of records", "var all: Map[Text, Participant] = {}\nset all = map_set(all, \"k\", p)\nlet out = map_keys(all)[0]"),
    ] {
        let run = run_with(&printing("", lines), &[], &[]);
        run.allowed(what);
        assert!(!run.stdout.is_empty(), "{what}");
    }
}

/// A program for each kind of effect that can be given labelled data: what it does with `p`, and
/// the flags that grant the effect itself, so only the terms can refuse it.
#[test]
fn every_effect_is_refused_before_it_happens() {
    let write = "    write_text(\"out.txt\", p.first_name)\n    print(\"done\")\n";
    let cases: &[(&str, &str, &str, &str, &[&str])] = &[
        ("output.write", "", "    print(p.first_name)\n", "", &[]),
        ("output.stderr", "", "    eprint(p.first_name)\n", "", &[]),
        ("filesystem.write", "import \"std:fs\"\n", write, "path = \"out.txt\"", &[]),
        (
            "filesystem.read",
            "import \"std:fs\"\n",
            "    print(is_ok(read_text(p.first_name)))\n",
            "path = \"Zephyrine\"",
            &[],
        ),
        (
            "process.spawn",
            "import \"std:process\"\n",
            "    let ran = process_run(\"touch\", [p.first_name + \".txt\"], \"\")\n    print(is_ok(ran))\n",
            "command = \"touch\"",
            &["--allow-command", "touch"],
        ),
        (
            "clock.sleep",
            "import \"std:time\"\n",
            "    sleep_ms(p.minutes)\n",
            "",
            &[],
        ),
    ];
    for (kind, imports, body, target, flags) in cases {
        let source = program(&format!(
            "{imports}\nfn main() -> Unit:\n    let p = sample()\n{body}"
        ));
        let to = if target.is_empty() {
            format!("kind = \"{kind}\"")
        } else {
            format!("kind = \"{kind}\", {target}")
        };
        let output = ("permit", "youth_record", "kind = \"output.write\"");
        // Not covered: no rule speaks of it.
        let others: &[(&str, &str, &str)] = if *kind == "output.write" {
            &[]
        } else {
            &[output]
        };
        let run = run_with(&source, others, flags);
        run.refused(kind, kind);
        assert!(
            run.stderr.contains("do not permit"),
            "{kind}: {}",
            run.stderr
        );
        assert!(
            !run.exists("out.txt") && !run.exists("Zephyrine.txt"),
            "{kind}"
        );
        // Forbidden, even beside a permit of the whole kind; the reason is the rule's own.
        let all = format!("kind = \"{kind}\"");
        let mut rules = others.to_vec();
        rules.push(("forbid", "youth_record", &to));
        if !target.is_empty() {
            rules.push(("permit", "youth_record", &all));
        }
        let run = run_with(&source, &rules, flags);
        run.refused(kind, kind);
        assert!(
            run.stderr.contains("rule about youth_record"),
            "{kind}: {}",
            run.stderr
        );
        assert!(
            !run.exists("out.txt") && !run.exists("Zephyrine.txt"),
            "{kind}"
        );
        // Permitted, at that place.
        let mut rules = others.to_vec();
        rules.push(("permit", "youth_record", &to));
        run_with(&source, &rules, flags).allowed(kind);
    }
}

/// The kinds that need more than one line to try: a worker, the environment, another language. A kind
/// of effect added to the VM has to be tried in one of these tests or in the runtime crate's.
#[test]
fn workers_the_environment_and_python_are_places_too() {
    let output = ("permit", "youth_record", "kind = \"output.write\"");
    for (kind, functions, body) in [
        (
            "concurrency.parallel",
            "fn id(p: Participant) -> Int:\n    return p.id\n",
            "    print(len(unwrap(parallel_map([sample()], id, 2))))\n",
        ),
        (
            "process.environment",
            "",
            "    print(is_some(env(sample().first_name)))\n",
        ),
        (
            "python.opaque",
            "extern python \"math:sqrt\" fn root(value: Int) -> Float64\n",
            "    print(root(sample().minutes))\n",
        ),
    ] {
        let source = program(&format!("{functions}\nfn main() -> Unit:\n{body}"));
        run_with(&source, &[output], &[]).refused(kind, kind);
        let to = format!("kind = \"{kind}\"");
        let rules = [output, ("forbid", "youth_record", &to)];
        run_with(&source, &rules, &[]).refused(kind, kind);
        let rules = [output, ("permit", "youth_record", &to)];
        let run = run_with(&source, &rules, &[]);
        assert!(
            !run.stderr.contains("R_LABEL_DENIED"),
            "{kind}: {}",
            run.stderr
        );
    }
    // Every kind there is: here, in the tests beside this one, or as `host.call` in
    // `crates/runtime/tests/labels.rs`.
    let tried = include_str!("labels_at_run_time.rs");
    for kind in guion_vm_core::labels::EFFECT_KINDS {
        assert!(
            *kind == "host.call"
                || tried.contains(&format!("\"{kind}\","))
                || tried.contains(&format!("\"{kind}\")")),
            "no test refuses {kind}"
        );
    }
}

/// Every place a run is refused at is one the static check had reported, and a program it reports
/// nothing about is never refused.
#[test]
fn a_run_refuses_nothing_the_check_had_not_reported() {
    const PROGRAMS: u64 = 300;
    let folder = Folder::new();
    folder.write("terms.toml", &terms(&[]));
    let next = std::sync::atomic::AtomicU64::new(0);
    let refused = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= PROGRAMS {
                    return;
                }
                let made = label_programs::program(10_000 + seed);
                let name = format!("p{seed}.gu");
                folder.write(&name, &made.source);
                let run = guion(
                    &folder,
                    &["run", "--no-cache", "--terms", "terms.toml", &name],
                );
                let check = guion(
                    &folder,
                    &["terms", "check", "--json", "--terms", "terms.toml", &name],
                );
                let check: guion_json::Value = guion_json::from_str(&text(&check.stdout)).unwrap();
                let reported: Vec<String> = check["findings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|finding| finding["outcome"].as_str() != Some("permitted"))
                    .map(|finding| finding["span"].as_str().unwrap().to_owned())
                    .collect();
                let errors = text(&run.stderr);
                assert_eq!(
                    run.status.success(),
                    !made.tells,
                    "{errors}\n{}",
                    made.source
                );
                if let Some(at) = errors.split("stopped at ").nth(1) {
                    let at = at.split(' ').next().unwrap();
                    assert!(
                        reported.iter().any(|span| span == at),
                        "refused at {at}, reported at {reported:?}\n{}",
                        made.source
                    );
                    refused.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    let refused = refused.into_inner();
    println!("programs: {PROGRAMS}; refused: {refused}; not reported: 0");
    assert!((50..280).contains(&refused), "{refused}");
}

/// Effects that take no data are refused where a rule about any data names their kind.
#[test]
fn a_rule_about_any_data_stops_an_effect_that_takes_none() {
    for (kind, imports, body, flags) in [
        (
            "clock.read",
            "import \"std:time\"\n",
            "    print(unix_time_ms() > 0)\n",
            &["--allow-clock"][..],
        ),
        ("process.arguments", "", "    print(len(args()))\n", &[]),
        (
            "process.stdin",
            "import \"std:io\"\n",
            "    print(is_ok(stdin_read_all()))\n",
            &[],
        ),
        (
            "process.signals",
            "import \"std:process\"\n",
            "    print(process_stop_requested())\n",
            &[],
        ),
        ("output.write", "", "    print(1)\n", &[]),
    ] {
        let source = format!("{imports}\nfn main() -> Unit:\n{body}");
        let to = format!("kind = \"{kind}\"");
        let run = run_with(&source, &[("forbid", "*", &to)], flags);
        run.refused(kind, kind);
        assert!(run.stdout.is_empty(), "{kind}: {}", run.stdout);
        run_with(&source, &[("permit", "*", &to)], flags).allowed(kind);
    }
}

/// A server that keeps every byte it is sent and how many connections were made.
fn listener() -> (u16, std::sync::mpsc::Receiver<Vec<u8>>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for connection in server.incoming() {
            let Ok(mut connection) = connection else {
                return;
            };
            let _ = connection.set_read_timeout(Some(Duration::from_millis(400)));
            let mut bytes = Vec::new();
            let mut piece = [0; 4096];
            while let Ok(count) = connection.read(&mut piece) {
                if count == 0 {
                    break;
                }
                bytes.extend_from_slice(&piece[..count]);
            }
            use std::io::Write;
            let _ = connection
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
            if sender.send(bytes).is_err() {
                return;
            }
        }
    });
    (port, receiver)
}

#[test]
fn a_refused_request_reaches_no_server() {
    let (port, received) = listener();
    let source = program(&format!(
        "import \"std:http\"\n\nfn main() -> Unit:\n    let p = sample()\n    let sent = http_request(\"POST\", \"http://127.0.0.1:{port}/in\", {{}}, p.first_name)\n    print(\"sent\")\n"
    ));
    let flags = ["--allow-http-host", "127.0.0.1"];
    run_with(&source, &[], &flags).refused("a request", "network.http");
    let elsewhere = "kind = \"network.http\", host = \"records.example.org\"";
    run_with(&source, &[("permit", "youth_record", elsewhere)], &flags)
        .refused("a request to another host", "network.http");
    // The refusal names the URL, not the key in it.
    let keyed = source.replace("/in", "/in?api_key=KEY-IN-URL&q=1");
    let refused = run_with(&keyed, &[], &flags);
    refused.refused("a request with a key", "network.http");
    assert!(refused.stderr.contains("q=1"), "{}", refused.stderr);
    assert!(!refused.stderr.contains("KEY-IN-URL"), "{}", refused.stderr);
    assert!(
        received.recv_timeout(Duration::from_millis(300)).is_err(),
        "a byte got out"
    );
    let here = "kind = \"network.http\", host = \"127.0.0.1\"";
    run_with(&source, &[("permit", "youth_record", here)], &flags).allowed("a request");
    let bytes = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(text(&bytes).contains(SECRET));
}

/// The client never follows a redirect to another host, so a permitted request cannot be passed on.
#[test]
fn a_redirect_does_not_carry_data_to_another_host() {
    let (other, received) = listener();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        use std::io::Write;
        if let Ok((mut connection, _)) = server.accept() {
            let _ = connection.set_read_timeout(Some(Duration::from_millis(300)));
            let _ = connection.read(&mut [0; 4096]);
            let _ = connection.write_all(
                format!("HTTP/1.1 307 Moved\r\nlocation: http://localhost:{other}/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .as_bytes(),
            );
        }
    });
    let source = program(&format!(
        "import \"std:http\"\n\nfn main() -> Unit:\n    let p = sample()\n    let sent = http_request(\"POST\", \"http://127.0.0.1:{port}/in\", {{}}, p.first_name)\n    print(\"sent\")\n"
    ));
    let here = "kind = \"network.http\", host = \"127.0.0.1\"";
    let flags = [
        "--allow-http-host",
        "127.0.0.1",
        "--allow-http-host",
        "localhost",
    ];
    run_with(&source, &[("permit", "youth_record", here)], &flags).allowed("a redirect");
    assert!(
        received.recv_timeout(Duration::from_millis(300)).is_err(),
        "a byte got out"
    );
}

/// A connection opened without labelled data is still the place that data would go when it is sent.
#[test]
fn a_socket_is_known_by_what_it_was_opened_on() {
    let (port, received) = listener();
    let source = program(&format!(
        "import \"std:net\"\n\nfn main() -> Unit:\n    let p = sample()\n    let conn = unwrap(tcp_connect(\"127.0.0.1\", {port}, 2000))\n    let sent = tcp_send_text(conn, p.first_name)\n    let closed = tcp_close(conn)\n    print(\"sent\")\n"
    ));
    let entry = format!("127.0.0.1:{port}");
    let flags = ["--allow-connect", entry.as_str()];
    let elsewhere = "kind = \"network.socket\", host = \"records.example.org\"";
    run_with(&source, &[("permit", "youth_record", elsewhere)], &flags)
        .refused("a send", "network.socket");
    assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), b"");
    let here = "kind = \"network.socket\", host = \"127.0.0.1\"";
    run_with(&source, &[("permit", "youth_record", here)], &flags).allowed("a send");
    assert!(text(&received.recv_timeout(Duration::from_secs(5)).unwrap()).contains(SECRET));
}

#[test]
fn a_started_command_and_a_database_are_known_by_what_they_were_opened_on() {
    let command = program(
        "import \"std:process\"\n\nfn main() -> Unit:\n    let p = sample()\n    let child = unwrap(start_process(\"tee\", [\"copy.txt\"]))\n    let sent = process_write(child, p.first_name)\n    let closed = process_close_input(child)\n    let ended = process_wait(child)\n    print(\"written\")\n",
    );
    let flags = ["--allow-command", "tee"];
    let other = "kind = \"process.spawn\", command = \"cat\"";
    let run = run_with(&command, &[("permit", "youth_record", other)], &flags);
    run.refused("a child's input", "process.spawn");
    assert!(!fs::read_to_string(run.folder.0.join("copy.txt"))
        .unwrap_or_default()
        .contains(SECRET));
    let tee = "kind = \"process.spawn\", command = \"tee\"";
    let run = run_with(&command, &[("permit", "youth_record", tee)], &flags);
    run.allowed("a child's input");
    assert_eq!(
        fs::read_to_string(run.folder.0.join("copy.txt")).unwrap(),
        SECRET
    );

    let database = program(
        "import \"std:sqlite\"\nimport \"std:types\"\n\nfn main() -> Unit:\n    let p = sample()\n    let db = unwrap(sqlite_open(\"people.db\"))\n    let work = unwrap(sqlite_begin(db))\n    let made = unwrap(sqlite_execute(work, \"create table people (name text)\", []))\n    let added = unwrap(sqlite_execute(work, \"insert into people values (?)\", [sql_text(p.first_name)]))\n    let kept = sqlite_commit(work)\n    let closed = sqlite_close(db)\n    print(\"kept\")\n",
    );
    let other = "kind = \"filesystem.write\", path = \"other.db\"";
    let run = run_with(&database, &[("permit", "youth_record", other)], &[]);
    run.refused("a database", "filesystem.write");
    let bytes = fs::read(run.folder.0.join("people.db")).unwrap();
    assert!(!text(&bytes).contains(SECRET));
    let here = "kind = \"filesystem.write\", path = \"./people.db\"";
    run_with(&database, &[("permit", "youth_record", here)], &[]).allowed("a database");
}

/// A rule about a file holds for that file however the program spells it.
#[test]
fn a_file_is_the_same_file_by_any_spelling() {
    let rules = [
        ("permit", "youth_record", "kind = \"filesystem.write\""),
        (
            "forbid",
            "youth_record",
            "kind = \"filesystem.write\", path = \"kept/secret.txt\"",
        ),
    ];
    for path in [
        "kept/secret.txt",
        "./kept/secret.txt",
        "kept//secret.txt",
        "link/secret.txt",
    ] {
        let folder = Folder::new();
        fs::create_dir(folder.0.join("kept")).unwrap();
        links::symlink(folder.0.join("kept"), folder.0.join("link")).unwrap();
        folder.write("terms.toml", &terms(&rules));
        folder.write(
            "main.gu",
            &program(&format!(
                "import \"std:fs\"\n\nfn main() -> Unit:\n    write_text(\"{path}\", sample().first_name)\n"
            )),
        );
        let output = guion(&folder, &["run", "--terms", "terms.toml", "main.gu"]);
        let errors = text(&output.stderr);
        assert!(errors.contains("R_LABEL_DENIED"), "{path}: {errors}");
        assert!(!folder.0.join("kept/secret.txt").exists(), "{path}");
    }
}

#[test]
fn the_text_of_an_error_is_kept_back_and_its_code_and_position_stay() {
    let printed = ("permit", "youth_record", "kind = \"output.write\"");
    for (what, code, line) in [
        (
            "a failed comparison",
            "R_ASSERTION",
            "assert(p.first_name == \"x\")",
        ),
        (
            "the message of an assert",
            "R_ASSERTION",
            "assert(p.id == 0, p.first_name)",
        ),
        (
            "an unwrapped Err",
            "R_RESULT_UNWRAP",
            "let x = unwrap(failed(p))",
        ),
        ("a missing key", "R_MAP_KEY", "let x = ages[p.first_name]"),
    ] {
        let source = program(&format!(
            "fn failed(p: Participant) -> Result[Int, Text]:\n    return Err(p.first_name)\n\nfn main() -> Unit:\n    let p = sample()\n    let ages: Map[Text, Int] = {{}}\n    {line}\n"
        ));
        let run = run_with(&source, &[printed], &[]);
        assert!(!run.success, "{what}");
        assert!(run.stderr.contains(code), "{what}: {}", run.stderr);
        assert!(run.stderr.contains("withheld"), "{what}: {}", run.stderr);
        assert!(run.stderr.contains("main.gu:"), "{what}: {}", run.stderr);
        assert!(!run.stderr.contains(SECRET), "{what}: {}", run.stderr);
        let shown = ("permit", "youth_record", "kind = \"output.stderr\"");
        let run = run_with(&source, &[printed, shown], &[]);
        assert!(run.stderr.contains(SECRET), "{what}: {}", run.stderr);
    }
    // An error with nothing labelled in it says what it always said.
    let source = program("fn main() -> Unit:\n    assert(sample().cohort == \"red\")\n");
    let run = run_with(&source, &[], &[]);
    assert!(
        run.stderr.contains("blue") && !run.stderr.contains("withheld"),
        "{}",
        run.stderr
    );
}

/// An error that becomes a value could go anywhere without its labels, so its text never holds them.
#[test]
fn an_error_that_becomes_a_value_shows_no_labelled_data() {
    let functions =
        "fn fails(p: Participant) -> Int:\n    assert(p.first_name == \"x\")\n    return 1\n";
    for (what, lines) in [
        ("try_map_list", "var out = \"\"\nmatch try_map_list([p], fails)[0]:\n    Ok(_):\n        pass\n    Err(error):\n        set out = task_message(error)"),
        ("a task", "var out = \"\"\ntogether:\n    let job = start(fails, p)\n    match wait(job):\n        Ok(_):\n            pass\n        Err(error):\n            set out = task_message(error)"),
    ] {
        let rules = [("permit", "youth_record", "kind = \"output.write\"")];
        let run = run_with(&printing(functions, lines), &rules, &[]);
        run.allowed(what);
        assert!(run.stdout.contains("withheld") && !run.stdout.contains(SECRET), "{what}: {}", run.stdout);
    }
}

/// A refusal is the end of the run: a program cannot catch it as the error of an item or a task.
#[test]
fn a_refusal_cannot_be_caught() {
    let functions = "fn tells(p: Participant) -> Int:\n    print(p.first_name)\n    return 1\n";
    for (what, lines) in [
        ("try_map_list", "let tried = try_map_list([p], tells)\nprint(\"after\")\nlet out = len(tried)"),
        ("a task", "var out = 0\ntogether:\n    let job = start(tells, p)\n    let ended = wait(job)\n    print(\"after\")\n    set out = 1"),
        ("parallel_map", "let ended = parallel_map([p, p, p], tells, 3)\nprint(\"after\")\nlet out = 1"),
    ] {
        let rules = [("permit", "youth_record", "kind = \"concurrency.parallel\"")];
        let run = run_with(&printing(functions, lines), &rules, &[]);
        run.refused(what, "output.write");
        assert!(!run.stdout.contains("after"), "{what}: {}", run.stdout);
    }
}

#[test]
fn the_json_report_shows_no_labelled_data() {
    let folder = Folder::new();
    folder.write("terms.toml", &terms(&[]));
    for (name, body) in [
        ("print.gu", "    print(p.first_name)\n"),
        ("path.gu", "    write_text(p.first_name, \"x\")\n"),
        ("assert.gu", "    assert(p.first_name == \"x\")\n"),
        (
            "host.gu",
            "    let got = http_get(\"http://\" + p.first_name + \".example.org/\")\n",
        ),
    ] {
        folder.write(
            name,
            &program(&format!(
                "import \"std:fs\"\nimport \"std:http\"\n\nfn main() -> Unit:\n    let p = sample()\n{body}"
            )),
        );
        let output = guion(&folder, &["run", "--json", "--terms", "terms.toml", name]);
        let out = text(&output.stdout) + &text(&output.stderr);
        assert!(!output.status.success(), "{name}: {out}");
        assert!(!out.to_lowercase().contains("zephyrine"), "{name}: {out}");
    }
    // A place made from labelled data that the terms do permit is still not named.
    folder.write(
        "terms.toml",
        &terms(&[("permit", "youth_record", "kind = \"network.http\"")]),
    );
    let output = guion(
        &folder,
        &["run", "--json", "--terms", "terms.toml", "host.gu"],
    );
    let out = text(&output.stdout) + &text(&output.stderr);
    assert!(!out.to_lowercase().contains("zephyrine"), "{out}");
}

#[test]
fn tests_are_held_to_terms_too() {
    let folder = Folder::new();
    folder.write("terms.toml", &terms(&[]));
    folder.write(
        "tests.gu",
        &program("fn test_quiet() -> Unit:\n    assert(sample().cohort == \"blue\")\n\nfn test_tells() -> Unit:\n    print(sample().first_name)\n\nfn test_fails() -> Unit:\n    assert(sample().first_name == \"x\")\n"),
    );
    let output = guion(&folder, &["test", "--terms", "terms.toml", "tests.gu"]);
    let out = text(&output.stdout) + &text(&output.stderr);
    assert!(!output.status.success());
    assert!(
        out.contains("R_LABEL_DENIED") && !out.contains(SECRET),
        "{out}"
    );
    assert!(out.contains("test_quiet"), "{out}");
    let output = guion(&folder, &["test", "tests.gu"]);
    assert!((text(&output.stdout) + &text(&output.stderr)).contains(SECRET));
}

#[test]
fn terms_come_from_whoever_runs_the_program() {
    let folder = Folder::new();
    folder.write("main.gu", &printing("", "let out = p.first_name"));
    folder.write("terms.toml", &terms(&[]));
    // Without the flag nothing is followed, whatever file lies beside the program.
    let output = guion(&folder, &["run", "main.gu"]);
    assert_eq!(text(&output.stdout), "Zephyrine\n");
    // Terms that cannot be read stop the run before it begins.
    folder.write("bad.toml", "[terms]\nformat = 2\n");
    let output = guion(&folder, &["run", "--terms", "bad.toml", "main.gu"]);
    assert!(text(&output.stderr).contains("E_TERMS_FORMAT"));
    assert!(output.stdout.is_empty());
    // A recording would keep labelled data in a file no rule is asked about.
    let output = guion(
        &folder,
        &[
            "run",
            "--terms",
            "terms.toml",
            "--record",
            "run.tape",
            "main.gu",
        ],
    );
    assert!(
        text(&output.stderr).contains("--record"),
        "{}",
        text(&output.stderr)
    );
    assert!(!folder.0.join("run.tape").exists());
    // The project file has no say.
    fs::write(folder.0.join("guion.toml"), "[project]\nname = \"x\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[terms]\nfile = \"terms.toml\"\n").unwrap();
    let output = guion(&folder, &["run", "--terms", "terms.toml", "."]);
    assert!(!text(&output.stdout).contains(SECRET));
}

#[test]
fn the_examples_folder_program_runs_under_its_terms() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/labels");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--terms", "records_terms.toml", "records_work.gu"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
}
