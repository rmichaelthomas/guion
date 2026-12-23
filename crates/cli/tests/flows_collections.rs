//! `guion inspect --flows` follows a labelled value into and out of sets, tuples and the loops
//! that take them apart.

use std::process::Command;

fn flows(name: &str, body: &str) -> String {
    let dir = std::env::temp_dir().join(format!(
        "guion-flows-collections-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = format!(
        "label secret\n\nrecord P:\n    name: Text labelled secret\n\nfn pair(p: P) -> (Int, Text):\n    return (1, p.name)\n\nfn main() -> Unit:\n    let p = P(\"Ann\")\n{body}"
    );
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .current_dir(&dir)
        .env("GUION_NO_PROMPT", "1")
        .args(["inspect", "--flows", "--json", "main.gu"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
    let surface: guion_json::Value =
        guion_json::from_str(&String::from_utf8_lossy(&output.stdout)).unwrap();
    surface["flows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|flow| {
            Some(format!(
                "{} {}",
                flow["data"].as_str()?,
                flow["sink"]["kind"].as_str()?
            ))
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn a_label_survives_sets_tuples_and_loops() {
    let cases = [
        (
            "let",
            "    let _, name = pair(p)\n    print(name)\n",
        ),
        ("whole", "    print((1, p.name))\n"),
        (
            "set",
            "    var s = set_of([p.name])\n    set s = set_add(s, \"x\")\n    for name in s:\n        print(name)\n",
        ),
        (
            "set_added",
            "    var s = set_new[Text]()\n    set s = set_add(s, p.name)\n    print(set_to_list(set_union(s, s)))\n",
        ),
        (
            "for_tuples",
            "    for _, name in [pair(p)]:\n        print(name)\n",
        ),
        (
            "for_map",
            "    for _, name in {\"a\": p.name}:\n        print(name)\n",
        ),
        (
            "enumerate",
            "    for _, name in enumerate([p.name]):\n        print(name)\n",
        ),
        (
            "match",
            "    match (1, p.name):\n        (1, name):\n            print(name)\n        _:\n            print(0)\n",
        ),
        (
            "index",
            "    var m = {\"a\": \"b\"}\n    set m[\"a\"] = p.name\n    let part = [m[\"a\"], \"c\"][0:1]\n    print(part)\n",
        ),
    ];
    for (name, body) in cases {
        let found = flows(name, body);
        assert!(found.contains("secret"), "{name}: `{found}`");
    }
}

#[test]
fn a_whole_record_keeps_its_labels_in_the_collections() {
    let cases = [
        ("tuple", "    print((1, p))\n"),
        ("second", "    let _, b = (1, p)\n    print(b)\n"),
        (
            "loop",
            "    for _, x in enumerate([p]):\n        print(x)\n",
        ),
        ("values", "    print(map_values({1: p}))\n"),
        ("slice", "    print([p][0:1])\n"),
        ("remove", "    print(list_remove([p], 0))\n"),
    ];
    for (name, body) in cases {
        let found = flows(&format!("whole-{name}"), body);
        assert!(found.contains("secret"), "{name}: `{found}`");
    }
}

#[test]
fn the_keys_and_places_beside_a_labelled_record_carry_nothing() {
    let cases = [
        ("first", "    let a, _ = (1, p)\n    print(a)\n"),
        (
            "place",
            "    for i, _ in enumerate([p]):\n        print(i)\n",
        ),
        ("text-keys", "    print(map_keys({\"a\": p}))\n"),
        ("int-keys", "    print(map_keys({1: p}))\n"),
        ("int-loop", "    for k, _ in {1: p}:\n        print(k)\n"),
        ("length", "    print(len([p][0:1]))\n"),
    ];
    for (name, body) in cases {
        let found = flows(&format!("beside-{name}"), body);
        assert!(!found.contains("secret"), "{name}: `{found}`");
    }
}
