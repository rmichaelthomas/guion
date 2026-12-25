//! The row walk behind `native_xml_rows` (artifact format 118): the names and cell texts of the
//! row elements of a parsed XML document. It is the loop of `element_rows` and the first half of
//! `rows_to_frame` in the frames package's `xml_io.gu`, step for step, and gives the same cells,
//! the same errors and the same faults at the runtime's list and text limits.

use crate::services::ServiceError;
use crate::{charge_allocation, Budget, VmLimits};
use guion_model::{BigInt, RuntimeError, Shared, SharedText, Span, Value};
use guion_xml::{Document, Kind};
use std::collections::HashMap;

/// Rows between looks at the cancellation flag.
const CANCEL_EVERY: usize = 1024;
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";

fn invalid(message: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", message, span)
}

struct Limited<'a> {
    limits: &'a VmLimits,
    span: Span,
}

impl Limited<'_> {
    fn xml_list(&self, len: usize) -> Result<(), RuntimeError> {
        if len > self.limits.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "an XML list exceeds the configured item limit",
                self.span,
            ));
        }
        Ok(())
    }

    fn xml_text(&self, text: &str) -> Result<(), RuntimeError> {
        if text.len() > self.limits.max_text_bytes {
            return Err(RuntimeError::new(
                "R_TEXT_LIMIT",
                "XML text exceeds the configured text byte limit",
                self.span,
            ));
        }
        Ok(())
    }

    fn list_room(&self, held: usize) -> Result<(), RuntimeError> {
        if held >= self.limits.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "list exceeds the configured item limit",
                self.span,
            ));
        }
        Ok(())
    }

    /// The children of a node, as `native_xml_children` lists them.
    fn children(&self, document: &Document, id: i64) -> Result<Vec<u32>, RuntimeError> {
        let children = document.children(id);
        self.xml_list(children.len())?;
        Ok(children)
    }

    /// The text before the first child node of an element (lxml's `.text`).
    fn lead(&self, document: &Document, children: &[u32]) -> Result<String, RuntimeError> {
        let mut lead = String::new();
        for &child in children {
            match document.kind(i64::from(child)) {
                Some(Kind::Text | Kind::CData) => {
                    let text = document.text(i64::from(child));
                    self.xml_text(&text)?;
                    if lead.len().saturating_add(text.len()) > self.limits.max_text_bytes {
                        return Err(RuntimeError::new(
                            "R_TEXT_LIMIT",
                            "text value exceeds the configured byte limit",
                            self.span,
                        ));
                    }
                    lead.push_str(&text);
                }
                _ => break,
            }
        }
        Ok(lead)
    }
}

/// The columns in the order their names first appear, each with a cell for every row so far.
struct Table {
    names: Vec<Value>,
    index: HashMap<String, usize>,
    columns: Vec<Vec<Value>>,
    empty: Value,
    rows: usize,
    /// The most cells a table may hold; past it the walk only counts.
    cap: usize,
    over: bool,
}

impl Table {
    fn put(
        &mut self,
        name: &str,
        value: Option<&str>,
        limits: &Limited<'_>,
        budget: &Budget,
    ) -> Result<(), RuntimeError> {
        let column = match self.index.get(name) {
            Some(&column) => column,
            None => {
                limits.list_room(self.names.len())?;
                charge_allocation(budget, name.len().saturating_mul(2) + 64, limits.span)?;
                self.index.insert(name.to_owned(), self.names.len());
                self.names.push(Value::Text(SharedText::from(name)));
                self.columns.push(Vec::new());
                self.names.len() - 1
            }
        };
        if self.over {
            return Ok(());
        }
        let cell = match value {
            Some(text) => {
                charge_allocation(budget, text.len() + 24, limits.span)?;
                Value::Text(SharedText::from(text))
            }
            None => self.empty.clone(),
        };
        let held = &mut self.columns[column];
        if held.len() > self.rows {
            held[self.rows] = cell;
        } else {
            charge_allocation(
                budget,
                (self.rows + 1 - held.len()) * std::mem::size_of::<Value>(),
                limits.span,
            )?;
            held.resize(self.rows, self.empty.clone());
            held.push(cell);
        }
        Ok(())
    }

    fn end_row(&mut self) {
        self.rows += 1;
        if !self.names.is_empty() && self.rows > self.cap / self.names.len() && !self.over {
            self.over = true;
            self.columns.iter_mut().for_each(Vec::clear);
        }
    }
}

/// `(nodes: List[Int], attrs_only: Bool, elems_only: Bool, names_given: Bool, max_cells: Int)`
/// after the document: `Result[XmlRows, StdError]`. Nodes that are not elements are passed over.
pub(crate) fn xml_rows(
    document: &Document,
    operands: &[Value],
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let (
        Value::List(nodes),
        Value::Bool(attrs_only),
        Value::Bool(elems_only),
        Value::Bool(names_given),
        Value::Int(cap),
    ) = (
        &operands[1],
        &operands[2],
        &operands[3],
        &operands[4],
        &operands[5],
    )
    else {
        return Err(invalid(
            "native_xml_rows requires List[Int], three Bools and an Int",
            span,
        ));
    };
    let (mode_attrs, mode_elems) = (*attrs_only, *elems_only && !*attrs_only);
    let limited = Limited { limits, span };
    let cap = cap.to_i64().unwrap_or(0).max(0) as usize;
    let mut table = Table {
        names: Vec::new(),
        index: HashMap::new(),
        columns: Vec::new(),
        empty: Value::Text(SharedText::from("")),
        rows: 0,
        cap,
        over: false,
    };
    for node in nodes.iter() {
        let Value::Int(node) = node else {
            return Err(invalid("expected List[Int]", span));
        };
        let node = node.to_i64().unwrap_or(i64::MAX);
        if document.kind(node) != Some(Kind::Element) {
            continue;
        }
        if table.rows % CANCEL_EVERY == CANCEL_EVERY - 1 && budget.is_cancelled() {
            return Err(RuntimeError::new(
                "R_CANCELLED",
                "the invocation was stopped while it read the XML rows",
                span,
            ));
        }
        limited.list_room(table.rows)?;
        if !mode_elems {
            let attributes = document.attributes(node);
            limited.xml_list(attributes.len() * 4)?;
            for (name, value) in &attributes {
                if name.namespace != XMLNS {
                    let shown = (!mode_attrs || !value.trim().is_empty()).then_some(value.as_str());
                    table.put(&name.local, shown, &limited, budget)?;
                }
            }
        }
        if !mode_attrs {
            let children = limited.children(document, node)?;
            let lead = limited.lead(document, &children)?;
            if !lead.trim().is_empty() && (!mode_elems || *names_given) {
                let own = if mode_elems { &lead } else { lead.trim() };
                table.put(&document.name(node).local, Some(own), &limited, budget)?;
            }
            for &child in &children {
                let child = i64::from(child);
                if document.kind(child) == Some(Kind::Element) {
                    let grand = limited.children(document, child)?;
                    let own = limited.lead(document, &grand)?;
                    let value = (!own.trim().is_empty()).then(|| {
                        if mode_elems {
                            own.as_str()
                        } else {
                            own.trim()
                        }
                    });
                    table.put(&document.name(child).local, value, &limited, budget)?;
                }
            }
        }
        table.end_row();
    }
    if table.over {
        return Ok(crate::service_result_value(Err(ServiceError::new(
            "E_FRAME_PARSE",
            format!(
                "the document gives {} rows of {} different names, more cells than a table can hold ({})",
                table.rows,
                table.names.len(),
                cap
            ),
        ))));
    }
    let Table {
        names,
        mut columns,
        empty,
        rows,
        ..
    } = table;
    for column in &mut columns {
        charge_allocation(
            budget,
            (rows - column.len()) * std::mem::size_of::<Value>(),
            span,
        )?;
        column.resize(rows, empty.clone());
    }
    Ok(Value::ResultOk(Box::new(Value::Record(
        "XmlRows".into(),
        Shared::new(vec![
            Value::Int(BigInt::from_i64(rows as i64)),
            Value::List(Shared::new(names)),
            Value::List(Shared::new(
                columns
                    .into_iter()
                    .map(|column| Value::List(Shared::new(column)))
                    .collect(),
            )),
        ]),
    ))))
}
