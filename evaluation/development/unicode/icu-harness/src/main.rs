//! Records what ICU4X 2.4 does, as fixtures for the guion-unicode build (build 7 of the own-it series).
//!
//! This crate is deliberately not part of the repository workspace: it is the only place `icu_collator`
//! and `icu_segmenter` appear, and the workspace lock never lists them. Subcommands:
//!
//! - `corpus <out>`: write the 100,000-string equivalence corpus (deterministic).
//! - `record <corpus> <dir>`: write ICU's casefold, normalization, whitespace and case-mapping results
//!   for the corpus, as lists of the strings whose output differs from the input.
//! - `collation <dir>`: write the word lists and ICU's collation results for ten locales.
//! - `speed <corpus> <out.json>`: time case mapping, normalization, grapheme segmentation and collation
//!   on a 10 MB mixed-script text (best of 5).

use icu_casemap::CaseMapper;
use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::preferences::{CollationCaseFirst, CollationNumericOrdering};
use icu_collator::{Collator, CollatorPreferences};
use icu_locale::Locale;
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_properties::props::{GeneralCategory, Script, WhiteSpace};
use icu_properties::{CodePointMapData, CodePointSetData};
use icu_segmenter::GraphemeClusterSegmenter;
use std::collections::BTreeMap;
use std::fs;
use std::time::Instant;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn assigned_by_script() -> BTreeMap<u16, Vec<char>> {
    let scripts = CodePointMapData::<Script>::new();
    let categories = CodePointMapData::<GeneralCategory>::new();
    let mut by_script: BTreeMap<u16, Vec<char>> = BTreeMap::new();
    for cp in 0..=0x10FFFFu32 {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        match categories.get(c) {
            GeneralCategory::Unassigned
            | GeneralCategory::PrivateUse
            | GeneralCategory::Surrogate
            | GeneralCategory::Control => continue,
            _ => {}
        }
        by_script
            .entry(scripts.get(c).to_icu4c_value())
            .or_default()
            .push(c);
    }
    by_script
}

const EDGE: &[&str] = &[
    "",
    " ",
    "  a  b  ",
    "\u{a0}x\u{2003}y\u{3000}",
    "\t\n\r\u{b}\u{c}\u{85}\u{1680}\u{2028}\u{2029}\u{202f}\u{205f}",
    "Straße",
    "STRASSE",
    "ẞ",
    "ß",
    "ΑΣ",
    "ΑΣ ΑΣΑ Σ",
    "ΌΣΟΣ",
    "İ",
    "ı",
    "I",
    "i̇",
    "ǅ",
    "ǆ",
    "Ǆ",
    "ŉ",
    "ﬃ",
    "ﬁ",
    "Å",
    "Å",
    "Å",
    "\u{212b}",
    "\u{2126}",
    "Ω",
    "ǰ",
    "ΐ",
    "ᾳ",
    "ᾼ",
    "ᾈ",
    "ᾷ",
    "\u{1e9e}",
    "\u{3c2}",
    "ς",
    "σ",
    "Σ",
    "ǈ",
    "ʼn",
    "\u{0}",
    "a\u{0}b",
    "\u{fffe}",
    "\u{ffff}",
    "\u{10ffff}",
    "\u{10fffe}",
    "\u{fdd0}",
    "\u{e000}",
    "\u{f8ff}",
    "é",
    "e\u{301}",
    "e\u{301}\u{323}",
    "e\u{323}\u{301}",
    "ệ",
    "ế",
    "\u{1e0b}\u{323}",
    "\u{1e0d}\u{307}",
    "각",
    "\u{1100}\u{1161}\u{11a8}",
    "\u{1100}\u{1161}",
    "\u{ac00}\u{11a8}",
    "\u{d7a3}",
    "\u{d7fb}",
    "\u{a960}",
    "ｱ",
    "ｶﾞ",
    "ガ",
    "カ\u{3099}",
    "㌀",
    "㍿",
    "①",
    "ⅷ",
    "⑴",
    "ﷺ",
    "ﬆ",
    "ǉ",
    "ǌ",
    "ĳ",
    "ĲĲ",
    "ﬀ",
    "ﬅ",
    "🏳️‍🌈",
    "👨‍👩‍👧‍👦",
    "👍🏽",
    "🇯🇵🇺🇸",
    "1️⃣",
    "#️⃣",
    "🧑‍🤝‍🧑",
    "🧑🏻‍🤝‍🧑🏿",
    "❤️",
    "❤",
    "✌🏿",
    "🏴󠁧󠁢󠁥󠁮󠁧󠁿",
    "\u{200d}",
    "\u{200c}",
    "\u{feff}",
    "\u{ad}",
    "\u{34f}",
    "\u{2060}",
    "\u{e0001}",
    "\u{e0100}",
    "\u{fe0f}",
    "ὈΔΥΣΣΕΎΣ",
    "ΧΑΟΣ",
    "ΧΑΟΣ.",
    "A.Σ",
    "Ὀδυσσεύς",
    "ΣΑΣ",
    "Σ.",
    "a Σ",
    "ΑΣ\u{301}",
    "Σ\u{301}Α",
    "Ǉ",
    "ǋ",
    "ǈ",
    "ʻ",
    "ꞌ",
    "Ꞌ",
    "Ꞔ",
    "Ɥ",
    "Ɦ",
    "ᲀ",
    "ᲈ",
    "Ᲊ",
    "ᲊ",
    "ꭰ",
    "Ꭰ",
    "ᏸ",
    "Ᏸ",
    "𐐀",
    "𐐨",
    "𐒰",
    "𐓘",
    "𖹀",
    "𖹠",
    "𞤀",
    "𞤢",
    "𑢠",
    "𑣀",
    "𐲀",
    "𐳀",
    "𐵐",
    "𐵰",
    "ǰ\u{301}",
    "ʼn\u{301}",
    "ǲ",
    "ᾲ",
    "ῂ",
    "ῄ",
    "ῲ",
    "ῴ",
    "ᾶ",
    "ῆ",
    "ῶ",
    "ΐ",
    "ΰ",
    "ῒ",
    "ῢ",
    "ῗ",
    "ῧ",
    "\u{0345}",
    "ͅ",
    "A\u{0345}",
    "ᾳ\u{0345}",
    "Ι\u{0345}",
    "a\u{0307}",
    "I\u{0307}",
    "i\u{0307}",
    "\u{300}\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307}\u{308}\u{309}",
    "a\u{300}\u{301}\u{302}\u{303}\u{304}",
    "a\u{1d16d}\u{1d165}",
    "\u{1d15e}",
    "\u{1d15f}",
    "\u{1d1bb}",
    "\u{1d1bc}",
    "\u{2f800}",
    "\u{2fa1d}",
    "\u{fa10}",
    "\u{f900}",
];

const ZWJ_BASES: &[&str] = &[
    "👨", "👩", "🧑", "👦", "👧", "👶", "🧒", "🧓", "👮", "🕵", "💂", "🏃", "🏊", "🚴", "⛹", "🏋",
    "🤸", "🧘", "🧙", "🧚", "👁", "🗨", "🏳", "🏴", "❤", "🔥", "🌈", "🚀", "🎤", "🏫", "🏭", "💻",
    "🔧", "🍳", "🌾", "⚕", "⚖", "✈", "🤝", "🐻", "🐦", "🐈", "🐕",
];
const SKIN: &[&str] = &[
    "\u{1f3fb}",
    "\u{1f3fc}",
    "\u{1f3fd}",
    "\u{1f3fe}",
    "\u{1f3ff}",
];

fn pick<'a, T>(rng: &mut Rng, items: &'a [T]) -> &'a T {
    &items[rng.below(items.len())]
}

fn emoji_sequence(rng: &mut Rng) -> String {
    let mut out = String::new();
    let parts = 1 + rng.below(4);
    for part in 0..parts {
        if part > 0 {
            out.push('\u{200d}');
        }
        match rng.below(6) {
            0 => {
                let a = char::from_u32(0x1F1E6 + rng.below(26) as u32).unwrap();
                let b = char::from_u32(0x1F1E6 + rng.below(26) as u32).unwrap();
                out.push(a);
                out.push(b);
            }
            1 => {
                out.push(['0', '1', '5', '9', '#', '*'][rng.below(6)]);
                out.push('\u{fe0f}');
                out.push('\u{20e3}');
            }
            _ => {
                out.push_str(pick(rng, ZWJ_BASES));
                match rng.below(4) {
                    0 => out.push_str(pick(rng, SKIN)),
                    1 => out.push('\u{fe0f}'),
                    2 => out.push('\u{fe0e}'),
                    _ => {}
                }
            }
        }
    }
    if rng.below(5) == 0 {
        out.push_str(" x");
    }
    out
}

fn build_corpus() -> Vec<String> {
    let mut rng = Rng(0x6775_696f_6e75_6e69);
    let by_script = assigned_by_script();
    let all: Vec<char> = by_script.values().flatten().copied().collect();
    let scripts: Vec<&Vec<char>> = by_script.values().collect();
    let marks: Vec<char> = all
        .iter()
        .copied()
        .filter(|c| {
            matches!(
                CodePointMapData::<GeneralCategory>::new().get(*c),
                GeneralCategory::NonspacingMark
                    | GeneralCategory::SpacingMark
                    | GeneralCategory::EnclosingMark
            )
        })
        .collect();
    let whitespace: Vec<char> = (0..=0x10FFFFu32)
        .filter_map(char::from_u32)
        .filter(|c| CodePointSetData::new::<WhiteSpace>().contains(*c))
        .collect();
    let mut corpus: Vec<String> = Vec::with_capacity(100_000);
    for edge in EDGE {
        corpus.push((*edge).to_owned());
    }
    // Every assigned character on its own, so no property is left out.
    for c in &all {
        if corpus.len() >= 30_000 {
            break;
        }
        if rng.below(4) == 0 {
            corpus.push(c.to_string());
        }
    }
    // One run per script with the script's own characters, at least 100 strings each.
    for chars in &scripts {
        for _ in 0..100 {
            let length = 1 + rng.below(24);
            let mut text = String::new();
            for _ in 0..length {
                if rng.below(9) == 0 {
                    text.push(*pick(&mut rng, &whitespace));
                } else {
                    text.push(*pick(&mut rng, chars));
                }
            }
            corpus.push(text);
        }
    }
    while corpus.len() < 56_000 {
        let chars = *pick(&mut rng, &scripts);
        let length = 1 + rng.below(40);
        let mut text = String::new();
        for _ in 0..length {
            if rng.below(8) == 0 {
                text.push(' ');
            } else {
                text.push(*pick(&mut rng, chars));
            }
        }
        corpus.push(text);
    }
    // Mixed scripts.
    while corpus.len() < 66_000 {
        let length = 2 + rng.below(30);
        let mut text = String::new();
        for _ in 0..length {
            text.push(*pick(&mut rng, &all));
        }
        corpus.push(text);
    }
    // Combining-mark stacks.
    while corpus.len() < 76_000 {
        let mut text = String::new();
        for _ in 0..1 + rng.below(4) {
            text.push(*pick(&mut rng, &all));
            for _ in 0..rng.below(7) {
                text.push(*pick(&mut rng, &marks));
            }
        }
        corpus.push(text);
    }
    // Emoji ZWJ sequences, flags and keycaps.
    while corpus.len() < 84_000 {
        let mut text = String::new();
        for _ in 0..1 + rng.below(3) {
            text.push_str(&emoji_sequence(&mut rng));
        }
        corpus.push(text);
    }
    // Hangul syllables, jamo sequences.
    while corpus.len() < 92_000 {
        let mut text = String::new();
        for _ in 0..1 + rng.below(8) {
            match rng.below(4) {
                0 => text.push(char::from_u32(0xAC00 + rng.below(11172) as u32).unwrap()),
                1 => {
                    text.push(char::from_u32(0x1100 + rng.below(19) as u32).unwrap());
                    text.push(char::from_u32(0x1161 + rng.below(21) as u32).unwrap());
                    if rng.below(2) == 0 {
                        text.push(char::from_u32(0x11A8 + rng.below(27) as u32).unwrap());
                    }
                }
                2 => text.push(char::from_u32(0x1100 + rng.below(256) as u32).unwrap()),
                _ => text.push(char::from_u32(0x3131 + rng.below(94) as u32).unwrap()),
            }
        }
        corpus.push(text);
    }
    // Whitespace-heavy strings, for the collapse and trim functions.
    while corpus.len() < 96_000 {
        let mut text = String::new();
        for _ in 0..1 + rng.below(12) {
            for _ in 0..rng.below(3) {
                text.push(*pick(&mut rng, &whitespace));
            }
            for _ in 0..1 + rng.below(4) {
                text.push(*pick(&mut rng, &all));
            }
        }
        corpus.push(text);
    }
    // Random code points over the whole range (includes characters newer than ICU4X's data).
    while corpus.len() < 100_000 {
        let mut text = String::new();
        for _ in 0..1 + rng.below(10) {
            loop {
                let cp = rng.below(0x110000) as u32;
                if let Some(c) = char::from_u32(cp) {
                    text.push(c);
                    break;
                }
            }
        }
        corpus.push(text);
    }
    corpus.truncate(100_000);
    corpus
}

fn read_corpus(path: &str) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap()
        .split('\n')
        .map(unescape)
        .collect::<Vec<_>>()
}

fn write_diffs(dir: &str, name: &str, corpus: &[String], f: &dyn Fn(&str) -> String) {
    let mut out = String::new();
    for (index, text) in corpus.iter().enumerate() {
        let result = f(text);
        if &result != text {
            out.push_str(&format!("{index}\t{}\n", escape(&result)));
        }
    }
    fs::write(format!("{dir}/{name}.tsv"), out).unwrap();
}

fn collapse(text: &str) -> String {
    let whitespace = CodePointSetData::new::<WhiteSpace>();
    let mut output = String::with_capacity(text.len());
    let mut needs_space = false;
    for scalar in text.chars() {
        if whitespace.contains(scalar) {
            needs_space = !output.is_empty();
        } else {
            if needs_space {
                output.push(' ');
            }
            needs_space = false;
            output.push(scalar);
        }
    }
    output
}

fn record(corpus_path: &str, dir: &str) {
    let corpus = read_corpus(corpus_path);
    fs::create_dir_all(dir).unwrap();
    let mapper = CaseMapper::new();
    write_diffs(dir, "casefold", &corpus, &|t| {
        mapper.fold_string(t).into_owned()
    });
    write_diffs(dir, "nfc", &corpus, &|t| {
        ComposingNormalizerBorrowed::new_nfc()
            .normalize(t)
            .into_owned()
    });
    write_diffs(dir, "nfd", &corpus, &|t| {
        DecomposingNormalizerBorrowed::new_nfd()
            .normalize(t)
            .into_owned()
    });
    write_diffs(dir, "nfkc", &corpus, &|t| {
        ComposingNormalizerBorrowed::new_nfkc()
            .normalize(t)
            .into_owned()
    });
    write_diffs(dir, "nfkd", &corpus, &|t| {
        DecomposingNormalizerBorrowed::new_nfkd()
            .normalize(t)
            .into_owned()
    });
    write_diffs(dir, "collapse_whitespace", &corpus, &|t| collapse(t));
    let root = icu_locale::LanguageIdentifier::UNKNOWN;
    write_diffs(dir, "upper", &corpus, &|t| {
        mapper.uppercase_to_string(t, &root).into_owned()
    });
    write_diffs(dir, "lower", &corpus, &|t| {
        mapper.lowercase_to_string(t, &root).into_owned()
    });
    // Grapheme boundaries (ICU4X's UAX #29) for strings that are not a single scalar.
    let segmenter = GraphemeClusterSegmenter::new();
    let mut out = String::new();
    for (index, text) in corpus.iter().enumerate() {
        if text.chars().count() < 2 {
            continue;
        }
        let breaks: Vec<String> = segmenter.segment_str(text).map(|b| b.to_string()).collect();
        out.push_str(&format!("{index}\t{}\n", breaks.join(",")));
    }
    fs::write(format!("{dir}/graphemes.tsv"), out).unwrap();
}

struct Setup {
    name: &'static str,
    locale: &'static str,
    strength: Option<Strength>,
    numeric: bool,
    upper_first: bool,
    pool: &'static str,
}

const LATIN: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 -'.,éèêëáàâäãåæçñöøüßíìîïóòôõúùûýÿœšžčěřůłśźżąęőű";

const SETUPS: &[Setup] = &[
    Setup { name: "en", locale: "en", strength: None, numeric: false, upper_first: false, pool: LATIN },
    Setup { name: "en-numeric", locale: "en", strength: None, numeric: true, upper_first: false, pool: "abcAB0123456789 -" },
    Setup { name: "en-upper-first", locale: "en", strength: None, numeric: false, upper_first: true, pool: "abcdABCDéÉ -" },
    Setup { name: "en-primary", locale: "en", strength: Some(Strength::Primary), numeric: false, upper_first: false, pool: LATIN },
    Setup { name: "en-secondary", locale: "en", strength: Some(Strength::Secondary), numeric: false, upper_first: false, pool: LATIN },
    Setup { name: "de", locale: "de", strength: None, numeric: false, upper_first: false, pool: "abcdefghijklmnopqrstuvwxyzäöüßABCÄÖÜ -" },
    Setup { name: "de-phonebook", locale: "de-u-co-phonebk", strength: None, numeric: false, upper_first: false, pool: "aeouäöüßAEOUÄÖÜbcdsmn -" },
    Setup { name: "fr", locale: "fr", strength: None, numeric: false, upper_first: false, pool: "abcdefghijklmnopqrstuvwxyzéèêëàâçîïôùûüœæÉÈABC -'" },
    Setup { name: "fr-CA", locale: "fr-CA", strength: None, numeric: false, upper_first: false, pool: "abcdefghijklmnopqrstuvwxyzéèêëàâçîïôùûüœæÉÈABC -'" },
    Setup { name: "es", locale: "es", strength: None, numeric: false, upper_first: false, pool: "abcdefghijklmnñopqrstuvwxyzáéíóúüÑABCÁ -" },
    Setup { name: "es-traditional", locale: "es-u-co-trad", strength: None, numeric: false, upper_first: false, pool: "abcdefghijklmnñopqrstuvwxyzáéíóúüchllCHLLÑ -" },
    Setup { name: "sv", locale: "sv", strength: None, numeric: false, upper_first: false, pool: "abcdefghijklmnopqrstuvwxyzåäöéüÅÄÖABC -" },
    Setup { name: "tr", locale: "tr", strength: None, numeric: false, upper_first: false, pool: "abcçdefgğhıiİjklmnoöprsştuüvyzABCÇĞIÖŞÜ -" },
    Setup { name: "pl", locale: "pl", strength: None, numeric: false, upper_first: false, pool: "aąbcćdeęfghijklłmnńoóprsśtuwyzźżAĄĆĘŁŃÓŚŹŻ -" },
    Setup { name: "ru", locale: "ru", strength: None, numeric: false, upper_first: false, pool: "абвгдеёжзийклмнопрстуфхцчшщъыьэюяАБВГДЕЁЖЗabc -" },
    Setup { name: "ja", locale: "ja", strength: None, numeric: false, upper_first: false, pool: "あいうえおかきくけこさしすせそたちつてとなにぬねのアイウエオカキクケコサシスセソタチツテトー漢字日本語東京大阪ゔがぎぐ゛゜ぁゃゅょっ abAB" },
    Setup { name: "zh-pinyin", locale: "zh", strength: None, numeric: false, upper_first: false, pool: "中文汉字拼音北京上海天地人大小山水火木金土日月阿啊爱安啊波 abAB" },
    Setup { name: "zh-stroke", locale: "zh-u-co-stroke", strength: None, numeric: false, upper_first: false, pool: "中文汉字拼音北京上海天地人大小山水火木金土日月阿啊爱安啊波 abAB" },
    Setup { name: "ko", locale: "ko", strength: None, numeric: false, upper_first: false, pool: "가나다라마바사아자차카타파하각힣한글韓國漢字ㄱㄴㅏㅓ abAB" },
    Setup { name: "cs", locale: "cs", strength: None, numeric: false, upper_first: false, pool: "abcčdeéfghchijklmnopqrřsštuvwxyzžáíýěúůÁČŘŠŽ -" },
    Setup { name: "da", locale: "da", strength: None, numeric: false, upper_first: false, pool: "abcdefghijklmnopqrstuvwxyzæøåäöüAAaaÆØÅ -" },
    Setup { name: "ar", locale: "ar", strength: None, numeric: false, upper_first: false, pool: "ابتثجحخدذرزسشصضطظعغفقكلمنهويةىءآأإؤئً ٌ ٍ َ ُ ِ ّ ْabAB ٠١٢٣" },
];

fn make_collator(setup: &Setup) -> icu_collator::CollatorBorrowed<'static> {
    let locale: Locale = setup.locale.parse().unwrap();
    let mut prefs = CollatorPreferences::from(&locale);
    if setup.numeric {
        prefs.numeric_ordering = Some(CollationNumericOrdering::True);
    }
    if setup.upper_first {
        prefs.case_first = Some(CollationCaseFirst::Upper);
    }
    let mut options = CollatorOptions::default();
    options.strength = setup.strength.or(Some(Strength::Tertiary));
    Collator::try_new(prefs, options).unwrap()
}

fn collation(dir: &str) {
    fs::create_dir_all(dir).unwrap();
    let mut index_out = String::new();
    for (position, setup) in SETUPS.iter().enumerate() {
        let mut rng = Rng(0x636f_6c6c + position as u64);
        let pool: Vec<char> = setup.pool.chars().collect();
        let mut words: Vec<String> = Vec::new();
        while words.len() < 4000 {
            let length = 1 + rng.below(6);
            let word: String = (0..length).map(|_| *pick(&mut rng, &pool)).collect();
            if !words.contains(&word) {
                words.push(word);
            }
        }
        let collator = make_collator(setup);
        let mut order: Vec<usize> = (0..words.len()).collect();
        order.sort_by(|a, b| collator.compare(&words[*a], &words[*b]).then(a.cmp(b)));
        let mut text = String::new();
        text.push_str(&format!("# {} locale={}\n", setup.name, setup.locale));
        for word in &words {
            text.push_str(&format!("W\t{}\n", escape(word)));
        }
        text.push_str(&format!(
            "O\t{}\n",
            order
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        ));
        // 20,000 pairs.
        let mut pairs = String::new();
        for _ in 0..5_000 {
            let a = rng.below(words.len());
            let b = rng.below(words.len());
            let sign = match collator.compare(&words[a], &words[b]) {
                std::cmp::Ordering::Less => '<',
                std::cmp::Ordering::Equal => '=',
                std::cmp::Ordering::Greater => '>',
            };
            pairs.push_str(&format!("{a},{b},{sign};"));
        }
        text.push_str(&format!("P\t{pairs}\n"));
        fs::write(format!("{dir}/{}.txt", setup.name), text).unwrap();
        index_out.push_str(&format!(
            "{}\t{}\t{}\n",
            setup.name,
            setup.locale,
            words.len()
        ));
    }
    fs::write(format!("{dir}/index.tsv"), index_out).unwrap();
}

fn speed_text(corpus: &[String]) -> String {
    let mut text = String::with_capacity(10_100_000);
    'outer: loop {
        for line in corpus {
            if line.is_empty() {
                continue;
            }
            text.push_str(line);
            text.push('\n');
            if text.len() >= 10_000_000 {
                break 'outer;
            }
        }
    }
    text
}

fn best_of_5(mut f: impl FnMut() -> usize) -> (f64, usize) {
    let mut best = f64::MAX;
    let mut check = 0;
    for _ in 0..5 {
        let start = Instant::now();
        check = f();
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed < best {
            best = elapsed;
        }
    }
    (best, check)
}

fn speed(corpus_path: &str, out: &str) {
    let corpus = read_corpus(corpus_path);
    let text = speed_text(&corpus);
    let mapper = CaseMapper::new();
    let root = icu_locale::LanguageIdentifier::UNKNOWN;
    let mut lines = Vec::new();
    let mut add = |name: &str, (seconds, check): (f64, usize)| {
        eprintln!("{name}: {seconds:.4}s ({check})");
        lines.push(format!("  \"{name}\": {seconds:.6}"));
    };
    add("casefold", best_of_5(|| mapper.fold_string(&text).len()));
    add(
        "uppercase",
        best_of_5(|| mapper.uppercase_to_string(&text, &root).len()),
    );
    add(
        "lowercase",
        best_of_5(|| mapper.lowercase_to_string(&text, &root).len()),
    );
    add(
        "nfc",
        best_of_5(|| {
            ComposingNormalizerBorrowed::new_nfc()
                .normalize(&text)
                .len()
        }),
    );
    add(
        "nfd",
        best_of_5(|| {
            DecomposingNormalizerBorrowed::new_nfd()
                .normalize(&text)
                .len()
        }),
    );
    add(
        "nfkc",
        best_of_5(|| {
            ComposingNormalizerBorrowed::new_nfkc()
                .normalize(&text)
                .len()
        }),
    );
    let segmenter = GraphemeClusterSegmenter::new();
    add(
        "graphemes",
        best_of_5(|| segmenter.segment_str(&text).count()),
    );
    let collator = Collator::try_new(Default::default(), CollatorOptions::default()).unwrap();
    let words: Vec<&str> = text.split('\n').collect();
    add(
        "collation_sort",
        best_of_5(|| {
            let mut sorted = words.clone();
            sorted.sort_by(|a, b| collator.compare(a, b));
            sorted.len() + sorted[0].len()
        }),
    );
    add(
        "collation_sort_keys",
        best_of_5(|| {
            let mut total = 0;
            let mut key = Vec::new();
            for word in &words {
                key.clear();
                let _ = collator.write_sort_key_to(word, &mut key);
                total += key.len();
            }
            total
        }),
    );
    let json = format!(
        "{{\n  \"bytes\": {},\n  \"icu4x\": \"2.4.0\",\n  \"method\": \"best of 5, release build, single thread\",\n{}\n}}\n",
        text.len(),
        lines.join(",\n")
    );
    fs::write(out, json).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("corpus") => {
            let corpus = build_corpus();
            let mut out = String::new();
            for line in &corpus {
                out.push_str(&escape(line));
                out.push('\n');
            }
            out.pop();
            fs::write(&args[2], out).unwrap();
        }
        Some("record") => record(&args[2], &args[3]),
        Some("collation") => collation(&args[2]),
        Some("speed") => speed(&args[2], &args[3]),
        _ => eprintln!("usage: corpus <out> | record <corpus> <dir> | collation <dir> | speed <corpus> <out.json>"),
    }
}
