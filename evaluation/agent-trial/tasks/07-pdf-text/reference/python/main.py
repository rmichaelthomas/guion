# /// script
# requires-python = ">=3.10"
# dependencies = ["pypdf"]
# ///
import sys

from pypdf import PdfReader

reader = PdfReader(sys.argv[1])
print(f"pages: {len(reader.pages)}")
words = 0
for number, page in enumerate(reader.pages, 1):
    text = " ".join(page.extract_text().split())
    words += len(text.split())
    print(f"page {number}: {text}")
print(f"words: {words}")
