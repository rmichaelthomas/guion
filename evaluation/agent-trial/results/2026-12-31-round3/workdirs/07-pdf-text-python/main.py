# /// script
# requires-python = ">=3.9"
# dependencies = ["pypdfium2>=4.30,<6"]
# ///
"""Print the text of each page of a PDF, with white space collapsed."""
import sys

import pypdfium2 as pdfium


def page_text(page):
    text = page.get_textpage().get_text_range()
    # PDFium reports a hyphen that ends a line as a marker and drops the line
    # break; put both back so the page reads as printed.
    text = text.replace("\ufffe", "-\n").replace("\x02", "-\n")
    return " ".join(text.replace("\x00", "").split())


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    document = pdfium.PdfDocument(sys.argv[1])
    print(f"pages: {len(document)}")
    words = 0
    for number, page in enumerate(document, 1):
        text = page_text(page)
        words += len(text.split())
        print(f"page {number}: {text}")
    print(f"words: {words}")


if __name__ == "__main__":
    main()
