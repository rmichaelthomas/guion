//! The structure tree of a tagged PDF (ISO 32000 14.7), as the order its content is read in.

use std::collections::{HashMap, HashSet};

use crate::file::File;
use crate::object::{Dict, Object};

/// For each page object number, the block of each marked-content identifier. Blocks are numbered
/// in reading order.
pub type Order = HashMap<u32, HashMap<i64, u32>>;

const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 500_000;

/// Elements whose content is part of the line or row around it.
fn inline(role: &str) -> bool {
    matches!(
        role,
        "Span"
            | "Link"
            | "Quote"
            | "Reference"
            | "Em"
            | "Strong"
            | "Code"
            | "Annot"
            | "Ruby"
            | "RB"
            | "RT"
            | "RP"
            | "Warichu"
            | "WT"
            | "WP"
            | "Lbl"
            | "LBody"
            | "BibEntry"
            | "Sub"
            | "Formula"
            | "Note"
            | "FENote"
    )
}

struct Walk<'a, 'd> {
    file: &'a File<'d>,
    roles: Dict,
    seen: HashSet<u32>,
    nodes: usize,
    blocks: u32,
    order: Order,
}

impl Walk<'_, '_> {
    /// The standard role a structure type stands for.
    fn role(&self, dict: &Dict) -> String {
        let mut role = dict.get("S").as_name().unwrap_or("").to_owned();
        for _ in 0..8 {
            match self.roles.get(&role).as_name() {
                Some(mapped) if mapped != role => role = mapped.to_owned(),
                _ => break,
            }
        }
        role
    }

    fn mark(&mut self, page: Option<u32>, mcid: i64, block: &mut Option<u32>) {
        let Some(page) = page else { return };
        let block = *block.get_or_insert_with(|| {
            self.blocks += 1;
            self.blocks
        });
        self.order.entry(page).or_default().insert(mcid, block);
    }

    /// `block` is the block content directly inside `node` belongs to; `row` is set inside a
    /// table row, which is read as one block.
    fn kids(
        &mut self,
        node: &Object,
        page: Option<u32>,
        block: &mut Option<u32>,
        row: bool,
        depth: usize,
    ) {
        self.nodes += 1;
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            return;
        }
        if let Object::Ref(number, _) = node {
            if !self.seen.insert(*number) {
                return;
            }
        }
        let resolved = self.file.resolve(node);
        if let Some(items) = resolved.as_array() {
            for item in items {
                self.kids(item, page, block, row, depth);
            }
            return;
        }
        if let Some(mcid) = resolved.as_int() {
            self.mark(page, mcid, block);
            return;
        }
        let Some(dict) = resolved.as_dict() else {
            return;
        };
        let page = match dict.get("Pg") {
            Object::Ref(number, _) => Some(*number),
            _ => page,
        };
        match dict.get("Type").as_name() {
            // Content of a form XObject has identifiers of its own and is left to the layout.
            Some("MCR") if dict.get("Stm") != &Object::Null => {}
            Some("MCR") => {
                if let Some(mcid) = self.file.resolve_key(dict, "MCID").as_int() {
                    self.mark(page, mcid, block);
                }
            }
            Some("OBJR") => {}
            _ => {
                let role = self.role(dict);
                let kids = dict.get("K").clone();
                if row || inline(&role) {
                    self.kids(&kids, page, block, row, depth + 1);
                } else {
                    let mut own = None;
                    self.kids(&kids, page, &mut own, role == "TR", depth + 1);
                    // What follows a nested block is a new block of the outer element.
                    if own.is_some() || self.blocks > block.unwrap_or(u32::MAX) {
                        *block = None;
                    }
                }
            }
        }
    }
}

/// The reading order a tagged document declares; empty for a document that is not tagged.
pub fn read(file: &File, root: &Dict) -> Order {
    let tagged = file
        .resolve_key(root, "MarkInfo")
        .as_dict()
        .map(|info| file.resolve_key(info, "Marked") == Object::Bool(true))
        .unwrap_or(false);
    let tree = file.resolve_key(root, "StructTreeRoot");
    let Some(tree) = tree.as_dict().filter(|_| tagged) else {
        return Order::new();
    };
    let roles = file
        .resolve_key(tree, "RoleMap")
        .as_dict()
        .cloned()
        .unwrap_or_default();
    let mut walk = Walk {
        file,
        roles,
        seen: HashSet::new(),
        nodes: 0,
        blocks: 0,
        order: Order::new(),
    };
    walk.kids(tree.get("K"), None, &mut None, false, 0);
    walk.order
}
