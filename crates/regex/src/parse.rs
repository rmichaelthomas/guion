//! The pattern parser. It reads the syntax of the Rust `regex` crate (with its messages and error
//! positions) plus Python `re`'s backreferences, lookaround, atomic groups, possessive quantifiers,
//! conditionals and comments, and produces a tree with every flag already applied.

use crate::classes::{
    self, case_fold, case_fold_ascii, difference, intersect, negate, normalize, orbit,
    symmetric_difference, union, PropertyError, Query, Ranges, ASCII_DIGIT, ASCII_SPACE,
    ASCII_WORD,
};
use guion_sort::ColdSort as _;
use std::collections::HashMap;

/// The nesting depth patterns may reach.
const NEST_LIMIT: usize = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Start,
    End,
    StartLF,
    EndLF,
    StartCRLF,
    EndCRLF,
    WordAscii,
    NotWordAscii,
    WordUnicode,
    NotWordUnicode,
    WordStartAscii,
    WordEndAscii,
    WordStartUnicode,
    WordEndUnicode,
    WordStartHalfAscii,
    WordEndHalfAscii,
    WordStartHalfUnicode,
    WordEndHalfUnicode,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Empty,
    Lit(char),
    /// A set of scalar values (or of bytes below 0x80 when Unicode is off).
    Class(Ranges),
    /// A set of bytes (a byte-mode class, `.` or `\xHH` with Unicode off).
    Bytes(Ranges),
    Look(Look),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Rep {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        possessive: bool,
    },
    Cap {
        index: u32,
        node: Box<Node>,
    },
    Backref {
        group: u32,
        fold: bool,
    },
    LookAround {
        behind: bool,
        negate: bool,
        /// Width of the sub-pattern in characters (lookbehind only).
        width: usize,
        node: Box<Node>,
    },
    Atomic(Box<Node>),
    Cond {
        group: u32,
        yes: Box<Node>,
        no: Box<Node>,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Flags {
    pub i: bool,
    pub m: bool,
    pub s: bool,
    pub x: bool,
    pub unicode: bool,
    pub swap: bool,
    pub crlf: bool,
    pub ascii: bool,
    /// The text searched is bytes, not necessarily UTF-8: with Unicode off (`(?-u)`) a class or
    /// a `\xHH` stands for bytes, `.` matches any byte, and an empty match may fall anywhere.
    pub bytes: bool,
}

impl Default for Flags {
    fn default() -> Self {
        Flags {
            i: false,
            m: false,
            s: false,
            x: false,
            unicode: true,
            swap: false,
            crlf: false,
            ascii: false,
            bytes: false,
        }
    }
}

#[derive(Debug)]
pub struct Parsed {
    pub node: Node,
    /// Group count including group 0.
    pub groups: usize,
    pub names: Vec<Option<String>>,
    /// True when the pattern needs the backtracking engine.
    pub irregular: bool,
}

#[derive(Clone, Debug)]
pub struct ParseError {
    pub pattern: String,
    pub span: (usize, usize),
    pub aux: Option<(usize, usize)>,
    pub message: String,
}

type Result<T> = std::result::Result<T, ParseError>;
type Span = (usize, usize);

impl ParseError {
    /// The error in the regex crate's layout: the pattern with carets under the span.
    pub fn render(&self) -> String {
        let pattern = &self.pattern;
        let pos = |offset: usize| -> (usize, usize) {
            let (mut line, mut col) = (1, 1);
            for (at, c) in pattern.char_indices() {
                if at >= offset {
                    break;
                }
                if c == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
            }
            (line, col)
        };
        let mut spans: Vec<(usize, usize, usize, usize, usize)> = Vec::new(); // (line, col_start, col_end, ..)
        let mut multi: Vec<(usize, usize, usize, usize)> = Vec::new();
        for span in std::iter::once(self.span).chain(self.aux) {
            let (sl, sc) = pos(span.0);
            let (el, ec) = pos(span.1);
            if sl == el {
                spans.push((sl, sc, ec, 0, 0));
            } else {
                multi.push((sl, sc, el, ec));
            }
        }
        spans.cold_sort();
        multi.cold_sort();
        let mut line_count = pattern.lines().count();
        if pattern.ends_with('\n') {
            line_count += 1;
        }
        let width = if line_count <= 1 {
            0
        } else {
            line_count.to_string().len()
        };
        let padding = if width == 0 { 4 } else { 2 + width };
        let mut notated = String::new();
        for (index, line) in pattern.lines().enumerate() {
            if width > 0 {
                notated.push_str(&format!("{:>width$}: ", index + 1));
            } else {
                notated.push_str("    ");
            }
            notated.push_str(line);
            notated.push('\n');
            let here: Vec<_> = spans.iter().filter(|s| s.0 == index + 1).collect();
            if !here.is_empty() {
                let mut notes = " ".repeat(padding);
                let mut at = 0;
                for s in here {
                    while at < s.1 - 1 {
                        notes.push(' ');
                        at += 1;
                    }
                    for _ in 0..(s.2.saturating_sub(s.1)).max(1) {
                        notes.push('^');
                        at += 1;
                    }
                }
                notated.push_str(&notes);
                notated.push('\n');
            }
        }
        let mut out = String::from("regex parse error:\n");
        if pattern.contains('\n') {
            let divider = "~".repeat(79);
            out.push_str(&divider);
            out.push('\n');
            out.push_str(&notated);
            out.push_str(&divider);
            out.push('\n');
            if !multi.is_empty() {
                let notes: Vec<String> = multi
                    .iter()
                    .map(|m| {
                        format!(
                            "on line {} (column {}) through line {} (column {})",
                            m.0,
                            m.1,
                            m.2,
                            m.3 - 1
                        )
                    })
                    .collect();
                out.push_str(&notes.join("\n"));
                out.push('\n');
            }
        } else {
            out.push_str(&notated);
        }
        out.push_str("error: ");
        out.push_str(&self.message);
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LitKind {
    Verbatim,
    HexByte,
    Other,
}

enum Prim {
    Lit {
        c: char,
        kind: LitKind,
        span: Span,
    },
    Look(Look, Span),
    Dot(Span),
    Perl {
        kind: char,
        negated: bool,
        span: Span,
    },
    Unicode {
        negated: bool,
        span: Span,
        class: std::sync::Arc<Ranges>,
        inverse: bool,
    },
}

impl Prim {
    fn span(&self) -> Span {
        match self {
            Prim::Lit { span, .. }
            | Prim::Look(_, span)
            | Prim::Dot(span)
            | Prim::Perl { span, .. }
            | Prim::Unicode { span, .. } => *span,
        }
    }
}

enum Item {
    Node(Node),
    /// `(?i)` and the like: affects what follows, repeats nothing.
    Flags,
}

struct Parser<'a> {
    pattern: &'a str,
    off: usize,
    flags: Flags,
    groups: u32,
    names: Vec<Option<String>>,
    name_spans: HashMap<String, Span>,
    open: Vec<u32>,
    irregular: bool,
    nest: usize,
    nest_error: Option<Span>,
    /// The first error of the translation phase; syntax errors found later take precedence.
    deferred: std::cell::RefCell<Option<ParseError>>,
    /// Spans of the bracketed classes being parsed, innermost last.
    open_classes: Vec<Span>,
}

pub fn is_meta(c: char) -> bool {
    matches!(
        c,
        '\\' | '.'
            | '+'
            | '*'
            | '?'
            | '('
            | ')'
            | '|'
            | '['
            | ']'
            | '{'
            | '}'
            | '^'
            | '$'
            | '#'
            | '&'
            | '-'
            | '~'
    )
}

fn is_escapeable(c: char) -> bool {
    if is_meta(c) {
        return true;
    }
    if !c.is_ascii() {
        return false;
    }
    !matches!(c, '0'..='9' | 'A'..='Z' | 'a'..='z' | '<' | '>')
}

/// The characters verbose mode skips. Python skips ASCII white space only.
fn is_verbose_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

fn is_capture_char(c: char, first: bool) -> bool {
    if first {
        c == '_' || c.is_alphabetic()
    } else {
        c == '_' || c.is_alphanumeric()
    }
}

pub fn parse(pattern: &str, flags: Flags) -> Result<Parsed> {
    let mut p = Parser {
        pattern,
        off: 0,
        flags,
        groups: 1,
        names: vec![None],
        name_spans: HashMap::new(),
        open: vec![],
        irregular: false,
        nest: 0,
        nest_error: None,
        deferred: std::cell::RefCell::new(None),
        open_classes: Vec::new(),
    };
    let node = p.parse_alternation(false)?;
    if let Some(span) = p.nest_error {
        return Err(p.err(
            span,
            format!("exceed the maximum number of nested parentheses/brackets ({NEST_LIMIT})"),
        ));
    }
    if let Some(error) = p.deferred.borrow_mut().take() {
        return Err(error);
    }
    let node = simplify(node);
    // Groups inside a `{0}` are gone, but the numbering of the others stays: the group count is
    // one more than the highest group still in the pattern, and the missing ones have no name.
    let mut used = vec![0u32];
    collect_groups(&node, &mut used);
    let groups = used.iter().copied().max().unwrap_or(0) as usize + 1;
    let mut names = p.names;
    let mut kept = vec![false; names.len()];
    collect_captures(&node, &mut kept);
    for (i, name) in names.iter_mut().enumerate() {
        if !kept[i] {
            *name = None;
        }
    }
    names.truncate(groups);
    names.resize(groups, None);
    Ok(Parsed {
        node,
        groups,
        names,
        irregular: p.irregular,
    })
}

fn collect_groups(node: &Node, out: &mut Vec<u32>) {
    match node {
        Node::Cap { index, node } => {
            out.push(*index);
            collect_groups(node, out);
        }
        Node::Backref { group, .. } => out.push(*group),
        Node::Cond { group, yes, no } => {
            out.push(*group);
            collect_groups(yes, out);
            collect_groups(no, out);
        }
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().for_each(|n| collect_groups(n, out)),
        Node::Rep { node, .. } | Node::Atomic(node) | Node::LookAround { node, .. } => {
            collect_groups(node, out)
        }
        _ => {}
    }
}

fn collect_captures(node: &Node, kept: &mut Vec<bool>) {
    match node {
        Node::Cap { index, node } => {
            if let Some(slot) = kept.get_mut(*index as usize) {
                *slot = true;
            }
            collect_captures(node, kept);
        }
        Node::Cond { yes, no, .. } => {
            collect_captures(yes, kept);
            collect_captures(no, kept);
        }
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().for_each(|n| collect_captures(n, kept)),
        Node::Rep { node, .. } | Node::Atomic(node) | Node::LookAround { node, .. } => {
            collect_captures(node, kept)
        }
        _ => {}
    }
}

/// The longest match of a node in bytes of input, `None` when unbounded.
fn max_len(node: &Node) -> Option<usize> {
    match node {
        Node::Empty | Node::Look(_) | Node::LookAround { .. } => Some(0),
        Node::Lit(_) | Node::Class(_) => Some(4),
        Node::Bytes(_) => Some(1),
        Node::Cat(nodes) => nodes.iter().map(max_len).sum(),
        Node::Alt(nodes) => nodes
            .iter()
            .map(max_len)
            .try_fold(0, |a, l| l.map(|l| a.max(l))),
        Node::Rep { node, max, .. } => match (max_len(node)?, max) {
            (0, _) => Some(0),
            (n, Some(max)) => n.checked_mul(*max as usize),
            (_, None) => None,
        },
        Node::Cap { node, .. } | Node::Atomic(node) => max_len(node),
        Node::Backref { .. } => None,
        Node::Cond { yes, no, .. } => Some(max_len(yes)?.max(max_len(no)?)),
    }
}

/// Whether the node holds nothing whose meaning depends on where it sits in the pattern.
fn plain(node: &Node) -> bool {
    match node {
        Node::Empty | Node::Lit(_) | Node::Class(_) | Node::Bytes(_) | Node::Look(_) => true,
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().all(plain),
        Node::Rep { node, .. } => plain(node),
        _ => false,
    }
}

/// `ab|ac` is `a(?:b|c)`: the regex crate's HIR lifts what every alternative starts with, which
/// leaves a literal alternation after it that the literal strategies can search for. The order
/// of the alternatives, and so which match is leftmost-first, is unchanged.
fn lift_common_prefix(alts: Vec<Node>) -> Node {
    fn split(node: &Node) -> (&Node, Vec<Node>) {
        match node {
            Node::Cat(nodes) => (&nodes[0], nodes[1..].to_vec()),
            other => (other, Vec::new()),
        }
    }
    let rejoin = |rest: Vec<Node>| match rest.len() {
        0 => Node::Empty,
        1 => rest.into_iter().next().unwrap(),
        _ => Node::Cat(rest),
    };
    if alts.len() < 2 || alts.iter().any(|a| matches!(a, Node::Empty)) {
        return Node::Alt(alts);
    }
    let (first, _) = split(&alts[0]);
    if !plain(first)
        || matches!(first, Node::Alt(_) | Node::Cat(_))
        || !alts.iter().all(|a| split(a).0 == first)
    {
        return Node::Alt(alts);
    }
    let head = first.clone();
    let rests: Vec<Node> = alts.iter().map(|a| rejoin(split(a).1)).collect();
    let tail = lift_common_prefix(rests);
    match tail {
        Node::Empty => head,
        Node::Cat(mut nodes) => {
            nodes.insert(0, head);
            Node::Cat(nodes)
        }
        other => Node::Cat(vec![head, other]),
    }
}

/// The simplifications the `regex` crate's HIR makes: `x{0}` is nothing (groups inside included),
/// `x{1}` is `x`, and repeating something that can only match nothing repeats it at most once.
fn simplify(node: Node) -> Node {
    match node {
        Node::Cat(nodes) => {
            let mut out = Vec::with_capacity(nodes.len());
            for node in nodes {
                match simplify(node) {
                    Node::Empty => {}
                    Node::Cat(inner) => out.extend(inner),
                    other => out.push(other),
                }
            }
            match out.len() {
                0 => Node::Empty,
                1 => out.pop().unwrap(),
                _ => Node::Cat(out),
            }
        }
        Node::Alt(nodes) => lift_common_prefix(nodes.into_iter().map(simplify).collect()),
        Node::Rep {
            node,
            mut min,
            mut max,
            greedy,
            possessive,
        } => {
            let sub = simplify(*node);
            if max_len(&sub) == Some(0) {
                min = min.min(1);
                max = Some(max.map_or(1, |n| n.min(1)));
            }
            if min == 0 && max == Some(0) {
                return Node::Empty;
            }
            if min == 1 && max == Some(1) {
                return sub;
            }
            Node::Rep {
                node: Box::new(sub),
                min,
                max,
                greedy,
                possessive,
            }
        }
        Node::Cap { index, node } => Node::Cap {
            index,
            node: Box::new(simplify(*node)),
        },
        Node::Atomic(node) => Node::Atomic(Box::new(simplify(*node))),
        Node::LookAround {
            behind,
            negate,
            width,
            node,
        } => Node::LookAround {
            behind,
            negate,
            width,
            node: Box::new(simplify(*node)),
        },
        Node::Cond { group, yes, no } => Node::Cond {
            group,
            yes: Box::new(simplify(*yes)),
            no: Box::new(simplify(*no)),
        },
        other => other,
    }
}

impl<'a> Parser<'a> {
    fn err(&self, span: Span, message: impl Into<String>) -> ParseError {
        ParseError {
            pattern: self.pattern.to_string(),
            span,
            aux: None,
            message: message.into(),
        }
    }
    fn defer(&self, span: Span, message: &str) {
        let mut slot = self.deferred.borrow_mut();
        if slot.is_none() {
            *slot = Some(self.err(span, message));
        }
    }
    fn err2(&self, span: Span, aux: Span, message: impl Into<String>) -> ParseError {
        ParseError {
            pattern: self.pattern.to_string(),
            span,
            aux: Some(aux),
            message: message.into(),
        }
    }
    fn eof(&self) -> bool {
        self.off >= self.pattern.len()
    }
    fn ch(&self) -> char {
        self.pattern[self.off..].chars().next().unwrap_or('\0')
    }
    fn width(&self) -> usize {
        self.ch().len_utf8()
    }
    /// The span of the current character.
    fn cspan(&self) -> Span {
        (self.off, self.off + self.width())
    }
    fn here(&self) -> Span {
        (self.off, self.off)
    }
    /// Moves past the current character; true if another remains.
    fn bump(&mut self) -> bool {
        if self.eof() {
            return false;
        }
        self.off += self.width();
        !self.eof()
    }
    fn bump_if(&mut self, prefix: &str) -> bool {
        if self.pattern[self.off..].starts_with(prefix) {
            self.off += prefix.len();
            true
        } else {
            false
        }
    }
    fn bump_space(&mut self) {
        if !self.flags.x {
            return;
        }
        while !self.eof() {
            let c = self.ch();
            if is_verbose_space(c) {
                self.bump();
            } else if c == '#' {
                self.bump();
                while !self.eof() {
                    let d = self.ch();
                    self.bump();
                    if d == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }
    fn bump_and_bump_space(&mut self) -> bool {
        if !self.bump() {
            return false;
        }
        self.bump_space();
        !self.eof()
    }
    fn peek(&self) -> Option<char> {
        if self.eof() {
            return None;
        }
        self.pattern[self.off + self.width()..].chars().next()
    }
    fn peek_space(&self) -> Option<char> {
        if !self.flags.x {
            return self.peek();
        }
        if self.eof() {
            return None;
        }
        let mut start = self.off + self.width();
        let mut in_comment = false;
        for (i, c) in self.pattern[start..].char_indices() {
            if is_verbose_space(c) {
                continue;
            } else if !in_comment && c == '#' {
                in_comment = true;
            } else if in_comment && c == '\n' {
                in_comment = false;
            } else {
                start += i;
                break;
            }
        }
        self.pattern[start..].chars().next()
    }

    // ---- alternation, concatenation, groups ----

    fn enter(&mut self, start: usize) {
        self.nest += 1;
        if self.nest > NEST_LIMIT && self.nest_error.is_none() {
            self.nest_error = Some((start, start));
        }
    }
    fn leave(&mut self, start: usize, end: usize) {
        if let Some(span) = &mut self.nest_error {
            if span.0 == start && span.1 == start {
                span.1 = end;
            }
        }
        self.nest -= 1;
    }

    fn parse_alternation(&mut self, in_group: bool) -> Result<Node> {
        let start = self.off;
        let mut alts = vec![self.parse_concat(in_group)?];
        while !self.eof() && self.ch() == '|' {
            self.bump();
            alts.push(self.parse_concat(in_group)?);
        }
        Ok(if alts.len() == 1 {
            alts.pop().unwrap()
        } else {
            let _ = start;
            Node::Alt(alts)
        })
    }

    fn parse_concat(&mut self, in_group: bool) -> Result<Node> {
        let mut items: Vec<Item> = Vec::new();
        loop {
            self.bump_space();
            if self.eof() {
                break;
            }
            match self.ch() {
                '|' => break,
                ')' => {
                    if in_group {
                        break;
                    }
                    return Err(self.err(self.cspan(), "unopened group"));
                }
                '(' => {
                    let item = self.parse_group()?;
                    items.push(item);
                }
                '[' => {
                    let start = self.off;
                    let class = self.parse_bracket()?;
                    let end = self.off;
                    let node = self.class_node(class, (start, end))?;
                    items.push(Item::Node(node));
                }
                '?' | '*' | '+' => {
                    let (min, max) = match self.ch() {
                        '?' => (0, Some(1)),
                        '*' => (0, None),
                        _ => (1, None),
                    };
                    self.repetition(&mut items, min, max, false)?;
                }
                '{' => self.counted_repetition(&mut items)?,
                _ => {
                    let prim = self.parse_primitive()?;
                    let node = self.prim_node(prim)?;
                    items.push(Item::Node(node));
                }
            }
        }
        let mut nodes: Vec<Node> = Vec::new();
        for item in items {
            if let Item::Node(node) = item {
                if !matches!(node, Node::Empty) {
                    nodes.push(node);
                }
            }
        }
        Ok(match nodes.len() {
            0 => Node::Empty,
            1 => nodes.pop().unwrap(),
            _ => Node::Cat(nodes),
        })
    }

    fn take_operand(&mut self, items: &mut Vec<Item>) -> Result<Node> {
        match items.pop() {
            Some(Item::Flags) | None => {
                Err(self.err(self.here(), "repetition operator missing expression"))
            }
            Some(Item::Node(node)) => Ok(node),
        }
    }

    fn repetition(
        &mut self,
        items: &mut Vec<Item>,
        min: u32,
        max: Option<u32>,
        _counted: bool,
    ) -> Result<()> {
        let start = self.off;
        let node = self.take_operand(items)?;
        let mut greedy = true;
        let mut possessive = false;
        if self.bump() {
            if self.ch() == '?' {
                greedy = false;
                self.bump();
            } else if self.ch() == '+' {
                possessive = true;
                self.bump();
            }
        }
        items.push(Item::Node(
            self.make_rep(node, min, max, greedy, possessive, start),
        ));
        Ok(())
    }

    fn make_rep(
        &mut self,
        node: Node,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        possessive: bool,
        _start: usize,
    ) -> Node {
        let greedy = if self.flags.swap { !greedy } else { greedy };
        if possessive {
            self.irregular = true;
        }
        Node::Rep {
            node: Box::new(node),
            min,
            max,
            greedy: greedy || possessive,
            possessive,
        }
    }

    fn parse_decimal(&mut self) -> std::result::Result<u32, (Span, bool)> {
        while !self.eof() && self.ch().is_whitespace() {
            self.bump();
        }
        let start = self.off;
        let mut digits = String::new();
        while !self.eof() && self.ch().is_ascii_digit() {
            digits.push(self.ch());
            self.bump_and_bump_space();
        }
        let span = (start, self.off);
        while !self.eof() && self.ch().is_whitespace() {
            self.bump_and_bump_space();
        }
        if digits.is_empty() {
            return Err((span, true));
        }
        digits.parse::<u32>().map_err(|_| (span, false))
    }

    fn counted_repetition(&mut self, items: &mut Vec<Item>) -> Result<()> {
        let start = self.off;
        let node = self.take_operand(items)?;
        let unclosed = |p: &Self, from: usize| p.err((from, p.off), "unclosed counted repetition");
        if !self.bump_and_bump_space() {
            return Err(unclosed(self, start));
        }
        let first = self.parse_decimal();
        if self.eof() {
            return Err(unclosed(self, start));
        }
        let decimal_err = |p: &Self, e: (Span, bool)| {
            if e.1 {
                p.err(e.0, "repetition quantifier expects a valid decimal")
            } else {
                p.err(e.0, "decimal literal invalid")
            }
        };
        let (min, max): (u32, Option<u32>) = if self.ch() == ',' {
            if !self.bump_and_bump_space() {
                return Err(unclosed(self, start));
            }
            if self.ch() != '}' {
                let min = first.map_err(|e| decimal_err(self, e))?;
                let max = self.parse_decimal().map_err(|e| decimal_err(self, e))?;
                (min, Some(max))
            } else {
                (first.map_err(|e| decimal_err(self, e))?, None)
            }
        } else {
            let n = first.map_err(|e| decimal_err(self, e))?;
            (n, Some(n))
        };
        if self.eof() || self.ch() != '}' {
            return Err(unclosed(self, start));
        }
        let mut greedy = true;
        let mut possessive = false;
        if self.bump_and_bump_space() {
            if self.ch() == '?' {
                greedy = false;
                self.bump();
            } else if self.ch() == '+' {
                possessive = true;
                self.bump();
            }
        }
        if let Some(max) = max {
            if min > max {
                return Err(self.err(
                    (start, self.off),
                    "invalid repetition count range, the start must be <= the end",
                ));
            }
        }
        items.push(Item::Node(
            self.make_rep(node, min, max, greedy, possessive, start),
        ));
        Ok(())
    }

    fn next_group(&mut self, span: Span) -> Result<u32> {
        let index = self.groups;
        self.groups = self.groups.checked_add(1).ok_or_else(|| {
            self.err(
                span,
                "exceeded the maximum number of capturing groups (4294967295)",
            )
        })?;
        self.names.push(None);
        Ok(index)
    }

    fn parse_capture_name(&mut self, index: u32) -> Result<()> {
        if self.eof() {
            return Err(self.err(self.here(), "unclosed capture group name"));
        }
        let start = self.off;
        loop {
            if self.ch() == '>' {
                break;
            }
            if !is_capture_char(self.ch(), self.off == start) {
                return Err(self.err(self.cspan(), "invalid capture group character"));
            }
            if !self.bump() {
                break;
            }
        }
        let end = self.off;
        if self.eof() {
            return Err(self.err(self.here(), "unclosed capture group name"));
        }
        self.bump();
        let name = &self.pattern[start..end];
        if name.is_empty() {
            return Err(self.err((start, start), "empty capture group name"));
        }
        if let Some(original) = self.name_spans.get(name) {
            return Err(self.err2((start, end), *original, "duplicate capture group name"));
        }
        self.name_spans.insert(name.to_string(), (start, end));
        self.names[index as usize] = Some(name.to_string());
        Ok(())
    }

    fn group_index(&self, name: &str) -> Option<u32> {
        self.names
            .iter()
            .position(|n| n.as_deref() == Some(name))
            .map(|i| i as u32)
    }

    fn parse_group(&mut self) -> Result<Item> {
        let open = self.cspan();
        self.bump();
        self.bump_space();
        let inner_start = self.here();
        let saved = self.flags;
        // Python-only constructs first.
        let kinds: [(&str, bool, bool); 4] = [
            ("?=", false, false),
            ("?!", false, true),
            ("?<=", true, false),
            ("?<!", true, true),
        ];
        for (prefix, behind, negate_la) in kinds {
            if self.bump_if(prefix) {
                self.irregular = true;
                let body = self.group_body(open)?;
                let width = if behind {
                    fixed_width(&body).ok_or_else(|| {
                        self.err(
                            (open.0, self.off),
                            "look-behind requires fixed-width pattern",
                        )
                    })?
                } else {
                    0
                };
                self.flags = saved;
                return Ok(Item::Node(Node::LookAround {
                    behind,
                    negate: negate_la,
                    width,
                    node: Box::new(body),
                }));
            }
        }
        if self.bump_if("?>") {
            self.irregular = true;
            let body = self.group_body(open)?;
            self.flags = saved;
            return Ok(Item::Node(Node::Atomic(Box::new(body))));
        }
        if self.bump_if("?#") {
            while !self.eof() && self.ch() != ')' {
                self.bump();
            }
            if self.eof() {
                return Err(self.err(open, "unclosed group"));
            }
            self.bump();
            return Ok(Item::Flags);
        }
        if self.bump_if("?P=") {
            let start = self.off;
            while !self.eof() && self.ch() != ')' {
                self.bump();
            }
            if self.eof() {
                return Err(self.err(open, "unclosed group"));
            }
            let name = self.pattern[start..self.off].to_string();
            let span = (open.0, self.off + 1);
            self.bump();
            let group = self.group_index(&name).ok_or_else(|| {
                self.err(
                    (start, start + name.len()),
                    format!("unknown group name '{name}'"),
                )
            })?;
            if self.open.contains(&group) {
                return Err(self.err(span, "cannot refer to an open group"));
            }
            self.irregular = true;
            return Ok(Item::Node(Node::Backref {
                group,
                fold: self.flags.i,
            }));
        }
        if self.bump_if("?(") {
            return self.parse_conditional(open, saved);
        }
        let mut starts_with_p = true;
        if self.bump_if("?P<") || {
            starts_with_p = false;
            self.bump_if("?<")
        } {
            let _ = starts_with_p;
            let index = self.next_group(open)?;
            self.parse_capture_name(index)?;
            self.open.push(index);
            let body = self.group_body(open)?;
            self.open.pop();
            self.flags = saved;
            return Ok(Item::Node(Node::Cap {
                index,
                node: Box::new(body),
            }));
        }
        if self.bump_if("?") {
            if self.eof() {
                return Err(self.err(open, "unclosed group"));
            }
            let (new_flags, end_char) = self.parse_flags()?;
            let ch = end_char;
            self.bump();
            if ch == ')' {
                if new_flags.1 == 0 {
                    return Err(self.err(
                        (inner_start.0, inner_start.1),
                        "repetition operator missing expression",
                    ));
                }
                self.flags = new_flags.0;
                return Ok(Item::Flags);
            }
            self.flags = new_flags.0;
            let body = self.group_body(open)?;
            self.flags = saved;
            return Ok(Item::Node(body));
        }
        let index = self.next_group(open)?;
        self.open.push(index);
        let body = self.group_body(open)?;
        self.open.pop();
        self.flags = saved;
        Ok(Item::Node(Node::Cap {
            index,
            node: Box::new(body),
        }))
    }

    /// Parses up to the closing `)` of a group, consuming it.
    fn group_body(&mut self, open: Span) -> Result<Node> {
        self.enter(open.0);
        let body = self.parse_alternation(true)?;
        if self.eof() {
            return Err(self.err(open, "unclosed group"));
        }
        self.bump();
        self.leave(open.0, self.off);
        Ok(body)
    }

    fn parse_conditional(&mut self, open: Span, saved: Flags) -> Result<Item> {
        let start = self.off;
        while !self.eof() && self.ch() != ')' {
            self.bump();
        }
        if self.eof() {
            return Err(self.err(open, "unclosed group"));
        }
        let reference = self.pattern[start..self.off].to_string();
        let ref_span = (start, self.off);
        self.bump();
        let group = if let Some(n) = reference
            .chars()
            .all(|c| c.is_ascii_digit())
            .then(|| reference.parse::<u32>().ok())
            .flatten()
        {
            if n == 0 || n >= self.groups {
                return Err(self.err(ref_span, format!("invalid group reference {n}")));
            }
            n
        } else {
            self.group_index(&reference)
                .ok_or_else(|| self.err(ref_span, format!("unknown group name '{reference}'")))?
        };
        if self.open.contains(&group) {
            return Err(self.err(ref_span, "cannot refer to an open group"));
        }
        self.enter(open.0);
        let yes = self.parse_concat(true)?;
        let no = if !self.eof() && self.ch() == '|' {
            self.bump();
            let no = self.parse_concat(true)?;
            if !self.eof() && self.ch() == '|' {
                return Err(self.err(
                    (open.0, self.off + 1),
                    "conditional backref with more than two branches",
                ));
            }
            no
        } else {
            Node::Empty
        };
        if self.eof() {
            return Err(self.err(open, "unclosed group"));
        }
        self.bump();
        self.leave(open.0, self.off);
        self.flags = saved;
        self.irregular = true;
        Ok(Item::Node(Node::Cond {
            group,
            yes: Box::new(yes),
            no: Box::new(no),
        }))
    }

    /// Reads inline flags up to `:` or `)`; returns the new flags and how many items were read.
    fn parse_flags(&mut self) -> Result<((Flags, usize), char)> {
        let mut flags = self.flags;
        let mut negated = false;
        let mut last_negation: Option<Span> = None;
        let mut seen: Vec<(char, Span)> = Vec::new();
        let mut items = 0;
        let mut neg_span: Option<Span> = None;
        let mut u_on = false;
        while !self.eof() && self.ch() != ':' && self.ch() != ')' {
            if self.ch() == '-' {
                last_negation = Some(self.cspan());
                if negated {
                    return Err(self.err2(
                        self.cspan(),
                        neg_span.unwrap(),
                        "flag negation operator repeated",
                    ));
                }
                negated = true;
                neg_span = Some(self.cspan());
                items += 1;
            } else {
                last_negation = None;
                let c = self.ch();
                if !matches!(c, 'i' | 'm' | 's' | 'U' | 'u' | 'R' | 'x' | 'a') {
                    return Err(self.err(self.cspan(), "unrecognized flag"));
                }
                // A flag repeated on the same side of `-`, or on both, is a duplicate.
                if let Some((_, original)) = seen.iter().find(|(f, _)| *f == c) {
                    return Err(self.err2(self.cspan(), *original, "duplicate flag"));
                }
                seen.push((c, self.cspan()));
                items += 1;
                let on = !negated;
                if c == 'a' && !on {
                    return Err(self.err(
                        self.cspan(),
                        "bad inline flags: cannot turn off flag 'a' (ASCII)",
                    ));
                }
                if c == 'u' && on {
                    u_on = true;
                }
                match c {
                    'i' => flags.i = on,
                    'm' => flags.m = on,
                    's' => flags.s = on,
                    'U' => flags.swap = on,
                    'u' => flags.unicode = on,
                    'R' => flags.crlf = on,
                    'x' => flags.x = on,
                    _ => flags.ascii = on,
                }
            }
            if !self.bump() {
                return Err(self.err(self.here(), "expected flag but got end of regex"));
            }
        }
        if self.eof() {
            return Err(self.err(self.here(), "expected flag but got end of regex"));
        }
        if let Some(span) = last_negation {
            return Err(self.err(span, "dangling flag negation operator"));
        }
        if flags.ascii && u_on {
            return Err(self.err(
                self.cspan(),
                "bad inline flags: flags 'a' (ASCII) and 'u' (Unicode) are incompatible",
            ));
        }
        Ok(((flags, items), self.ch()))
    }

    // ---- primitives ----

    fn parse_primitive(&mut self) -> Result<Prim> {
        match self.ch() {
            '\\' => self.parse_escape(false),
            '.' => {
                let span = self.cspan();
                self.bump();
                Ok(Prim::Dot(span))
            }
            '^' => {
                let span = self.cspan();
                self.bump();
                let look = if self.flags.m {
                    if self.flags.crlf {
                        Look::StartCRLF
                    } else {
                        Look::StartLF
                    }
                } else {
                    Look::Start
                };
                Ok(Prim::Look(look, span))
            }
            '$' => {
                let span = self.cspan();
                self.bump();
                let look = if self.flags.m {
                    if self.flags.crlf {
                        Look::EndCRLF
                    } else {
                        Look::EndLF
                    }
                } else {
                    Look::End
                };
                Ok(Prim::Look(look, span))
            }
            c => {
                let span = self.cspan();
                self.bump();
                Ok(Prim::Lit {
                    c,
                    kind: LitKind::Verbatim,
                    span,
                })
            }
        }
    }

    fn parse_hex_digits(&mut self, n: usize, kind: LitKind) -> Result<Prim> {
        let start = self.off;
        let mut hex = String::new();
        for i in 0..n {
            if i > 0 && !self.bump_and_bump_space() {
                return Err(self.err(
                    self.here(),
                    "incomplete escape sequence, reached end of pattern prematurely",
                ));
            }
            if !self.ch().is_ascii_hexdigit() {
                return Err(self.err(self.cspan(), "invalid hexadecimal digit"));
            }
            hex.push(self.ch());
        }
        self.bump_and_bump_space();
        let span = (start, self.off);
        match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
            None => Err(self.err(span, "hexadecimal literal is not a Unicode scalar value")),
            Some(c) => Ok(Prim::Lit { c, kind, span }),
        }
    }

    fn parse_hex_brace(&mut self) -> Result<Prim> {
        let brace = self.off;
        let start = self.off + 1;
        let mut hex = String::new();
        while self.bump_and_bump_space() && self.ch() != '}' {
            if !self.ch().is_ascii_hexdigit() {
                return Err(self.err(self.cspan(), "invalid hexadecimal digit"));
            }
            hex.push(self.ch());
        }
        if self.eof() {
            return Err(self.err(
                (brace, self.off),
                "incomplete escape sequence, reached end of pattern prematurely",
            ));
        }
        let end = self.off;
        self.bump_and_bump_space();
        if hex.is_empty() {
            return Err(self.err((brace, self.off), "hexadecimal literal empty"));
        }
        match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
            None => Err(self.err(
                (start, end),
                "hexadecimal literal is not a Unicode scalar value",
            )),
            Some(c) => Ok(Prim::Lit {
                c,
                kind: LitKind::Other,
                span: (start, self.off),
            }),
        }
    }

    fn parse_unicode_class(&mut self, start: usize) -> Result<Prim> {
        let negated = self.ch() == 'P';
        if !self.bump_and_bump_space() {
            return Err(self.err(
                self.here(),
                "incomplete escape sequence, reached end of pattern prematurely",
            ));
        }
        let query_text: String;
        let query_start;
        let one_letter: Option<char>;
        if self.ch() == '{' {
            query_start = self.off + 1;
            let mut text = String::new();
            while self.bump_and_bump_space() && self.ch() != '}' {
                text.push(self.ch());
            }
            if self.eof() {
                return Err(self.err(
                    self.here(),
                    "incomplete escape sequence, reached end of pattern prematurely",
                ));
            }
            self.bump();
            query_text = text;
            one_letter = None;
        } else {
            query_start = self.off;
            let c = self.ch();
            if c == '\\' {
                return Err(self.err(self.cspan(), "invalid Unicode character class"));
            }
            self.bump_and_bump_space();
            query_text = String::new();
            one_letter = Some(c);
        }
        let span = (start, self.off);
        let _ = query_start;
        if !self.flags.unicode {
            self.defer(span, "Unicode not allowed here");
            return Ok(Prim::Unicode {
                negated: false,
                span,
                class: std::sync::Arc::new(Ranges::new()),
                inverse: false,
            });
        }
        let (neg_op, result) = if let Some(c) = one_letter {
            (false, classes::property_class(&Query::OneLetter(c)))
        } else if let Some(i) = query_text.find("!=") {
            (
                true,
                classes::property_class(&Query::ByValue {
                    name: &query_text[..i],
                    value: &query_text[i + 2..],
                }),
            )
        } else if let Some(i) = query_text.find(':') {
            (
                false,
                classes::property_class(&Query::ByValue {
                    name: &query_text[..i],
                    value: &query_text[i + 1..],
                }),
            )
        } else if let Some(i) = query_text.find('=') {
            (
                false,
                classes::property_class(&Query::ByValue {
                    name: &query_text[..i],
                    value: &query_text[i + 1..],
                }),
            )
        } else {
            (false, classes::property_class(&Query::Binary(&query_text)))
        };
        match result {
            Ok(class) => Ok(Prim::Unicode {
                negated,
                span,
                class,
                inverse: neg_op,
            }),
            Err(error) => {
                self.defer(
                    span,
                    if error == PropertyError::NotFound {
                        "Unicode property not found"
                    } else {
                        "Unicode property value not found"
                    },
                );
                Ok(Prim::Unicode {
                    negated: false,
                    span,
                    class: std::sync::Arc::new(Ranges::new()),
                    inverse: false,
                })
            }
        }
    }

    fn parse_escape(&mut self, in_class: bool) -> Result<Prim> {
        let start = self.off;
        if !self.bump() {
            return Err(self.err(
                (start, self.off),
                "incomplete escape sequence, reached end of pattern prematurely",
            ));
        }
        let c = self.ch();
        match c {
            '0' => {
                // Python octal escape: \0 and up to two more octal digits.
                let mut value = 0u32;
                let mut count = 0;
                while !self.eof() && count < 3 && ('0'..='7').contains(&self.ch()) {
                    value = value * 8 + self.ch().to_digit(8).unwrap();
                    self.bump();
                    count += 1;
                }
                return Ok(Prim::Lit {
                    c: char::from_u32(value).unwrap(),
                    kind: LitKind::Other,
                    span: (start, self.off),
                });
            }
            '1'..='9' => {
                if in_class {
                    // Python: an octal escape of up to three digits (\1 to \377).
                    if !('1'..='7').contains(&c) {
                        return Err(
                            self.err((start, self.off + 1), "backreferences are not supported")
                        );
                    }
                    let mut value = 0u32;
                    let mut count = 0;
                    while !self.eof() && count < 3 && ('0'..='7').contains(&self.ch()) {
                        value = value * 8 + self.ch().to_digit(8).unwrap();
                        self.bump();
                        count += 1;
                    }
                    if value > 0o377 {
                        return Err(self.err(
                            (start, self.off),
                            "octal escape value outside of range 0-0o377",
                        ));
                    }
                    return Ok(Prim::Lit {
                        c: char::from_u32(value).unwrap(),
                        kind: LitKind::Other,
                        span: (start, self.off),
                    });
                }
                let mut digits = String::new();
                digits.push(c);
                self.bump();
                if !self.eof() && self.ch().is_ascii_digit() {
                    digits.push(self.ch());
                    let octal = |d: char| ('0'..='7').contains(&d);
                    let chars: Vec<char> = digits.chars().collect();
                    self.bump();
                    if octal(chars[0]) && octal(chars[1]) && !self.eof() && octal(self.ch()) {
                        digits.push(self.ch());
                        self.bump();
                        let value = u32::from_str_radix(&digits, 8).unwrap();
                        if value > 0o377 {
                            return Err(self.err(
                                (start, self.off),
                                "octal escape value outside of range 0-0o377",
                            ));
                        }
                        return Ok(Prim::Lit {
                            c: char::from_u32(value).unwrap(),
                            kind: LitKind::Other,
                            span: (start, self.off),
                        });
                    }
                }
                let span = (start, self.off);
                let group: u32 = digits.parse().unwrap_or(u32::MAX);
                if group >= self.groups {
                    return Err(self.err(span, format!("invalid group reference {group}")));
                }
                if self.open.contains(&group) {
                    return Err(self.err(span, "cannot refer to an open group"));
                }
                self.irregular = true;
                // Carried to `prim_node` as a marker: the group in `span.0`, the fold flag in `span.1`.
                return Ok(Prim::Perl {
                    kind: 'g',
                    negated: false,
                    span: (group as usize, usize::from(self.flags.i)),
                });
            }
            'x' | 'u' | 'U' => {
                let (digits, kind) = match c {
                    'x' => (2, LitKind::HexByte),
                    'u' => (4, LitKind::Other),
                    _ => (8, LitKind::Other),
                };
                if !self.bump_and_bump_space() {
                    return Err(self.err(
                        self.here(),
                        "incomplete escape sequence, reached end of pattern prematurely",
                    ));
                }
                let mut prim = if self.ch() == '{' {
                    self.parse_hex_brace()?
                } else {
                    self.parse_hex_digits(digits, kind)?
                };
                if let Prim::Lit { span, .. } = &mut prim {
                    span.0 = start;
                }
                return Ok(prim);
            }
            'p' | 'P' => return self.parse_unicode_class(start),
            'd' | 's' | 'w' | 'D' | 'S' | 'W' => {
                self.bump();
                return Ok(Prim::Perl {
                    kind: c.to_ascii_lowercase(),
                    negated: c.is_ascii_uppercase(),
                    span: (start, self.off),
                });
            }
            _ => {}
        }
        self.bump();
        let span = (start, self.off);
        if is_meta(c) || is_escapeable(c) {
            return Ok(Prim::Lit {
                c,
                kind: LitKind::Other,
                span,
            });
        }
        let special = |c: char| {
            Ok(Prim::Lit {
                c,
                kind: LitKind::Other,
                span,
            })
        };
        match c {
            'a' => special('\x07'),
            'f' => special('\x0C'),
            't' => special('\t'),
            'n' => special('\n'),
            'r' => special('\r'),
            'v' => special('\x0B'),
            'A' => Ok(Prim::Look(Look::Start, span)),
            'z' | 'Z' => Ok(Prim::Look(Look::End, span)),
            'b' if in_class => special('\x08'),
            'b' => {
                let ascii = !self.flags.unicode || self.flags.ascii;
                let mut look = if ascii {
                    Look::WordAscii
                } else {
                    Look::WordUnicode
                };
                let mut end = self.off;
                if !self.eof() && self.ch() == '{' {
                    if let Some(special_look) = self.special_word_boundary(start)? {
                        look = special_look;
                        end = self.off;
                    }
                }
                Ok(Prim::Look(look, (start, end)))
            }
            'B' => Ok(Prim::Look(
                if !self.flags.unicode || self.flags.ascii {
                    Look::NotWordAscii
                } else {
                    Look::NotWordUnicode
                },
                span,
            )),
            '<' => Ok(Prim::Look(
                if !self.flags.unicode || self.flags.ascii {
                    Look::WordStartAscii
                } else {
                    Look::WordStartUnicode
                },
                span,
            )),
            '>' => Ok(Prim::Look(
                if !self.flags.unicode || self.flags.ascii {
                    Look::WordEndAscii
                } else {
                    Look::WordEndUnicode
                },
                span,
            )),
            _ => Err(self.err(span, "unrecognized escape sequence")),
        }
    }

    fn special_word_boundary(&mut self, wb_start: usize) -> Result<Option<Look>> {
        let start = self.off;
        let valid = |c: char| c.is_ascii_alphabetic() || c == '-';
        if !self.bump_and_bump_space() {
            return Err(self.err((wb_start, self.off), "found either the beginning of a special word boundary or a bounded repetition on a \\b with an opening brace, but no closing brace"));
        }
        let start_contents = self.off;
        if !valid(self.ch()) {
            self.off = start;
            return Ok(None);
        }
        let mut name = String::new();
        while !self.eof() && valid(self.ch()) {
            name.push(self.ch());
            self.bump_and_bump_space();
        }
        if self.eof() || self.ch() != '}' {
            return Err(self.err((start, self.off), "special word boundary assertion is either unclosed or contains an invalid character"));
        }
        let end = self.off;
        self.bump();
        let ascii = !self.flags.unicode || self.flags.ascii;
        Ok(Some(match (name.as_str(), ascii) {
            ("start", true) => Look::WordStartAscii,
            ("start", false) => Look::WordStartUnicode,
            ("end", true) => Look::WordEndAscii,
            ("end", false) => Look::WordEndUnicode,
            ("start-half", true) => Look::WordStartHalfAscii,
            ("start-half", false) => Look::WordStartHalfUnicode,
            ("end-half", true) => Look::WordEndHalfAscii,
            ("end-half", false) => Look::WordEndHalfUnicode,
            _ => {
                return Err(self.err((start_contents, end), "unrecognized special word boundary assertion, valid choices are: start, end, start-half or end-half"))
            }
        }))
    }

    // ---- turning primitives into nodes ----

    fn perl_ranges(&self, kind: char, negated: bool, span: Span) -> Result<Ranges> {
        let unicode_sets = self.flags.unicode && !self.flags.ascii;
        let base: Ranges = if unicode_sets {
            match kind {
                'd' => (*classes::perl_digit()).clone(),
                's' => (*classes::perl_space()).clone(),
                _ => (*classes::perl_word()).clone(),
            }
        } else {
            match kind {
                'd' => ASCII_DIGIT.to_vec(),
                's' => ASCII_SPACE.to_vec(),
                _ => ASCII_WORD.to_vec(),
            }
        };
        if !negated {
            return Ok(base);
        }
        if self.flags.unicode {
            Ok(negate(&base, 0x10FFFF))
        } else {
            let _ = span;
            Ok(negate(&base, 0xFF))
        }
    }

    fn fold(&self, ranges: &Ranges) -> Ranges {
        if self.flags.unicode && !self.flags.ascii {
            case_fold(ranges)
        } else {
            case_fold_ascii(ranges)
        }
    }

    /// A finished class as a node; in byte mode the class must stay within ASCII.
    fn class_node(&self, ranges: Ranges, span: Span) -> Result<Node> {
        if !self.flags.unicode && self.flags.bytes {
            return Ok(Node::Bytes(ranges));
        }
        if !self.flags.unicode && ranges.last().is_some_and(|r| r.1 >= 0x80) {
            self.defer(span, "pattern can match invalid UTF-8");
            return Ok(Node::Class(Ranges::new()));
        }
        Ok(Node::Class(ranges))
    }

    fn prim_node(&mut self, prim: Prim) -> Result<Node> {
        match prim {
            Prim::Look(look, _) => Ok(Node::Look(look)),
            Prim::Dot(span) => {
                if !self.flags.unicode && self.flags.bytes {
                    let mut hole: Ranges = Vec::new();
                    if !self.flags.s {
                        hole.push((0x0A, 0x0A));
                        if self.flags.crlf {
                            hole.push((0x0D, 0x0D));
                        }
                    }
                    let all: Ranges = vec![(0, 0xFF)];
                    let class = if hole.is_empty() {
                        all
                    } else {
                        difference(&all, &normalize(hole))
                    };
                    return Ok(Node::Bytes(class));
                }
                if !self.flags.unicode {
                    self.defer(span, "pattern can match invalid UTF-8");
                    return Ok(Node::Class(Ranges::new()));
                }
                let mut hole: Ranges = Vec::new();
                if !self.flags.s {
                    hole.push((0x0A, 0x0A));
                    if self.flags.crlf {
                        hole.push((0x0D, 0x0D));
                    }
                }
                let all: Ranges = vec![(0, 0xD7FF), (0xE000, 0x10FFFF)];
                let class = if hole.is_empty() {
                    all
                } else {
                    difference(&all, &normalize(hole))
                };
                Ok(Node::Class(class))
            }
            Prim::Perl {
                kind: 'g', span, ..
            } => {
                // A numbered backreference parsed by `parse_escape`.
                Ok(Node::Backref {
                    group: span.0 as u32,
                    fold: span.1 != 0,
                })
            }
            Prim::Perl {
                kind,
                negated,
                span,
            } => {
                let ranges = self.perl_ranges(kind, negated, span)?;
                self.class_node(ranges, span)
            }
            Prim::Unicode {
                negated,
                span,
                class,
                inverse,
            } => {
                let mut ranges = (*class).clone();
                if self.flags.i {
                    ranges = self.fold(&ranges);
                }
                if negated != inverse {
                    ranges = negate(&ranges, 0x10FFFF);
                }
                let _ = span;
                Ok(Node::Class(ranges))
            }
            Prim::Lit { c, kind, span } => self.literal_node(c, kind, span),
        }
    }

    fn literal_node(&self, c: char, kind: LitKind, span: Span) -> Result<Node> {
        if !self.flags.unicode && kind == LitKind::HexByte && (c as u32) > 0x7F {
            if self.flags.bytes {
                return Ok(Node::Bytes(vec![(c as u32, c as u32)]));
            }
            self.defer(span, "pattern can match invalid UTF-8");
            return Ok(Node::Lit(c));
        }
        if self.flags.i {
            if self.flags.unicode && !self.flags.ascii {
                if let Some(orbit) = orbit(c) {
                    return Ok(Node::Class(normalize(
                        orbit.iter().map(|&o| (o, o)).collect(),
                    )));
                }
            } else if c.is_ascii_alphabetic() {
                let (a, b) = (c.to_ascii_lowercase() as u32, c.to_ascii_uppercase() as u32);
                return Ok(Node::Class(normalize(vec![(a, a), (b, b)])));
            }
        }
        Ok(Node::Lit(c))
    }

    // ---- bracketed classes ----

    fn class_literal(&self, prim: &Prim) -> Result<Option<u32>> {
        match prim {
            Prim::Lit { c, kind, span } => {
                if self.flags.unicode || *kind == LitKind::HexByte || c.is_ascii() {
                    Ok(Some(*c as u32))
                } else {
                    self.defer(*span, "Unicode not allowed here");
                    Ok(Some(0))
                }
            }
            _ => Ok(None),
        }
    }

    fn parse_set_item(&mut self) -> Result<Prim> {
        if self.ch() == '\\' {
            self.parse_escape(true)
        } else {
            let span = self.cspan();
            let c = self.ch();
            self.bump();
            Ok(Prim::Lit {
                c,
                kind: LitKind::Verbatim,
                span,
            })
        }
    }

    fn ascii_class(&mut self) -> Option<Ranges> {
        let start = self.off;
        let fail = |p: &mut Self| {
            p.off = start;
            None
        };
        if !self.bump() || self.ch() != ':' {
            return fail(self);
        }
        if !self.bump() {
            return fail(self);
        }
        let mut negated = false;
        if self.ch() == '^' {
            negated = true;
            if !self.bump() {
                return fail(self);
            }
        }
        let name_start = self.off;
        while self.ch() != ':' && self.bump() {}
        if self.eof() {
            return fail(self);
        }
        let name = self.pattern[name_start..self.off].to_string();
        if !self.bump_if(":]") {
            return fail(self);
        }
        let ranges: Ranges = match name.as_str() {
            "alnum" => vec![(48, 57), (65, 90), (97, 122)],
            "alpha" => vec![(65, 90), (97, 122)],
            "ascii" => vec![(0, 127)],
            "blank" => vec![(9, 9), (32, 32)],
            "cntrl" => vec![(0, 31), (127, 127)],
            "digit" => vec![(48, 57)],
            "graph" => vec![(33, 126)],
            "lower" => vec![(97, 122)],
            "print" => vec![(32, 126)],
            "punct" => vec![(33, 47), (58, 64), (91, 96), (123, 126)],
            "space" => vec![(9, 13), (32, 32)],
            "upper" => vec![(65, 90)],
            "word" => vec![(48, 57), (65, 90), (95, 95), (97, 122)],
            "xdigit" => vec![(48, 57), (65, 70), (97, 102)],
            _ => return fail(self),
        };
        Some(if negated {
            negate(&ranges, if self.flags.unicode { 0x10FFFF } else { 0xFF })
        } else {
            ranges
        })
    }

    fn parse_bracket(&mut self) -> Result<Ranges> {
        let start = self.off;
        let unclosed = |p: &Self, span: Span| p.err(span, "unclosed character class");
        if !self.bump_and_bump_space() {
            return Err(unclosed(self, (start, self.off)));
        }
        let mut negated = false;
        if self.ch() == '^' {
            if !self.bump_and_bump_space() {
                return Err(unclosed(self, (start, self.off)));
            }
            negated = true;
        }
        let mut operand: Ranges = Vec::new();
        let mut has_items = false;
        while self.ch() == '-' {
            operand.push((b'-' as u32, b'-' as u32));
            has_items = true;
            if !self.bump_and_bump_space() {
                return Err(unclosed(self, (start, start)));
            }
        }
        if !has_items && self.ch() == ']' {
            operand.push((b']' as u32, b']' as u32));
            if !self.bump_and_bump_space() {
                return Err(unclosed(self, (start, self.off)));
            }
        }
        let open_span = (start, self.off);
        self.open_classes.push(open_span);
        self.enter(start);
        let mut lhs: Option<(Ranges, u8)> = None; // accumulated result and pending op kind
        let apply = |p: &Self, lhs_val: Ranges, op: u8, rhs: Ranges| -> Ranges {
            let (a, b) = if p.flags.i {
                (p.fold(&lhs_val), p.fold(&rhs))
            } else {
                (lhs_val, rhs)
            };
            match op {
                0 => intersect(&a, &b),
                1 => difference(&a, &b),
                _ => symmetric_difference(&a, &b),
            }
        };
        let result;
        loop {
            self.bump_space();
            if self.eof() {
                return Err(unclosed(
                    self,
                    *self.open_classes.last().unwrap_or(&open_span),
                ));
            }
            match self.ch() {
                '[' => {
                    let item_start = self.off;
                    if let Some(cls) = self.ascii_class() {
                        if !self.flags.unicode
                            && !self.flags.bytes
                            && cls.last().is_some_and(|r| r.1 >= 0x80)
                        {
                            self.defer((item_start, self.off), "pattern can match invalid UTF-8");
                            continue;
                        }
                        operand = union(&operand, &normalize(cls));
                        continue;
                    }
                    let nested = self.parse_bracket()?;
                    operand = union(&operand, &nested);
                }
                ']' => {
                    let operand_n = normalize(std::mem::take(&mut operand));
                    result = match lhs.take() {
                        Some((l, op)) => apply(self, l, op, operand_n),
                        None => operand_n,
                    };
                    self.bump();
                    break;
                }
                '&' if self.peek() == Some('&') => {
                    self.bump_if("&&");
                    let operand_n = normalize(std::mem::take(&mut operand));
                    lhs = Some((
                        match lhs.take() {
                            Some((l, op)) => apply(self, l, op, operand_n),
                            None => operand_n,
                        },
                        0,
                    ));
                }
                '-' if self.peek() == Some('-') => {
                    self.bump_if("--");
                    let operand_n = normalize(std::mem::take(&mut operand));
                    lhs = Some((
                        match lhs.take() {
                            Some((l, op)) => apply(self, l, op, operand_n),
                            None => operand_n,
                        },
                        1,
                    ));
                }
                '~' if self.peek() == Some('~') => {
                    self.bump_if("~~");
                    let operand_n = normalize(std::mem::take(&mut operand));
                    lhs = Some((
                        match lhs.take() {
                            Some((l, op)) => apply(self, l, op, operand_n),
                            None => operand_n,
                        },
                        2,
                    ));
                }
                _ => {
                    let item = self.parse_set_range()?;
                    operand.extend(item);
                }
            }
        }
        // Fold and negate this bracket as a whole.
        let mut class = result;
        if self.flags.unicode {
            if self.flags.i {
                class = self.fold(&class);
            }
            if negated {
                class = negate(&class, 0x10FFFF);
            }
        } else {
            if self.flags.i {
                class = case_fold_ascii(&class);
            }
            if negated {
                class = negate(&class, 0xFF);
            }
            if !self.flags.bytes && class.last().is_some_and(|r| r.1 >= 0x80) {
                self.defer((start, self.off), "pattern can match invalid UTF-8");
                class = Ranges::new();
            }
        }
        self.open_classes.pop();
        self.leave(start, self.off);
        Ok(class)
    }

    fn parse_set_range(&mut self) -> Result<Ranges> {
        let prim1 = self.parse_set_item()?;
        self.bump_space();
        let unclosed = |p: &Self| {
            p.err(
                *p.open_classes.last().unwrap_or(&(p.off, p.off)),
                "unclosed character class",
            )
        };
        if self.eof() {
            return Err(unclosed(self));
        }
        if self.ch() != '-' || self.peek_space() == Some(']') || self.peek_space() == Some('-') {
            return self.class_item_ranges(prim1);
        }
        if !self.bump_and_bump_space() {
            return Err(unclosed(self));
        }
        let prim2 = self.parse_set_item()?;
        let span = (prim1.span().0, prim2.span().1);
        let lo = self.class_literal(&prim1)?;
        let hi = self.class_literal(&prim2)?;
        let (Some(lo), Some(hi)) = (lo, hi) else {
            let bad = if lo.is_none() {
                prim1.span()
            } else {
                prim2.span()
            };
            return Err(self.err(bad, "invalid range boundary, must be a literal"));
        };
        if lo > hi {
            return Err(self.err(
                span,
                "invalid character class range, the start must be <= the end",
            ));
        }
        Ok(vec![(lo, hi)])
    }

    fn class_item_ranges(&mut self, prim: Prim) -> Result<Ranges> {
        match prim {
            Prim::Lit { .. } => {
                let c = self.class_literal(&prim)?.unwrap();
                Ok(vec![(c, c)])
            }
            Prim::Perl {
                kind,
                negated,
                span,
            } => self.perl_ranges(kind, negated, span),
            Prim::Unicode {
                negated,
                class,
                inverse,
                ..
            } => {
                let mut ranges = (*class).clone();
                if self.flags.i {
                    ranges = self.fold(&ranges);
                }
                if negated != inverse {
                    ranges = negate(&ranges, 0x10FFFF);
                }
                Ok(ranges)
            }
            other => Err(self.err(
                other.span(),
                "invalid escape sequence found in character class",
            )),
        }
    }
}

/// The width in characters of everything the node can match, when it is one fixed number.
pub fn fixed_width(node: &Node) -> Option<usize> {
    match node {
        Node::Empty | Node::Look(_) | Node::LookAround { .. } => Some(0),
        Node::Lit(_) | Node::Class(_) | Node::Bytes(_) => Some(1),
        Node::Cat(nodes) => nodes
            .iter()
            .try_fold(0usize, |total, n| total.checked_add(fixed_width(n)?)),
        Node::Alt(nodes) => {
            let first = fixed_width(nodes.first()?)?;
            nodes
                .iter()
                .all(|n| fixed_width(n) == Some(first))
                .then_some(first)
        }
        Node::Rep { node, min, max, .. } => {
            if Some(*min) == *max {
                fixed_width(node).and_then(|w| w.checked_mul(*min as usize))
            } else {
                None
            }
        }
        Node::Cap { node, .. } | Node::Atomic(node) => fixed_width(node),
        Node::Backref { .. } | Node::Cond { .. } => None,
    }
}
