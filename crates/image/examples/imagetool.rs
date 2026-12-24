//! `imagetool probe <file>`, or `imagetool convert <in> <out> [width height filter]`: the output
//! format is the extension. Used to check the codecs against other programs, and to time them.

use std::time::Instant;

use guion_image::{Filter, Limits};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let limits = Limits::default();
    let data = std::fs::read(&args[1]).expect("readable");
    if args[0] == "probe" {
        match guion_image::probe(&data, &limits) {
            Ok(info) => println!(
                "{} {}x{} depth {} channels {} animated {} orientation {}",
                info.format,
                info.width,
                info.height,
                info.bit_depth,
                info.channels,
                info.animated,
                info.orientation
            ),
            Err(error) => println!("{error}"),
        }
        return;
    }
    let start = Instant::now();
    let mut image = guion_image::decode(&data, true, &limits).expect("decodes");
    let decoded = start.elapsed();
    if args.len() > 5 {
        let filter = Filter::from_name(&args[5]).expect("a filter");
        let (w, h) = (args[3].parse().unwrap(), args[4].parse().unwrap());
        image = guion_image::resize(&image, w, h, filter, &limits).expect("resizes");
    }
    let start = Instant::now();
    let out = match args[2].rsplit('.').next().unwrap_or("") {
        "png" => guion_image::encode_png(&image, 6),
        "jpg" => guion_image::encode_jpeg(&image, 90, true),
        "bmp" => guion_image::encode_bmp(&image, &limits),
        "tif" => guion_image::encode_tiff(std::slice::from_ref(&image), true),
        "gif" => {
            let frame = guion_image::Frame { image, delay_ms: 0 };
            guion_image::encode_gif(&[frame], 0, &limits)
        }
        other => panic!("unknown output {other}"),
    }
    .expect("encodes");
    eprintln!(
        "decode {:.3}s encode {:.3}s",
        decoded.as_secs_f64(),
        start.elapsed().as_secs_f64()
    );
    std::fs::write(&args[2], out).expect("writable");
}
