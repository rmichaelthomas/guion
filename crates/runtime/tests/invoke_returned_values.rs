//! `Instance::invoke` skips the full check of an argument that is one of the instance's own recent
//! results passed back as the same type, and checks everything else in full.
use guion_compiler::compile;
use guion_model::{BigInt, Shared, SharedText, Value};
use guion_runtime::{HostPolicy, Runtime};

const SOURCE: &str = r#"record Doc:
    words: List[Text]
    count: Int

record Other:
    words: List[Text]
    count: Int

fn start() -> Doc:
    return Doc(["a"], 1)

fn add(doc: Doc, word: Text) -> Doc:
    return Doc(list_push(doc.words, word), doc.count + 1)

fn count(doc: Doc) -> Int:
    return doc.count

fn other_count(other: Other) -> Int:
    return other.count

fn main() -> Int:
    return 0
"#;

fn int(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn text(value: &str) -> Value {
    Value::Text(SharedText::from(value))
}

#[test]
fn a_returned_value_passed_back_is_accepted_each_call() {
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let artifact = compile("doc.gu", SOURCE).unwrap();
        let mut instance = runtime.load(artifact, HostPolicy::default()).unwrap();
        let mut doc = instance.invoke("start", vec![]).unwrap();
        for step in 0..20 {
            // Smaller results in between do not push the state out.
            assert_eq!(
                instance.invoke("count", vec![doc.clone()]).unwrap(),
                int(step + 1)
            );
            doc = instance.invoke("add", vec![doc, text("w")]).unwrap();
        }
        assert_eq!(instance.invoke("count", vec![doc]).unwrap(), int(21));
    }
}

#[test]
fn a_value_the_embedder_builds_is_still_checked_in_full() {
    let artifact = compile("doc.gu", SOURCE).unwrap();
    let mut instance = Runtime::vm_only()
        .load(artifact, HostPolicy::default())
        .unwrap();
    // The right record name and shape, but an Int where the list holds Text.
    let wrong = Value::Record(
        "Doc".into(),
        Shared::new(vec![Value::List(Shared::new(vec![int(5)])), int(1)]),
    );
    assert_eq!(
        instance.invoke("count", vec![wrong]).unwrap_err().code,
        "R_CALL_TYPE"
    );
    // Too many items for the policy, in a list the instance did not make.
    let policy = HostPolicy {
        max_collection_items: 2,
        ..HostPolicy::default()
    };
    let artifact = compile("doc.gu", SOURCE).unwrap();
    let mut instance = Runtime::vm_only().load(artifact, policy).unwrap();
    let long = Value::Record(
        "Doc".into(),
        Shared::new(vec![
            Value::List(Shared::new(vec![text("a"), text("b"), text("c")])),
            int(3),
        ]),
    );
    assert_eq!(
        instance.invoke("count", vec![long]).unwrap_err().code,
        "R_COLLECTION_LIMIT"
    );
}

#[test]
fn a_returned_value_passed_as_another_type_is_checked() {
    let artifact = compile("doc.gu", SOURCE).unwrap();
    let mut instance = Runtime::vm_only()
        .load(artifact, HostPolicy::default())
        .unwrap();
    let doc = instance.invoke("start", vec![]).unwrap();
    assert_eq!(
        instance.invoke("other_count", vec![doc]).unwrap_err().code,
        "R_CALL_TYPE"
    );
}
