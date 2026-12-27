//! The `Op::Document` instructions (artifact formats 118 and 119): the PDF reader of `guion-pdf`, the
//! office documents of `guion-office` and the images of `guion-image`. They need no host
//! capability, so the native runtime and the browser VM run this same code.
//!
//! Every limit a guest passes is capped by the instance's own ceilings, and what a read returns
//! is charged to the allocation limit.

mod image;
mod office;
mod workbook;

use crate::{Budget, VmLimits};
use guion_model::{BigInt, DocumentFunction, Float64, RuntimeError, Shared, Span, TextMap, Value};
use guion_workbook::value;

struct Operands<'a> {
    values: &'a [Value],
    span: Span,
}

impl<'a> Operands<'a> {
    fn invalid(&self, what: &str) -> RuntimeError {
        RuntimeError::new(
            "R_TYPE_INVALID",
            format!("a document instruction requires {what}"),
            self.span,
        )
    }

    fn bytes(&self, at: usize) -> Result<&'a [u8], RuntimeError> {
        match &self.values[at] {
            Value::Bytes(bytes) => Ok(bytes),
            _ => Err(self.invalid("Bytes")),
        }
    }

    fn text(&self, at: usize) -> Result<&'a str, RuntimeError> {
        match &self.values[at] {
            Value::Text(text) => Ok(text),
            _ => Err(self.invalid("Text")),
        }
    }

    /// A count or a size; a negative or enormous number is read as 0 or the most there is.
    fn size(&self, value: &Value) -> Result<usize, RuntimeError> {
        match value {
            Value::Int(n) => Ok(match n.to_i64() {
                Some(n) => usize::try_from(n).unwrap_or(0),
                None => usize::MAX,
            }),
            _ => Err(self.invalid("Int")),
        }
    }

    fn int(&self, at: usize) -> Result<usize, RuntimeError> {
        self.size(&self.values[at])
    }

    fn sizes<const N: usize>(&self, at: usize) -> Result<[usize; N], RuntimeError> {
        let Value::List(items) = &self.values[at] else {
            return Err(self.invalid("List[Int]"));
        };
        if items.len() != N {
            return Err(self.invalid("a full set of limits"));
        }
        let mut out = [0; N];
        for (slot, item) in out.iter_mut().zip(items.iter()) {
            *slot = self.size(item)?;
        }
        Ok(out)
    }
}

fn int(n: usize) -> Value {
    Value::Int(BigInt::from_i64(i64::try_from(n).unwrap_or(i64::MAX)))
}

fn signed(n: i64) -> Value {
    Value::Int(BigInt::from_i64(n))
}

fn float(n: f64) -> Value {
    // Coordinates are written to a thousandth of a point.
    let rounded = (n * 1000.0).round() / 1000.0;
    Value::Float64(Float64::new(rounded).unwrap_or_else(|| Float64::new(0.0).unwrap()))
}

fn text(value: impl Into<String>) -> Value {
    Value::Text(value.into().into())
}

fn list(items: Vec<Value>) -> Value {
    Value::from_list_items(items)
}

fn record(name: &'static str, fields: Vec<Value>) -> Value {
    Value::Record(name.into(), Shared::new(fields))
}

fn map(entries: Vec<(String, String)>) -> Value {
    Value::Map(Shared::new(
        entries
            .into_iter()
            .map(|(k, v)| (k, Value::Text(v.into())))
            .collect::<TextMap>(),
    ))
}

fn failure(code: &str, message: String) -> Value {
    Value::ResultErr(Box::new(crate::pure_host::entropy_error_value(
        code, message,
    )))
}

fn success(value: Value) -> Value {
    Value::ResultOk(Box::new(value))
}

fn too_large(code: &str) -> Value {
    failure(
        code,
        "the result needs more memory than the allocation limit allows".to_owned(),
    )
}

/// Runs one `Op::Document` function over its operands (in push order).
pub fn run_document(
    function: DocumentFunction,
    operands: Vec<Value>,
    vm: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let operands = Operands {
        values: &operands,
        span,
    };
    match function {
        DocumentFunction::PdfRead => pdf_read(&operands, vm, budget),
        DocumentFunction::DocumentRead => office::document_read(&operands, vm, budget),
        DocumentFunction::RtfText => office::rtf_text(&operands, budget),
        DocumentFunction::ImageProbe => image::probe(&operands, budget),
        DocumentFunction::ImageRead => image::read(&operands, vm, budget),
        DocumentFunction::ImageMetadata => image::metadata(&operands, vm, budget),
        DocumentFunction::ImageEncode => image::encode(&operands, vm, budget),
        DocumentFunction::ImageTransform => image::transform(&operands, vm, budget),
        DocumentFunction::WorkbookRead => workbook::read(&operands, vm, budget, value::record_of),
        DocumentFunction::WorkbookWrite => {
            workbook::write(&operands, vm, budget, value::workbook_of)
        }
        DocumentFunction::WorkbookFileRead => {
            workbook::read(&operands, vm, budget, value::file_record_of)
        }
        DocumentFunction::WorkbookFileWrite => {
            workbook::write(&operands, vm, budget, value::workbook_of_file)
        }
        DocumentFunction::OfficeTextRead => office::text_read(&operands, vm, budget),
        DocumentFunction::OfficeTextWrite => office::text_write(&operands, vm, budget),
        DocumentFunction::OfficeTextLosses => office::text_losses(&operands, budget),
    }
}

fn pdf_read(operands: &Operands, vm: &VmLimits, budget: &Budget) -> Result<Value, RuntimeError> {
    let data = operands.bytes(0)?;
    let parts = operands.int(2)?;
    let [max_bytes, max_decoded, max_objects, max_pages, max_glyphs, max_text] =
        operands.sizes(5)?;
    let limits = guion_pdf::Limits {
        max_bytes,
        max_decoded_bytes: max_decoded.min(vm.allocation_limit_bytes),
        max_objects,
        max_pages: max_pages.min(vm.max_collection_items),
        max_glyphs: max_glyphs.min(vm.allocation_limit_bytes / 64),
        max_operations: max_glyphs.saturating_mul(10),
        max_text_bytes: max_text.min(vm.max_text_bytes),
    };
    let options = guion_pdf::Options {
        password: operands.text(1)?.as_bytes().to_vec(),
        text: parts & 1 != 0,
        runs: parts & 2 != 0,
        outline: parts & 4 != 0,
        first: operands.int(3)?,
        count: operands.int(4)?,
    };
    let read = match guion_pdf::read(data, &options, limits) {
        Ok(read) => read,
        Err(error) => return Ok(failure(error.code, error.message)),
    };
    let size: usize = read
        .pages
        .iter()
        .map(|p| p.text.len() + 128 + p.runs.iter().map(|r| r.text.len() + 160).sum::<usize>())
        .sum::<usize>()
        + read.xmp.len()
        + read
            .outline
            .iter()
            .map(|b| b.title.len() + 96)
            .sum::<usize>();
    if !budget.allocate(size) {
        return Ok(too_large("E_PDF_LIMIT"));
    }
    let fonts = &read.fonts;
    let pages = read
        .pages
        .into_iter()
        .map(|page| {
            let runs = page
                .runs
                .into_iter()
                .map(|run| {
                    record(
                        "PdfRun",
                        vec![
                            text(run.text),
                            float(run.x),
                            float(run.y),
                            float(run.width),
                            float(run.size),
                            text(fonts.get(run.font).cloned().unwrap_or_default()),
                        ],
                    )
                })
                .collect();
            record(
                "PdfPageContent",
                vec![
                    int(page.number),
                    float(page.width),
                    float(page.height),
                    signed(page.rotation),
                    text(page.text),
                    list(runs),
                ],
            )
        })
        .collect();
    let outline = read
        .outline
        .into_iter()
        .map(|b| {
            record(
                "PdfBookmark",
                vec![text(b.title), int(b.level), int(b.page)],
            )
        })
        .collect();
    Ok(success(record(
        "PdfContent",
        vec![
            text(read.version),
            Value::Bool(read.encrypted),
            int(read.page_count),
            list(pages),
            map(read.info),
            text(read.xmp),
            list(outline),
        ],
    )))
}
