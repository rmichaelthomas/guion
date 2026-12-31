# /// script
# requires-python = ">=3.9"
# dependencies = ["pypdfium2"]
# ///
"""Print the text of each page of a PDF, followed by a total word count."""
import sys

import pypdfium2 as pdfium


def page_text(page):
    text = page.get_textpage().get_text_range()
    # PDFium replaces a hyphen that ends a line with a marker (U+0002 or
    # U+FFFE) and drops the line break; restore both.
    for marker in ("\x02", "\ufffe"):
        text = text.replace(marker, "-\n")
    return " ".join(text.replace("\x00", "").split())


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="replace", newline="\n")
    doc = pdfium.PdfDocument(sys.argv[1])
    print(f"pages: {len(doc)}")
    words = 0
    for number, page in enumerate(doc, 1):
        text = page_text(page)
        words += len(text.split())
        print(f"page {number}: {text}")
    print(f"words: {words}")


if __name__ == "__main__":
    main()
