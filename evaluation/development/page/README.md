# std:page and url_resolve

Programs that check `std:page` and `url_resolve`, each printing a count and what is wrong; `crates/cli/tests/stdlib_page_and_diff.rs` runs them all from this folder with `--file-root .`.

- `resolve.gu`: every example of RFC 3986 sections 5.4.1 and 5.4.2, and what else a page can write.
- `lines.gu`: what is read of each page in `fixtures/reading`, written as Koncord's `ContentReaderTests` writes it and compared with `expected/`. Name pages to print them: `guion run --file-root . lines.gu tables`.
- `reading.gu`, `declared.gu`, `forms.gu`: the cases of Koncord's other tests that need only a page's bytes, and `std:page`'s own rules.
- `hostile.gu`, `fuzz.gu`: pages made to be hard to read, and 1,500 cut up at random from the fixtures with a fixed seed.

`fixtures/` holds pages Koncord's authors wrote for its tests, copied byte for byte from its repository at commit `81e761e`, folders `atlas`, `declarations`, `forms` and `reading` of `Tests/ConcordanceCoreTests/ParsingTests`. None is a copy of anyone's live page.

`expected/` is Koncord's own expected reading with its `voices` field left out. Three pages differ from it on purpose:

- `measures`: the text a value is given is cleaned of white space at its ends, as all text is (`12`, not ` 12 `).
- `positions`: a heading whose `aria-level` is 2.5 is at level 2; `level` is a whole number.
- `widgets`: `std:html` reads a page as a browser that runs no scripts, so a `<p>` inside `<noscript>` is a paragraph of its own and ends the one around it. Koncord parses as a browser with scripts on.
