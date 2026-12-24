//! Prints the text of each file, pages separated by form feeds, as `pdftotext` does.
fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: pdftext file.pdf [password]");
        std::process::exit(2);
    };
    let options = guion_pdf::Options {
        text: true,
        outline: true,
        password: args.next().unwrap_or_default().into_bytes(),
        ..Default::default()
    };
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    match guion_pdf::read(&data, &options, guion_pdf::Limits::default()) {
        Ok(document) => {
            for page in &document.pages {
                println!("{}", page.text);
                print!("\u{c}");
            }
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
