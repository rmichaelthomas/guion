"""std:pst against readpst: python3 -I pst_check.py GUION FILE ...

Every folder with something in it, its counts, and for each message the subject, the date, who it
was sent to (by address, or by name where the file has no headers) and the SHA-256 of every attachment. Only counts are printed, so it can be run on a
person's own export. readpst (libpst) is a test tool: it is not part of Guion.

What readpst does differently, and is allowed for here: a message without transport headers gets its
date in this computer's zone marked as UTC (so readpst runs with TZ=UTC); the compressed RTF body and
the meeting it writes itself are not attachments of the message; posts (IPM.Post) are left out; a
journal entry is written as a calendar file."""
import collections, email, email.policy, email.utils, hashlib, json, os, re, shutil, subprocess, sys, tempfile
guion = os.path.abspath(sys.argv[1]); here = os.path.dirname(os.path.abspath(__file__))
C = collections.Counter
def norm(t): return re.sub(r"\s+", " ", (t or "").replace("\ufffd", "?")).strip()
def ours(path, work):
    shutil.copy(os.path.join(here, "pst_dump.gu"), work); shutil.copy(path, os.path.join(work, "in.pst"))
    out = subprocess.run([guion, "run", "pst_dump.gu", "in.pst"], cwd=work, capture_output=True, text=True)
    folder, seen, problems, people = "", collections.defaultdict(C), 0, collections.defaultdict(list)
    for line in out.stdout.splitlines():
        if not line.startswith("{"): continue
        d = json.loads(line)
        if "folder" in d: folder = d["folder"][-1] if d["folder"] else ""
        if "id" not in d: continue
        if "error" in d or d["problems"]: problems += 1
        k = d.get("class", "").lower()
        if "event" in d: seen[folder][("event", norm(d["event"][1]))] += 1
        elif k.startswith("ipm.activity"): seen[folder][("event", norm(d["subject"]))] += 1
        elif "contact" in d: seen[folder][("contact",)] += 1
        elif k.startswith(("ipm.note", "ipm.schedule")):
            files = tuple(sorted(a.split("|")[2] for a in d["attachments"] if a.split("|")[3] == "" and not a.split("|")[0].endswith(".eml")))
            seen[folder][("mail", norm(d["subject"]), d["sent"], files)] += 1
            people[(folder, norm(d["subject"]), d["sent"])].append((set(d["to"]), names(r.split("|")[1] or r.split("|")[2] for r in d["recipients"] if not r.startswith("bcc"))))
        else: seen[folder][("other", k)] += 1
    return seen, problems, people, out
def who(text):
    return {a.strip("'").lower() for _, a in email.utils.getaddresses(text) if re.fullmatch(r"[^@\s]+@[^@\s]+", a)}
def names(values):
    return {n for n in (re.sub(r"<.*|\(.*?\)|[\s\"'\\]", "", v).lower() for v in values) if n}
def theirs(path, work):
    subprocess.run(["readpst", "-D", "-S", "-e", "-t", "ecaj", "-o", work, path], capture_output=True, env={**os.environ, "TZ": "UTC"})
    seen, people = collections.defaultdict(C), collections.defaultdict(list)
    for root, _, files in os.walk(work):
        for f in files:
            raw = open(os.path.join(root, f), "rb").read(); folder = os.path.basename(root)
            if f.endswith(".ics"):
                m = re.search(rb"\r?\nSUMMARY:(.*?)\r?\n(?! )", raw, re.S)
                seen[folder][("event", norm(re.sub(r"\\(.)", r"\1", re.sub(r"\r?\n ", "", (m.group(1) if m else b"").decode("utf-8", "replace")))))] += 1
            elif f.endswith(".vcf"): seen[folder][("contact",)] += 1
            elif f.endswith(".eml"):
                m = email.message_from_bytes(raw, policy=email.policy.default)
                try: when = int(email.utils.parsedate_to_datetime(str(m["Date"])).timestamp())
                except Exception: when = None
                # An item readpst makes of something that is not a message: no date, subject or text.
                if when is None and not norm(str(m["Subject"] or "")) and m["Message-ID"] is None and len(raw) < 600: continue
                files = []
                for p in m.walk():
                    if p.get_content_maintype() == "multipart" or p.get_content_type() == "message/rfc822": continue
                    if p.get_content_disposition() == "attachment" and p.get_filename() != "rtf-body.rtf" and not (p.get_content_type() == "text/calendar" and re.fullmatch(r"i\d+\.ics", p.get_filename() or "i0.ics")): files.append(hashlib.sha256(p.get_payload(decode=True) or b"").hexdigest())
                seen[folder][("mail", norm(str(m["Subject"] or "")), when, tuple(sorted(files)))] += 1
                text = [str(v) for h in ("To", "Cc") for v in m.get_all(h, [])]
                people[(folder, norm(str(m["Subject"] or "")), when)].append((who(text), names(x for t in text for x in re.split(r";|>,", t))))
    return seen, people
bad = 0
for path in sys.argv[2:]:
    with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
        mine, problems, p1, out = ours(path, a); other, p2 = theirs(path, b)
        if out.returncode or "unreadable" not in out.stdout: print(os.path.basename(path), "did not read", out.stdout[:200], out.stderr[:200]); bad += 1; continue
        both = C(); diff = C()
        detail = []
        for folder in sorted(set(mine) | set(other)):
            x, y = mine.get(folder, C()), other.get(folder, C())
            for kind in ("mail", "event", "contact"):
                strip = lambda c: C({k: n for k, n in c.items() if k[0] == kind})
                p, q = strip(x), strip(y)
                both[kind] += sum((p & q).values())
                if p != q:
                    diff[kind] += max(sum((p - q).values()), sum((q - p).values())); detail.append((folder, list((p - q).items())[:3], list((q - p).items())[:3]))
        same = other_people = 0
        for key in p1.keys() & p2.keys():
            for a1, n1 in p1[key]:
                if any(a1 == a2 or n1 == n2 for a2, n2 in p2[key]): same += 1
                else: other_people += 1; detail.append((key, a1, n1, p2[key]))
        if other_people: diff["recipients"] = other_people
        both["recipients"] = same
        print(f"{os.path.basename(path)}: agree {dict(both)}, differ {dict(diff)}, with problems {problems}, only here {sum(n for c in mine.values() for k, n in c.items() if k[0] == 'other')}")
        if os.environ.get("PST_DETAIL"): [print("  ", d) for d in detail[:8]]
        bad += sum(diff.values())
sys.exit(bool(bad))
