"""Writes the std:mime test corpus: evaluation/development/mime/corpus/*.eml.

Every message is written here, by hand-made templates; none comes from a real mailbox. The
names, addresses and domains are invented (example.com, example.org, example.net). Run with
`python3 -I make_corpus.py`; the output is the same bytes on every run.

The corpus covers plain, HTML-only, alternative, related with inline images, mixed with
attachments, nested message/rfc822, each transfer encoding, twenty-four character sets (Shift_JIS,
EUC-JP, ISO-2022-JP, GBK, gb18030, Big5 and EUC-KR among them), RFC 2047 B and Q words, RFC 2231
continued and charset-tagged filenames, groups and quoted display names, every defect std:mime
names, and threads with In-Reply-To and References.
"""

import base64
import os
import quopri
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "corpus")

PEOPLE = [
    ("Ada Lovelace", "ada@example.com"),
    ("Grace Hopper", "grace@example.org"),
    ("Alan Turing", "alan@example.net"),
    ("Edsger Dijkstra", "edsger@example.com"),
    ("Barbara Liskov", "barbara@example.org"),
    ("Ken Thompson", "ken@example.net"),
    ("Frances Allen", "fran@example.com"),
    ("John Backus", "john@example.org"),
]

# (label written in the message, Python codec, sample text) — twenty-four charsets.
CHARSETS = [
    ("utf-8", "utf-8", "Grüße aus Köln — naïve café, 東京, Ελλάδα"),
    ("us-ascii", "ascii", "Plain ASCII text only."),
    ("iso-8859-1", "latin-1", "Café crème, señor, Grüße"),
    ("iso-8859-2", "iso8859_2", "Zażółć gęślą jaźń"),
    ("iso-8859-5", "iso8859_5", "Привет, мир"),
    ("iso-8859-7", "iso8859_7", "Γειά σου Κόσμε"),
    ("iso-8859-9", "iso8859_9", "Şişli'de güzel bir gün"),
    ("iso-8859-15", "iso8859_15", "Prix: 10 € - œuvre"),
    ("windows-1250", "cp1250", "Příliš žluťoučký kůň"),
    ("windows-1251", "cp1251", "Съешь же ещё этих мягких булок"),
    ("windows-1252", "cp1252", "“Quoted” — dash… and € sign"),
    ("windows-1253", "cp1253", "Καλημέρα"),
    ("windows-1254", "cp1254", "Ağaç ve çiçek"),
    ("windows-1255", "cp1255", "שלום עולם"),
    ("windows-1256", "cp1256", "مرحبا بالعالم"),
    ("windows-1257", "cp1257", "Labdien, pasaule ąčę"),
    ("koi8-r", "koi8_r", "Широкая электрификация"),
    ("koi8-u", "koi8_u", "Привіт, світ ґ"),
    ("shift_jis", "shift_jis", "日本語のメールです。"),
    ("euc-jp", "euc_jp", "こんにちは世界"),
    ("iso-2022-jp", "iso2022_jp", "ご確認ください"),
    ("gbk", "gbk", "你好，世界"),
    ("gb18030", "gb18030", "中文邮件测试"),
    ("big5", "big5", "繁體中文郵件"),
    ("euc-kr", "euc_kr", "안녕하세요 세계"),
    ("macintosh", "mac_roman", "Ünïcödé on a Mac"),
    ("ibm866", "cp866", "Досовская кодировка"),
]

PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d4948445200000001000000010806000000"
    "1f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082"
)
PDF = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n"


def date(i):
    days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    # 2026-01-05 is a Monday.
    day = 5 + i % 20
    hour = (7 + i * 5) % 24
    zones = ["+0000", "-0500", "+0100", "+0900", "-0800", "+0530", "-0330"]
    return "%s, %d Jan 2026 %02d:%02d:%02d %s" % (
        days[(day - 5) % 7], day, hour, (i * 7) % 60, (i * 13) % 60, zones[i % len(zones)])


def b_word(text, charset="utf-8"):
    return "=?%s?b?%s?=" % (charset, base64.b64encode(text.encode(charset_codec(charset))).decode())


def q_word(text, charset="utf-8"):
    raw = text.encode(charset_codec(charset))
    out = []
    for byte in raw:
        c = chr(byte)
        if c == " ":
            out.append("_")
        elif c.isalnum() and byte < 128:
            out.append(c)
        else:
            out.append("=%02X" % byte)
    return "=?%s?q?%s?=" % (charset, "".join(out))


def charset_codec(label):
    for name, codec, _ in CHARSETS:
        if name == label:
            return codec
    return label


def qp(data):
    return quopri.encodestring(data).replace(b"\r\n", b"\n").replace(b"\n", b"\r\n")


def b64(data):
    text = base64.b64encode(data).decode()
    return "\r\n".join(text[i:i + 76] for i in range(0, len(text), 76)).encode() + b"\r\n"


def headers(i, subject, extra=(), sender=None, to=None):
    who = sender or PEOPLE[i % len(PEOPLE)]
    dest = to or PEOPLE[(i + 1) % len(PEOPLE)]
    lines = [
        "From: %s <%s>" % who,
        "To: %s <%s>" % dest,
        "Subject: %s" % subject,
        "Date: %s" % date(i),
        "Message-ID: <msg%04d@example.com>" % i,
        "MIME-Version: 1.0",
    ]
    lines.extend(extra)
    return "\r\n".join(lines).encode("utf-8") + b"\r\n"


def entity(content_type, body, cte=None, extra=()):
    lines = ["Content-Type: %s" % content_type]
    if cte:
        lines.append("Content-Transfer-Encoding: %s" % cte)
    lines.extend(extra)
    return ("\r\n".join(lines) + "\r\n\r\n").encode("utf-8") + body


def multipart(subtype, boundary, parts, preamble=b"", epilogue=b"", params=""):
    out = [preamble]
    for part in parts:
        out.append(b"--" + boundary.encode() + b"\r\n" + part + b"\r\n")
    out.append(b"--" + boundary.encode() + b"--\r\n" + epilogue)
    return ("multipart/%s; boundary=\"%s\"%s" % (subtype, boundary, params)), b"".join(out)


def message(i, subject, content_type, body, cte=None, extra=(), **kw):
    head = headers(i, subject, extra, **kw)
    lines = ["Content-Type: %s" % content_type]
    if cte:
        lines.append("Content-Transfer-Encoding: %s" % cte)
    return head + ("\r\n".join(lines) + "\r\n\r\n").encode() + body


def paragraph(i):
    words = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa"]
    return " ".join(words[(i + k) % len(words)] for k in range(12 + i % 9))


def build():
    corpus = []
    add = lambda name, data: corpus.append((name, data))
    n = 0

    # Plain text, each transfer encoding.
    for k in range(10):
        text = ("Hello %d,\r\n\r\n%s\r\n\r\n-- \r\nsender\r\n" % (k, paragraph(k))).encode()
        add("plain-7bit-%d" % k, message(n, "Plain note %d" % k, "text/plain; charset=us-ascii", text, "7bit")); n += 1
    for k in range(5):
        text = ("Grüße %d — %s\r\n" % (k, paragraph(k))).encode("utf-8")
        add("plain-8bit-%d" % k, message(n, "Eight bit %d" % k, "text/plain; charset=utf-8", text, "8bit")); n += 1
    for k in range(5):
        text = ("Binary-labelled text %d\r\nline two\r\n" % k).encode()
        add("plain-binary-%d" % k, message(n, "Binary %d" % k, "text/plain; charset=utf-8", text, "binary")); n += 1
    for k in range(6):
        text = ("Café = %d; %s with a long line that will need a soft line break because it runs on and on past seventy-six characters\r\n" % (k, paragraph(k))).encode("utf-8")
        add("plain-qp-%d" % k, message(n, "Quoted printable %d" % k, "text/plain; charset=utf-8", qp(text), "quoted-printable")); n += 1
    for k in range(6):
        text = ("Base64 body %d: %s\r\n" % (k, paragraph(k) * 3)).encode("utf-8")
        add("plain-base64-%d" % k, message(n, "Base64 %d" % k, "text/plain; charset=utf-8", b64(text), "base64")); n += 1
    add("plain-no-content-type", headers(n, "No content type") + b"\r\nJust a body.\r\n"); n += 1
    add("plain-no-mime-version", b"From: a@example.com\r\nTo: b@example.com\r\nSubject: old\r\nDate: " + date(n).encode() + b"\r\n\r\nNo MIME here.\r\n"); n += 1
    add("plain-empty-body", headers(n, "Empty") + b"Content-Type: text/plain\r\n\r\n"); n += 1
    add("plain-no-body", headers(n, "Headers only")); n += 1
    add("plain-mbox-from", b"From ada@example.com Mon Jan  5 10:00:00 2026\r\n" + headers(n, "mbox line") + b"Content-Type: text/plain\r\n\r\nbody\r\n"); n += 1
    add("plain-format-flowed", message(n, "Flowed", "text/plain; charset=utf-8; format=flowed; delsp=yes", b"A flowed \r\nparagraph.\r\n", "7bit")); n += 1

    # Twenty-four character sets, in the body (8bit, QP, base64) and in encoded words.
    for k, (label, codec, sample) in enumerate(CHARSETS):
        data = (sample + "\r\n").encode(codec)
        if label == "iso-2022-jp":
            cte, body = "7bit", data
        elif k % 3 == 0:
            cte, body = "8bit", data
        elif k % 3 == 1:
            cte, body = "quoted-printable", qp(data)
        else:
            cte, body = "base64", b64(data)
        subject = b_word(sample, label) if label != "us-ascii" else sample
        add("charset-%s" % label, message(n, subject, "text/plain; charset=%s" % label, body, cte)); n += 1
    for k, (label, codec, sample) in enumerate(CHARSETS[:12]):
        if label == "us-ascii":
            continue
        add("q-word-%s" % label, message(n, q_word(sample, label) + " (" + label + ")", "text/plain; charset=utf-8", b"see subject\r\n", "7bit")); n += 1

    # Encoded words: B and Q, split across words, adjacent, mixed with text, language tags.
    add("ew-b-split", message(n, b_word("日本") + " " + b_word("語の件名"), "text/plain", b"x\r\n")); n += 1
    add("ew-q-underscore", message(n, q_word("hello world again"), "text/plain", b"x\r\n")); n += 1
    add("ew-mixed-text", message(n, "Re: " + q_word("Grüße") + " und mehr", "text/plain", b"x\r\n")); n += 1
    add("ew-folded", message(n, b_word("Ein sehr langer Betreff mit Umlauten: äöü") + "\r\n " + b_word(" und noch mehr Text: ÄÖÜß"), "text/plain", b"x\r\n")); n += 1
    add("ew-language", message(n, "=?utf-8*en?q?Hello?= world", "text/plain", b"x\r\n")); n += 1
    add("ew-lower-hex", message(n, "=?iso-8859-1?q?caf=e9?=", "text/plain", b"x\r\n")); n += 1
    add("ew-in-from", message(n, "Encoded sender", "text/plain", b"x\r\n", sender=(b_word("Zoë Ñúñez"), "zoe@example.com"))); n += 1
    add("ew-q-in-to", message(n, "Encoded recipient", "text/plain", b"x\r\n", to=(q_word("Jürgen Groß", "iso-8859-1"), "juergen@example.de"))); n += 1
    for k in range(8):
        sample = CHARSETS[(k * 3) % len(CHARSETS)]
        if sample[0] == "us-ascii":
            sample = CHARSETS[0]
        word = b_word(sample[2], sample[0]) if k % 2 else q_word(sample[2], sample[0])
        add("ew-variety-%d" % k, message(n, word, "text/plain", b"x\r\n")); n += 1

    # HTML only, and alternative.
    for k in range(6):
        html = ("<html><body><p>Hello <b>%d</b></p><p>%s</p></body></html>\r\n" % (k, paragraph(k))).encode()
        cte = ["7bit", "quoted-printable", "base64"][k % 3]
        body = html if cte == "7bit" else (qp(html) if cte == "quoted-printable" else b64(html))
        add("html-only-%d" % k, message(n, "HTML only %d" % k, "text/html; charset=utf-8", body, cte)); n += 1
    for k in range(12):
        plain = ("Plain version %d\r\n%s\r\n" % (k, paragraph(k))).encode()
        html = ("<p>HTML version %d</p><p>%s</p>\r\n" % (k, paragraph(k))).encode()
        ctype, body = multipart("alternative", "alt-%d" % k, [
            entity("text/plain; charset=utf-8", qp(plain), "quoted-printable"),
            entity("text/html; charset=utf-8", qp(html), "quoted-printable"),
        ], preamble=b"This is a multi-part message in MIME format.\r\n" if k % 2 else b"")
        add("alternative-%d" % k, message(n, "Alternative %d" % k, ctype, body)); n += 1

    # Related with inline images (with and without a start parameter).
    for k in range(8):
        html = ("<p>Logo: <img src=\"cid:logo%d@example.com\"></p>\r\n" % k).encode()
        parts = [
            entity("text/html; charset=utf-8", html, "7bit"),
            entity("image/png; name=\"logo.png\"", b64(PNG), "base64",
                   ["Content-ID: <logo%d@example.com>" % k, "Content-Disposition: inline; filename=\"logo.png\""]),
        ]
        params = ""
        if k % 2:
            parts.reverse()
            parts[1] = entity("text/html; charset=utf-8", html, "7bit", ["Content-ID: <body%d@example.com>" % k])
            params = "; type=\"text/html\"; start=\"<body%d@example.com>\"" % k
        ctype, related = multipart("related", "rel-%d" % k, parts, params=params)
        if k >= 4:
            plain = entity("text/plain; charset=utf-8", b"Logo attached inline.\r\n", "7bit")
            ctype, body = multipart("alternative", "alt-rel-%d" % k, [plain, entity(ctype, related)])
        else:
            body = related
        add("related-%d" % k, message(n, "Related %d" % k, ctype, body)); n += 1

    # Mixed with attachments.
    files = [
        ("report.pdf", "application/pdf", PDF),
        ("photo.png", "image/png", PNG),
        ("data.csv", "text/csv", b"a,b\r\n1,2\r\n"),
        ("notes.txt", "text/plain", "Notizen über Ärger\r\n".encode("utf-8")),
        ("archive.bin", "application/octet-stream", bytes(range(256))),
    ]
    for k in range(14):
        body_part = entity("text/plain; charset=utf-8", ("See attached %d.\r\n" % k).encode(), "7bit")
        attachments = []
        for j in range(1 + k % 3):
            name, ctype, data = files[(k + j) % len(files)]
            attachments.append(entity("%s; name=\"%s\"" % (ctype, name), b64(data), "base64",
                                      ["Content-Disposition: attachment; filename=\"%s\"" % name]))
        ctype, body = multipart("mixed", "mix-%d" % k, [body_part] + attachments,
                                epilogue=b"epilogue text\r\n" if k % 4 == 0 else b"")
        add("mixed-%d" % k, message(n, "Mixed %d" % k, ctype, body)); n += 1
    # Mixed with alternative inside, and attachments with odd names.
    for k in range(6):
        alt_type, alt_body = multipart("alternative", "inner-%d" % k, [
            entity("text/plain; charset=utf-8", b"plain\r\n", "7bit"),
            entity("text/html; charset=utf-8", b"<b>html</b>\r\n", "7bit"),
        ])
        att = entity("application/pdf", b64(PDF), "base64", ["Content-Disposition: attachment; filename=\"dir/../evil\\\\name %d.pdf\"" % k])
        ctype, body = multipart("mixed", "outer-%d" % k, [entity(alt_type, alt_body), att])
        add("mixed-alternative-%d" % k, message(n, "Mixed alternative %d" % k, ctype, body)); n += 1

    # RFC 2231: continued and charset-tagged filenames.
    rfc2231 = [
        "attachment; filename*=utf-8''r%C3%A9sum%C3%A9.pdf",
        "attachment; filename*=iso-8859-1'fr'r%E9sum%E9.pdf",
        "attachment; filename*0=\"a very long file name that \"; filename*1=\"continues here.pdf\"",
        "attachment; filename*0*=utf-8''%E6%97%A5%E6%9C%AC; filename*1*=%E8%AA%9E.txt",
        "attachment; filename*0*=utf-8'en'part%20one%20; filename*1=\"part two.txt\"",
        "attachment; filename=\"plain.txt\"; filename*=utf-8''pr%C3%A9f%C3%A9r%C3%A9.txt",
        "attachment; filename*=shift_jis''%93%FA%96%7B.txt",
        "attachment; filename*=UTF-8''%E2%82%AC%20rates.xlsx",
        "attachment;\r\n filename*0*=utf-8''%C3%BC; filename*2=\"three\"; filename*1=\"two\"",
        "attachment; filename==?utf-8?b?w6lsw6h2ZS5kb2M=?=",
    ]
    for k, disposition in enumerate(rfc2231):
        att = entity("application/octet-stream", b64(b"file %d" % k), "base64", ["Content-Disposition: " + disposition])
        ctype, body = multipart("mixed", "f-%d" % k, [entity("text/plain", b"see file\r\n"), att])
        add("rfc2231-%d" % k, message(n, "Filename %d" % k, ctype, body)); n += 1
    add("rfc2231-type-name", message(n, "Name in type", *multipart("mixed", "tn", [
        entity("text/plain", b"x\r\n"),
        entity("application/octet-stream; name*=utf-8''na%C3%AFve.bin", b64(b"naive"), "base64")]))); n += 1

    # Nested message/rfc822, including a digest and a message inside a message.
    for k in range(8):
        inner = message(900 + k, "Inner message %d" % k, "text/plain; charset=utf-8", ("Forwarded text %d\r\n" % k).encode(), "7bit")
        if k % 2:
            inner_type, inner_body = multipart("mixed", "fwd-in-%d" % k, [
                entity("text/plain", b"inner plain\r\n"),
                entity("application/pdf", b64(PDF), "base64", ["Content-Disposition: attachment; filename=\"in.pdf\""]),
            ])
            inner = headers(900 + k, "Inner multipart %d" % k) + ("Content-Type: %s\r\n\r\n" % inner_type).encode() + inner_body
        ctype, body = multipart("mixed", "fwd-%d" % k, [
            entity("text/plain", b"Forwarding a message.\r\n"),
            entity("message/rfc822", inner, None, ["Content-Disposition: inline"] if k % 3 == 0 else []),
        ])
        add("rfc822-%d" % k, message(n, "Fwd: inner %d" % k, ctype, body)); n += 1
    digest_parts = [message(950 + j, "Digest item %d" % j, "text/plain", b"item\r\n") for j in range(3)]
    ctype, body = multipart("digest", "dig", digest_parts)
    add("digest", message(n, "A digest", ctype, body)); n += 1
    deep = message(980, "Deepest", "text/plain", b"deep\r\n")
    for level in range(3):
        ctype, body = multipart("mixed", "deep-%d" % level, [entity("text/plain", b"level\r\n"), entity("message/rfc822", deep)])
        deep = message(981 + level, "Level %d" % level, ctype, body)
    add("rfc822-deep", deep); n += 1

    # Addresses: groups, quoted names, comments, several recipients.
    address_cases = [
        "undisclosed-recipients:;",
        "Team: ada@example.com, \"Hopper, Grace\" <grace@example.org>;",
        "\"Lovelace, Ada (Countess)\" <ada@example.com>",
        "ada@example.com (Ada Lovelace)",
        "Ada <ada@example.com>, Bob <bob@example.org>, carol@example.net",
        "\"quoted \\\"inner\\\" name\" <q@example.com>",
        "=?utf-8?q?Andr=C3=A9?= <andre@example.com>",
        "Friends: a@example.com, b@example.com;, Other <o@example.org>",
        "<bare@example.com>",
        "\"\" <empty-name@example.com>",
        "Mary Smith <mary@x.example.com>, jdoe@one.example.org",
        "\"Joe Q. Public\" <john.q.public@example.com>",
        "Pete(A nice \\) chap) <pete(his account)@silly.test(his host)>",
        "A Group:Ed Jones <c@a.test>,joe@where.test,John <jdoe@one.test>;",
        "\"Giant; \\\"Big\\\" Box\" <sysservices@example.net>",
        "ada@[192.0.2.1]",
    ]
    for k, to in enumerate(address_cases):
        head = ("From: \"Sender, The\" <sender@example.com>\r\nTo: %s\r\nCc: %s\r\nSubject: Addresses %d\r\nDate: %s\r\nMessage-ID: <addr%d@example.com>\r\n\r\nbody\r\n"
                % (to, address_cases[(k + 3) % len(address_cases)], k, date(n), k)).encode("utf-8")
        add("addresses-%d" % k, head); n += 1

    # Dates in their forms.
    date_cases = [
        "Mon, 5 Jan 2026 10:00:00 +0000",
        "5 Jan 2026 10:00:00 -0500",
        "Mon, 05 Jan 2026 10:00 +0100",
        "Mon, 5 Jan 26 10:00:00 GMT",
        "Mon, 5 Jan 99 10:00:00 EST",
        "Mon, 5 Jan 126 10:00:00 PDT",
        "Mon,  5 Jan 2026 10:00:00 +0000 (UTC)",
        "Tue, 29 Feb 2028 23:59:59 -1200",
        "Wed, 31 Dec 2025 00:00:00 +1400",
        "Thu, 1 Jan 1970 00:00:00 UT",
        "Fri, 2 Jan 2026 12:00:00 CST",
        "Sat, 3 Jan 2026 12:00:00 MDT",
    ]
    for k, value in enumerate(date_cases):
        add("date-%d" % k, ("From: a@example.com\r\nTo: b@example.com\r\nSubject: Date %d\r\nDate: %s\r\n\r\nx\r\n" % (k, value)).encode()); n += 1

    # Threads.
    for k in range(12):
        refs = " ".join("<thread%d-%d@example.com>" % (k % 3, j) for j in range(k % 4 + 1))
        reply_to = "<thread%d-%d@example.com>" % (k % 3, k % 4)
        extra = ["In-Reply-To: %s" % reply_to, "References: %s" % refs]
        if k % 3 == 0:
            extra[1] = "References: %s\r\n %s" % (refs, "<extra%d@example.com>" % k)
        if k % 5 == 0:
            extra[0] = "In-Reply-To: %s (message from Ada)" % reply_to
        add("thread-%d" % k, message(n, "Re: thread %d" % (k % 3), "text/plain", b"reply\r\n", "7bit", extra)); n += 1

    # Every defect std:mime names.
    add("defect-bare-lf", headers(n, "bare LF").replace(b"\r\n", b"\n") + b"Content-Type: text/plain\n\nline one\nline two\n"); n += 1
    add("defect-bare-lf-multipart", (headers(n, "bare LF multipart") + b"Content-Type: multipart/mixed; boundary=\"lf\"\r\n\r\n--lf\r\nContent-Type: text/plain\r\n\r\nplain\r\n--lf--\r\n").replace(b"\r\n", b"\n")); n += 1
    add("defect-no-separator", headers(n, "No separator") + b"Content-Type: text/plain\r\nthis line is body text without a blank line\r\nmore\r\n"); n += 1
    add("defect-continuation-first", b"  folded first line\r\n" + headers(n, "continuation first") + b"\r\nbody\r\n"); n += 1
    add("defect-8bit-header-utf8", headers(n, "Grüße ohne Kodierung") + b"\r\nbody\r\n"); n += 1
    add("defect-8bit-header-latin1", headers(n, "x").replace(b"Subject: x", "Subject: caf\xe9 cr\xe8me".encode("latin-1")) + b"\r\nbody\r\n"); n += 1
    add("defect-no-boundary-param", message(n, "No boundary", "multipart/mixed", b"--x\r\nContent-Type: text/plain\r\n\r\nhidden\r\n--x--\r\n")); n += 1
    add("defect-repeated-boundary", message(n, "Two boundaries", "multipart/mixed; boundary=\"one\"; boundary=\"two\"",
                                            b"--one\r\nContent-Type: text/plain\r\n\r\nfirst wins\r\n--one--\r\n")); n += 1
    add("defect-no-start-boundary", message(n, "Never starts", "multipart/mixed; boundary=\"zzz\"", b"no boundary line at all\r\n")); n += 1
    add("defect-no-closing-boundary", message(n, "Never closes", "multipart/mixed; boundary=\"open\"",
                                              b"--open\r\nContent-Type: text/plain\r\n\r\nfirst\r\n--open\r\nContent-Type: text/plain\r\n\r\nlast part runs to the end\r\n")); n += 1
    add("defect-unknown-cte", message(n, "x-uuencode", "text/plain", b"begin 644 file\r\n`\r\nend\r\n", "x-uuencode")); n += 1
    add("defect-unknown-cte-2", message(n, "weird cte", "text/plain", b"as is\r\n", "x-gzip64")); n += 1
    add("defect-base64-padding", message(n, "Missing padding", "text/plain", b"SGVsbG8gd29ybGQ\r\n", "base64")); n += 1
    add("defect-base64-chars", message(n, "Bad characters", "text/plain", b"SGVs*bG8g!d29y\r\nbGQh\r\n", "base64")); n += 1
    add("defect-base64-length", message(n, "Impossible length", "text/plain", b"SGVsbG8gd\r\n", "base64")); n += 1
    add("defect-unknown-charset", message(n, "Unknown charset", "text/plain; charset=x-klingon", b"qapla'\r\n", "7bit")); n += 1
    add("defect-unknown-charset-word", message(n, "=?x-klingon?q?qapla?= ok", "text/plain", b"x\r\n")); n += 1
    add("defect-utf7-charset", message(n, "UTF-7", "text/plain; charset=utf-7", b"Hi Mom -+Jjo--!\r\n", "7bit")); n += 1

    # Odd but legal shapes.
    add("odd-boundary-padding", message(n, "Padding after boundary", "multipart/mixed; boundary=\"pad\"",
                                        b"--pad   \r\nContent-Type: text/plain\r\n\r\npadded\r\n--pad--  \r\n")); n += 1
    add("odd-boundary-prefix", message(n, "Boundary prefix in text", "multipart/mixed; boundary=\"bb\"",
                                       b"--bb\r\nContent-Type: text/plain\r\n\r\n--bbx is not a boundary\r\n--bb--\r\n")); n += 1
    add("odd-uppercase-type", message(n, "Upper case", "TEXT/PLAIN; CHARSET=UTF-8", "Größe\r\n".encode(), "8BIT")); n += 1
    add("odd-comment-in-type", message(n, "Comment", "text/plain (a comment); charset=\"utf-8\" (another)", b"x\r\n")); n += 1
    add("odd-invalid-type", message(n, "Invalid type", "garbage", b"x\r\n")); n += 1
    add("odd-header-space-before-colon", b"From: a@example.com\r\nSubject : spaced\r\nDate: " + date(n).encode() + b"\r\n\r\nx\r\n"); n += 1
    add("odd-long-header", message(n, "Long " + " ".join("word%d" % j for j in range(150)), "text/plain", b"x\r\n")); n += 1
    add("odd-many-headers", headers(n, "Many", ["X-Header-%d: value %d" % (j, j) for j in range(60)]) + b"\r\nx\r\n"); n += 1
    add("odd-attachment-text", message(n, "Text attachment", *multipart("mixed", "ta", [
        entity("text/plain", b"body\r\n"),
        entity("text/plain; charset=utf-8", b"attached text\r\n", "7bit", ["Content-Disposition: attachment; filename=\"a.txt\""])]))); n += 1
    add("odd-inline-text-parts", message(n, "Inline parts", *multipart("mixed", "il", [
        entity("text/plain", b"first\r\n"), entity("text/plain", b"second\r\n", None, ["Content-Disposition: inline"])]))); n += 1
    add("odd-empty-multipart", message(n, "Empty multipart", "multipart/mixed; boundary=\"e\"", b"--e--\r\n")); n += 1
    add("odd-crlf-in-qp", message(n, "QP soft breaks", "text/plain; charset=utf-8", b"soft=\r\nbreak =3D x=20\r\nlow =c3=a9\r\n", "quoted-printable")); n += 1
    add("odd-html-alternative-first", message(n, "HTML first", *multipart("alternative", "hf", [
        entity("text/html", b"<i>html</i>\r\n"), entity("text/plain", b"plain\r\n")]))); n += 1
    add("odd-nested-alternative-in-related", message(n, "Nested", *multipart("related", "nr", [
        entity(*multipart("alternative", "nr-alt", [entity("text/plain", b"p\r\n"), entity("text/html", b"<p>h</p>\r\n")])),
        entity("image/png", b64(PNG), "base64", ["Content-ID: <img@x>"])]))); n += 1
    add("odd-signed", message(n, "Signed", *multipart("signed", "sig", [
        entity("text/plain", b"signed text\r\n"),
        entity("application/pgp-signature; name=\"signature.asc\"", b"-----BEGIN PGP SIGNATURE-----\r\nAAAA\r\n-----END PGP SIGNATURE-----\r\n")],
        params="; protocol=\"application/pgp-signature\"; micalg=pgp-sha256"))); n += 1
    add("odd-calendar", message(n, "Invite", *multipart("mixed", "cal", [
        entity("text/plain", b"invite\r\n"),
        entity("text/calendar; method=REQUEST; charset=utf-8", b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n", "7bit")]))); n += 1

    # Fill with varied ordinary messages until the corpus has well over two hundred.
    k = 0
    while len(corpus) < 230:
        label, codec, sample = CHARSETS[k % len(CHARSETS)]
        text = ("%s\r\n%s\r\n" % (sample, paragraph(k))).encode(codec, errors="replace") if label != "us-ascii" else (paragraph(k) + "\r\n").encode()
        shape = k % 4
        if shape == 0:
            add("filler-plain-%d" % k, message(n, "Filler %d %s" % (k, b_word(sample, label) if label != "us-ascii" else ""), "text/plain; charset=%s" % label, b64(text), "base64"))
        elif shape == 1:
            ctype, body = multipart("alternative", "fa-%d" % k, [
                entity("text/plain; charset=%s" % label, qp(text), "quoted-printable"),
                entity("text/html; charset=utf-8", ("<p>%d</p>" % k).encode(), "7bit")])
            add("filler-alt-%d" % k, message(n, "Filler alt %d" % k, ctype, body))
        elif shape == 2:
            ctype, body = multipart("mixed", "fm-%d" % k, [
                entity("text/plain; charset=%s" % label, b64(text), "base64"),
                entity("application/octet-stream", b64(bytes((k * j) % 256 for j in range(300))), "base64", ["Content-Disposition: attachment; filename=\"blob%d.bin\"" % k])])
            add("filler-mixed-%d" % k, message(n, "Filler mixed %d" % k, ctype, body))
        else:
            add("filler-thread-%d" % k, message(n, "Re: Re: filler %d" % k, "text/plain; charset=%s" % label, qp(text), "quoted-printable",
                                                ["In-Reply-To: <filler%d@example.com>" % (k - 1), "References: <filler%d@example.com> <filler%d@example.com>" % (k - 2, k - 1)]))
        n += 1
        k += 1
    return corpus


def main():
    corpus = build()
    os.makedirs(OUT, exist_ok=True)
    for old in os.listdir(OUT):
        if old.endswith(".eml"):
            os.remove(os.path.join(OUT, old))
    for index, (name, data) in enumerate(corpus):
        with open(os.path.join(OUT, "%03d-%s.eml" % (index, name)), "wb") as handle:
            handle.write(data)
    print("%d messages written to %s" % (len(corpus), OUT), file=sys.stderr)


if __name__ == "__main__":
    main()
