//! The same checks on the Mac, for comparison: `cargo run --release --example on_mac -- <bundle>
//! <work>` with `smoke.gub` in `<bundle>`. Prints the JSON report.
fn main() {
    let mut args = std::env::args().skip(1);
    let bundle = std::path::PathBuf::from(args.next().expect("bundle directory"));
    let work = std::path::PathBuf::from(args.next().expect("work directory"));
    let report = guion_ios_smoke::run(&bundle, &work);
    // GUION_SMOKE_WRITE_EXPECTED=<data dir> writes the Mac's answers as the files the other
    // platforms are compared with.
    if let Ok(dir) = std::env::var("GUION_SMOKE_WRITE_EXPECTED") {
        for (name, text) in &report.outputs {
            std::fs::write(std::path::Path::new(&dir).join(name), text)
                .expect("write expected file");
        }
    }
    println!("{}", guion_ios_smoke::report(&report));
}
