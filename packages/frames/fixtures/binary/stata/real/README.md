# Stata files from other projects' test data

Unchanged copies of small files from two public repositories. `tests_stata.gu` compares each with what `pandas.read_stata` returns
(`expected_stata.py`, `real_cases`).

* `haven_*.dta`: <https://github.com/tidyverse/haven>, `tests/testthat/stata/` (MIT License, `LICENSE-haven.md`).
* `pyreadstat_*.dta`: <https://github.com/Roche/pyreadstat>, `test_data/missing_data/` (Apache License 2.0, `LICENSE-pyreadstat`).

| fixture | origin | holds |
|---|---|---|
| `haven_types.dta` | haven `types.dta` | every Stata type |
| `haven_tagged_na_double.dta` | haven `tagged-na-double.dta` | extended missing values `.a` to `.z` in a labelled double |
| `haven_notes.dta` | haven `notes.dta` | a file with notes (characteristics) |
| `pyreadstat_missing_test.dta` | pyreadstat `missing_test.dta` | missing values with labels |
