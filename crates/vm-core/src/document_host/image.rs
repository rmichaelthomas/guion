//! The `Image*` instructions of `Op::Document`, run by `guion-image`.

use super::{failure, int, list, map, record, success, text, too_large, Operands};
use crate::{Budget, VmLimits};
use guion_image::{Error, Filter, Frame, Image, Layout, Limits};
use guion_model::{Float64, RuntimeError, Shared, Value};

fn limits(vm: &VmLimits, max_pixels: usize) -> Limits {
    let most = vm.allocation_limit_bytes / 4;
    Limits {
        max_pixels: if max_pixels == 0 {
            most
        } else {
            max_pixels.min(most)
        },
        max_bytes: vm.allocation_limit_bytes,
        max_frames: vm.max_collection_items,
        threads: Limits::default().threads,
    }
}

fn bytes(data: Vec<u8>) -> Value {
    Value::Bytes(data.into())
}

fn float(n: f64) -> Value {
    Value::Float64(Float64::new(n).unwrap_or_else(|| Float64::new(0.0).expect("zero")))
}

fn image_record(image: Image) -> Value {
    record(
        "Image",
        vec![
            int(image.width),
            int(image.height),
            text(image.layout.name()),
            bytes(image.data),
        ],
    )
}

/// Charges the pixels to the allocation limit, then makes the value.
fn charged(result: Result<Image, Error>, budget: &Budget) -> Result<Value, RuntimeError> {
    Ok(match result {
        Ok(image) if !budget.allocate(image.data.len()) => too_large("E_IMAGE_LIMIT"),
        Ok(image) => success(image_record(image)),
        Err(error) => failure(error.code, error.message),
    })
}

fn fields<'a>(
    value: &'a Value,
    operands: &Operands,
) -> Result<&'a Shared<Vec<Value>>, RuntimeError> {
    match value {
        Value::Record(_, fields) => Ok(fields),
        _ => Err(operands.invalid("Record")),
    }
}

/// An `Image` record, its pixels copied out. The inner error is a record whose bytes do not fit
/// its size.
fn image_from(value: &Value, operands: &Operands) -> Result<Result<Image, Error>, RuntimeError> {
    let found = fields(value, operands)?;
    let [width, height, Value::Text(layout), Value::Bytes(pixels)] = found.as_slice() else {
        return Err(operands.invalid("an Image"));
    };
    let Some(layout) = Layout::from_name(layout) else {
        return Ok(Err(Error::argument(format!(
            "`{layout}` is not a pixel layout"
        ))));
    };
    Ok(Image::new(
        operands.size(width)?,
        operands.size(height)?,
        layout,
        pixels.to_vec(),
    ))
}

pub(super) fn probe(operands: &Operands, budget: &Budget) -> Result<Value, RuntimeError> {
    Ok(
        match guion_image::probe(operands.bytes(0)?, &Limits::default()) {
            Ok(_) if !budget.allocate(256) => too_large("E_IMAGE_LIMIT"),
            Ok(info) => success(record(
                "ImageInfo",
                vec![
                    text(info.format),
                    int(info.width),
                    int(info.height),
                    int(info.bit_depth as usize),
                    int(info.channels as usize),
                    Value::Bool(info.animated),
                    int(usize::from(info.orientation)),
                    Value::Bool(info.adobe),
                ],
            )),
            Err(error) => failure(error.code, error.message),
        },
    )
}

pub(super) fn read(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let data = operands.bytes(0)?;
    let parts = operands.int(1)?;
    let limits = limits(vm, operands.int(2)?);
    let found = if parts & 2 != 0 {
        guion_image::frames(data, &limits)
    } else {
        guion_image::decode(data, parts & 1 != 0, &limits)
            .map(|image| vec![Frame { image, delay_ms: 0 }])
    };
    let mut found = match found {
        Ok(found) => found,
        Err(error) => return Ok(failure(error.code, error.message)),
    };
    // Frames are turned as the file's one orientation says.
    if parts & 3 == 3 {
        let degrees_and_flip = guion_image::exif_orientation(data);
        for frame in &mut found {
            match guion_image::orient(&frame.image, degrees_and_flip, &limits) {
                Ok(turned) => frame.image = turned,
                Err(error) => return Ok(failure(error.code, error.message)),
            }
        }
    }
    let size = found.iter().map(|f| f.image.data.len() + 128).sum();
    if !budget.allocate(size) {
        return Ok(too_large("E_IMAGE_LIMIT"));
    }
    Ok(success(list(
        found
            .into_iter()
            .map(|frame| {
                record(
                    "ImageFrame",
                    vec![image_record(frame.image), int(frame.delay_ms as usize)],
                )
            })
            .collect(),
    )))
}

pub(super) fn metadata(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let found = match guion_image::metadata(operands.bytes(0)?, &limits(vm, 0)) {
        Ok(found) => found,
        Err(error) => return Ok(failure(error.code, error.message)),
    };
    let size = found.icc.len()
        + found
            .exif
            .iter()
            .chain(&found.text)
            .map(|(k, v)| k.len() + v.len() + 64)
            .sum::<usize>();
    if !budget.allocate(size) {
        return Ok(too_large("E_IMAGE_LIMIT"));
    }
    Ok(success(record(
        "ImageMetadata",
        vec![
            float(found.gamma),
            super::signed(i64::from(found.srgb_intent)),
            text(found.icc_name),
            bytes(found.icc),
            float(found.dpi_x),
            float(found.dpi_y),
            map(found.exif),
            map(found.text),
        ],
    )))
}

pub(super) fn encode(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let Value::List(items) = &operands.values[0] else {
        return Err(operands.invalid("List[ImageFrame]"));
    };
    let limits = limits(vm, 0);
    let mut frames = Vec::with_capacity(items.len());
    let mut total = 0usize;
    for item in items.iter() {
        let [image, delay] = fields(item, operands)?.as_slice() else {
            return Err(operands.invalid("an ImageFrame"));
        };
        let image = match image_from(image, operands)? {
            Ok(image) => image,
            Err(error) => return Ok(failure(error.code, error.message)),
        };
        total = total.saturating_add(image.data.len());
        if total > limits.max_bytes {
            return Ok(too_large("E_IMAGE_LIMIT"));
        }
        let delay_ms = u32::try_from(operands.size(delay)?).unwrap_or(u32::MAX);
        frames.push(Frame { image, delay_ms });
    }
    let format = operands.text(1)?;
    let [first, second] = operands.sizes(2)?;
    let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let still = || match frames.as_slice() {
        [frame] => Ok(&frame.image),
        _ => Err(Error::argument(format!("a {format} holds one picture"))),
    };
    let written = match format {
        "png" => still().and_then(|i| guion_image::encode_png(i, number(first.min(9)))),
        "jpeg" => still().and_then(|i| guion_image::encode_jpeg(i, number(first), second != 0)),
        "bmp" => still().and_then(|i| guion_image::encode_bmp(i, &limits)),
        "webp" => still().and_then(|i| guion_image::encode_webp(i, &limits)),
        "gif" => {
            guion_image::encode_gif(&frames, u16::try_from(first).unwrap_or(u16::MAX), &limits)
        }
        "tiff" => {
            let pages: Vec<Image> = frames.into_iter().map(|f| f.image).collect();
            guion_image::encode_tiff(&pages, first != 0)
        }
        other => Err(Error::argument(format!(
            "`{other}` is not a format that is written"
        ))),
    };
    Ok(match written {
        Ok(data) if data.len() > vm.max_text_bytes || !budget.allocate(data.len()) => {
            too_large("E_IMAGE_LIMIT")
        }
        Ok(data) => success(bytes(data)),
        Err(error) => failure(error.code, error.message),
    })
}

pub(super) fn transform(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let image = match image_from(&operands.values[0], operands)? {
        Ok(image) => image,
        Err(error) => return Ok(failure(error.code, error.message)),
    };
    let limits = limits(vm, 0);
    let detail = operands.text(2)?;
    let [a, b, c, d] = operands.sizes(3)?;
    let result = match operands.text(1)? {
        "convert" => Layout::from_name(detail)
            .ok_or_else(|| Error::argument(format!("`{detail}` is not a pixel layout")))
            .and_then(|layout| guion_image::convert(&image, layout, &limits)),
        "crop" => guion_image::crop(&image, a, b, c, d, &limits),
        "resize" => Filter::from_name(detail)
            .ok_or_else(|| Error::argument(format!("`{detail}` is not a filter")))
            .and_then(|filter| guion_image::resize(&image, a, b, filter, &limits)),
        "rotate" => u32::try_from(a % 360)
            .map_err(|_| Error::argument("rotation is by 0, 90, 180 or 270 degrees"))
            .and_then(|degrees| guion_image::rotate(&image, degrees, &limits)),
        "flip" => guion_image::flip(&image, a != 0, &limits),
        "alpha" => guion_image::alpha(&image, &limits),
        other => Err(Error::argument(format!("`{other}` is not an operation"))),
    };
    charged(result, budget)
}
