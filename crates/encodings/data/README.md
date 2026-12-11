# WHATWG Encoding Standard data

The index files (`index-*.txt`) and `encodings.json` in this folder are from the
[Encoding Standard](https://encoding.spec.whatwg.org/), Copyright © WHATWG (Apple, Google, Mozilla,
Microsoft), licensed under the
[Creative Commons Attribution 4.0 International License](https://creativecommons.org/licenses/by/4.0/).

They are vendored unchanged. `../build.rs` reads them and generates the decoder lookup tables;
`../tests/indexes.rs` checks every generated table against these files.
