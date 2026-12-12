//! The same checks on the Mac, for comparison: `cargo run --release --example on_mac -- <bundle>
//! <work>` with `smoke.gub` in `<bundle>`. Prints the JSON report.
fn main() {
    let mut args = std::env::args().skip(1);
    let bundle = std::path::PathBuf::from(args.next().expect("bundle directory"));
    let work = std::path::PathBuf::from(args.next().expect("work directory"));
    println!(
        "{}",
        guion_ios_smoke::report(&guion_ios_smoke::run(&bundle, &work))
    );
}
