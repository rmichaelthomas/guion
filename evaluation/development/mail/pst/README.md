# Outlook samples

These five files are from Microsoft's PST File Format SDK (`sourceCode/fairport/trunk/test`), copied
unchanged from https://github.com/enrondata/microsoft-pst-sdk at 70701d755f52412f0f21ed216968e314433a324e.
The SDK is under the Apache License 2.0, which allows it; the licence is in `LICENSE`.

| File | Version |
| --- | --- |
| sample1.pst, submessage.pst, test_unicode.pst | 23 (Unicode) |
| sample2.pst, test_ansi.pst | 14 (ANSI) |

`std:pst` was also compared with `readpst` (libpst 0.6.76, a test tool that is not part of Guion) on
files that are not kept here because of their size or because they are somebody's mailbox:

- `dist-list.pst`, `passworded.pst`, `example-2013.ost` from https://github.com/rjohnsondev/java-libpst
  at f158a64acf2a0e46ac3bd699bc7a5a8da6c40d26 (Apache License 2.0 or LGPL 3). The last is version 36,
  4,096-byte pages.
- `enron.pst`, `mtnman1965@outlook.com.ost`, `pstextractortest@outlook.com.ost` and
  `pstextractortestpdf@outlook.com.ost` from https://github.com/epfromer/pst-extractor at
  7d08ef9bc7112c23275fa948306c76bba6e24fba (MIT). The .ost files are version 36.
- `sample.pst` from the EDRM file format data set (CC BY 4.0), version 14.

To compare: `python3 -I ../pst_check.py GUION FILE ...`.

`made-items.pst` is not from the SDK: `../make_pst.py` writes it (a task, a repeating task, a sticky
note, a journal entry, a distribution list and an appointment) from the Microsoft specifications, so
it shows that the readers agree with the specifications and not that they agree with Outlook.
