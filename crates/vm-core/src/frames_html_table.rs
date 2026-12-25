//! The cell walk behind `native_html_table` (artifact format 118): the cells of one table of a parsed
//! HTML page. It is `table_rows`, `expand_table` and the first half of `table_frame` in the frames
//! package's `html.gu`, step for step, and gives the same cells, the same errors and the same faults
//! at the runtime's list and text limits.

use crate::services::ServiceError;
use crate::{charge_allocation, Budget, VmLimits};
use guion_model::{BigInt, RuntimeError, Shared, SharedText, Span, Value};

/// Rows between looks at the cancellation flag.
const CANCEL_EVERY: usize = 1024;
/// The largest span of a cell (`html_max_span`).
const MAX_SPAN: usize = 1000;
/// The cell that pads a short header row.
const BLANK: u32 = u32::MAX;

fn invalid(message: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", message, span)
}

/// A failure of the walk: a runtime fault, or the `Err` the Guion reading returns.
enum Stop {
    Fault(RuntimeError),
    Failed(ServiceError),
}

/// The head, body and foot rows of a table.
type Sections = (Vec<Row>, Vec<Row>, Vec<Row>);

impl From<RuntimeError> for Stop {
    fn from(error: RuntimeError) -> Self {
        Stop::Fault(error)
    }
}

#[derive(Clone)]
struct Cell {
    text: SharedText,
    link: Option<SharedText>,
    colspan: usize,
    rowspan: usize,
}

struct Row {
    cells: Vec<u32>,
    all_th: bool,
}

struct Walk<'a> {
    tag: &'a [Value],
    text: &'a [Value],
    parent: &'a [Value],
    first: &'a [Value],
    next: &'a [Value],
    attr_start: &'a [Value],
    attr_count: &'a [Value],
    attr_name: &'a [Value],
    attr_value: &'a [Value],
    limits: &'a VmLimits,
    budget: &'a Budget,
    span: Span,
    cells: Vec<Cell>,
    empty: SharedText,
    /// Steps taken between nodes. A tree visits each link a few times; lists that are not a tree stop here.
    steps: usize,
}

impl<'a> Walk<'a> {
    fn broken(&self) -> RuntimeError {
        invalid(
            "native_html_table requires the node lists of one parsed page",
            self.span,
        )
    }

    fn step(&mut self) -> Result<(), RuntimeError> {
        self.steps += 1;
        if self.steps > self.tag.len().saturating_mul(16) + 1024 {
            return Err(self.broken());
        }
        Ok(())
    }

    fn int(&self, list: &[Value], at: usize) -> Result<i64, RuntimeError> {
        match list.get(at) {
            Some(Value::Int(value)) => value.to_i64().ok_or_else(|| self.broken()),
            _ => Err(self.broken()),
        }
    }

    /// A link to a node: -1 for none.
    fn link(&self, list: &[Value], at: usize) -> Result<Option<usize>, RuntimeError> {
        let value = self.int(list, at)?;
        if value < 0 {
            return Ok(None);
        }
        let node = usize::try_from(value).map_err(|_| self.broken())?;
        if node >= self.tag.len() {
            return Err(self.broken());
        }
        Ok(Some(node))
    }

    fn first_of(&self, node: usize) -> Result<Option<usize>, RuntimeError> {
        self.link(self.first, node)
    }

    fn next_of(&self, node: usize) -> Result<Option<usize>, RuntimeError> {
        self.link(self.next, node)
    }

    fn shared(&self, list: &'a [Value], at: usize) -> Result<&'a SharedText, RuntimeError> {
        match list.get(at) {
            Some(Value::Text(text)) => Ok(text),
            _ => Err(self.broken()),
        }
    }

    fn tag_of(&self, node: usize) -> Result<&'a str, RuntimeError> {
        Ok(self.shared(self.tag, node)?.as_ref())
    }

    fn room(&self, held: usize) -> Result<(), RuntimeError> {
        if held >= self.limits.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "list exceeds the configured item limit",
                self.span,
            ));
        }
        Ok(())
    }

    fn push<T>(&self, list: &mut Vec<T>, value: T) -> Result<(), RuntimeError> {
        self.room(list.len())?;
        charge_allocation(self.budget, std::mem::size_of::<Value>(), self.span)?;
        list.push(value);
        Ok(())
    }

    fn cancelled(&self, done: usize) -> Result<(), RuntimeError> {
        if done % CANCEL_EVERY == CANCEL_EVERY - 1 && self.budget.is_cancelled() {
            return Err(RuntimeError::new(
                "R_CANCELLED",
                "the invocation was stopped while it read an HTML table",
                self.span,
            ));
        }
        Ok(())
    }

    fn attr_count_of(&self, node: usize) -> Result<usize, RuntimeError> {
        usize::try_from(self.int(self.attr_count, node)?).map_err(|_| self.broken())
    }

    fn attr(&self, node: usize, name: &str) -> Result<Option<&'a SharedText>, RuntimeError> {
        let count = self.attr_count_of(node)?;
        if count == 0 {
            return Ok(None);
        }
        let start = usize::try_from(self.int(self.attr_start, node)?).map_err(|_| self.broken())?;
        for at in start..start.saturating_add(count) {
            if self.shared(self.attr_name, at)?.as_ref() == name {
                return Ok(Some(self.shared(self.attr_value, at)?));
            }
        }
        Ok(None)
    }

    fn style_hides(&self, node: usize) -> Result<bool, RuntimeError> {
        Ok(self
            .attr(node, "style")?
            .is_some_and(|style| style.as_ref().replace(' ', "").contains("display:none")))
    }

    /// Whether the walk leaves this element and what is under it out.
    fn hidden(&self, node: usize, tag: &str, displayed_only: bool) -> Result<bool, RuntimeError> {
        Ok(tag != "#text"
            && displayed_only
            && (tag == "style" || (self.attr_count_of(node)? > 0 && self.style_hides(node)?)))
    }

    fn span_of(&self, node: usize, name: &str) -> Result<usize, RuntimeError> {
        let Some(shown) = self.attr(node, name)? else {
            return Ok(1);
        };
        Ok(match crate::data::text_parse_int(shown.as_ref().trim()) {
            Ok(value) => {
                if value < BigInt::from_i64(0) {
                    1
                } else if value > BigInt::from_i64(MAX_SPAN as i64) {
                    MAX_SPAN
                } else {
                    value.to_i64().unwrap_or(1) as usize
                }
            }
            Err(_) => 1,
        })
    }

    fn made(&self, text: String) -> Result<SharedText, RuntimeError> {
        if text.len() > self.limits.max_text_bytes {
            return Err(RuntimeError::new(
                "R_TEXT_LIMIT",
                "text value exceeds the configured byte limit",
                self.span,
            ));
        }
        charge_allocation(self.budget, text.len() + 24, self.span)?;
        Ok(SharedText::from(text))
    }

    fn whole(&self, raw: &SharedText) -> Result<SharedText, RuntimeError> {
        match remove_whitespace(raw.as_ref()) {
            None => Ok(raw.clone()),
            Some(changed) => self.made(changed),
        }
    }

    /// The text under a cell and the first `href` of an `a` under it.
    fn cell(&mut self, node: usize, displayed_only: bool) -> Result<Cell, RuntimeError> {
        if let Some(only) = self.first_of(node)? {
            if self.next_of(only)?.is_none() && self.tag_of(only)? == "#text" {
                return Ok(Cell {
                    text: self.whole(self.shared(self.text, only)?)?,
                    link: None,
                    colspan: self.span_of(node, "colspan")?,
                    rowspan: self.span_of(node, "rowspan")?,
                });
            }
        }
        let mut joined = String::new();
        let mut parts = 0usize;
        let mut link = None;
        let mut at = self.first_of(node)?;
        let mut below = 0usize;
        while let Some(here) = at {
            self.step()?;
            let tag = self.tag_of(here)?;
            let hidden = self.hidden(here, tag, displayed_only)?;
            let part = if tag == "#text" {
                Some(self.shared(self.text, here)?.as_ref())
            } else if tag == "br" && !hidden {
                Some("\n")
            } else {
                if tag == "a" && link.is_none() && !hidden {
                    link = self.attr(here, "href")?.cloned();
                }
                None
            };
            if let Some(part) = part {
                self.room(parts)?;
                parts += 1;
                if joined.len().saturating_add(part.len()) > self.limits.max_text_bytes {
                    // what `text_join_native` faults with
                    return Err(RuntimeError::new(
                        "R_ALLOCATION_LIMIT",
                        "joined text exceeds the configured text limit",
                        self.span,
                    ));
                }
                joined.push_str(part);
            }
            match self.first_of(here)? {
                Some(child) if !hidden => {
                    at = Some(child);
                    below += 1;
                }
                _ => {
                    let mut here = here;
                    while self.next_of(here)?.is_none() && below > 0 {
                        self.step()?;
                        here = self.link(self.parent, here)?.ok_or_else(|| self.broken())?;
                        below -= 1;
                    }
                    let next = self.next_of(here)?;
                    at = if below == 0 && next.is_none() {
                        None
                    } else {
                        next
                    };
                }
            }
        }
        let text = match remove_whitespace(&joined) {
            None => self.made(joined)?,
            Some(changed) => self.made(changed)?,
        };
        Ok(Cell {
            text,
            link,
            colspan: self.span_of(node, "colspan")?,
            rowspan: self.span_of(node, "rowspan")?,
        })
    }

    fn row(&mut self, tr: usize, displayed_only: bool) -> Result<Row, RuntimeError> {
        let mut row = Row {
            cells: Vec::new(),
            all_th: true,
        };
        let mut child = self.first_of(tr)?;
        while let Some(here) = child {
            self.step()?;
            let tag = self.tag_of(here)?;
            if (tag == "td" || tag == "th")
                && !(displayed_only && self.attr_count_of(here)? > 0 && self.style_hides(here)?)
            {
                let cell = self.cell(here, displayed_only)?;
                charge_allocation(self.budget, std::mem::size_of::<Cell>(), self.span)?;
                let id = u32::try_from(self.cells.len()).map_err(|_| self.broken())?;
                self.cells.push(cell);
                self.push(&mut row.cells, id)?;
                if tag != "th" {
                    row.all_th = false;
                }
            }
            child = self.next_of(here)?;
        }
        Ok(row)
    }

    fn rows_of(
        &mut self,
        ids: &[usize],
        displayed_only: bool,
        out: &mut Vec<Row>,
    ) -> Result<(), RuntimeError> {
        for &id in ids {
            self.cancelled(out.len())?;
            let row = self.row(id, displayed_only)?;
            self.push(out, row)?;
        }
        Ok(())
    }

    /// The rows of one table in the three sections (`table_rows`).
    fn table_rows(&mut self, table: usize, displayed_only: bool) -> Result<Sections, RuntimeError> {
        let mut theads = Vec::new();
        let mut body_ids = Vec::new();
        let mut root_ids = Vec::new();
        let mut foot_ids = Vec::new();
        let (mut in_body, mut in_foot) = (0usize, 0usize);
        let mut at = self.first_of(table)?;
        let mut below = 0usize;
        while let Some(here) = at {
            self.step()?;
            let tag = self.tag_of(here)?;
            let hidden = self.hidden(here, tag, displayed_only)?;
            if tag == "thead" && !hidden {
                self.push(&mut theads, here)?;
            }
            if tag == "tr" && !hidden {
                if in_body > 0 {
                    self.push(&mut body_ids, here)?;
                }
                if in_foot > 0 {
                    self.push(&mut foot_ids, here)?;
                }
                if self.link(self.parent, here)? == Some(table) {
                    self.push(&mut root_ids, here)?;
                }
            }
            match self.first_of(here)? {
                Some(child) if !hidden => {
                    if tag == "tbody" {
                        in_body += 1;
                    }
                    if tag == "tfoot" {
                        in_foot += 1;
                    }
                    at = Some(child);
                    below += 1;
                }
                _ => {
                    let mut here = here;
                    loop {
                        self.step()?;
                        if let Some(next) = self.next_of(here)? {
                            at = Some(next);
                            break;
                        }
                        if below == 0 {
                            at = None;
                            break;
                        }
                        here = self.link(self.parent, here)?.ok_or_else(|| self.broken())?;
                        below -= 1;
                        match self.tag_of(here)? {
                            "tbody" => in_body = in_body.saturating_sub(1),
                            "tfoot" => in_foot = in_foot.saturating_sub(1),
                            _ => {}
                        }
                    }
                }
            }
        }
        let mut head_ids = Vec::new();
        for &thead in &theads {
            let mut direct = false;
            let mut child = self.first_of(thead)?;
            while let Some(here) = child {
                self.step()?;
                let tag = self.tag_of(here)?;
                if tag == "tr" {
                    self.push(&mut head_ids, here)?;
                }
                direct |= tag == "td" || tag == "th";
                child = self.next_of(here)?;
            }
            if direct {
                self.push(&mut head_ids, thead)?;
            }
        }
        let mut head = Vec::new();
        self.rows_of(&head_ids, displayed_only, &mut head)?;
        let mut body = Vec::new();
        self.rows_of(&body_ids, displayed_only, &mut body)?;
        self.rows_of(&root_ids, displayed_only, &mut body)?;
        let mut foot = Vec::new();
        self.rows_of(&foot_ids, displayed_only, &mut foot)?;
        // With no `thead`, the rows at the top made only of `th` are the header.
        if head.is_empty() {
            let moved = body.iter().take_while(|row| row.all_th).count();
            head = body.drain(..moved).collect();
        }
        Ok((head, body, foot))
    }

    fn spans_over(&self, most: usize) -> Stop {
        Stop::Failed(ServiceError::new(
            "E_FRAME_FORMAT",
            format!("html: a table expands to more than {most} cells by its spans"),
        ))
    }

    /// Copies the spans out (`expand_rows`): `carry` holds `(column, cell, rows left)`.
    fn expand(
        &self,
        source: Vec<Row>,
        carry: &mut Vec<(usize, u32, usize)>,
        overflow: bool,
        count: &mut i64,
        most: usize,
        out: &mut Vec<Vec<u32>>,
    ) -> Result<(), Stop> {
        for row in source {
            self.cancelled(out.len())?;
            let mut texts: Vec<u32> = Vec::new();
            let mut next = Vec::new();
            let mut index = 0usize;
            let mut rp = 0usize;
            for &id in &row.cells {
                while rp < carry.len() && carry[rp].0 <= index {
                    let (column, cell, left) = carry[rp];
                    self.push(&mut texts, cell)?;
                    if left > 1 {
                        self.push(&mut next, (column, cell, left - 1))?;
                    }
                    index += 1;
                    rp += 1;
                }
                let (colspan, rowspan) = {
                    let cell = &self.cells[id as usize];
                    (cell.colspan, cell.rowspan)
                };
                for _ in 0..colspan {
                    self.push(&mut texts, id)?;
                    if rowspan > 1 {
                        self.push(&mut next, (index, id, rowspan - 1))?;
                    }
                    index += 1;
                }
                if count.saturating_add(texts.len() as i64) > most as i64 {
                    return Err(self.spans_over(most));
                }
            }
            while rp < carry.len() {
                let (column, cell, left) = carry[rp];
                self.push(&mut texts, cell)?;
                if left > 1 {
                    self.push(&mut next, (column, cell, left - 1))?;
                }
                rp += 1;
            }
            // A row of zero-width cells gives fewer cells than it holds.
            *count += texts.len() as i64 - row.cells.len() as i64;
            if *count > most as i64 {
                return Err(self.spans_over(most));
            }
            self.push(out, texts)?;
            *carry = next;
        }
        if !overflow {
            while !carry.is_empty() {
                let mut texts = Vec::new();
                let mut next = Vec::new();
                for &(column, cell, left) in carry.iter() {
                    self.push(&mut texts, cell)?;
                    if left > 1 {
                        self.push(&mut next, (column, cell, left - 1))?;
                    }
                }
                *count += texts.len() as i64;
                if *count > most as i64 {
                    return Err(self.spans_over(most));
                }
                self.push(out, texts)?;
                *carry = next;
            }
        }
        Ok(())
    }

    fn cell_text(&self, id: u32) -> Value {
        Value::Text(if id == BLANK {
            self.empty.clone()
        } else {
            self.cells[id as usize].text.clone()
        })
    }

    fn cell_link(&self, id: u32) -> Option<&SharedText> {
        if id == BLANK {
            None
        } else {
            self.cells[id as usize].link.as_ref()
        }
    }

    fn list(&self, values: Vec<Value>) -> Result<Value, RuntimeError> {
        charge_allocation(
            self.budget,
            values.len().saturating_mul(std::mem::size_of::<Value>()),
            self.span,
        )?;
        Ok(Value::List(Shared::new(values)))
    }
}

/// Python's `str.isspace` set (`py_space`).
fn py_space(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t'
            | '\n'
            | '\r'
            | '\u{c}'
            | '\u{b}'
            | '\u{a0}'
            | '\u{85}'
            | '\u{1c}'..='\u{1f}'
            | '\u{2000}'..='\u{200a}'
            | '\u{1680}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// pandas' `_remove_whitespace`: strip, then `[\r\n]+|\s{2,}` becomes one space. `None` when the
/// text stays as it is.
fn remove_whitespace(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(py_space);
    let mut out = String::with_capacity(trimmed.len());
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' || c == '\n' {
            while chars.next_if(|&c| c == '\r' || c == '\n').is_some() {}
            out.push(' ');
        } else if py_space(c) && chars.peek().is_some_and(|&next| py_space(next)) {
            while chars.next_if(|&c| py_space(c)).is_some() {}
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    (out != raw).then_some(out)
}

#[allow(clippy::too_many_lines)]
fn read(walk: &mut Walk<'_>, table: usize, options: &Options<'_>) -> Result<Vec<Value>, Stop> {
    let (head, body, foot) = walk.table_rows(table, options.displayed_only)?;
    let head_rows_len;
    let mut head_out = Vec::new();
    let mut body_out = Vec::new();
    let mut foot_out = Vec::new();
    {
        let mut carry = Vec::new();
        let mut count = 0i64;
        let has_foot = !foot.is_empty();
        walk.expand(
            head,
            &mut carry,
            true,
            &mut count,
            options.most,
            &mut head_out,
        )?;
        walk.expand(
            body,
            &mut carry,
            has_foot,
            &mut count,
            options.most,
            &mut body_out,
        )?;
        walk.expand(
            foot,
            &mut carry,
            false,
            &mut count,
            options.most,
            &mut foot_out,
        )?;
        head_rows_len = head_out.len();
    }
    // The header rows: the ones asked for, or the rows of the head that hold some text.
    let mut header: Vec<i64> = Vec::new();
    let mut given: Vec<Value> = options.header.to_vec();
    let mut rows: Vec<Vec<u32>>;
    if head_rows_len > 0 {
        if given.is_empty() {
            if head_rows_len == 1 {
                given.push(Value::Int(BigInt::from_i64(0)));
            } else {
                for (at, row) in head_out.iter().enumerate() {
                    let any = row
                        .iter()
                        .any(|&id| !walk.cells[id as usize].text.as_ref().is_empty());
                    if any {
                        given.push(Value::Int(BigInt::from_i64(at as i64)));
                    }
                }
            }
        }
        rows = head_out;
        for row in body_out {
            walk.push(&mut rows, row)?;
        }
    } else {
        rows = body_out;
    }
    for row in foot_out {
        walk.push(&mut rows, row)?;
    }
    for value in &given {
        let Value::Int(value) = value else {
            return Err(Stop::Fault(walk.broken()));
        };
        header.push(value.to_i64().unwrap_or(i64::MAX));
    }
    if options.skiprows > 0 || !options.skip_rows.is_empty() {
        let skipped: std::collections::HashSet<i64> = options
            .skip_rows
            .iter()
            .filter_map(|value| match value {
                Value::Int(value) => value.to_i64(),
                _ => None,
            })
            .collect();
        let mut at = 0i64;
        rows.retain(|_| {
            let keep = at >= options.skiprows && !skipped.contains(&at);
            at += 1;
            keep
        });
    }
    let mut width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 1 {
        rows.retain(|row| {
            row.first()
                .is_some_and(|&id| !walk.cells[id as usize].text.as_ref().is_empty())
        });
        if rows.is_empty() {
            width = 0;
        }
    }
    if width == 0 {
        rows.clear();
    }
    let row_count = rows.len();
    // Each header row padded to the width; a row that is not there gives empty lists.
    let mut header_texts = Vec::new();
    let mut header_links = Vec::new();
    let mut header_flags = Vec::new();
    let mut first_data = 0usize;
    if width > 0 {
        let in_range = header
            .iter()
            .all(|&h| h >= 0 && (h as u64) < row_count as u64);
        if in_range && !header.is_empty() {
            let last = header.iter().copied().max().unwrap_or(0);
            first_data = last as usize + 1;
            for &h in &header {
                let row = &rows[h as usize];
                let at = |column: usize| row.get(column).copied().unwrap_or(BLANK);
                walk.room(width.saturating_sub(1))?;
                let texts = (0..width).map(|c| walk.cell_text(at(c))).collect();
                let links = (0..width)
                    .map(|c| {
                        Value::Text(
                            walk.cell_link(at(c))
                                .cloned()
                                .unwrap_or_else(|| walk.empty.clone()),
                        )
                    })
                    .collect();
                let flags = (0..width)
                    .map(|c| Value::Bool(walk.cell_link(at(c)).is_some()))
                    .collect();
                let texts = walk.list(texts)?;
                let links = walk.list(links)?;
                let flags = walk.list(flags)?;
                walk.push(&mut header_texts, texts)?;
                walk.push(&mut header_links, links)?;
                walk.push(&mut header_flags, flags)?;
            }
        }
    }
    let data = rows.get(first_data..).unwrap_or(&[]);
    let mut texts = Vec::new();
    let mut links = Vec::new();
    let mut flags = Vec::new();
    for column in 0..width {
        walk.cancelled(column)?;
        walk.room(data.len().saturating_sub(1))?;
        let at = |row: &Vec<u32>| row.get(column).copied().unwrap_or(BLANK);
        let cells = data.iter().map(|row| walk.cell_text(at(row))).collect();
        let cells = walk.list(cells)?;
        walk.push(&mut texts, cells)?;
        let (mut hrefs, mut present) = (Vec::new(), Vec::new());
        if options.want_links {
            hrefs = data
                .iter()
                .map(|row| {
                    Value::Text(
                        walk.cell_link(at(row))
                            .cloned()
                            .unwrap_or_else(|| walk.empty.clone()),
                    )
                })
                .collect();
            present = data
                .iter()
                .map(|row| Value::Bool(walk.cell_link(at(row)).is_some()))
                .collect();
        }
        let hrefs = walk.list(hrefs)?;
        let present = walk.list(present)?;
        walk.push(&mut links, hrefs)?;
        walk.push(&mut flags, present)?;
    }
    let header = header
        .into_iter()
        .map(|h| Value::Int(BigInt::from_i64(h)))
        .collect();
    Ok(vec![
        walk.list(Vec::new())?,
        Value::Int(BigInt::from_i64(row_count as i64)),
        Value::Int(BigInt::from_i64(width as i64)),
        walk.list(header)?,
        walk.list(header_texts)?,
        walk.list(header_links)?,
        walk.list(header_flags)?,
        walk.list(texts)?,
        walk.list(links)?,
        walk.list(flags)?,
    ])
}

struct Options<'a> {
    displayed_only: bool,
    header: &'a [Value],
    skiprows: i64,
    skip_rows: &'a [Value],
    want_links: bool,
    most: usize,
}

/// `(tag, text, parent, first, next, attr_start, attr_count, attr_name, attr_value, table: Int,
/// displayed_only: Bool, header: List[Int], skiprows: Int, skip_rows: List[Int], want_links: Bool,
/// max_cells: Int)`: `Result[HtmlTableCells, StdError]`. A `table` below 0 asks for the `table`
/// elements of the page, in `tables`, and reads no cells.
pub(crate) fn html_table(
    operands: &[Value],
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let wrong = || invalid("native_html_table has an operand of the wrong type", span);
    let list = |at: usize| match &operands[at] {
        Value::List(values) => Ok(values.as_slice()),
        _ => Err(wrong()),
    };
    let int = |at: usize| match &operands[at] {
        Value::Int(value) => Ok(value.to_i64().unwrap_or(if *value < BigInt::from_i64(0) {
            -1
        } else {
            i64::MAX
        })),
        _ => Err(wrong()),
    };
    let flag = |at: usize| match &operands[at] {
        Value::Bool(value) => Ok(*value),
        _ => Err(wrong()),
    };
    let mut walk = Walk {
        tag: list(0)?,
        text: list(1)?,
        parent: list(2)?,
        first: list(3)?,
        next: list(4)?,
        attr_start: list(5)?,
        attr_count: list(6)?,
        attr_name: list(7)?,
        attr_value: list(8)?,
        limits,
        budget,
        span,
        cells: Vec::new(),
        empty: SharedText::from(""),
        steps: 0,
    };
    let table = int(9)?;
    let options = Options {
        displayed_only: flag(10)?,
        header: list(11)?,
        skiprows: int(12)?,
        skip_rows: list(13)?,
        want_links: flag(14)?,
        most: usize::try_from(int(15)?.max(0)).map_err(|_| wrong())?,
    };
    let fields = if table < 0 {
        let mut tables = Vec::new();
        for node in 1..walk.tag.len() {
            if walk.tag_of(node)? == "table" {
                walk.push(&mut tables, Value::Int(BigInt::from_i64(node as i64)))?;
            }
        }
        let none = || Value::List(Shared::new(Vec::new()));
        let zero = || Value::Int(BigInt::from_i64(0));
        Ok(vec![
            walk.list(tables)?,
            zero(),
            zero(),
            none(),
            none(),
            none(),
            none(),
            none(),
            none(),
            none(),
        ])
    } else {
        let table = usize::try_from(table)
            .ok()
            .filter(|&table| table < walk.tag.len())
            .ok_or_else(|| walk.broken())?;
        read(&mut walk, table, &options)
    };
    match fields {
        Ok(fields) => Ok(crate::service_result_value(Ok(Value::Record(
            "HtmlTableCells".into(),
            Shared::new(fields),
        )))),
        Err(Stop::Failed(error)) => Ok(crate::service_result_value(Err(error))),
        Err(Stop::Fault(fault)) => Err(fault),
    }
}
