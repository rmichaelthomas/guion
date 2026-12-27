//! Generated programs over labelled data, for the tests of labels at run time. No branch, loop or
//! failure depends on a labelled value, so two runs over different labelled data may differ only in
//! what a labelled value put somewhere.

#![allow(dead_code)]

pub struct Generated {
    /// A program whose `work(p: Participant)` does the work and whose `main` calls it.
    pub source: String,
    /// Whether anything it prints can hold labelled data.
    pub tells: bool,
}

const HEAD: &str = r#"label youth_record

record Participant:
    first_name: Text labelled youth_record
    minutes: Int labelled youth_record
    cohort: Text

record Pair:
    left: Text
    right: Text

fn shout(text: Text) -> Text:
    return text + "!"

fn again(text: Text, n: Int) -> Text:
    if n == 0:
        return text
    return again(text + ".", n - 1)

fn found(text: Text) -> Option[Text]:
    return Some(text)

fn checked(text: Text, good: Bool) -> Result[Text, Text]:
    if good:
        return Ok(text)
    return Err(text + "?")

fn passed(text: Text, good: Bool) -> Result[Text, Text]:
    let got = checked(text, good)?
    return Ok(got + ",")

fn error_text(result: Result[Text, Text]) -> Text:
    match result:
        Ok(text):
            return text
        Err(text):
            return text

fn swapped(pair: Pair) -> Pair:
    return Pair(pair.right, pair.left)

"#;

pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) % limit as u64) as usize
    }
}

#[derive(Default)]
struct Names {
    /// Each variable with whether it can hold labelled data.
    texts: Vec<(String, bool)>,
    numbers: Vec<(String, bool)>,
    lists: Vec<(String, bool)>,
    maps: Vec<(String, bool)>,
    pairs: Vec<(String, bool)>,
}

pub fn program(seed: u64) -> Generated {
    let mut dice = Dice::new(seed + 1);
    let mut names = Names::default();
    let mut lines = vec![
        "    var t0 = p.first_name".to_owned(),
        "    var t1 = p.cohort".to_owned(),
        "    var t2 = \"plain\"".to_owned(),
        "    var n0 = p.minutes".to_owned(),
        "    var n1 = 5".to_owned(),
        "    var l0: List[Text] = [p.cohort]".to_owned(),
        "    var l1 = [p.first_name, \"x\"]".to_owned(),
        "    var m0: Map[Text, Text] = {}".to_owned(),
        "    set m0 = map_set(m0, \"k\", \"v\")".to_owned(),
    ];
    names.texts = vec![
        ("t0".into(), true),
        ("t1".into(), false),
        ("t2".into(), false),
    ];
    names.numbers = vec![("n0".into(), true), ("n1".into(), false)];
    names.lists = vec![("l0".into(), false), ("l1".into(), true)];
    names.maps = vec![("m0".into(), false)];
    let mut tells = false;
    let steps = 12 + dice.below(16);
    for next in 10..10 + steps {
        let indent = if dice.below(6) == 0 {
            // A block that runs a fixed number of times.
            lines.push(format!(
                "    for i{next} in range(0, {}):",
                1 + dice.below(3)
            ));
            "        "
        } else {
            "    "
        };
        let inside = indent.len() > 4;
        let pick = |dice: &mut Dice, from: &[(String, bool)]| from[dice.below(from.len())].clone();
        let text = pick(&mut dice, &names.texts);
        let other = pick(&mut dice, &names.texts);
        let number = pick(&mut dice, &names.numbers);
        let list = pick(&mut dice, &names.lists);
        let map = pick(&mut dice, &names.maps);
        let good = dice.below(2) == 0;
        let (a, b, n, l, m) = (&text.0, &other.0, &number.0, &list.0, &map.0);
        let both = text.1 || other.1;
        // What a new text is made of, and whether that can hold labelled data.
        let made: Option<(String, bool)> = match dice.below(27) {
            0 => Some((format!("{a} + {b}"), both)),
            1 => Some((format!("f\"<{{{a}}}|{{{n}}}>\""), text.1 || number.1)),
            2 => Some((format!("to_text({n} * 3 + 1)"), number.1)),
            3 => Some((format!("shout({a})"), text.1)),
            4 => Some((format!("again({a}, {})", dice.below(4)), text.1)),
            5 => Some((format!("unwrap(found({a}))"), text.1)),
            6 => Some((format!("error_text(passed({a}, {good}))"), text.1)),
            7 => Some((format!("{l}[0]"), list.1)),
            8 => Some((format!("{m}[\"k\"]"), map.1)),
            9 => Some((format!("map_list({l}, shout)[0]"), list.1)),
            10 => Some((
                format!("map_list({l}, fn(x: Text) -> Text: x + {b})[0]"),
                list.1 || other.1,
            )),
            11 => Some((
                format!("fold_list({l}, {a}, fn(so_far: Text, x: Text) -> Text: so_far + x)"),
                list.1 || text.1,
            )),
            12 => Some((
                format!("sort_by({l}, fn(x: Text, y: Text) -> Int: len(x) - len(y))[0]"),
                list.1,
            )),
            13 => Some((format!("swapped(Pair({a}, {b})).left"), both)),
            14 => Some((format!("unwrap(try_map_list({l}, shout)[0])"), list.1)),
            15 => Some((format!("[{a}, {b}][{}]", dice.below(2)), both)),
            16 => Some((format!("to_text([{a}])"), text.1)),
            17 => Some((format!("to_text({a} == {b})"), both)),
            18 => Some((
                format!("filter_list({l}, fn(x: Text) -> Bool: true)[0]"),
                list.1,
            )),
            19 => {
                lines.push(format!("{indent}set {l} = list_push({l}, {a})"));
                mark(&mut names.lists, l, text.1);
                None
            }
            20 => {
                lines.push(format!("{indent}set {l}[0] = {a}"));
                mark(&mut names.lists, l, text.1);
                None
            }
            21 => {
                lines.push(format!("{indent}set {m} = map_set({m}, \"k\", {a})"));
                mark(&mut names.maps, m, text.1);
                None
            }
            22 => {
                let value = pick(&mut dice, &names.numbers);
                lines.push(format!("{indent}set {n} = {n} + {} - 1", value.0));
                mark(&mut names.numbers, n, value.1);
                None
            }
            23 => {
                lines.push(format!("{indent}set {a} = {a} + \",\" + {b}"));
                mark(&mut names.texts, a, other.1);
                None
            }
            _ => {
                // Print, mostly something that holds no labelled data.
                let wanted = dice.below(9) == 0;
                let from: Vec<&(String, bool)> = names
                    .texts
                    .iter()
                    .chain(&names.numbers)
                    .chain(&names.lists)
                    .filter(|name| name.1 == wanted)
                    .collect();
                if !from.is_empty() {
                    let name = from[dice.below(from.len())];
                    lines.push(format!("{indent}print({})", name.0));
                    tells |= name.1;
                }
                None
            }
        };
        match made {
            Some((value, labelled)) if inside => {
                // Inside a block a new name would not outlive it.
                lines.push(format!("{indent}set t2 = {value}"));
                names.texts[2].1 = labelled;
            }
            Some((value, labelled)) => {
                lines.push(format!("    var t{next} = {value}"));
                names.texts.push((format!("t{next}"), labelled));
            }
            None if inside => {}
            None => {}
        }
        if inside && lines.last().is_some_and(|line| line.ends_with(':')) {
            lines.push(format!("{indent}pass"));
        }
    }
    lines.push("    print(\"end\")".to_owned());
    Generated {
        source: format!(
            "{HEAD}fn work(p: Participant) -> Unit:\n{}\n\nfn main() -> Unit:\n    work(Participant(\"Zephyrine\", 41, \"blue\"))\n",
            lines.join("\n")
        ),
        tells,
    }
}

/// A list, a map or a sum that took one more value in. A block holds one statement, so what a round
/// leaves for the next is what the statement says it is.
fn mark(names: &mut [(String, bool)], name: &str, labelled: bool) {
    for known in names.iter_mut().filter(|known| known.0 == name) {
        known.1 |= labelled;
    }
}
