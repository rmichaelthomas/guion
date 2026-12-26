#!/usr/bin/env python3
"""Writes the PDF fixtures of this folder, whose text is known. Needs qpdf for the encrypted ones.

    python3 make.py      (run in this folder)
"""
import subprocess
import zlib


def pdf(objects, root, info=None, extra=b""):
    """A file from a list of (body, stream) pairs, numbered from 1, with a classic xref."""
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, (body, stream) in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % number
        if stream is None:
            out += body + b"\nendobj\n"
        else:
            out += b"<<" + body + b" /Length %d>>\nstream\n" % len(stream) + stream + b"\nendstream\nendobj\n"
    start = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    for offset in offsets:
        out += b"%010d 00000 n \n" % offset
    trailer = b"/Size %d /Root %d 0 R /ID [<00112233445566778899aabbccddeeff> <00112233445566778899aabbccddeeff>]" % (len(objects) + 1, root)
    if info:
        trailer += b" /Info %d 0 R" % info
    out += b"trailer\n<<" + trailer + extra + b">>\nstartxref\n%d\n%%%%EOF\n" % start
    return bytes(out)


def text(x, y, value, size=10, font=b"F1"):
    return b"BT /%s %d Tf %d %d Td (%s) Tj ET\n" % (font, size, x, y, value.encode("latin-1"))


left = ["The quick brown fox jumps over the lazy dog today",
        "and the dog, who had been asleep, did not mind it",
        "very much, because foxes are known to jump about",
        "in the morning when the grass is still quite wet."]
right = ["A second column stands beside the first and holds",
         "its own sentences, which are to be read only after",
         "every line of the column on the left has been read",
         "from the top of the page to the bottom of the page."]

page1 = text(72, 740, "A heading that spans both of the columns of this page", 16)
for i, line in enumerate(left):
    page1 += text(40, 700 - 14 * i, line, 10)
for i, line in enumerate(right):
    page1 += text(320, 700 - 14 * i, line, 10)

# A table, an ActualText span, a form XObject, escapes and a Differences encoding.
page2 = text(72, 740, "Item") + text(250, 740, "Count") + text(400, 740, "Price")
page2 += text(72, 724, "Apples") + text(250, 724, "3") + text(400, 724, "1.50")
page2 += text(72, 708, "Pears") + text(250, 708, "12") + text(400, 708, "0.75")
page2 += b"/Span <</ActualText (replaced)>> BDC " + text(72, 680, "XXXX") + b"EMC\n"
page2 += b"/Fm1 Do\n"
page2 += b"BT /F2 12 Tf 72 640 Td <01 02 03> Tj ET\n"
page2 += b"BT /F1 10 Tf 72 620 Td (paren \\( \\) and \\\\ backslash) Tj ET\n"
page2 += b"BT /F1 10 Tf 1 0 0 1 72 600 Tm 14 TL (first of two) Tj (second of two) ' ET\n"

page3 = b"BT /F1 12 Tf 100 700 Td (on a rotated page) Tj ET\n"

font1 = b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>"
font2 = b"<</Type /Font /Subtype /Type1 /BaseFont /Times-Roman /Encoding <</Differences [1 /Euro /fi /uni4E2D]>>>>"
xmp = b"<?xpacket begin='' id=''?><x:xmpmeta xmlns:x='adobe:ns:meta/'/><?xpacket end='w'?>"
resources = b"<</Font <</F1 3 0 R /F2 4 0 R>> /XObject <</Fm1 8 0 R>>>>"

objects = [
    (b"<</Type /Catalog /Pages 2 0 R /Outlines 12 0 R /Metadata 11 0 R>>", None),
    (b"<</Type /Pages /Kids [5 0 R 6 0 R 7 0 R] /Count 3 /MediaBox [0 0 612 792] /Resources %s>>" % resources, None),
    (font1, None),
    (font2, None),
    (b"<</Type /Page /Parent 2 0 R /Contents 9 0 R>>", None),
    (b"<</Type /Page /Parent 2 0 R /Contents 10 0 R>>", None),
    (b"<</Type /Page /Parent 2 0 R /Contents 16 0 R /Rotate 90>>", None),
    (b"/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Matrix [1 0 0 1 0 -20]", text(72, 680, "inside a form")),
    (b"/Filter /FlateDecode", zlib.compress(page1, 9)),
    (b"", page2),
    (b"/Type /Metadata /Subtype /XML", xmp),
    (b"<</Type /Outlines /First 13 0 R /Last 14 0 R /Count 2>>", None),
    (b"<</Title (Chapter one) /Parent 12 0 R /Next 14 0 R /First 15 0 R /Last 15 0 R /Count 1 /Dest [5 0 R /Fit]>>", None),
    (b"<</Title <FEFF00530065006300740069006F006E0020004900490020014D> /Parent 12 0 R /Prev 13 0 R /A <</S /GoTo /D [7 0 R /Fit]>>>>", None),
    (b"<</Title (Under one) /Parent 13 0 R /Dest [6 0 R /Fit]>>", None),
    (b"", page3),
    (b"<</Title (Known text) /Author (Guion tests) /CreationDate (D:20260101120000Z)>>", None),
]
known = pdf(objects, 1, info=17)
open("known.pdf", "wb").write(known)

for name, user, bits, extra in [("rc4-40", "", "40", []), ("rc4-128", "", "128", ["--use-aes=n"]),
                                ("aes-128", "", "128", ["--use-aes=y"]), ("aes-256", "", "256", []),
                                ("aes-256-r5", "", "256", ["--force-R5"]), ("locked-rc4", "secret", "128", ["--use-aes=n"]),
                                ("locked-aes-256", "secret", "256", [])]:
    subprocess.run(["qpdf", "--static-id", "--allow-weak-crypto", "--object-streams=generate",
                    "--encrypt", user, "owner", bits] + extra + ["--", "known.pdf", name + ".pdf"], check=True)
subprocess.run(["qpdf", "--static-id", "--object-streams=generate", "known.pdf", "object-streams.pdf"], check=True)
