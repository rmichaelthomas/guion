//! Equations: Presentation MathML as the one form, from and to Office Math.
//!
//! The form is small and fixed, so the same equation is always the same text: `mi`, `mn`, `mo`,
//! `mtext`, `mrow`, `mfrac`, `msup`, `msub`, `msubsup`, `msqrt`, `mroot`, `munder`, `mover`,
//! `munderover`, `mtable`, `mtr` and `mtd`. An `mrow` stands only where one is needed, and a row
//! between fences is an `mrow` whose first and last are `mo` with `fence="true"`.

use guion_xml::escape_text;

use crate::raw::Elem;

pub const NAMESPACE: &str = "http://www.w3.org/1998/Math/MathML";
const DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Math {
    /// `mi`, `mn`, `mo` or `mtext`, its text, and whether it is upright, a fence or an accent.
    Token(&'static str, String, bool),
    Of(&'static str, Vec<Math>),
    /// `mover` or `munder` with `accent` set.
    Accent(&'static str, Vec<Math>),
}

const LARGE: &str = "∑∏∐∫∬∭∮∯∰⋀⋁⋂⋃⨀⨁⨂⨄⨆";
const APPLY: &str = "\u{2061}";

fn row(mut items: Vec<Math>) -> Math {
    if items.len() == 1 {
        items.remove(0)
    } else {
        Math::Of("mrow", items)
    }
}

fn fence(text: &str) -> Math {
    Math::Token("mo", text.to_owned(), true)
}

/// Something under and something over is one element, not two.
fn limits(name: &'static str, mut kids: Vec<Math>) -> Math {
    match &mut kids[0] {
        Math::Of("munder", inner) if name == "mover" => {
            let mut all = std::mem::take(inner);
            all.push(kids.remove(1));
            Math::Of("munderover", all)
        }
        _ => Math::Of(name, kids),
    }
}

fn is_fence(math: &Math) -> bool {
    matches!(math, Math::Token("mo", _, true))
}

fn fenced(math: &Math) -> bool {
    matches!(math, Math::Of("mrow", kids) if kids.len() >= 2 && is_fence(&kids[0]) && is_fence(&kids[kids.len() - 1]))
}

fn large(math: &Math) -> bool {
    let base = match math {
        Math::Of("munderover" | "msubsup" | "munder" | "mover" | "msub" | "msup", kids) => &kids[0],
        _ => return false,
    };
    matches!(base, Math::Token("mo", text, _) if text.chars().count() == 1 && LARGE.contains(text.as_str()))
}

/// The items of a slot: a plain row gives its own.
fn items(math: &Math) -> &[Math] {
    match math {
        Math::Of("mrow", kids) if !fenced(math) => kids,
        other => std::slice::from_ref(other),
    }
}

// ---- MathML ----

/// Reads a `math` element, or `None` when it holds something the form has not got.
pub(crate) fn read(math: &Elem) -> Option<Vec<Math>> {
    let mut out = Vec::new();
    let from = match math.child("semantics").or_else(|| local(math, "semantics")) {
        Some(semantics) => elements(semantics)
            .next()
            .map_or(&[][..], std::slice::from_ref),
        None => &math.children[..],
    };
    for child in from.iter().filter(|c| !c.is_text()) {
        read_into(child, &mut out, 0)?;
    }
    Some(spliced(out))
}

fn local<'a>(node: &'a Elem, name: &str) -> Option<&'a Elem> {
    node.children.iter().find(|c| c.name.local == name)
}

fn elements(node: &Elem) -> impl Iterator<Item = &Elem> {
    node.children.iter().filter(|c| !c.is_text())
}

fn plain(node: &Elem, name: &str) -> Option<String> {
    node.attributes
        .iter()
        .find(|(n, _)| n.local == name)
        .map(|(_, v)| v.clone())
}

/// Plain rows inside a row dissolve, but for what a large operator works on.
fn spliced(found: Vec<Math>) -> Vec<Math> {
    let mut out: Vec<Math> = Vec::new();
    for math in found {
        let after_large = out.last().is_some_and(|m| large(m) || is_apply(m));
        match math {
            Math::Of("mrow", kids) if !after_large && !fenced(&Math::Of("mrow", kids.clone())) => {
                out.extend(kids);
            }
            other => out.push(other),
        }
    }
    out
}

fn is_apply(math: &Math) -> bool {
    matches!(math, Math::Token("mo", text, _) if text == APPLY)
}

fn slot(node: &Elem, depth: usize) -> Option<Math> {
    let mut out = Vec::new();
    read_into(node, &mut out, depth)?;
    Some(row(spliced(out)))
}

/// A letter by itself leans and a word stands, unless it says otherwise.
fn token(kind: &'static str, text: String, marked: bool) -> Math {
    Math::Token(kind, text, marked)
}

fn read_into(node: &Elem, out: &mut Vec<Math>, depth: usize) -> Option<()> {
    if depth > DEPTH {
        return None;
    }
    let name = node.name.local.as_str();
    let text = || {
        node.text_content()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let slots = |least: usize| -> Option<Vec<Math>> {
        let kids: Option<Vec<Math>> = elements(node).map(|k| slot(k, depth + 1)).collect();
        kids.filter(|k| k.len() == least)
    };
    match name {
        "mi" => {
            let text = text();
            let upright =
                plain(node, "mathvariant").as_deref() == Some("normal") || text.chars().count() > 1;
            tokens(&text, upright, out);
        }
        "mn" => tokens(&text(), true, out),
        "mtext" | "ms" => out.push(token("mtext", node.text_content(), false)),
        "mo" => {
            let fence = plain(node, "fence").as_deref() == Some("true")
                || plain(node, "form").is_some_and(|f| f != "infix")
                    && matches!(text().as_str(), "(" | ")" | "[" | "]" | "{" | "}" | "|");
            if fence {
                out.push(self::fence(&text()));
            } else {
                tokens(&text(), true, out);
            }
        }
        "mrow" | "mstyle" | "mpadded" | "math" => {
            let mut inner = Vec::new();
            for kid in elements(node) {
                read_into(kid, &mut inner, depth + 1)?;
            }
            let inner = spliced(inner);
            out.push(row(inner));
        }
        "mspace" => {}
        "mfenced" => {
            let mut inner = vec![fence(&plain(node, "open").unwrap_or_else(|| "(".into()))];
            for (at, kid) in elements(node).enumerate() {
                if at > 0 {
                    inner.push(token("mo", ",".into(), false));
                }
                read_into(kid, &mut inner, depth + 1)?;
            }
            inner.push(fence(&plain(node, "close").unwrap_or_else(|| ")".into())));
            let last = inner.pop()?;
            let mut inner = spliced(inner);
            inner.push(last);
            out.push(Math::Of("mrow", inner));
        }
        "mfrac" => out.push(Math::Of("mfrac", slots(2)?)),
        "msup" => out.push(Math::Of("msup", slots(2)?)),
        "msub" => out.push(Math::Of("msub", slots(2)?)),
        "msubsup" => out.push(Math::Of("msubsup", slots(3)?)),
        "mroot" => out.push(Math::Of("mroot", slots(2)?)),
        "munderover" => out.push(Math::Of("munderover", slots(3)?)),
        "msqrt" => {
            let mut inner = Vec::new();
            for kid in elements(node) {
                read_into(kid, &mut inner, depth + 1)?;
            }
            out.push(Math::Of("msqrt", vec![row(spliced(inner))]));
        }
        "mover" | "munder" => {
            let name = if name == "mover" { "mover" } else { "munder" };
            let kids = slots(2)?;
            let accent = plain(node, "accent").or_else(|| plain(node, "accentunder"));
            if accent.as_deref() == Some("true") && matches!(kids[1], Math::Token("mo", ..)) {
                out.push(Math::Accent(name, kids));
            } else {
                out.push(limits(name, kids));
            }
        }
        "mtable" => {
            let mut rows = Vec::new();
            for tr in elements(node) {
                if tr.name.local != "mtr" {
                    return None;
                }
                let mut cells = Vec::new();
                for td in elements(tr) {
                    let mut inner = Vec::new();
                    for kid in elements(td) {
                        read_into(kid, &mut inner, depth + 1)?;
                    }
                    cells.push(Math::Of("mtd", vec![row(spliced(inner))]));
                }
                rows.push(Math::Of("mtr", cells));
            }
            out.push(Math::Of("mtable", rows));
        }
        _ => return None,
    }
    Some(())
}

pub(crate) fn write(math: &[Math], display: bool) -> String {
    let mut out = format!("<math xmlns=\"{NAMESPACE}\"");
    if display {
        out.push_str(" display=\"block\"");
    }
    out.push('>');
    for item in math {
        show(item, &mut out);
    }
    out.push_str("</math>");
    out
}

fn show(math: &Math, out: &mut String) {
    let (name, attribute, kids) = match math {
        Math::Token(name, text, marked) => {
            let attribute = match (*name, *marked) {
                ("mi", true) => " mathvariant=\"normal\"",
                ("mo", true) => " fence=\"true\"",
                _ => "",
            };
            out.push_str(&format!(
                "<{name}{attribute}>{}</{name}>",
                escape_text(text)
            ));
            return;
        }
        Math::Of(name, kids) => (*name, "", kids),
        Math::Accent("mover", kids) => ("mover", " accent=\"true\"", kids),
        Math::Accent(name, kids) => (*name, " accentunder=\"true\"", kids),
    };
    out.push_str(&format!("<{name}{attribute}>"));
    for kid in kids {
        show(kid, out);
    }
    out.push_str(&format!("</{name}>"));
}

/// About how wide and how high an equation stands in 12-point letters, in points: the room a
/// frame gives one, which a program that draws it corrects.
pub(crate) fn room(math: &[Math]) -> (f64, f64) {
    let (wide, high) = room_of(math);
    ((wide + 2.0).clamp(8.0, 600.0), high.clamp(14.0, 600.0))
}

fn room_of(math: &[Math]) -> (f64, f64) {
    math.iter().fold((0.0, 14.0), |(wide, high), item| {
        let (w, h) = item_room(item);
        (wide + w, f64::max(high, h))
    })
}

fn item_room(item: &Math) -> (f64, f64) {
    let kids = match item {
        Math::Token(_, text, _) if text == APPLY => return (3.0, 14.0),
        Math::Token(kind, text, _) => {
            let around = if *kind == "mo" { 5.0 } else { 0.0 };
            return (text.chars().count() as f64 * 6.5 + around, 14.0);
        }
        Math::Of(_, kids) | Math::Accent(_, kids) => kids,
    };
    let each: Vec<(f64, f64)> = kids
        .iter()
        .map(|k| room_of(std::slice::from_ref(k)))
        .collect();
    let widest = each.iter().fold(0.0, |most, r| f64::max(most, r.0));
    let across: f64 = each.iter().map(|r| r.0).sum();
    let highest = each.iter().fold(14.0, |most, r| f64::max(most, r.1));
    let down: f64 = each.iter().map(|r| r.1).sum();
    let name = match item {
        Math::Token(..) => "",
        Math::Of(name, _) | Math::Accent(name, _) => name,
    };
    match name {
        "mfrac" => (widest + 4.0, down + 4.0),
        "mover" | "munder" | "munderover" => (widest, highest + 8.0 * (kids.len() - 1) as f64),
        "msup" | "msub" | "msubsup" => (across, highest + 5.0 * (kids.len() - 1) as f64),
        "msqrt" | "mroot" => (across + 9.0, highest + 4.0),
        "mtable" => (widest, down + 4.0 * kids.len() as f64),
        "mtr" => (across + 10.0 * kids.len() as f64, highest),
        _ => (across, highest),
    }
}

/// The characters in order, for a reader that has no equations.
pub(crate) fn words(math: &[Math]) -> String {
    let mut out = String::new();
    for item in math {
        match item {
            Math::Token(_, text, _) if text == APPLY => out.push(' '),
            Math::Token(_, text, _) => out.push_str(text),
            Math::Of("mfrac", kids) => {
                for (at, kid) in kids.iter().enumerate() {
                    if at > 0 {
                        out.push('/');
                    }
                    let said = words(std::slice::from_ref(kid));
                    if said.chars().count() > 1 {
                        out.push_str(&format!("({said})"));
                    } else {
                        out.push_str(&said);
                    }
                }
            }
            Math::Of(_, kids) | Math::Accent(_, kids) => out.push_str(&words(kids)),
        }
    }
    out
}

/// Reads the form's own text.
pub(crate) fn from_text(text: &str) -> Option<Vec<Math>> {
    let tree = crate::raw::parse(text.as_bytes()).ok()?;
    (tree.root.name.local == "math")
        .then(|| read(&tree.root))
        .flatten()
}

// ---- Office Math ----

/// Reads `m:oMath`'s content, or `None` when it holds something the form has not got.
pub(crate) fn read_office(node: &Elem) -> Option<Vec<Math>> {
    let mut out = Vec::new();
    for child in elements(node) {
        office_into(child, &mut out, 0)?;
    }
    Some(spliced(out))
}

fn office_slot(node: Option<&Elem>, depth: usize) -> Option<Math> {
    let mut out = Vec::new();
    if let Some(node) = node {
        for child in elements(node) {
            office_into(child, &mut out, depth)?;
        }
    }
    Some(row(spliced(out)))
}

fn setting<'a>(node: &'a Elem, properties: &str, name: &str) -> Option<&'a str> {
    node.child(properties)?.child(name)?.attr("m:val")
}

fn on(node: &Elem, properties: &str, name: &str) -> bool {
    node.child(properties)
        .and_then(|p| p.child(name))
        .is_some_and(|n| !matches!(n.attr("m:val"), Some("0" | "off" | "false")))
}

fn tokens(text: &str, upright: bool, out: &mut Vec<Math>) {
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let from = at;
        at += 1;
        if c.is_ascii_digit() {
            while at < chars.len()
                && (chars[at].is_ascii_digit()
                    || matches!(chars[at], '.' | ',')
                        && chars.get(at + 1).is_some_and(char::is_ascii_digit))
            {
                at += 1;
            }
            out.push(token("mn", chars[from..at].iter().collect(), false));
        } else if c.is_alphabetic() {
            if upright {
                while at < chars.len() && chars[at].is_alphabetic() {
                    at += 1;
                }
            }
            let single = at - from == 1;
            out.push(token(
                "mi",
                chars[from..at].iter().collect(),
                upright && single,
            ));
        } else if !c.is_whitespace() {
            out.push(token("mo", c.to_string(), false));
        }
    }
}

fn office_into(node: &Elem, out: &mut Vec<Math>, depth: usize) -> Option<()> {
    if depth > DEPTH {
        return None;
    }
    let slot = |name: &str| office_slot(node.child(name), depth + 1);
    match node.short() {
        "m:r" => {
            let text: String = node.all("m:t").map(Elem::text_content).collect();
            let properties = node.child("m:rPr");
            if properties.is_some_and(|p| p.child("m:nor").is_some()) {
                out.push(token("mtext", text, false));
            } else {
                let upright = properties
                    .and_then(|p| p.child("m:sty"))
                    .and_then(|s| s.attr("m:val"))
                    == Some("p");
                tokens(&text, upright, out);
            }
        }
        "m:f" => out.push(Math::Of("mfrac", vec![slot("m:num")?, slot("m:den")?])),
        "m:sSup" => out.push(Math::Of("msup", vec![slot("m:e")?, slot("m:sup")?])),
        "m:sSub" => out.push(Math::Of("msub", vec![slot("m:e")?, slot("m:sub")?])),
        "m:sSubSup" => out.push(Math::Of(
            "msubsup",
            vec![slot("m:e")?, slot("m:sub")?, slot("m:sup")?],
        )),
        "m:rad" => {
            let base = slot("m:e")?;
            let degree = slot("m:deg")?;
            if on(node, "m:radPr", "m:degHide") || degree == Math::Of("mrow", Vec::new()) {
                out.push(Math::Of("msqrt", vec![base]));
            } else {
                out.push(Math::Of("mroot", vec![base, degree]));
            }
        }
        "m:nary" => {
            let sign = match node.path(&["m:naryPr", "m:chr"]) {
                Some(chr) => chr.attr("m:val").unwrap_or(""),
                None => "∫",
            };
            let base = Math::Token("mo", sign.to_owned(), false);
            let no_sub = on(node, "m:naryPr", "m:subHide");
            let no_sup = on(node, "m:naryPr", "m:supHide");
            let beside = setting(node, "m:naryPr", "m:limLoc") == Some("subSup");
            let (sub, sup) = (slot("m:sub")?, slot("m:sup")?);
            out.push(match (no_sub, no_sup, beside) {
                (false, false, false) => Math::Of("munderover", vec![base, sub, sup]),
                (false, false, true) => Math::Of("msubsup", vec![base, sub, sup]),
                (false, true, false) => Math::Of("munder", vec![base, sub]),
                (false, true, true) => Math::Of("msub", vec![base, sub]),
                (true, false, false) => Math::Of("mover", vec![base, sup]),
                (true, false, true) => Math::Of("msup", vec![base, sup]),
                (true, true, _) => base,
            });
            let body = slot("m:e")?;
            if body != Math::Of("mrow", Vec::new()) {
                out.push(body);
            }
        }
        "m:limLow" => out.push(Math::Of("munder", vec![slot("m:e")?, slot("m:lim")?])),
        "m:limUpp" => out.push(limits("mover", vec![slot("m:e")?, slot("m:lim")?])),
        "m:acc" => {
            let chr = setting(node, "m:accPr", "m:chr").unwrap_or("\u{302}");
            let sign = Math::Token("mo", accent_from_office(chr), false);
            out.push(Math::Accent("mover", vec![slot("m:e")?, sign]));
        }
        "m:bar" => {
            let below = setting(node, "m:barPr", "m:pos") != Some("top");
            let sign = Math::Token("mo", "‾".into(), false);
            let name = if below { "munder" } else { "mover" };
            out.push(Math::Accent(name, vec![slot("m:e")?, sign]));
        }
        "m:groupChr" => {
            let chr = setting(node, "m:groupChrPr", "m:chr").unwrap_or("⏟");
            let above = setting(node, "m:groupChrPr", "m:pos") == Some("top");
            let sign = Math::Token("mo", chr.to_owned(), false);
            let name = if above { "mover" } else { "munder" };
            out.push(Math::Accent(name, vec![slot("m:e")?, sign]));
        }
        "m:func" => {
            out.push(slot("m:fName")?);
            out.push(token("mo", APPLY.into(), false));
            out.push(slot("m:e")?);
        }
        "m:d" => {
            let side =
                |name: &str, plain: &str| setting(node, "m:dPr", name).unwrap_or(plain).to_owned();
            let mut inner = Vec::new();
            for (at, e) in node.all("m:e").enumerate() {
                if at > 0 {
                    inner.push(token("mo", side("m:sepChr", "|"), false));
                }
                match office_slot(Some(e), depth + 1)? {
                    Math::Of("mrow", kids) if !fenced(&Math::Of("mrow", kids.clone())) => {
                        inner.extend(kids);
                    }
                    other => inner.push(other),
                }
            }
            let mut all = vec![fence(&side("m:begChr", "("))];
            all.extend(inner);
            all.push(fence(&side("m:endChr", ")")));
            out.push(Math::Of("mrow", all));
        }
        "m:m" => {
            let mut rows = Vec::new();
            for mr in node.all("m:mr") {
                let cells: Option<Vec<Math>> = mr
                    .all("m:e")
                    .map(|e| Some(Math::Of("mtd", vec![office_slot(Some(e), depth + 1)?])))
                    .collect();
                rows.push(Math::Of("mtr", cells?));
            }
            out.push(Math::Of("mtable", rows));
        }
        "m:eqArr" => {
            let rows: Option<Vec<Math>> = node
                .all("m:e")
                .map(|e| {
                    let cell = Math::Of("mtd", vec![office_slot(Some(e), depth + 1)?]);
                    Some(Math::Of("mtr", vec![cell]))
                })
                .collect();
            out.push(Math::Of("mtable", rows?));
        }
        "m:box" => {
            for child in node.child("m:e").into_iter().flat_map(elements) {
                office_into(child, out, depth + 1)?;
            }
        }
        "m:oMath" => {
            for child in elements(node) {
                office_into(child, out, depth + 1)?;
            }
        }
        "w:bookmarkStart"
        | "w:bookmarkEnd"
        | "w:proofErr"
        | "w:commentRangeStart"
        | "w:commentRangeEnd"
        | "m:ctrlPr"
        | "m:argPr" => {}
        _ => return None,
    }
    Some(())
}

/// Accents are combining characters in Office Math and spacing ones in MathML.
const ACCENTS: [(&str, &str); 8] = [
    ("\u{302}", "^"),
    ("\u{303}", "~"),
    ("\u{304}", "¯"),
    ("\u{305}", "‾"),
    ("\u{307}", "˙"),
    ("\u{308}", "¨"),
    ("\u{30c}", "ˇ"),
    ("\u{20d7}", "→"),
];

fn accent_from_office(chr: &str) -> String {
    ACCENTS
        .iter()
        .find(|(office, _)| *office == chr && *office != "\u{305}")
        .map_or(chr, |(_, plain)| plain)
        .to_owned()
}

pub(crate) fn write_office(math: &[Math], out: &mut String) {
    let mut at = 0;
    while at < math.len() {
        let item = &math[at];
        at += 1;
        if math.get(at).is_some_and(is_apply) && math.len() > at + 1 {
            out.push_str("<m:func><m:fName>");
            write_office(items(item), out);
            out.push_str("</m:fName><m:e>");
            write_office(items(&math[at + 1]), out);
            out.push_str("</m:e></m:func>");
            at += 2;
            continue;
        }
        if large(item) {
            let body = math.get(at);
            at += usize::from(body.is_some());
            nary(item, body, out);
            continue;
        }
        one(item, out);
    }
}

fn office_run(text: &str, properties: &str, out: &mut String) {
    out.push_str("<m:r>");
    if !properties.is_empty() {
        out.push_str(&format!("<m:rPr>{properties}</m:rPr>"));
    }
    out.push_str(&format!(
        "<m:t xml:space=\"preserve\">{}</m:t></m:r>",
        escape_text(text)
    ));
}

fn put(name: &str, math: &Math, out: &mut String) {
    out.push_str(&format!("<m:{name}>"));
    write_office(items(math), out);
    out.push_str(&format!("</m:{name}>"));
}

fn nary(item: &Math, body: Option<&Math>, out: &mut String) {
    let Math::Of(name, kids) = item else {
        return;
    };
    let sign = match &kids[0] {
        Math::Token(_, text, _) => text.as_str(),
        _ => "",
    };
    let (sub, sup) = match *name {
        "munderover" | "msubsup" => (Some(&kids[1]), Some(&kids[2])),
        "munder" | "msub" => (Some(&kids[1]), None),
        _ => (None, Some(&kids[1])),
    };
    let place = if name.starts_with('m') && name.contains("sub") || *name == "msup" {
        "subSup"
    } else {
        "undOvr"
    };
    out.push_str(&format!(
        "<m:nary><m:naryPr><m:chr m:val=\"{}\"/><m:limLoc m:val=\"{place}\"/>",
        escape_text(sign)
    ));
    if sub.is_none() {
        out.push_str("<m:subHide m:val=\"1\"/>");
    }
    if sup.is_none() {
        out.push_str("<m:supHide m:val=\"1\"/>");
    }
    out.push_str("</m:naryPr>");
    let empty = Math::Of("mrow", Vec::new());
    put("sub", sub.unwrap_or(&empty), out);
    put("sup", sup.unwrap_or(&empty), out);
    put("e", body.unwrap_or(&empty), out);
    out.push_str("</m:nary>");
}

fn one(item: &Math, out: &mut String) {
    match item {
        Math::Token("mtext", text, _) => office_run(text, "<m:nor/>", out),
        Math::Token("mi", text, upright) => {
            let word = *upright || text.chars().count() > 1;
            office_run(text, if word { "<m:sty m:val=\"p\"/>" } else { "" }, out);
        }
        Math::Token(_, text, _) => office_run(text, "", out),
        Math::Of("mfrac", kids) => {
            out.push_str("<m:f>");
            put("num", &kids[0], out);
            put("den", &kids[1], out);
            out.push_str("</m:f>");
        }
        Math::Of("msup", kids) => {
            out.push_str("<m:sSup>");
            put("e", &kids[0], out);
            put("sup", &kids[1], out);
            out.push_str("</m:sSup>");
        }
        Math::Of("msub", kids) => {
            out.push_str("<m:sSub>");
            put("e", &kids[0], out);
            put("sub", &kids[1], out);
            out.push_str("</m:sSub>");
        }
        Math::Of("msubsup", kids) => {
            out.push_str("<m:sSubSup>");
            put("e", &kids[0], out);
            put("sub", &kids[1], out);
            put("sup", &kids[2], out);
            out.push_str("</m:sSubSup>");
        }
        Math::Of("msqrt", kids) => {
            out.push_str("<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>");
            put("e", &kids[0], out);
            out.push_str("</m:rad>");
        }
        Math::Of("mroot", kids) => {
            out.push_str("<m:rad>");
            put("deg", &kids[1], out);
            put("e", &kids[0], out);
            out.push_str("</m:rad>");
        }
        Math::Of("munder", kids) => {
            out.push_str("<m:limLow>");
            put("e", &kids[0], out);
            put("lim", &kids[1], out);
            out.push_str("</m:limLow>");
        }
        Math::Of("mover", kids) => {
            out.push_str("<m:limUpp>");
            put("e", &kids[0], out);
            put("lim", &kids[1], out);
            out.push_str("</m:limUpp>");
        }
        Math::Of("munderover", kids) => {
            out.push_str("<m:limUpp><m:e>");
            one(&Math::Of("munder", kids[..2].to_vec()), out);
            out.push_str("</m:e>");
            put("lim", &kids[2], out);
            out.push_str("</m:limUpp>");
        }
        Math::Accent(name, kids) => accent(name, kids, out),
        Math::Of("mtable", rows) => {
            out.push_str("<m:m>");
            for tr in rows {
                out.push_str("<m:mr>");
                if let Math::Of(_, cells) = tr {
                    for td in cells {
                        if let Math::Of(_, inner) = td {
                            put("e", &inner[0], out);
                        }
                    }
                }
                out.push_str("</m:mr>");
            }
            out.push_str("</m:m>");
        }
        Math::Of(_, kids) if fenced(item) => {
            let side = |math: &Math| match math {
                Math::Token(_, text, _) => guion_xml::escape_attribute(text),
                _ => String::new(),
            };
            out.push_str(&format!(
                "<m:d><m:dPr><m:begChr m:val=\"{}\"/><m:endChr m:val=\"{}\"/></m:dPr><m:e>",
                side(&kids[0]),
                side(&kids[kids.len() - 1])
            ));
            write_office(&kids[1..kids.len() - 1], out);
            out.push_str("</m:e></m:d>");
        }
        Math::Of(_, kids) => write_office(kids, out),
    }
}

fn accent(name: &str, kids: &[Math], out: &mut String) {
    let sign = match &kids[1] {
        Math::Token(_, text, _) => text.as_str(),
        _ => "",
    };
    if sign == "‾" {
        let place = if name == "mover" { "top" } else { "bot" };
        out.push_str(&format!(
            "<m:bar><m:barPr><m:pos m:val=\"{place}\"/></m:barPr>"
        ));
        put("e", &kids[0], out);
        out.push_str("</m:bar>");
        return;
    }
    let known = ACCENTS.iter().find(|(_, plain)| *plain == sign);
    let grouped = "⏞⏟⏜⏝".contains(sign) || name == "munder" || known.is_none();
    if grouped && !(name == "mover" && sign.chars().all(|c| ('\u{300}'..'\u{370}').contains(&c))) {
        let place = if name == "mover" { "top" } else { "bot" };
        out.push_str(&format!(
            "<m:groupChr><m:groupChrPr><m:chr m:val=\"{}\"/><m:pos m:val=\"{place}\"/></m:groupChrPr>",
            guion_xml::escape_attribute(sign)
        ));
        put("e", &kids[0], out);
        out.push_str("</m:groupChr>");
        return;
    }
    let chr = known.map_or(sign, |(office, _)| office);
    out.push_str(&format!(
        "<m:acc><m:accPr><m:chr m:val=\"{chr}\"/></m:accPr>"
    ));
    put("e", &kids[0], out);
    out.push_str("</m:acc>");
}
