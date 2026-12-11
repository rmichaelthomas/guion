# Office corpus for the std:xml differential and round-trip tests

Fourteen real office files: every XML part of each is parsed by `guion-xml` and by CPython's
`xml.etree.ElementTree`, compared (element names, namespaces, attributes, text), rendered back
byte-identical with no edit, and rendered with one attribute changed (the diff is that attribute
only). The test is `crates/xml/tests/office.rs`.

| File | Family | Format | Made by |
|---|---|---|---|
| spec-pandoc.docx | word processing | OOXML | pandoc (fixture from the agent-file-optimizer test suite) |
| spec-libreoffice.docx | word processing | OOXML | LibreOffice 26.8.3.1, from spec-libreoffice.odt |
| spec-libreoffice.odt | word processing | ODF | LibreOffice 26.8.3.1, from spec-pandoc.docx |
| contributing-pandoc.odt | word processing | ODF | pandoc 3.9.0.2, from CONTRIBUTING.md |
| sales-openpyxl.xlsx | spreadsheet | OOXML | openpyxl (fixture) |
| stock-xlsxwriter.xlsx | spreadsheet | OOXML | XlsxWriter (fixture) |
| sales-libreoffice.xlsx | spreadsheet | OOXML | LibreOffice 26.8.3.1, from sales-openpyxl-libreoffice.ods |
| sales-openpyxl-libreoffice.ods | spreadsheet | ODF | LibreOffice 26.8.3.1, from sales-openpyxl.xlsx |
| stock-xlsxwriter-libreoffice.ods | spreadsheet | ODF | LibreOffice 26.8.3.1, from stock-xlsxwriter.xlsx |
| deck-pandoc.pptx | presentation | OOXML | pandoc (fixture) |
| deck-libreoffice.pptx | presentation | OOXML | LibreOffice 26.8.3.1, from deck-libreoffice.odp |
| versioning-pandoc.pptx | presentation | OOXML | pandoc 3.9.0.2, from VERSIONING.md |
| deck-libreoffice.odp | presentation | ODF | LibreOffice 26.8.3.1, from deck-pandoc.pptx |
| versioning-libreoffice.odp | presentation | ODF | LibreOffice 26.8.3.1, from versioning-pandoc.pptx |

Made on 2026-12-11. No real person's documents are in the corpus.
