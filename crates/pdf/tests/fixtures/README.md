# PDF fixtures

- `known.pdf` and the files made from it (`rc4-*.pdf`, `aes-*.pdf`, `locked-*.pdf`,
  `object-streams.pdf`): written by `make.py` in this folder; the encrypted ones and the object
  streams by qpdf. The user password of the `locked-*` files is `secret`, the owner password of
  every encrypted file is `owner`.
- `irs-fw9.pdf`: IRS Form W-9, a work of the United States government (public domain), from
  https://www.irs.gov/pub/irs-pdf/fw9.pdf.
- `irs-fw9.pdftotext.txt`: that form's text by poppler's `pdftotext`, the reference the tests
  compare against.
