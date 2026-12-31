# /// script
# requires-python = ">=3.9"
# dependencies = ["pypdfium2"]
# ///
import re
import sys

import pypdfium2 as pdfium


def page_text(page):
    raw = page.get_textpage().get_text_range()
    # PDFium marks a hyphen at a line end with a placeholder and drops the
    # line break; restore both.
    raw = re.sub("[\ufffe\x02]", "- ", raw)
    return " ".join(raw.replace("\x00", "").split())


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    pdf = pdfium.PdfDocument(sys.argv[1])
    print(f"pages: {len(pdf)}")
    words = 0
    for number, page in enumerate(pdf, 1):
        text = page_text(page)
        words += len(text.split())
        print(f"page {number}: {text}")
    print(f"words: {words}")


if __name__ == "__main__":
    main()
