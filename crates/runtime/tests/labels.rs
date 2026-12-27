//! Labels at run time, from an application that embeds Guion: what gets out does not depend on
//! labelled data, labels travel in with arguments and out with results, and host functions are
//! places data goes.

mod label_programs;
mod sort_support;

use guion_model::{BigInt, Shared, Value};
use guion_runtime::{HostPolicy, Instance, LabelRule, LabelRules, Runtime};
use sort_support::{build_artifact, policy};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

fn participant(name: &str, minutes: i64) -> Value {
    Value::Record(
        "Participant".into(),
        Shared::new(vec![
            Value::Text(name.into()),
            Value::Int(BigInt::from_i64(minutes)),
            Value::Text("blue".into()),
        ]),
    )
}

fn permit(kind: &str) -> LabelRule {
    LabelRule {
        forbid: false,
        data: Some("youth_record".into()),
        kind: kind.into(),
        host: String::new(),
        path: String::new(),
        command: String::new(),
        because: "the test permits it".into(),
    }
}

fn rules(kinds: &[&str]) -> LabelRules {
    LabelRules {
        owner: "Riverside Youth League".into(),
        rules: kinds.iter().map(|kind| permit(kind)).collect(),
    }
}

/// Everything a run lets out: its streams, how it ended, and what it says it was refused.
fn seen(instance: &mut Instance, arguments: Vec<Value>) -> (String, bool) {
    let result = instance.invoke("work", arguments);
    let finished = result.is_ok();
    let ended = match result {
        Ok(_) => "finished".to_owned(),
        Err(error) => format!("{error:?}"),
    };
    (
        format!(
            "{}\n--\n{}\n--\n{ended}\n--\n{:?}\n--\n{:?}",
            instance.take_output(),
            instance.take_program_stderr(),
            instance.denials(),
            instance.effect_report()
        ),
        finished,
    )
}

/// 2,000 programs, each run twice over different labelled data under terms that permit nothing:
/// everything that got out is the same, a program that prints labelled data is stopped, and one
/// that prints none is not.
#[test]
fn nothing_that_gets_out_depends_on_labelled_data() {
    const PROGRAMS: usize = 2_000;
    let next = AtomicUsize::new(0);
    let stopped = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= PROGRAMS {
                    return;
                }
                let made = label_programs::program(seed as u64);
                let artifact = build_artifact(&made.source);
                let run = |name: &str, minutes: i64| {
                    let policy = policy().with_terms(rules(&[]));
                    let mut instance = Runtime::new().load(artifact.clone(), policy).unwrap();
                    seen(&mut instance, vec![participant(name, minutes)])
                };
                let (first, finished) = run("Zephyrine", 41);
                let (second, _) = run("Balthazar", 77);
                let refused = first.contains("R_LABEL_DENIED");
                let right = first == second
                    && refused == made.tells
                    && finished != refused
                    && !first.contains("Zephyr");
                if refused {
                    stopped.fetch_add(1, Ordering::Relaxed);
                }
                if !right {
                    wrong.lock().unwrap().push(format!(
                        "seed {seed} (tells {}):\n{}\n{first}\n==\n{second}",
                        made.tells, made.source
                    ));
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(
        wrong.is_empty(),
        "{} wrong, first:\n{}",
        wrong.len(),
        wrong[0]
    );
    let stopped = stopped.into_inner();
    println!("programs: {PROGRAMS}; stopped: {stopped}; differ: 0");
    assert!((300..1_800).contains(&stopped), "{stopped}");
}

/// The same programs without terms give what they always gave, in both tiers, whether or not they
/// say which data is labelled.
#[test]
fn without_terms_labels_change_nothing() {
    for seed in 0..60 {
        let made = label_programs::program(seed);
        let run = |runtime: Runtime, source: &str| {
            let mut instance = runtime.load(build_artifact(source), policy()).unwrap();
            seen(&mut instance, vec![participant("Zephyrine", 41)]).0
        };
        let plain = made
            .source
            .replace(" labelled youth_record", "")
            .replace("label youth_record\n", "\n");
        let wanted = run(Runtime::vm_only(), &plain);
        assert_eq!(run(Runtime::vm_only(), &made.source), wanted, "seed {seed}");
        assert_eq!(run(Runtime::new(), &made.source), wanted, "seed {seed}");
    }
}

#[test]
fn labels_go_in_with_arguments_and_come_out_with_the_result() {
    let source = "label youth_record\n\nrecord Kept:\n    name: Text labelled youth_record\n    n: Int\n\nfn joined(a: Text, b: Text) -> Text:\n    return a + b\n\nfn first(a: Text, b: Text) -> Text:\n    let unused = b\n    return a\n\nfn kept(a: Text) -> Kept:\n    return Kept(\"x\", len(a))\n\nfn told(a: Text) -> Unit:\n    print(a)\n\nfn main() -> Unit:\n    pass\n";
    let mut instance = Runtime::new()
        .load(build_artifact(source), policy().with_terms(rules(&[])))
        .unwrap();
    let text = |value: &str, labels: &[&str]| {
        (
            Value::Text(value.into()),
            labels
                .iter()
                .map(|label| (*label).to_owned())
                .collect::<Vec<_>>(),
        )
    };
    let mut labels = |entry: &str, arguments: Vec<(Value, Vec<String>)>| {
        let (_, labels) = instance.invoke_labelled(entry, arguments).unwrap();
        labels.into_iter().collect::<Vec<_>>().join(" ")
    };
    let two = || vec![text("a", &["medical", "contact"]), text("b", &["school"])];
    assert_eq!(labels("joined", two()), "contact medical school");
    assert_eq!(labels("first", two()), "contact medical");
    assert_eq!(
        labels("first", vec![text("a", &[]), text("b", &["school"])]),
        ""
    );
    // A record's own declared labels count as well.
    assert_eq!(labels("kept", vec![text("a", &[])]), "youth_record");
    let error = instance
        .invoke_labelled("told", vec![text("Zephyrine", &["medical"])])
        .unwrap_err();
    assert_eq!(error.code, "R_LABEL_DENIED");
    assert!(error.message.contains("`medical`") && error.message.contains("argument 1 of told"));
    assert!(!error.message.contains("Zephyrine"));
    // The refusal of one run is not carried into the next.
    instance
        .invoke_labelled("told", vec![text("a", &[])])
        .unwrap();
    assert_eq!(instance.take_output(), "a\n");
    let mut without = Runtime::new()
        .load(build_artifact(source), policy())
        .unwrap();
    assert_eq!(
        without.invoke_labelled("first", two()).unwrap_err().code,
        "R_LABEL_TERMS"
    );
}

#[test]
fn a_host_function_is_a_place_data_goes() {
    let source = "label youth_record\n\nrecord Participant:\n    first_name: Text labelled youth_record\n    minutes: Int\n    cohort: Text\n\nextern host \"app:keep\" fn keep(text: Text) -> Text\n\nfn work(p: Participant) -> Unit:\n    let a = keep(p.cohort)\n    let b = keep(p.first_name)\n\nfn main() -> Unit:\n    pass\n";
    let run = |rules: LabelRules| {
        let given = Arc::new(Mutex::new(Vec::new()));
        let mut instance = Runtime::new()
            .load(
                build_artifact(source),
                HostPolicy {
                    allowed_host_functions: ["app:keep".to_owned()].into(),
                    ..policy()
                }
                .with_terms(rules),
            )
            .unwrap();
        let keep = Arc::clone(&given);
        instance
            .register_host_function("app:keep", move |arguments| {
                keep.lock().unwrap().push(arguments[0].to_string());
                Ok(arguments[0].clone())
            })
            .unwrap();
        let result = instance.invoke("work", vec![participant("Zephyrine", 41)]);
        let given = given.lock().unwrap().join(",");
        (result.map(|_| ()).map_err(|error| error.code), given)
    };
    assert_eq!(
        run(rules(&[])),
        (Err("R_LABEL_DENIED".into()), "blue".into())
    );
    assert_eq!(
        run(rules(&["host.call"])),
        (Ok(()), "blue,Zephyrine".into())
    );
}

/// A value a place gave back carries the labels of what it was given.
#[test]
fn an_answer_carries_the_labels_of_the_question() {
    let source = "label youth_record\n\nrecord Participant:\n    first_name: Text labelled youth_record\n    minutes: Int\n    cohort: Text\n\nextern host \"app:keep\" fn keep(text: Text) -> Text\n\nfn work(p: Participant) -> Unit:\n    print(keep(p.cohort))\n    print(keep(p.first_name))\n\nfn main() -> Unit:\n    pass\n";
    let mut instance = Runtime::new()
        .load(
            build_artifact(source),
            policy()
                .with_host_function("app:keep")
                .with_terms(rules(&["host.call"])),
        )
        .unwrap();
    instance
        .register_host_function("app:keep", |_| Ok(Value::Text("answer".into())))
        .unwrap();
    let error = instance
        .invoke("work", vec![participant("Zephyrine", 41)])
        .unwrap_err();
    assert_eq!(error.code, "R_LABEL_DENIED");
    assert_eq!(instance.take_output(), "answer\n");
    let denials = instance.denials();
    assert_eq!(denials.len(), 1);
    assert_eq!(denials[0].code, "R_LABEL_DENIED");
    assert_eq!(denials[0].message, error.message);
}
