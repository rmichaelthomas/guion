# SPSS files from other projects' test data

Unchanged copies of small files from two public repositories, used to check the reader on files that were not laid out by this
package's own scripts. `tests_spss.gu` compares each with what `pandas.read_spss` (pyreadstat) returns, and its metadata with
pyreadstat's (`expected_spss.py`, `real_cases`).

* `haven_*.sav`: <https://github.com/tidyverse/haven>, `tests/testthat/spss/` (MIT License, `LICENSE-haven.md`).
* `pyreadstat_*.sav`: <https://github.com/Roche/pyreadstat>, `test_data/basic/` and `test_data/missing_data/` (Apache License 2.0, `LICENSE-pyreadstat`).

| fixture | origin | holds |
|---|---|---|
| `haven_labelled-num-na.sav`, `haven_labelled-str.sav` | haven | value labels on numbers (with missing values) and strings |
| `haven_umlauts.sav`, `haven_variable-label.sav` | haven | non-ASCII text, a variable label |
| `haven_multiple-response-sets.sav` | haven | multiple-response sets |
| `pyreadstat_hebrews.sav`, `pyreadstat_tegulu.sav` | pyreadstat | UTF-8 names and strings that the file's fixed widths cut in the middle of a character |
| `pyreadstat_ordered_category.sav` | pyreadstat | an ordinal variable with labels |
| `pyreadstat_missing_char.sav`, `pyreadstat_missing_test.sav` | pyreadstat | user-defined missing values |
