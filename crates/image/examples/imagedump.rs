//! `imagedump <file> [--frames]`: writes `width height layout\n` and the pixels of each picture.

use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&args[1]).expect("readable");
    let limits = guion_image::Limits::default();
    let pictures = if args.iter().any(|a| a == "--frames") {
        guion_image::frames(&data, &limits).map(|f| f.into_iter().map(|f| f.image).collect())
    } else {
        guion_image::decode(&data, false, &limits).map(|i| vec![i])
    };
    let mut out = std::io::stdout().lock();
    match pictures {
        Ok(pictures) => {
            for p in pictures {
                writeln!(out, "{} {} {}", p.width, p.height, p.layout.name()).unwrap();
                out.write_all(&p.data).unwrap();
            }
        }
        Err(error) => {
            writeln!(out, "error {error}").unwrap();
            std::process::exit(1);
        }
    }
}
