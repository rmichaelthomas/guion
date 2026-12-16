//! `std:merge`: the hybrid logical clock, last-write-wins values and Fugue. The Fugue tests replay
//! Guion's seeded three-writer scripts on an independent implementation of Algorithm 1 of Weidner
//! and Kleppmann, "The Art of the Fugue" (arXiv 2305.00583v3, section IV), written below as plainly
//! as the paper states it (one tree node per element, children kept sorted by id, recursive
//! in-order traversal). Every local insert's parent and side, every local remove's ids and every
//! writer's final list must agree with it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-merge-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/merge")
            .join(name),
    )
    .unwrap()
}

fn run(name: &str, source: &str, args: &[&str]) -> String {
    let scratch = Scratch::new(name);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_guion"));
    command.args(["run", "main.gu"]).args(args);
    let output: Output = command
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

// ---- the reference: Algorithm 1, one node per element ------------------------------------------

type Id = (String, i64);

#[derive(Clone)]
struct Node {
    parent: Option<Id>,
    value: char,
    deleted: bool,
    left: Vec<Id>,
    right: Vec<Id>,
}

#[derive(Clone)]
enum RefOp {
    Insert {
        id: Id,
        parent: Option<Id>,
        side: char,
        content: Vec<char>,
    },
    Remove {
        start: Id,
        length: i64,
    },
}

#[derive(Default, Clone)]
struct Replica {
    nodes: HashMap<Id, Node>,
    root_right: Vec<Id>,
    held: Vec<RefOp>,
}

fn sorted_insert(list: &mut Vec<Id>, id: Id) {
    let at = list.partition_point(|other| *other < id);
    list.insert(at, id);
}

impl Replica {
    fn ready(&self, op: &RefOp) -> bool {
        match op {
            RefOp::Insert { parent, .. } => {
                parent.as_ref().is_none_or(|p| self.nodes.contains_key(p))
            }
            RefOp::Remove { start, length } => {
                (0..*length).all(|k| self.nodes.contains_key(&(start.0.clone(), start.1 + k)))
            }
        }
    }

    fn apply_now(&mut self, op: &RefOp) {
        match op {
            RefOp::Insert {
                id,
                parent,
                side,
                content,
            } => {
                if self.nodes.contains_key(id) {
                    return;
                }
                for (k, value) in content.iter().enumerate() {
                    let element: Id = (id.0.clone(), id.1 + k as i64);
                    let (element_parent, element_side) = if k == 0 {
                        (parent.clone(), *side)
                    } else {
                        (Some((id.0.clone(), id.1 + k as i64 - 1)), 'R')
                    };
                    match &element_parent {
                        None => sorted_insert(&mut self.root_right, element.clone()),
                        Some(p) => {
                            let node = self.nodes.get_mut(p).unwrap();
                            if element_side == 'L' {
                                sorted_insert(&mut node.left, element.clone());
                            } else {
                                sorted_insert(&mut node.right, element.clone());
                            }
                        }
                    }
                    self.nodes.insert(
                        element,
                        Node {
                            parent: element_parent,
                            value: *value,
                            deleted: false,
                            left: vec![],
                            right: vec![],
                        },
                    );
                }
            }
            RefOp::Remove { start, length } => {
                for k in 0..*length {
                    self.nodes
                        .get_mut(&(start.0.clone(), start.1 + k))
                        .unwrap()
                        .deleted = true;
                }
            }
        }
    }

    fn apply(&mut self, op: RefOp) {
        if !self.ready(&op) {
            self.held.push(op);
            return;
        }
        self.apply_now(&op);
        while let Some(at) = self.held.iter().position(|op| self.ready(op)) {
            let op = self.held.remove(at);
            self.apply_now(&op);
        }
    }

    fn traverse(&self, id: &Id, out: &mut Vec<Id>) {
        let node = &self.nodes[id];
        for child in &node.left {
            self.traverse(child, out);
        }
        out.push(id.clone());
        for child in &node.right {
            self.traverse(child, out);
        }
    }

    /// Every element in list order, tombstones included.
    fn all(&self) -> Vec<Id> {
        let mut out = Vec::new();
        for child in &self.root_right {
            self.traverse(child, &mut out);
        }
        out
    }

    fn visible(&self) -> Vec<Id> {
        self.all()
            .into_iter()
            .filter(|id| !self.nodes[id].deleted)
            .collect()
    }

    /// Algorithm 1, lines 21 to 29: the parent and side of a local insert at visible index i.
    fn local_parent(&self, index: usize) -> (Option<Id>, char) {
        let visible = self.visible();
        let left = if index == 0 {
            None
        } else {
            Some(visible[index - 1].clone())
        };
        let has_right = match &left {
            None => !self.root_right.is_empty(),
            Some(id) => !self.nodes[id].right.is_empty(),
        };
        if !has_right {
            return (left, 'R');
        }
        let all = self.all();
        let right = match &left {
            None => all[0].clone(),
            Some(id) => all[all.iter().position(|other| other == id).unwrap() + 1].clone(),
        };
        assert!(
            self.nodes[&right].left.is_empty(),
            "rightOrigin has no left children"
        );
        (Some(right), 'L')
    }

    fn slices(&self) -> String {
        let mut out = String::new();
        let mut current: Option<(Id, i64, String)> = None;
        for id in self.visible() {
            let value = self.nodes[&id].value;
            if let Some((start, length, content)) = current.as_mut() {
                if start.0 == id.0 && start.1 + *length == id.1 {
                    *length += 1;
                    content.push(value);
                    continue;
                }
                out.push_str(&format!("{}:{}:{}:{}|", start.0, start.1, length, content));
            }
            current = Some((id.clone(), 1, value.to_string()));
        }
        if let Some((start, length, content)) = current {
            out.push_str(&format!("{}:{}:{}:{}|", start.0, start.1, length, content));
        }
        out
    }

    #[allow(dead_code)]
    fn depth(&self, id: &Id) -> usize {
        match &self.nodes[id].parent {
            None => 1,
            Some(parent) => 1 + self.depth(parent),
        }
    }
}

/// Replays a transcript of `scripts.gu` on the reference and checks every event.
fn replay(transcript: &str) -> usize {
    let mut scripts = 0;
    let mut ops: Vec<RefOp> = Vec::new();
    let mut replicas: Vec<Replica> = vec![Replica::default(); 3];
    for line in transcript.lines() {
        let parts: Vec<&str> = line.split(' ').collect();
        match parts[0] {
            "S" => {
                scripts += 1;
                ops.clear();
                replicas = vec![Replica::default(); 3];
            }
            "I" => {
                assert_eq!(parts[1].parse::<usize>().unwrap(), ops.len());
                let parent = if parts[4] == "-" {
                    None
                } else {
                    Some((parts[4].to_string(), parts[5].parse().unwrap()))
                };
                ops.push(RefOp::Insert {
                    id: (parts[2].to_string(), parts[3].parse().unwrap()),
                    parent,
                    side: parts[6].chars().next().unwrap(),
                    content: parts[8].chars().collect(),
                });
            }
            "X" => {
                assert_eq!(parts[1].parse::<usize>().unwrap(), ops.len());
                ops.push(RefOp::Remove {
                    start: (parts[2].to_string(), parts[3].parse().unwrap()),
                    length: parts[4].parse().unwrap(),
                });
            }
            "LI" => {
                let writer: usize = parts[1].parse().unwrap();
                let index: usize = parts[2].parse().unwrap();
                let op = ops[parts[3].parse::<usize>().unwrap()].clone();
                let (want_parent, want_side) = replicas[writer].local_parent(index);
                let RefOp::Insert { parent, side, .. } = &op else {
                    panic!("LI names an insert")
                };
                assert_eq!(
                    (parent, *side),
                    (&want_parent, want_side),
                    "{line}: parent and side of a local insert"
                );
                replicas[writer].apply(op);
            }
            "LR" => {
                let writer: usize = parts[1].parse().unwrap();
                let index: usize = parts[2].parse().unwrap();
                let count: usize = parts[3].parse().unwrap();
                let removed: Vec<Id> = replicas[writer].visible()[index..index + count].to_vec();
                let mut logged: Vec<Id> = Vec::new();
                for at in parts[4].split(',') {
                    let op = ops[at.parse::<usize>().unwrap()].clone();
                    if let RefOp::Remove { start, length } = &op {
                        for k in 0..*length {
                            logged.push((start.0.clone(), start.1 + k));
                        }
                    }
                }
                assert_eq!(logged, removed, "{line}: the ids a local remove covers");
                for at in parts[4].split(',') {
                    let op = ops[at.parse::<usize>().unwrap()].clone();
                    replicas[writer].apply(op);
                }
            }
            "D" => {
                let writer: usize = parts[1].parse().unwrap();
                let op = ops[parts[2].parse::<usize>().unwrap()].clone();
                replicas[writer].apply(op);
            }
            "F" => {
                let writer: usize = parts[1].parse().unwrap();
                let guion = parts.get(2).copied().unwrap_or("");
                assert!(replicas[writer].held.is_empty());
                assert_eq!(
                    guion,
                    replicas[writer].slices(),
                    "final list of writer {writer}"
                );
            }
            other => panic!("unknown line {other}: {line}"),
        }
    }
    scripts
}

#[test]
fn five_hundred_three_writer_scripts_converge_and_match_algorithm_1() {
    let transcript = run("scripts", &fixture("scripts.gu"), &["0", "500"]);
    assert_eq!(replay(&transcript), 500);
    // The scripts are not trivial: they hold ops and produce concurrent siblings.
    assert!(
        transcript
            .lines()
            .filter(|line| line.starts_with("D "))
            .count()
            > 5000
    );
}

const PRELUDE: &str = r#"import "std:merge"
import "std:types"
import "std:random"
import "std:json"

fn text_of(seq: Fugue) -> Text:
    var out = ""
    for slice in fugue_slices(seq):
        set out = out + slice.content
    return out

fn typed_forward(seq: Fugue, at: Int, origin: Text, start: Int, word: Text) -> FugueResult:
    var next = seq
    var ops: List[FugueInsert] = []
    var k = 0
    while k < len(word):
        let result = unwrap(fugue_insert_at(next, at + k, ElementId(origin, start + k), 1, word[k]))
        set next = result.seq
        set ops = list_push(ops, result.inserts[0])
        set k = k + 1
    return FugueResult(next, ops, [])

fn typed_backward(seq: Fugue, at: Int, origin: Text, start: Int, word: Text) -> FugueResult:
    var next = seq
    var ops: List[FugueInsert] = []
    var k = len(word) - 1
    var counter = start
    while k >= 0:
        let result = unwrap(fugue_insert_at(next, at, ElementId(origin, counter), 1, word[k]))
        set next = result.seq
        set ops = list_push(ops, result.inserts[0])
        set k = k - 1
        set counter = counter + 1
    return FugueResult(next, ops, [])

fn receive(seq: Fugue, ops: List[FugueInsert]) -> Fugue:
    var next = seq
    for op in ops:
        set next = unwrap(fugue_apply_insert(next, op))
    return next

fn base() -> Fugue:
    return unwrap(fugue_insert_at(fugue_new(), 0, ElementId("base", 0), 2, "XY")).seq
"#;

/// Two writers type at the same place concurrently: forwards (each character after the last),
/// backwards (each at the same index) and as one multi-character run, received in both orders.
/// Section V-D of the paper proves Fugue forward non-interleaving; Table I (section III-A) marks it
/// backward non-interleaving too outside the cases section V-B shows to be unavoidable, none of which
/// arise with two writers and one shared left neighbour.
#[test]
fn concurrent_typing_at_one_place_does_not_interleave() {
    let source = format!(
        "{PRELUDE}
fn check(a: FugueResult, b: FugueResult, first: Text, second: Text) -> Unit:
    let at_a = text_of(receive(a.seq, b.inserts))
    let at_b = text_of(receive(b.seq, a.inserts))
    assert(at_a == at_b)
    assert(at_a == \"X\" + first + second + \"Y\" or at_a == \"X\" + second + first + \"Y\")

fn main() -> Int:
    check(typed_forward(base(), 1, \"alice\", 0, \"milk\"), typed_forward(base(), 1, \"bob\", 0, \"eggs\"), \"milk\", \"eggs\")
    check(typed_forward(base(), 1, \"bob\", 0, \"eggs\"), typed_forward(base(), 1, \"alice\", 0, \"milk\"), \"eggs\", \"milk\")
    check(typed_backward(base(), 1, \"alice\", 0, \"milk\"), typed_backward(base(), 1, \"bob\", 0, \"eggs\"), \"milk\", \"eggs\")
    check(typed_backward(base(), 1, \"bob\", 0, \"eggs\"), typed_backward(base(), 1, \"alice\", 0, \"milk\"), \"eggs\", \"milk\")
    let run_a = unwrap(fugue_insert_at(base(), 1, ElementId(\"alice\", 0), 4, \"milk\"))
    let run_b = unwrap(fugue_insert_at(base(), 1, ElementId(\"bob\", 0), 4, \"eggs\"))
    check(run_a, run_b, \"milk\", \"eggs\")
    check(run_b, run_a, \"eggs\", \"milk\")
    return 0
"
    );
    run("interleave", &source, &[]);
}

/// Figure 1 of the paper (section I): a shopping list "milk" and a line break; one user adds a line
/// break and "eggs" and another a line break and "bread", concurrently, each typing forward at the
/// end. Fugue must give both lines whole, never letters mixed as in the figure's "ebgrgesad".
#[test]
fn paper_figure_1_shopping_list() {
    let source = format!(
        "{PRELUDE}
fn main() -> Int:
    let start = unwrap(fugue_insert_at(fugue_new(), 0, ElementId(\"doc\", 0), 5, \"milk\\n\")).seq
    let a = typed_forward(start, 5, \"a\", 0, \"\\neggs\")
    let b = typed_forward(start, 5, \"b\", 0, \"\\nbread\")
    let one = text_of(receive(a.seq, b.inserts))
    let two = text_of(receive(b.seq, a.inserts))
    assert(one == two)
    assert(one == \"milk\\n\\neggs\\nbread\" or one == \"milk\\n\\nbread\\neggs\")
    return 0
"
    );
    run("figure1", &source, &[]);
}

/// Figures 6 to 8 of the paper (section V-B): three replicas insert A, B and C concurrently into an
/// empty list; replica 1 has A and C and inserts X between them, replica 2 has A and B and inserts Y
/// between them. X and Y are both right children of A, so Fugue orders them by id (section V-C: it
/// may put Y first where FugueMax would not). With X's id below Y's the result is AXYBC, the order
/// the paper calls the only maximally non-interleaving one; with the ids the other way round Fugue
/// gives AYXBC, as section V-C says it may.
#[test]
fn paper_figures_6_to_8() {
    let source = format!(
        "{PRELUDE}
fn main() -> Int:
    let a = unwrap(fugue_insert_at(fugue_new(), 0, ElementId(\"a\", 0), 1, \"A\"))
    let b = unwrap(fugue_insert_at(fugue_new(), 0, ElementId(\"b\", 0), 1, \"B\"))
    let c = unwrap(fugue_insert_at(fugue_new(), 0, ElementId(\"c\", 0), 1, \"C\"))
    let one = receive(fugue_new(), [a.inserts[0], c.inserts[0]])
    assert(text_of(one) == \"AC\")
    let two = receive(fugue_new(), [a.inserts[0], b.inserts[0]])
    assert(text_of(two) == \"AB\")
    let x = unwrap(fugue_insert_at(one, 1, ElementId(\"x\", 0), 1, \"X\"))
    let y = unwrap(fugue_insert_at(two, 1, ElementId(\"y\", 0), 1, \"Y\"))
    let all = [a.inserts[0], b.inserts[0], c.inserts[0], x.inserts[0], y.inserts[0]]
    assert(text_of(receive(fugue_new(), all)) == \"AXYBC\")
    assert(text_of(receive(fugue_new(), [y.inserts[0], x.inserts[0], c.inserts[0], b.inserts[0], a.inserts[0]])) == \"AXYBC\")
    let x_late = unwrap(fugue_insert_at(one, 1, ElementId(\"z\", 0), 1, \"X\"))
    assert(text_of(receive(fugue_new(), [a.inserts[0], b.inserts[0], c.inserts[0], x_late.inserts[0], y.inserts[0]])) == \"AYXBC\")
    return 0
"
    );
    run("figures6to8", &source, &[]);
}

/// Every delivery order of 200 short scripts (two to six ops from three writers, with removes) gives
/// one list, applying an op twice changes nothing, and nothing is left held.
#[test]
fn every_delivery_order_of_short_scripts_agrees() {
    let source = format!(
        "{PRELUDE}
record Op:
    kind: Text
    insert: FugueInsert
    remove: FugueRemove

fn apply(seq: Fugue, op: Op) -> Fugue:
    if op.kind == \"I\":
        return unwrap(fugue_apply_insert(seq, op.insert))
    return unwrap(fugue_apply_remove(seq, op.remove))

fn slices_text(seq: Fugue) -> Text:
    var out = \"\"
    for slice in fugue_slices(seq):
        set out = out + f\"{{slice.id.origin}}:{{slice.id.counter}}:{{slice.content}}|\"
    return out

fn permutations(count: Int) -> List[List[Int]]:
    if count == 0:
        return [[]]
    var out: List[List[Int]] = []
    for rest in permutations(count - 1):
        var at = 0
        while at <= len(rest):
            set out = list_push(out, list_concat(list_push(list_slice(rest, 0, at), count - 1), list_slice(rest, at, len(rest))))
            set at = at + 1
    return out

fn main() -> Int:
    var rng = random_new(6)
    var script = 0
    var orders = 0
    let blank = FugueRemove(ElementId(\"\", 0), 1)
    let nothing = FugueInsert(ElementId(\"\", 0), None, \"R\", 1, \"x\")
    while script < 200:
        var seqs = [fugue_new(), fugue_new(), fugue_new()]
        var counters = [0, 0, 0]
        var ops: List[Op] = []
        let size = random_next_range(rng, 2, 7)
        set rng = size.rng
        while len(ops) < size.value:
            let pick = random_next_range(rng, 0, 3)
            set rng = pick.rng
            let w = pick.value
            let kind = random_next_range(rng, 0, 4)
            set rng = kind.rng
            let length = fugue_length(seqs[w])
            if kind.value == 0 and length > 0:
                let at = random_next_range(rng, 0, length)
                set rng = at.rng
                let removed = unwrap(fugue_remove_at(seqs[w], at.value, 1))
                set seqs = list_set(seqs, w, removed.seq)
                set ops = list_push(ops, Op(\"R\", nothing, removed.removes[0]))
            else:
                let at = random_next_range(rng, 0, length + 1)
                set rng = at.rng
                let inserted = unwrap(fugue_insert_at(seqs[w], at.value, ElementId(f\"w{{w}}\", counters[w]), 2, f\"{{w}}{{len(ops)}}\"))
                set counters = list_set(counters, w, counters[w] + 2)
                set seqs = list_set(seqs, w, inserted.seq)
                set ops = list_push(ops, Op(\"I\", inserted.inserts[0], blank))
            # Sometimes a writer sees another's op before writing again, so later ops depend on it.
            let share = random_next_range(rng, 0, 2)
            set rng = share.rng
            if share.value == 1:
                let to = random_next_range(rng, 0, 3)
                set rng = to.rng
                if to.value != w:
                    set seqs = list_set(seqs, to.value, apply(seqs[to.value], ops[len(ops) - 1]))
        var expected = \"\"
        for order in permutations(len(ops)):
            var seq = fugue_new()
            for index in order:
                set seq = apply(seq, ops[index])
            # Applying everything again changes nothing.
            for index in order:
                set seq = apply(seq, ops[index])
            assert(fugue_pending(seq) == 0)
            let got = slices_text(seq)
            if expected == \"\":
                set expected = got
            assert(got == expected)
            set orders = orders + 1
        set script = script + 1
    print(f\"{{orders}}\")
    return 0
"
    );
    let out = run("permutations", &source, &[]);
    let orders: usize = out.trim().parse().unwrap();
    assert!(orders > 2_000, "{orders} delivery orders");
}

#[test]
fn fugue_errors_and_lookups() {
    let source = format!(
        "{PRELUDE}
fn code(result: Result[Fugue, StdError]) -> Text:
    match result:
        Ok(seq):
            return \"ok\"
        Err(problem):
            return problem.code

fn code_result(result: Result[FugueResult, StdError]) -> Text:
    match result:
        Ok(found):
            return \"ok\"
        Err(problem):
            return problem.code

fn main() -> Int:
    let start = unwrap(fugue_insert_at(fugue_new(), 0, ElementId(\"a\", 0), 3, \"abc\"))
    let seq = start.seq
    let op = start.inserts[0]
    # The same op again changes nothing; the same id with anything else is E_MERGE_ID.
    assert(text_of(unwrap(fugue_apply_insert(seq, op))) == \"abc\")
    assert(code(fugue_apply_insert(seq, FugueInsert(op.id, op.parent, op.side, 3, \"abd\"))) == \"E_MERGE_ID\")
    assert(code(fugue_apply_insert(seq, FugueInsert(ElementId(\"a\", 2), None, \"R\", 1, \"z\"))) == \"E_MERGE_ID\")
    assert(code_result(fugue_insert_at(seq, 0, ElementId(\"a\", 1), 1, \"z\")) == \"E_MERGE_ID\")
    assert(code(fugue_apply_insert(seq, FugueInsert(ElementId(\"b\", -1), None, \"R\", 1, \"z\"))) == \"E_MERGE_ID\")
    assert(code(fugue_apply_insert(seq, FugueInsert(ElementId(\"b\", 0), None, \"R\", 2, \"z\"))) == \"E_MERGE_RUN\")
    assert(code(fugue_apply_insert(seq, FugueInsert(ElementId(\"b\", 0), None, \"R\", 0, \"\"))) == \"E_MERGE_RUN\")
    assert(code(fugue_apply_insert(seq, FugueInsert(ElementId(\"b\", 0), None, \"L\", 1, \"z\"))) == \"E_MERGE_RUN\")
    assert(code(fugue_apply_insert(seq, FugueInsert(ElementId(\"b\", 0), Some(ElementId(\"a\", 0)), \"M\", 1, \"z\"))) == \"E_MERGE_RUN\")
    assert(code_result(fugue_insert_at(seq, 4, ElementId(\"b\", 0), 1, \"z\")) == \"E_MERGE_INDEX\")
    assert(code_result(fugue_remove_at(seq, 2, 2)) == \"E_MERGE_INDEX\")
    assert(code_result(fugue_remove_at(seq, 0, 0)) == \"E_MERGE_INDEX\")
    # An op whose parent has not arrived is held, then applied when it does.
    let later = unwrap(fugue_insert_at(seq, 3, ElementId(\"b\", 0), 1, \"d\"))
    let held = unwrap(fugue_apply_insert(fugue_new(), later.inserts[0]))
    assert(fugue_pending(held) == 1)
    assert(fugue_length(held) == 0)
    let removal = unwrap(fugue_remove_at(later.seq, 1, 1))
    let held_both = unwrap(fugue_apply_remove(held, removal.removes[0]))
    assert(fugue_pending(held_both) == 2)
    let caught_up = unwrap(fugue_apply_insert(held_both, op))
    assert(fugue_pending(caught_up) == 0)
    assert(text_of(caught_up) == \"acd\")
    # Lookups.
    assert(unwrap(fugue_index_of(caught_up, ElementId(\"b\", 0))) == 2)
    assert(not is_some(fugue_index_of(caught_up, ElementId(\"a\", 1))))
    assert(not is_some(fugue_index_of(caught_up, ElementId(\"q\", 0))))
    # A removed element's position is where it would stand; an unknown one has none.
    assert(unwrap(fugue_position_of(caught_up, ElementId(\"a\", 1))) == 1)
    assert(unwrap(fugue_position_of(caught_up, ElementId(\"b\", 0))) == 2)
    assert(not is_some(fugue_position_of(caught_up, ElementId(\"q\", 0))))
    let id = unwrap(fugue_id_at(caught_up, 1))
    assert(id.origin == \"a\" and id.counter == 2)
    let slices = fugue_slices(caught_up)
    assert(len(slices) == 3)
    assert(slices[0].content == \"a\" and slices[1].content == \"c\" and slices[1].id.counter == 2)
    # A remove gives one op per stretch of consecutive ids: a:0, then a:2 (a:1 is a tombstone
    # between them), then b:0.
    let spanning = unwrap(fugue_remove_at(caught_up, 0, 3))
    assert(len(spanning.removes) == 3)
    assert(fugue_length(spanning.seq) == 0)
    return 0
"
    );
    run("errors", &source, &[]);
}

/// A long sequence keeps working across block splits: a thousand runs, then many scattered single
/// inserts and removes, checked against a plain list of the expected text.
#[test]
fn large_sequences_stay_consistent() {
    let source = format!(
        "{PRELUDE}
fn main() -> Int:
    var seq = fugue_new()
    var expected: List[Text] = []
    var rng = random_new(99)
    var counter = 0
    var step = 0
    while step < 1500:
        let length = fugue_length(seq)
        let at = random_next_range(rng, 0, length + 1)
        set rng = at.rng
        let kind = random_next_range(rng, 0, 5)
        set rng = kind.rng
        if kind.value == 0 and length > 2:
            let spot = random_next_range(rng, 0, length - 1)
            set rng = spot.rng
            set seq = unwrap(fugue_remove_at(seq, spot.value, 2)).seq
            set expected = list_concat(list_slice(expected, 0, spot.value), list_slice(expected, spot.value + 2, len(expected)))
        else:
            let word = f\"{{counter % 10}}{{(counter + 1) % 10}}{{(counter + 2) % 10}}\"
            set seq = unwrap(fugue_insert_at(seq, at.value, ElementId(\"w\", counter), 3, word)).seq
            set expected = list_concat(list_concat(list_slice(expected, 0, at.value), [word[0], word[1], word[2]]), list_slice(expected, at.value, len(expected)))
            set counter = counter + 3
        set step = step + 1
    var want = \"\"
    for item in expected:
        set want = want + item
    assert(text_of(seq) == want)
    assert(fugue_length(seq) == len(expected))
    var index = 0
    while index < fugue_length(seq):
        assert(unwrap(fugue_index_of(seq, unwrap(fugue_id_at(seq, index)))) == index)
        assert(unwrap(fugue_position_of(seq, unwrap(fugue_id_at(seq, index)))) == index)
        set index = index + 37
    return 0
"
    );
    run("large", &source, &[]);
}

#[test]
fn hybrid_logical_clock() {
    let source = format!(
        "{PRELUDE}
fn code(result: Result[Hlc, StdError]) -> Text:
    match result:
        Ok(clock):
            return \"ok\"
        Err(problem):
            return problem.code

fn main() -> Int:
    var rng = random_new(1)
    var clocks = [hlc_zero(\"a\"), hlc_zero(\"b\"), hlc_zero(\"c\")]
    var now = 1700000000000
    var step = 0
    while step < 10000:
        let move = random_next_range(rng, -5, 20)
        set rng = move.rng
        set now = now + move.value
        let who = random_next_range(rng, 0, 3)
        set rng = who.rng
        let kind = random_next_range(rng, 0, 2)
        set rng = kind.rng
        let local = clocks[who.value]
        # Each writer's own clock may run behind or ahead of `now`.
        let skew = random_next_range(rng, -50, 50)
        set rng = skew.rng
        var next = local
        if kind.value == 0:
            set next = unwrap(hlc_send(local, now + skew.value))
        else:
            let from = random_next_range(rng, 0, 3)
            set rng = from.rng
            let remote = clocks[from.value]
            set next = unwrap(hlc_receive(local, remote, now + skew.value, 1000))
            assert(next.wall_ms > remote.wall_ms or (next.wall_ms == remote.wall_ms and next.counter > remote.counter))
        assert(hlc_compare(next, local) > 0)
        assert(hlc_compare(local, next) < 0)
        assert(next.wall_ms >= now + skew.value)
        # Text keeps the order and reads back exactly.
        assert(hlc_compare(unwrap(hlc_from_text(hlc_to_text(next))), next) == 0)
        assert(hlc_to_text(unwrap(hlc_from_text(hlc_to_text(next)))) == hlc_to_text(next))
        let other = clocks[(who.value + 1) % 3]
        let by_text = hlc_to_text(next) < hlc_to_text(other)
        assert(by_text == (hlc_compare(next, other) < 0))
        set clocks = list_set(clocks, who.value, next)
        set step = step + 1
    assert(hlc_to_text(Hlc(1, 2, \"n\")) == \"000000000000001-0000000002-n\")
    assert(hlc_compare(Hlc(5, 1, \"a\"), Hlc(5, 1, \"b\")) == -1)
    assert(hlc_compare(Hlc(5, 1, \"\\u{{e9}}\"), Hlc(5, 1, \"z\")) == 1)
    assert(hlc_compare(Hlc(5, 1, \"a\"), Hlc(5, 1, \"a\")) == 0)
    assert(code(hlc_receive(hlc_zero(\"a\"), Hlc(2000, 0, \"b\"), 1000, 999)) == \"E_HLC_DRIFT\")
    assert(code(hlc_receive(hlc_zero(\"a\"), Hlc(2000, 0, \"b\"), 1000, 1000)) == \"ok\")
    assert(code(hlc_receive(hlc_zero(\"a\"), Hlc(1, 0, \"b\"), 1000, -1)) == \"E_HLC\")
    assert(code(hlc_send(Hlc(5, 4294967296, \"a\"), 5)) == \"E_HLC\")
    assert(code(hlc_send(Hlc(5, 4294967294, \"a\"), 5)) == \"ok\")
    assert(code(hlc_send(Hlc(5, 4294967295, \"a\"), 5)) == \"E_HLC_COUNTER\")
    assert(code(hlc_send(Hlc(5, 4294967295, \"a\"), 6)) == \"ok\")
    assert(code(hlc_receive(Hlc(5, 7, \"a\"), Hlc(5, 4294967295, \"b\"), 5, 0)) == \"E_HLC_COUNTER\")
    assert(code(hlc_send(hlc_zero(\"a\"), -1)) == \"E_HLC\")
    assert(code(hlc_from_text(\"000000000000001-0000000002\")) == \"E_HLC\")
    assert(code(hlc_from_text(\"00000000000000a-0000000002-n\")) == \"E_HLC\")
    assert(code(hlc_from_text(\"000000000000001_0000000002-n\")) == \"E_HLC\")
    assert(code(hlc_from_text(\"000000000000001-4294967296-n\")) == \"E_HLC\")
    assert(unwrap(hlc_from_text(\"000000000000001-0000000002-\")).node == \"\")
    return 0
"
    );
    run("hlc", &source, &[]);
}

#[test]
fn last_write_wins_is_commutative_associative_and_idempotent() {
    let source = format!(
        "{PRELUDE}
fn same(a: LwwValue, b: LwwValue) -> Bool:
    return hlc_to_text(a.at) == hlc_to_text(b.at) and json_stringify(a.value) == json_stringify(b.value)

fn pick(rng: Rng) -> RandomInt:
    return random_next_range(rng, 0, 4)

fn main() -> Int:
    let values = [unwrap(json_parse(\"1\")), unwrap(json_parse(\"\\\"x\\\"\")), unwrap(json_parse(\"[1,2]\")), unwrap(json_parse(\"{{\\\"a\\\":null}}\")), unwrap(json_parse(\"1.0\")), unwrap(json_parse(\"{{\\\"/\\\":{{\\\"bytes\\\":\\\"AQI\\\"}}}}\")), unwrap(json_parse(\"{{\\\"/\\\":{{\\\"bytes\\\":\\\"AQI=\\\"}}}}\")), unwrap(json_parse(\"{{\\\"/\\\":1}}\"))]
    var rng = random_new(3)
    var triple = 0
    while triple < 10000:
        var made: List[LwwValue] = []
        while len(made) < 3:
            let wall = pick(rng)
            set rng = wall.rng
            let counter = pick(rng)
            set rng = counter.rng
            let node = random_next_range(rng, 0, 2)
            set rng = node.rng
            let value = random_next_range(rng, 0, len(values))
            set rng = value.rng
            set made = list_push(made, LwwValue(values[value.value], Hlc(wall.value, counter.value % 2, f\"n{{node.value}}\")))
        let a = made[0]
        let b = made[1]
        let c = made[2]
        assert(same(lww_merge(a, b), lww_merge(b, a)))
        assert(same(lww_merge(lww_merge(a, b), c), lww_merge(a, lww_merge(b, c))))
        assert(same(lww_merge(a, a), a))
        let winner = lww_merge(a, b)
        assert(same(winner, a) or same(winner, b))
        set triple = triple + 1
    # The greater clock wins whatever the values are.
    let older = LwwValue(unwrap(json_parse(\"\\\"z\\\"\")), Hlc(1, 0, \"a\"))
    let newer = LwwValue(unwrap(json_parse(\"\\\"a\\\"\")), Hlc(1, 1, \"a\"))
    assert(same(lww_merge(older, newer), newer))
    return 0
"
    );
    run("lww", &source, &[]);
}

// ---- snapshots -----------------------------------------------------------------------------------

/// The seeded three-writer scripts again, but every delivery and every local edit starts from
/// `fugue_decode(fugue_encode(seq))` instead of `seq`. Each round trip must give back the same bytes,
/// slices, length and pending count; the transcript is then replayed on the reference, so every later
/// local insert's parent and side, every local remove's ids and every final list must still be
/// Algorithm 1's.
#[test]
fn five_hundred_scripts_run_through_snapshots_and_match_algorithm_1() {
    let mut source = fixture("scripts.gu");
    for (from, to) in [
        (
            "fn deliver(seq: Fugue, op: Op) -> Fugue:\n    if op.kind",
            "fn deliver(given: Fugue, op: Op) -> Fugue:\n    let seq = roundtrip(given)\n    if op.kind",
        ),
        (
            "fugue_insert_at(seqs[w],",
            "fugue_insert_at(roundtrip(seqs[w]),",
        ),
        (
            "fugue_remove_at(seqs[w],",
            "fugue_remove_at(roundtrip(seqs[w]),",
        ),
    ] {
        assert!(source.contains(from), "the fixture still has {from:?}");
        source = source.replace(from, to);
    }
    source.push_str(
        r#"
fn roundtrip(seq: Fugue) -> Fugue:
    let bytes = unwrap(fugue_encode(seq))
    let back = unwrap(fugue_decode(bytes))
    assert(unwrap(fugue_encode(back)) == bytes)
    assert(slices_text(back) == slices_text(seq))
    assert(fugue_length(back) == fugue_length(seq))
    assert(fugue_pending(back) == fugue_pending(seq))
    return back
"#,
    );
    let transcript = run("snapshot-scripts", &source, &["0", "500"]);
    assert_eq!(replay(&transcript), 500);
}

/// The laws on larger sequences: two writers edit apart with removes and held ops; at random points
/// a snapshot is taken, and the same later ops are applied to the original and to the decoded copy.
/// The two must end with the same encoding (so the same state), slices, length and pending count.
#[test]
fn snapshots_answer_later_ops_as_the_original_does() {
    let out = run(
        "snapshot-laws",
        &format!(
            "{PRELUDE}{}",
            r#"
record Edit:
    kind: Text
    insert: FugueInsert
    remove: FugueRemove

fn apply(seq: Fugue, edit: Edit) -> Fugue:
    if edit.kind == "I":
        return unwrap(fugue_apply_insert(seq, edit.insert))
    return unwrap(fugue_apply_remove(seq, edit.remove))

fn main() -> Int:
    var trial = 0
    var checked = 0
    while trial < 20:
        var rng = random_new(1000 + trial)
        # Writer b's edits, made on its own copy, then delivered to a in a shuffled order.
        var a = fugue_new()
        var b = fugue_new()
        var edits: List[Edit] = []
        var step = 0
        while step < 300:
            let pick = random_next_range(rng, 0, 10)
            set rng = pick.rng
            if pick.value < 7 or fugue_length(b) == 0:
                let at = random_next_range(rng, 0, fugue_length(b) + 1)
                set rng = at.rng
                let size = random_next_range(rng, 1, 6)
                set rng = size.rng
                let r = unwrap(fugue_insert_at(b, at.value, ElementId("b", step * 10), size.value, text_slice("vwxyz", 0, size.value)))
                set b = r.seq
                set edits = list_push(edits, Edit("I", r.inserts[0], FugueRemove(ElementId("", 0), 1)))
            else:
                let at = random_next_range(rng, 0, fugue_length(b))
                set rng = at.rng
                let r = unwrap(fugue_remove_at(b, at.value, 1))
                set b = r.seq
                for op in r.removes:
                    set edits = list_push(edits, Edit("X", FugueInsert(ElementId("", 0), None, "R", 1, "x"), op))
            # a types too.
            let mine = random_next_range(rng, 0, fugue_length(a) + 1)
            set rng = mine.rng
            set a = unwrap(fugue_insert_at(a, mine.value, ElementId("a", step), 1, "a")).seq
            set step = step + 1
        # Deliver b's edits to a in reverse, so many are held for a while, taking snapshots on the way.
        var copy = a
        var index = len(edits) - 1
        while index >= 0:
            set a = apply(a, edits[index])
            set copy = apply(copy, edits[index])
            let roll = random_next_range(rng, 0, 25)
            set rng = roll.rng
            if roll.value == 0:
                let bytes = unwrap(fugue_encode(copy))
                set copy = unwrap(fugue_decode(bytes))
                assert(unwrap(fugue_encode(copy)) == bytes)
                assert(text_of(copy) == text_of(a))
                assert(fugue_pending(copy) == fugue_pending(a))
                set checked = checked + 1
            set index = index - 1
        # Local edits after the last snapshot land in the same places.
        var more = 0
        while more < 50:
            let at = random_next_range(rng, 0, fugue_length(a) + 1)
            set rng = at.rng
            set a = unwrap(fugue_insert_at(a, at.value, ElementId("c", more * 2), 2, "cc")).seq
            set copy = unwrap(fugue_insert_at(copy, at.value, ElementId("c", more * 2), 2, "cc")).seq
            set more = more + 1
        assert(unwrap(fugue_encode(copy)) == unwrap(fugue_encode(a)))
        assert(text_of(copy) == text_of(a))
        assert(fugue_pending(a) == 0)
        set trial = trial + 1
    print(f"checked {checked}")
    return 0
"#
        ),
        &[],
    );
    let checked: usize = out
        .trim()
        .strip_prefix("checked ")
        .unwrap()
        .parse()
        .unwrap();
    assert!(checked >= 100, "{out}");
}

/// fugue_decode refuses whatever fugue_encode would not write, with E_MERGE_SNAPSHOT: every edit of a
/// valid snapshot below, and 3,000 random one-byte changes and truncations, are either refused or
/// decode to a sequence that encodes back to exactly the changed bytes.
#[test]
fn snapshot_decoding_is_strict() {
    let out = run(
        "snapshot-strict",
        r#"import "std:merge"
import "std:types"
import "std:random"
import "std:json"
import "std:encoding"

fn code(data: Bytes) -> Text:
    match fugue_decode(data):
        Ok(seq):
            if unwrap(fugue_encode(seq)) == data:
                return "same"
            return "DIFFERENT"
        Err(problem):
            return problem.code

fn with_item(list: Json, at: Int, value: Json) -> Json:
    var out = json_array()
    var index = 0
    while index < json_len(list):
        if index == at:
            set out = json_push(out, value)
        else:
            set out = json_push(out, json_index(list, index))
        set index = index + 1
    return out

fn swapped(list: Json, a: Int, b: Int) -> Json:
    return with_item(with_item(list, a, json_index(list, b)), b, json_index(list, a))

fn edited(root: Json, key: Text, value: Json) -> Text:
    return code(unwrap(dagcbor_encode(json_set(root, key, value))))

fn set_item(root: Json, key: Text, at: Int, value: Json) -> Text:
    return edited(root, key, with_item(json_get(root, key), at, value))

fn id(origin: Text, counter: Int) -> Json:
    return json_push(json_push(json_array(), json_text(origin)), json_int(counter))

fn row(origin: Text, counter: Int, parent: Json, side: Text, length: Int, content: Text) -> Json:
    var out = json_array()
    set out = json_push(out, json_text(origin))
    set out = json_push(out, json_int(counter))
    set out = json_push(out, parent)
    set out = json_push(out, json_text(side))
    set out = json_push(out, json_int(length))
    set out = json_push(out, json_text(content))
    return out

fn range(origin: Text, counter: Int, length: Int) -> Json:
    return json_push(json_push(json_push(json_array(), json_text(origin)), json_int(counter)), json_int(length))

fn run_keys() -> List[Text]:
    return ["run_origin", "run_counter", "run_length", "run_parent", "run_parent_offset", "run_side", "run_content"]

fn main() -> Int:
    var seq = fugue_new()
    set seq = unwrap(fugue_insert_at(seq, 0, ElementId("a", 0), 6, "abcdef")).seq
    set seq = unwrap(fugue_insert_at(seq, 3, ElementId("b", 0), 4, "WXYZ")).seq
    set seq = unwrap(fugue_insert_at(seq, 10, ElementId("a", 10), 2, "!!")).seq
    set seq = unwrap(fugue_remove_at(seq, 1, 1)).seq
    set seq = unwrap(fugue_remove_at(seq, 5, 2)).seq
    set seq = unwrap(fugue_remove_at(seq, fugue_length(seq) - 2, 2)).seq
    set seq = unwrap(fugue_apply_insert(seq, FugueInsert(ElementId("h", 4), Some(ElementId("q", 1)), "R", 1, "?")))
    set seq = unwrap(fugue_apply_insert(seq, FugueInsert(ElementId("h", 0), Some(ElementId("q", 0)), "L", 2, "??")))
    set seq = unwrap(fugue_apply_remove(seq, FugueRemove(ElementId("q", 0), 2)))
    set seq = unwrap(fugue_apply_remove(seq, FugueRemove(ElementId("p", 0), 1)))
    let good = unwrap(fugue_encode(seq))
    let root = unwrap(dagcbor_decode(good))
    print(json_stringify(root))
    print(code(good))
    print("version " + edited(root, "fugue", json_int(2)))
    print("extra key " + edited(root, "more", json_int(1)))
    var missing = json_object()
    set missing = json_set(missing, "fugue", json_int(1))
    set missing = json_set(missing, "run_content", json_get(root, "run_content"))
    print("missing keys " + code(unwrap(dagcbor_encode(missing))))
    print("a column that is a map " + edited(root, "run_length", json_object()))
    print("a column one item short " + edited(root, "run_side", with_item(json_array(), 0, json_int(1))))
    print("a column one item long " + edited(root, "run_side", json_push(json_get(root, "run_side"), json_int(1))))
    print("a float in a column " + set_item(root, "run_counter", 0, json_float(0.0)))
    print("text in a column " + set_item(root, "run_counter", 0, json_text("0")))
    print("null in a column " + set_item(root, "run_counter", 0, json_null()))
    print("a list in a column " + set_item(root, "run_counter", 0, json_array()))
    print("origins out of order " + edited(root, "origins", swapped(json_get(root, "origins"), 0, 1)))
    print("an origin no run uses " + edited(root, "origins", json_push(json_get(root, "origins"), json_text("zzz"))))
    print("an origin index past the list " + set_item(root, "run_origin", 1, json_int(7)))
    # Runs swapped in every column (so the parents no longer match either).
    var swapped_root = root
    for key in run_keys():
        set swapped_root = json_set(swapped_root, key, swapped(json_get(root, key), 1, 2))
    print("runs reordered " + code(unwrap(dagcbor_encode(swapped_root))))
    print("runs overlap " + set_item(root, "run_counter", 2, json_int(3)))
    print("a parent past the runs " + set_item(root, "run_parent", 1, json_int(9)))
    print("a parent offset past its run " + set_item(root, "run_parent_offset", 1, json_int(6)))
    print("a negative parent offset " + set_item(root, "run_parent_offset", 1, json_int(-1)))
    print("wrong content length " + set_item(root, "run_content", 1, json_text("WXY")))
    print("a side that is not 0 or 1 " + set_item(root, "run_side", 1, json_int(2)))
    print("a left child of the root " + set_item(root, "run_side", 0, json_int(0)))
    print("a root child with an offset " + set_item(root, "run_parent_offset", 0, json_int(1)))
    print("a zero-length run " + set_item(root, "run_length", 1, json_int(0)))
    print("a negative counter " + set_item(root, "run_counter", 0, json_int(-1)))
    # Two runs that hang from each other and not from the root.
    var cycle = json_set(root, "run_parent", with_item(with_item(json_get(root, "run_parent"), 1, json_int(2)), 2, json_int(1)))
    print("cycle " + code(unwrap(dagcbor_encode(cycle))))
    print(json_stringify(json_get(root, "removed_length")))
    print("removed split " + code(unwrap(dagcbor_encode(edited_removed(root, 3, 1, 1)))))
    print("removed reordered " + code(unwrap(dagcbor_encode(swap_removed(root, 0, 1)))))
    print("removed unknown " + code(unwrap(dagcbor_encode(add_removed(root, 0, 20, 1)))))
    print("removed past a run " + code(unwrap(dagcbor_encode(add_removed(root, 1, 3, 2)))))
    print("removed twice " + code(unwrap(dagcbor_encode(add_removed(root, 0, 1, 1)))))
    print("removed zero length " + set_item(root, "removed_length", 0, json_int(0)))
    let held = json_get(root, "held_inserts")
    let held_removes = json_get(root, "held_removes")
    print("held reordered " + edited(root, "held_inserts", swapped(held, 0, 1)))
    print("held with a known parent " + edited(root, "held_inserts", with_item(held, 0, row("h", 0, id("a", 0), "L", 2, "??"))))
    print("held overlapping a run " + edited(root, "held_inserts", with_item(held, 0, row("a", 3, id("q", 0), "L", 2, "??"))))
    print("held removes reordered " + edited(root, "held_removes", swapped(held_removes, 0, 1)))
    print("held remove known " + edited(root, "held_removes", json_push(held_removes, range("a", 0, 1))))
    print("truncated " + code(bytes_slice(good, 0, len(good) - 1)))
    print("trailing " + code(bytes_join([good, bytes_from_ints([0])])))
    print("empty " + code(bytes_from_ints([])))
    # Random one-byte changes and truncations.
    var rng = random_new(99)
    var same = 0
    var refused = 0
    var other = 0
    var trial = 0
    let octets = bytes_to_ints(good)
    while trial < 3000:
        let at = random_next_range(rng, 0, len(octets))
        set rng = at.rng
        let value = random_next_range(rng, 0, 256)
        set rng = value.rng
        var changed = bytes_from_ints(list_set(octets, at.value, value.value))
        if trial % 10 == 0:
            set changed = bytes_slice(good, 0, at.value)
        let result = code(changed)
        if result == "same":
            set same = same + 1
        else:
            if result == "E_MERGE_SNAPSHOT":
                set refused = refused + 1
            else:
                set other = other + 1
                print("unexpected " + result)
        set trial = trial + 1
    print(f"mutations same {same} refused {refused} other {other}")
    return 0

# The removed range at `at` cut in two at `cut`.
fn edited_removed(root: Json, at: Int, cut: Int, unused: Int) -> Json:
    let origins = json_get(root, "removed_origin")
    let counters = json_get(root, "removed_counter")
    let lengths = json_get(root, "removed_length")
    var o = json_array()
    var c = json_array()
    var l = json_array()
    var index = 0
    while index < json_len(counters):
        if index == at:
            set o = json_push(json_push(o, json_index(origins, index)), json_index(origins, index))
            set c = json_push(json_push(c, json_index(counters, index)), json_int(json_as_int(json_index(counters, index)) + cut))
            set l = json_push(json_push(l, json_int(cut)), json_int(json_as_int(json_index(lengths, index)) - cut))
        else:
            set o = json_push(o, json_index(origins, index))
            set c = json_push(c, json_index(counters, index))
            set l = json_push(l, json_index(lengths, index))
        set index = index + 1
    return json_set(json_set(json_set(root, "removed_origin", o), "removed_counter", c), "removed_length", l)

fn swap_removed(root: Json, a: Int, b: Int) -> Json:
    var out = root
    for key in ["removed_origin", "removed_counter", "removed_length"]:
        set out = json_set(out, key, swapped(json_get(root, key), a, b))
    return out

fn add_removed(root: Json, origin: Int, counter: Int, length: Int) -> Json:
    var out = json_set(root, "removed_origin", json_push(json_get(root, "removed_origin"), json_int(origin)))
    set out = json_set(out, "removed_counter", json_push(json_get(root, "removed_counter"), json_int(counter)))
    return json_set(out, "removed_length", json_push(json_get(root, "removed_length"), json_int(length)))
"#,
        &[],
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[1], "same", "{out}");
    assert!(
        out.contains("\n[1,1,1,2]\n"),
        "the sample has a removed range of two: {out}"
    );
    for line in lines[2..lines.len() - 1]
        .iter()
        .filter(|line| !line.starts_with('['))
    {
        assert!(
            line.ends_with(" E_MERGE_SNAPSHOT"),
            "every edited snapshot is refused: {line}\n{out}"
        );
    }
    let last = lines[lines.len() - 1];
    assert!(last.ends_with(" other 0"), "{out}");
    let refused: usize = last.split(' ').nth(4).unwrap().parse().unwrap();
    assert!(refused > 2500, "{out}");
}
