# /// script
# requires-python = ">=3.10,<3.14"
# dependencies = ["pymupdf"]
# ///
"""Print the text of each page of a PDF, followed by a total word count."""
import sys

import pymupdf


def main():
    # Keep MuPDF's diagnostics out of the program's output.
    pymupdf.TOOLS.mupdf_display_errors(False)
    pymupdf.TOOLS.mupdf_display_warnings(False)
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")

    # Expand ligatures (e.g. "fi") into their ordinary letters.
    flags = pymupdf.TEXTFLAGS_TEXT & ~pymupdf.TEXT_PRESERVE_LIGATURES

    with pymupdf.open(sys.argv[1]) as doc:
        print(f"pages: {doc.page_count}")
        total = 0
        for number, page in enumerate(doc, 1):
            words = page.get_text("text", flags=flags).split()
            total += len(words)
            print(f"page {number}: {' '.join(words)}")
        print(f"words: {total}")


if __name__ == "__main__":
    main()
