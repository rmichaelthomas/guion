//! Writes one line per code point (code point, category, canonical combining class, decomposition,
//! numeric value, East Asian width, mirrored, name) to the file named by `GUION_UNICODE_DUMP`, for
//! `evaluation/development/unicode/lane_b_python.py` to compare with Python's `unicodedata`.
//! Run with `GUION_UNICODE_DUMP=/path cargo test -p guion-unicode --test dump_properties --release -- --ignored`.

use guion_unicode::{names, props, query};

#[test]
#[ignore = "writes a file for the Python comparison"]
fn dump_properties() {
    let Ok(path) = std::env::var("GUION_UNICODE_DUMP") else {
        panic!("set GUION_UNICODE_DUMP to the output path");
    };
    let mirrored = props::binary_property_index("Bidi_Mirrored").unwrap();
    let mut out = String::new();
    for cp in 0..=0x10ffffu32 {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let name = names::name(c).unwrap_or_default();
        let numeric = query::property(c, "numeric_value").unwrap_or_default();
        out.push_str(&format!(
            "{cp:X}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            props::general_category(c),
            props::combining_class(c),
            props::decomposition(c),
            numeric,
            props::east_asian_width(c),
            u8::from(props::has_binary(c, mirrored)),
            props::age(c),
            name
        ));
    }
    std::fs::write(path, out).unwrap();
}
