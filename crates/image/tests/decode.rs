//! Pictures made by others decode to the pixels recorded for them; what the encoders write
//! reads back.

use std::path::Path;

use guion_image::{
    decode, encode_bmp, encode_gif, encode_jpeg, encode_png, encode_tiff, encode_webp,
    exif_orientation, frames, metadata, probe, resize, rotate, Filter, Frame, Image, Layout,
    Limits,
};

fn crc(data: &[u8]) -> String {
    format!("{:08x}", guion_deflate::crc32(data))
}

fn check(folder: &str) -> usize {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
    let expected = std::fs::read_to_string(folder.join("expected.txt")).unwrap();
    let mut count = 0;
    for line in expected.lines() {
        let mut fields = line.split(' ');
        let name = fields.next().unwrap();
        let data = std::fs::read(folder.join(name)).unwrap();
        let found = match decode(&data, false, &Limits::default()) {
            Ok(i) => format!(
                "{name} {} {} {} {}",
                i.width,
                i.height,
                i.layout.name(),
                crc(&i.data)
            ),
            Err(_) => format!("{name} error"),
        };
        assert_eq!(found, line);
        count += 1;
    }
    count
}

#[test]
fn png_suite() {
    assert_eq!(check("tests/pngsuite"), 176);
}

#[test]
fn samples_from_pillow() {
    assert_eq!(check("tests/samples"), 27);
}

fn picture(layout: Layout) -> Image {
    let limits = Limits::default();
    let mut image = Image::blank(23, 17, layout, &limits).unwrap();
    let mut state = 7u32;
    for byte in &mut image.data {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        *byte = (state >> 16) as u8;
    }
    image
}

#[test]
fn lossless_encoders_read_back() {
    let limits = Limits::default();
    use Layout::*;
    for layout in [Gray8, GrayA8, Rgb8, Rgba8, Gray16, GrayA16, Rgb16, Rgba16] {
        let image = picture(layout);
        let png = encode_png(&image, 6).unwrap();
        assert_eq!(decode(&png, false, &limits).unwrap(), image, "{layout:?}");
        for deflate in [false, true] {
            let tiff = encode_tiff(std::slice::from_ref(&image), deflate).unwrap();
            assert_eq!(decode(&tiff, false, &limits).unwrap(), image, "{layout:?}");
        }
    }
    for layout in [Gray8, GrayA8, Rgb8, Rgba8] {
        let image = picture(layout);
        let webp = encode_webp(&image, &limits).unwrap();
        let back = decode(&webp, false, &limits).unwrap();
        assert_eq!(
            guion_image::convert(&back, layout, &limits).unwrap(),
            image,
            "{layout:?}"
        );
    }
    for layout in [Rgb8, Rgba8] {
        let image = picture(layout);
        let bmp = encode_bmp(&image, &limits).unwrap();
        assert_eq!(decode(&bmp, false, &limits).unwrap(), image, "{layout:?}");
    }
    let cmyk = picture(Cmyk8);
    let tiff = encode_tiff(std::slice::from_ref(&cmyk), true).unwrap();
    assert_eq!(decode(&tiff, false, &limits).unwrap(), cmyk);
}

#[test]
fn several_frames_and_pages() {
    let limits = Limits::default();
    let pages = [picture(Layout::Rgb8), picture(Layout::Gray8)];
    let tiff = encode_tiff(&pages, false).unwrap();
    let found = frames(&tiff, &limits).unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].image, pages[1]);

    // Few enough colours to be kept exactly, with a clear pixel that moves.
    let gif_frames: Vec<Frame> = (0..3)
        .map(|k| {
            let mut image = Image::blank(9, 5, Layout::Rgba8, &limits).unwrap();
            for (i, p) in image.data.chunks_exact_mut(4).enumerate() {
                if i != k {
                    p.copy_from_slice(&[(i % 7) as u8 * 30, k as u8 * 90, 4, 255]);
                }
            }
            Frame {
                image,
                delay_ms: 50 * (k as u32 + 1),
            }
        })
        .collect();
    let gif = encode_gif(&gif_frames, 0, &limits).unwrap();
    assert_eq!(frames(&gif, &limits).unwrap(), gif_frames);
    assert!(probe(&gif, &limits).unwrap().animated);

    // Enough colours to need new LZW tables.
    let mut noisy = Image::blank(200, 200, Layout::Rgb8, &limits).unwrap();
    for (i, p) in noisy.data.chunks_exact_mut(3).enumerate() {
        let v = (i * i / 7 % 251) as u8;
        p.copy_from_slice(&[v, v, v]);
    }
    let still = [Frame {
        image: noisy.clone(),
        delay_ms: 0,
    }];
    let back = decode(&encode_gif(&still, 0, &limits).unwrap(), false, &limits).unwrap();
    for (a, b) in back.data.chunks_exact(4).zip(noisy.data.chunks_exact(3)) {
        assert_eq!(&a[..3], b);
    }
}

#[test]
fn jpeg_is_close_to_what_was_written() {
    let limits = Limits::default();
    let mut smooth = Image::blank(41, 27, Layout::Rgb8, &limits).unwrap();
    for (i, p) in smooth.data.chunks_exact_mut(3).enumerate() {
        let (x, y) = (i % 41, i / 41);
        p.copy_from_slice(&[x as u8 * 6, y as u8 * 9, 128]);
    }
    for subsample in [false, true] {
        let jpeg = encode_jpeg(&smooth, 95, subsample).unwrap();
        let back = decode(&jpeg, false, &limits).unwrap();
        let worst = back
            .data
            .iter()
            .zip(&smooth.data)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 12, "{worst}");
    }
    let gray = picture(Layout::Gray8);
    let jpeg = encode_jpeg(&gray, 100, true).unwrap();
    assert_eq!(decode(&jpeg, false, &limits).unwrap().layout, Layout::Gray8);
}

#[test]
fn orientation_is_read_and_applied() {
    let limits = Limits::default();
    let image = picture(Layout::Rgb8);
    let jpeg = encode_jpeg(&image, 90, false).unwrap();
    // An Exif block saying 6: the picture is shown turned a quarter clockwise.
    let mut tagged = vec![0xFF, 0xD8, 0xFF, 0xE1, 0, 34];
    tagged.extend_from_slice(b"Exif\0\0MM\0*\0\0\0\x08\0\x01");
    tagged.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
    tagged.extend_from_slice(&jpeg[2..]);
    assert_eq!(exif_orientation(&tagged), 6);
    assert_eq!(probe(&tagged, &limits).unwrap().orientation, 6);
    let stored = decode(&tagged, false, &limits).unwrap();
    let shown = decode(&tagged, true, &limits).unwrap();
    assert_eq!(shown, rotate(&stored, 90, &limits).unwrap());
    let tags = metadata(&tagged, &limits).unwrap().exif;
    assert_eq!(tags, [("Orientation".to_owned(), "6".to_owned())]);
}

#[test]
fn sizes_are_checked_before_allocating() {
    let small = Limits {
        max_pixels: 100,
        ..Limits::default()
    };
    let png = encode_png(&picture(Layout::Rgb8), 6).unwrap();
    assert_eq!(
        decode(&png, false, &small).unwrap_err().code,
        "E_IMAGE_LIMIT"
    );
    assert_eq!(
        resize(
            &picture(Layout::Rgb8),
            100_000,
            100_000,
            Filter::Area,
            &small
        )
        .unwrap_err()
        .code,
        "E_IMAGE_LIMIT"
    );
}
