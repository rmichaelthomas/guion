//! The `plots` package checks and passes its own tests, every golden chart is reproduced byte for
//! byte, and an application can use it together with `frames`, both by path.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn packages() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages")
}

fn package() -> PathBuf {
    packages().join("plots")
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("guion starts")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn package_checks_cleanly() {
    let checked = guion(&package(), &["check", "tests.gu"]);
    assert!(checked.status.success(), "{}", text(&checked));
    assert!(!text(&checked).contains("warning"), "{}", text(&checked));
    let golden = guion(&package(), &["check", "golden.gu"]);
    assert!(golden.status.success(), "{}", text(&golden));
    assert!(!text(&golden).contains("warning"), "{}", text(&golden));
}

#[test]
fn package_tests_pass() {
    let tested = guion(&package(), &["test", "tests.gu"]);
    assert!(tested.status.success(), "{}", text(&tested));
}

#[test]
fn package_needs_no_capability_and_no_dependency() {
    let manifest = std::fs::read_to_string(package().join("guion.toml")).unwrap();
    assert!(manifest.contains("version = \"0.1.0\""));
    assert!(manifest.contains("guion = \">=0.11.0\""));
    assert!(!manifest.contains("[capabilities]"), "{manifest}");
    assert!(!manifest.contains("[dependencies]"), "{manifest}");
}

/// The chart names the golden program lists.
fn chart_names() -> Vec<String> {
    let listed = guion(&package(), &["run", "golden.gu"]);
    assert!(listed.status.success(), "{}", text(&listed));
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_golden_chart_is_reproduced_byte_for_byte() {
    let names = chart_names();
    assert_eq!(names.len(), 12, "{names:?}");
    let mut on_disk: Vec<String> = std::fs::read_dir(package().join("fixtures"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".svg"))
        .map(|name| name.trim_end_matches(".svg").to_owned())
        .collect();
    on_disk.sort();
    let mut listed = names.clone();
    listed.sort();
    assert_eq!(
        on_disk, listed,
        "a fixture has no chart, or a chart no fixture"
    );
    for name in names {
        let ran = guion(&package(), &["run", "golden.gu", &name]);
        assert!(ran.status.success(), "{name}: {}", text(&ran));
        let golden = std::fs::read(package().join(format!("fixtures/{name}.svg"))).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout),
            String::from_utf8_lossy(&golden),
            "{name} differs from its golden file"
        );
    }
}

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

#[test]
fn an_application_plots_a_frame_by_path() {
    let dir = std::env::temp_dir().join(format!("guion-plots-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    );
    // The frames package's own fixture, copied where the project may read it.
    std::fs::copy(
        packages().join("frames/fixtures/small.csv"),
        dir.join("small.csv"),
    )
    .unwrap();
    let program = r#"import "pkg:frames/src/lib.gu"
import "pkg:plots/src/lib.gu"

fn draw() -> Result[Text, StdError]:
    let frame = frame_read_csv("small.csv")?
    let totals = frame_group(frame, ["name"], ["x:sum"])?
    let names = frame_column(totals, "name")?
    let sums = frame_column(totals, "x_sum")?
    var c = chart_default()?
    set c = chart_title(c, "Sum of x by name")?
    set c = chart_bars(c, column_dictionary(names), column_floats(sums))?
    return chart_svg(c)

fn main() -> Unit:
    match draw():
        Ok(svg):
            print(svg)
        Err(problem):
            print(problem.code + " " + problem.message)
"#;
    write(&dir.join("src/main.gu"), program);
    let added = guion(
        &dir,
        &[
            "add",
            "frames",
            "--path",
            packages().join("frames").to_str().unwrap(),
            "--approve-capabilities",
        ],
    );
    assert!(added.status.success(), "{}", text(&added));
    // `plots` declares no capabilities, so no approval is asked for.
    let added = guion(
        &dir,
        &["add", "plots", "--path", package().to_str().unwrap()],
    );
    assert!(added.status.success(), "{}", text(&added));
    let ran = guion(&dir, &["run", "src/main.gu"]);
    assert!(ran.status.success(), "{}", text(&ran));
    let svg = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(svg.starts_with("<svg "), "{svg}");
    assert!(svg.contains("<title id=\"plot-title\">Sum of x by name</title>"));
    assert!(
        svg.contains(">a</text>") && svg.contains(">b</text>"),
        "{svg}"
    );
    // One bar per group, and nothing else in the marks group is a rectangle.
    let marks = svg.split("<g clip-path").nth(1).unwrap();
    assert_eq!(marks.matches("<rect ").count(), 2, "{svg}");
    let _ = std::fs::remove_dir_all(&dir);
}
