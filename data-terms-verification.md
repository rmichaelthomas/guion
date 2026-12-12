# Data terms: verification

Branch `feat/data-terms` at b88e9d71, from `main` at e3ec576a. Artifact format 106. Written by `scripts/verify-data-terms.sh` on Darwin arm64.

Every row is a command over fixtures in the repository (`crates/cli/tests/fixtures/terms`, `crates/cli/tests/fixtures/flows`). No real terms and no real catalog are used. Logs are in `target/verify-data-terms/`.

## A. Terms

| # | Check | Result |
|---|---|---|
| A1 | every error code reproduced from a fixture, from a directory outside the repository: E_TERMS_PARSE, E_TERMS_FORMAT, E_TERMS_UNKNOWN_KIND, E_TERMS_MISSING_BECAUSE, E_TERMS_CONFLICT, E_SURFACE_FORMAT, E_RESULT_FORMAT | **PASS** |
| A2 | a permit and a forbid with the same data and target are refused (E_TERMS_CONFLICT, with the line, exit 1 from validate) | **PASS** |
| A3 | guion terms explain on the youth-records fixture gives exactly the expected sentences | **PASS** |
| A4 | the package's own tests (every error code, rule matching, canonical form, diff, Cutter, explain) | **PASS** |

## B. Check

| # | Check | Result |
|---|---|---|
| B1 | one fixture gives all four outcomes: {"cannot_tell":1,"forbidden":1,"not_covered":1,"permitted":2}; exit 1 | **PASS** |
| B2 | exit codes: cannot_tell alone exits 0, and 1 with --strict; forbidden exits 1; a usage mistake exits 2 | **PASS** |
| B3 | the CLI terms tests (outcomes, exit codes, declared surfaces, conflicts) | **PASS** |
| B4 | invariant 1: the browser (real guion_vm.wasm and terms.gub) and guion terms check --json give byte-identical result JSON | **PASS** |

## C. Signing

| # | Check | Result |
|---|---|---|
| C1 | sign, verify, a tampered result fails, the wrong expected key fails | **PASS** |
| C2 | the key file is mode 0600 and its bytes appear in no output (temporary GUION_TERMS_KEY) | **PASS** |
| C3 | end to end from the command line: signed, verified against the printed public key, key file 0600, private key absent from all output | **PASS** |

## D. Diff

| # | Check | Result |
|---|---|---|
| D1 | an identical result exits 0; a new destination exits 1 (widening); a terms change is reported | **PASS** |
| D2 | a result compared with itself exits 0, from the command line | **PASS** |

## E. Labels and flows

| # | Check | Result |
|---|---|---|
| E1 | every flow case: HTTP body (proven), helper path, record into list into file, unlabelled field, closure via map_list (possible), recursion, computed host (cannot_tell), labelled host, a program without labels gives the phase-1 surface, terms check on a labelled program, label/labelled as identifiers, E_LABEL_UNKNOWN and E_LABEL_DUPLICATE, labels through imports, format 106 artifact flows | **PASS** |
| E2 | an instruction with no rule joins every operand (a label is never lost); call paths are cut at cycles | **PASS** |
| E3 | format 106 round-trips labels; format 105 reads with none; a labelled field cannot be written below 106 | **PASS** |
| E4 | the browser VM adapter runs the same program written at format 105 and, labelled, at 106 | **PASS** |
| E5 | the built browser module loads format 106 artifacts (site tests run the format 106 terms.gub) | **PASS** |

## F. Cutter

| # | Check | Result |
|---|---|---|
| F1 | labelled, importing, unlabelled and unmapped-kind cards give the expected outcomes; the report says may reach; an unknown system exits 2 | **PASS** |
| F2 | 2,000-card catalog and 2,000-flow check fit the step budget (steps printed) | **PASS** |
| F3 | measured: 2,000 flows: 3287272 steps of 4000000000;2,000 cards: 6182896 steps to convert, 8041621 to check, of 4000000000; | **INFO** |

## G. Browser

| # | Check | Result |
|---|---|---|
| G1 | json_parse and toml_parse run under PortableHost::invoke | **PASS** |
| G2 | the page: check, Cutter, invalid terms and diff through the real wasm; no network API touched; only its own two assets fetched; the form round-trips to valid terms and explains them back | **PASS** |

## H. Package

| # | Check | Result |
|---|---|---|
| H1 | packages/terms/guion.toml has an empty [capabilities] table and the package's entries reach no effect | **PASS** |
| H2 | the effect kinds the package accepts are exactly those the inspector reports; every package file is embedded; the package version is the workspace version | **PASS** |

## I. Build

| # | Check | Result |
|---|---|---|
| I1 | cargo fmt --check | **PASS** |
| I2 | cargo clippy --workspace --all-targets -D warnings | **PASS** |
| I3 | cargo test --workspace | **PASS** |
| I4 | surface-diff against language/surface-0.4.0.json is additions only | **PASS** |
| I5 | artifact-format tests use the current-version constant | **PASS** |
| I6 | the generated agent reference is current | **PASS** |
| I7 | the site builds, passes check-site, and every site test passes (the committed site/public is a fresh build) | **PASS** |
| I8 | cargo xtask bootstrap --stages 3: not run; the self-hosted compiler is frozen (out of the build, tests and releases) and its seed is not regenerated | **INFO** |

## Not run

- cargo xtask bootstrap --stages 3 and seed regeneration: the self-hosted compiler is frozen; labels are read only by the Rust compiler
