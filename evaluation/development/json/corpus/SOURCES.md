# JSON corpus sources

- `JSONTestSuite/` is nst/JSONTestSuite at commit `1ef36fa01286573e846ac449e8683f8833c5b26a` (MIT license, copyright 2016 Nicolas Seriot). Only `test_parsing/` and the license are vendored.
- `nativejson-benchmark/` is miloyip/nativejson-benchmark at commit `478d5727c2a4048e835a29c65adecc7d795360d5` (MIT license, copyright 2014 Milo Yip). `data/twitter.json`, `data/jsonchecker/` and `data/roundtrip/` are vendored. `data/canada.json` and `data/citm_catalog.json` are over 1 MB; `fetch-corpus.sh` downloads them and they are git-ignored.
