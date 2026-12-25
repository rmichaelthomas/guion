//! The named character references of the HTML Standard (2,231 names, from its `entities.json`), sorted
//! by name for a binary search. A name with a `;` is the full form; the 106 legacy names also stand
//! without one. The table is stored compressed (`cargo xtask packed-tables`, from `data/entities.txt`)
//! and read on first use.

use std::sync::OnceLock;

/// Each name with the text it stands for, sorted by name.
pub fn entities() -> &'static [(&'static str, &'static str)] {
    static TEXT: OnceLock<String> = OnceLock::new();
    static LIST: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    LIST.get_or_init(|| {
        let text = TEXT.get_or_init(|| {
            String::from_utf8(guion_unicode::unpack(include_bytes!(
                "../data/entities.zst"
            )))
            .expect("the entity table is text")
        });
        let mut parts = text.split('\0');
        std::iter::from_fn(|| Some((parts.next().filter(|n| !n.is_empty())?, parts.next()?)))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::entities;

    #[test]
    fn the_compressed_table_is_the_source_file() {
        let source: Vec<(String, String)> = include_str!("../data/entities.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| {
                let (name, codes) = line.rsplit_once(' ').unwrap();
                let value = codes
                    .split(',')
                    .map(|c| char::from_u32(u32::from_str_radix(c, 16).unwrap()).unwrap())
                    .collect();
                (name.to_owned(), value)
            })
            .collect();
        let read: Vec<(String, String)> = entities()
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        assert_eq!(read.len(), 2231);
        assert_eq!(read, source);
        assert!(entities().windows(2).all(|pair| pair[0].0 < pair[1].0));
    }
}
