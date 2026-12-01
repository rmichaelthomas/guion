//! A path dependency is copied into `.guion/packages` when it is added or updated. Editing its
//! source afterwards must never leave runs on the old copy without the user being told: `run`,
//! `test`, `check` and `build` refresh it, while `--sealed`, `--replay` and `sync --locked`, which
//! must not change the package tree, refuse with a message naming `guion update`.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn guion(directory: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap()
}

fn ok(output: Output) -> Output {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn library(root: &Path, name: &str, greeting: &str, dependency: Option<(&str, &str)>) {
    let mut manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/lib.gu\"\nexports = [\"src/lib.gu\"]\n"
    );
    let mut source = String::new();
    if let Some((dependency, path)) = dependency {
        manifest.push_str(&format!(
            "\n[dependencies.{dependency}]\nversion = \"0.1.0\"\npath = \"{path}\"\n"
        ));
        source.push_str(&format!("import \"pkg:{dependency}/src/lib.gu\"\n\n"));
    }
    source.push_str(&format!(
        "pub fn greeting() -> Text:\n    return \"{greeting}\"\n"
    ));
    write(root.join(name).join("guion.toml"), &manifest);
    write(root.join(name).join("src/lib.gu"), &source);
}

/// `root/app` depends on `root/<dependency>` by path and prints its greeting.
fn app(root: &Path, dependency: &str, printed: &str) -> PathBuf {
    let app = root.join("app");
    write(
        app.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    );
    write(
        app.join("src/main.gu"),
        &format!(
            "import \"pkg:{printed}/src/lib.gu\"\n\nfn main() -> Int:\n    print(greeting())\n    return 0\n\nfn test_greeting() -> Unit:\n    assert(greeting() == \"hello\")\n"
        ),
    );
    ok(guion(
        &app,
        &["add", dependency, "--path", &format!("../{dependency}")],
    ));
    app
}

fn fresh_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("guion-stale-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn edit_greeting(root: &Path, name: &str, greeting: &str) {
    let path = root.join(name).join("src/lib.gu");
    let text = fs::read_to_string(&path).unwrap();
    let start = text.find("return \"").unwrap() + "return \"".len();
    let end = start + text[start..].find('"').unwrap();
    fs::write(
        &path,
        format!("{}{greeting}{}", &text[..start], &text[end..]),
    )
    .unwrap();
}

#[cfg(unix)]
fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().ino()
}

#[test]
fn an_edited_path_dependency_is_refreshed_before_run_and_test() {
    let root = fresh_root("run");
    library(&root, "greeter", "hello", None);
    let app = app(&root, "greeter", "greeter");
    assert_eq!(stdout(&ok(guion(&app, &["run", "."]))), "hello\n");
    let lock_before = fs::read_to_string(app.join("guion.lock")).unwrap();

    edit_greeting(&root, "greeter", "howdy");
    let run = ok(guion(&app, &["run", "."]));
    assert_eq!(stdout(&run), "howdy\n");
    assert!(
        stderr(&run).contains("refreshed path dependency `greeter`"),
        "{}",
        stderr(&run)
    );
    let lock_after = fs::read_to_string(app.join("guion.lock")).unwrap();
    assert_ne!(lock_before, lock_after, "the lock records the new content");
    assert_eq!(
        fs::read_to_string(app.join(".guion/packages/greeter/0.1.0/src/lib.gu")).unwrap(),
        fs::read_to_string(root.join("greeter/src/lib.gu")).unwrap()
    );

    // `test` sees the edit too: the test expects "hello", so it now fails rather than passing on
    // the old copy.
    edit_greeting(&root, "greeter", "hi");
    let test = guion(&app, &["test", "."]);
    assert!(!test.status.success(), "{}", stdout(&test));
    assert!(stderr(&test).contains("refreshed path dependency `greeter`"));
    edit_greeting(&root, "greeter", "hello");
    ok(guion(&app, &["test", "."]));
    ok(guion(&app, &["check", "."]));
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn an_unchanged_path_dependency_is_not_copied_again() {
    let root = fresh_root("unchanged");
    library(&root, "greeter", "hello", None);
    let app = app(&root, "greeter", "greeter");
    let cached = app.join(".guion/packages/greeter/0.1.0/src/lib.gu");
    let lock = app.join("guion.lock");
    let first = ok(guion(&app, &["run", "."]));
    assert!(!stderr(&first).contains("refreshed"), "{}", stderr(&first));
    let (inode_before, lock_before) = (inode(&cached), fs::read(&lock).unwrap());
    for command in ["run", "test", "check", "run"] {
        let output = ok(guion(&app, &[command, "."]));
        assert!(
            !stderr(&output).contains("refreshed"),
            "{}",
            stderr(&output)
        );
    }
    assert_eq!(
        inode(&cached),
        inode_before,
        "the vendored copy was not rewritten"
    );
    assert_eq!(fs::read(&lock).unwrap(), lock_before);

    edit_greeting(&root, "greeter", "howdy");
    ok(guion(&app, &["run", "."]));
    assert_ne!(
        inode(&cached),
        inode_before,
        "a changed source is copied again"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn guion_update_alone_refreshes_a_path_dependency_of_the_same_version() {
    let root = fresh_root("update");
    library(&root, "greeter", "hello", None);
    let app = app(&root, "greeter", "greeter");
    edit_greeting(&root, "greeter", "howdy");
    ok(guion(&app, &["update"]));
    let run = ok(guion(&app, &["run", "--sealed", "."]));
    assert_eq!(stdout(&run), "howdy\n");
    assert!(!stderr(&run).contains("refreshed"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn locked_sealed_and_replayed_runs_refuse_a_stale_copy_and_leave_it_alone() {
    let root = fresh_root("refuse");
    library(&root, "greeter", "hello", None);
    let app = app(&root, "greeter", "greeter");
    let tape = root.join("run.tape");
    ok(guion(
        &app,
        &["run", "--record", tape.to_str().unwrap(), "."],
    ));
    ok(guion(&app, &["sync", "--locked", "--offline"]));
    let lock_before = fs::read(app.join("guion.lock")).unwrap();

    edit_greeting(&root, "greeter", "howdy");
    let refusals = [
        (
            guion(&app, &["sync", "--locked", "--offline"]),
            "`guion sync --locked`",
        ),
        (
            guion(&app, &["run", "--sealed", "."]),
            "`guion run --sealed`",
        ),
        (
            guion(&app, &["run", "--replay", tape.to_str().unwrap(), "."]),
            "a replay",
        ),
    ];
    for (output, mode) in refusals {
        assert!(!output.status.success(), "{mode}: {}", stdout(&output));
        let message = stderr(&output);
        assert!(
            message.contains("path dependency `greeter` changed since it was vendored")
                && message.contains(mode)
                && message.contains("run `guion update`"),
            "{mode}: {message}"
        );
    }
    assert_eq!(fs::read(app.join("guion.lock")).unwrap(), lock_before);
    assert!(
        fs::read_to_string(app.join(".guion/packages/greeter/0.1.0/src/lib.gu"))
            .unwrap()
            .contains("hello")
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_edit_to_a_transitive_path_dependency_is_refreshed() {
    let root = fresh_root("transitive");
    library(&root, "leaf", "hello", None);
    library(&root, "middle", "unused", Some(("leaf", "../leaf")));
    let app = app(&root, "middle", "leaf");
    assert_eq!(stdout(&ok(guion(&app, &["run", "."]))), "hello\n");
    edit_greeting(&root, "leaf", "howdy");
    let run = ok(guion(&app, &["run", "."]));
    assert_eq!(stdout(&run), "howdy\n");
    assert!(
        stderr(&run).contains("refreshed path dependency `leaf`"),
        "{}",
        stderr(&run)
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_project_shipped_without_its_path_sources_runs_from_the_vendored_copy() {
    let root = fresh_root("shipped");
    library(&root, "greeter", "hello", None);
    let app = app(&root, "greeter", "greeter");
    fs::remove_dir_all(root.join("greeter")).unwrap();
    let run = ok(guion(&app, &["run", "."]));
    assert_eq!(stdout(&run), "hello\n");
    ok(guion(&app, &["sync", "--locked", "--offline"]));
    let _ = fs::remove_dir_all(root);
}

#[cfg(not(feature = "python-interop"))]
#[test]
fn plain_sync_says_what_to_run_instead() {
    let root = fresh_root("sync");
    library(&root, "greeter", "hello", None);
    let app = app(&root, "greeter", "greeter");
    let output = guion(&app, &["sync"]);
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(
        message.contains("guion sync --locked --offline") && message.contains("guion update"),
        "{message}"
    );
    let _ = fs::remove_dir_all(root);
}
