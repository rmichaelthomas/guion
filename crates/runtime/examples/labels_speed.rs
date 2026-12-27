// What following data labels costs: the core benchmark programs, a program that does real work with
// labelled records, and the same program with its labels taken out, each through an embedder that
// keeps the compiled program loaded.
//
//     labels_speed MODE RUNS [PROGRAM]
//
// MODE is `vm` (the interpreter alone), `native` (machine code on) or `terms` (the labelled program
// under `records_terms.toml`'s rules). Prints one line for each program: its name and the fastest
// and the median run in milliseconds, tab between them. `scripts/verify-labels-at-run-time.sh`
// runs it in turn with a build from before labels were followed.
use guion_compiler::compile_project_with_roots;
use guion_runtime::{HostPolicy, Runtime};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

const PROGRAMS: [&str; 7] = [
    "richards",
    "nbody",
    "mandelbrot",
    "text_processing",
    "parallel_cpu",
    "labelled",
    "unlabelled",
];

fn source(root: &Path, name: &str) -> String {
    let file = match name {
        "labelled" | "unlabelled" => "labels/records_work.gu".to_owned(),
        _ => format!("famous_benchmarks/{name}.vr"),
    };
    let text = std::fs::read_to_string(root.join("evaluation/development").join(file)).unwrap();
    match name {
        "unlabelled" => text
            .replace("label youth_record\n", "\n")
            .replace(" labelled youth_record", ""),
        _ => text,
    }
}

fn policy(terms: bool) -> HostPolicy {
    let policy = HostPolicy {
        max_parallelism: 4,
        instruction_limit: u64::MAX / 4,
        allocation_limit_bytes: 4 << 30,
        ..HostPolicy::default()
    };
    if terms {
        return with_terms(policy);
    }
    policy
}

// TERMS
fn with_terms(policy: HostPolicy) -> HostPolicy {
    use guion_runtime::{LabelRule, LabelRules};
    let permit = |kind: &str| LabelRule {
        forbid: false,
        data: Some("youth_record".into()),
        kind: kind.into(),
        host: String::new(),
        path: String::new(),
        command: String::new(),
        because: "records_terms.toml".into(),
    };
    policy.with_terms(LabelRules {
        owner: "Riverside Youth League".into(),
        rules: vec![permit("filesystem.write"), permit("output.write")],
    })
}
// END TERMS

fn main() {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let mode = given[0].as_str();
    let runs: usize = given[1].parse().unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folder = std::env::temp_dir().join(format!("guion-labels-speed-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_current_dir(&folder).unwrap();
    for name in PROGRAMS {
        if given.get(2).is_some_and(|only| only != name) || (mode == "terms" && name != "labelled")
        {
            continue;
        }
        let main = folder.join("main.gu");
        std::fs::write(&main, source(&root, name)).unwrap();
        let stdlib = root.join("language/stdlib");
        let artifact = compile_project_with_roots(&main, &folder, Some(&stdlib), &HashMap::new())
            .unwrap_or_else(|error| panic!("{name}: {} {}", error.code, error.message));
        let runtime = if mode == "native" {
            Runtime::new()
        } else {
            Runtime::vm_only()
        };
        let mut instance = runtime.load(artifact, policy(mode == "terms")).unwrap();
        let mut times = Vec::new();
        for _ in 0..runs {
            let started = Instant::now();
            instance
                .invoke("main", vec![])
                .unwrap_or_else(|error| panic!("{name}: {}: {}", error.code, error.message));
            times.push(started.elapsed().as_secs_f64() * 1e3);
            instance.take_output();
        }
        times.sort_by(f64::total_cmp);
        println!("{name}\t{:.3}\t{:.3}", times[0], times[runs / 2]);
    }
    let _ = std::fs::remove_dir_all(&folder);
}
