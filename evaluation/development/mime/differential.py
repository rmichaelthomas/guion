"""Compares std:mime with CPython's email package (policy.default) over corpus/.

Usage: python3 -I differential.py GUION_DUMP [--report FILE]

GUION_DUMP is the output of `guion run dump.gu` in this folder. This script makes the same facts
with CPython (see dump.gu for the line format), compares them, and fails on any disagreement that
differences.txt does not list. differences.txt lines are `file<TAB>fact<TAB>reason`, where fact is
the first word of the line that differs (SUBJECT, ADDR, DATE, PART, PLAIN, HTML, ATTACH) or `*`.
"""

import email
import email.policy
import hashlib
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def digest(data):
    return hashlib.sha256(data).hexdigest()


def hex_text(text):
    return text.encode("utf-8", "surrogatepass").hex()


def addresses(header, value):
    out = []
    for group in value.groups:
        if group.display_name is not None:
            out.append("ADDR %s %s %s %s" % (header, hex_text(group.display_name), "", hex_text(group.display_name)))
        for address in group.addresses:
            name = group.display_name or ""
            out.append("ADDR %s %s %s %s" % (header, hex_text(address.display_name), hex_text(address.addr_spec), hex_text(name)))
    return out


def text_of(part):
    try:
        return digest(part.get_content().encode("utf-8", "surrogatepass"))
    except Exception:
        return "ERR"


def cpython_facts(name, data):
    lines = ["FILE " + name]
    msg = email.message_from_bytes(data, policy=email.policy.default)
    subject = msg["subject"]
    lines.append("SUBJECT " + (hex_text(str(subject)) if subject is not None else "-"))
    for header in ("from", "to", "cc"):
        values = msg.get_all(header)
        if values:
            for value in values:
                try:
                    lines.extend(addresses(header, value))
                except Exception:
                    lines.append("ADDRERR " + header)
    date = msg["date"]
    if date is None:
        lines.append("DATE -")
    else:
        try:
            moment = date.datetime
            if moment is None:
                lines.append("DATE ERR")
            else:
                if moment.tzinfo is None:
                    import datetime
                    moment = moment.replace(tzinfo=datetime.timezone.utc)
                lines.append("DATE %d" % int(moment.timestamp()))
        except Exception:
            lines.append("DATE ERR")
    for index, part in enumerate(msg.walk()):
        ctype = part.get_content_type()
        if part.is_multipart():
            body = b""
        else:
            body = part.get_payload(decode=True)
            if body is None:
                body = b""
        text = text_of(part) if ctype.startswith("text/") else "-"
        lines.append("PART %d %s %s %s" % (index, ctype, digest(body), text))
    for kind in ("plain", "html"):
        body = msg.get_body(preferencelist=(kind,))
        lines.append("%s %s" % (kind.upper(), text_of(body) if body is not None else "-"))
    return lines


def group(lines):
    files = {}
    current = None
    for line in lines:
        if line.startswith("FILE "):
            current = line[5:]
            files[current] = []
        elif current is not None:
            files[current].append(line)
    return files


def comparable(lines):
    # Defects, attachments and errors are std:mime's own reports; CPython has no line for them.
    return [line for line in lines if not line.startswith(("DEFECTS", "ATTACH", "ERROR"))]


def main():
    guion_dump = sys.argv[1]
    report = None
    if "--report" in sys.argv:
        report = sys.argv[sys.argv.index("--report") + 1]
    allowed = {}
    with open(os.path.join(HERE, "differences.txt"), encoding="utf-8") as handle:
        for line in handle:
            line = line.rstrip("\n")
            if not line or line.startswith("#"):
                continue
            file, fact, reason = line.split("\t", 2)
            allowed[(file, fact)] = reason
    with open(guion_dump, encoding="utf-8") as handle:
        guion = group(handle.read().splitlines())
    corpus = os.path.join(HERE, "corpus")
    names = sorted(name for name in os.listdir(corpus) if name.endswith(".eml"))
    unlisted = []
    listed = []
    used = set()
    for name in names:
        with open(os.path.join(corpus, name), "rb") as handle:
            data = handle.read()
        theirs = comparable(cpython_facts(name, data)[1:])
        ours = comparable(guion.get(name, ["MISSING"]))
        if theirs == ours:
            continue
        facts = set()
        for line in set(theirs) ^ set(ours):
            facts.add(line.split(" ", 1)[0])
        for fact in sorted(facts):
            key = (name, fact) if (name, fact) in allowed else (name, "*")
            if key in allowed:
                listed.append((name, fact, allowed[key]))
                used.add(key)
            else:
                ours_only = [line for line in ours if line not in theirs and line.startswith(fact)]
                theirs_only = [line for line in theirs if line not in ours and line.startswith(fact)]
                unlisted.append((name, fact, ours_only, theirs_only))
    stale = sorted(set(allowed) - used)
    out = []
    out.append("messages: %d; agree on every fact: %d; listed differences: %d; unlisted: %d; stale list entries: %d"
               % (len(names), len(names) - len({n for n, _, _ in listed} | {n for n, _, _, _ in unlisted}), len(listed), len(unlisted), len(stale)))
    for name, fact, reason in listed:
        out.append("LISTED %s %s: %s" % (name, fact, reason))
    for name, fact, ours_only, theirs_only in unlisted:
        out.append("UNLISTED %s %s\n  guion:   %s\n  cpython: %s" % (name, fact, ours_only, theirs_only))
    for key in stale:
        out.append("STALE %s %s" % key)
    text = "\n".join(out) + "\n"
    sys.stdout.write(text)
    if report:
        with open(report, "w", encoding="utf-8") as handle:
            handle.write(text)
    sys.exit(1 if unlisted or stale else 0)


if __name__ == "__main__":
    main()
