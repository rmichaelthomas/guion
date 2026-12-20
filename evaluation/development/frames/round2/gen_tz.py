import zoneinfo, datetime, random, sys
random.seed(7)
zones = sorted(zoneinfo.available_timezones())
UTC = datetime.timezone.utc
def off(z, t):
    d = datetime.datetime.fromtimestamp(t, UTC).astimezone(z)
    return int(d.utcoffset().total_seconds()), d
out = []
lo, hi = -2*10**9, 4_102_444_800  # 1906 .. 2100
for name in zones:
    z = zoneinfo.ZoneInfo(name)
    pts = set()
    prev = None
    t = 0
    # scan weekly 1970..2037 for offset changes, then bisect
    step = 7*86400
    last_t, last_o = None, None
    for t in range(-1_000_000_000, 2_150_000_000, step):
        try:
            o, _ = off(z, t)
        except (OverflowError, OSError, ValueError):
            continue
        if last_o is not None and o != last_o:
            a, b = last_t, t
            while b - a > 1:
                m = (a + b)//2
                if off(z, m)[0] == last_o: a = m
                else: b = m
            for dt in (-2, -1, 0, 1, 2):
                pts.add(b + dt)
        last_t, last_o = t, o
    for _ in range(60):
        pts.add(random.randint(lo, hi))
    for t in sorted(pts):
        try:
            o, d = off(z, t)
        except (OverflowError, OSError, ValueError):
            continue
        fr = random.choice([0,0,123456])
        out.append(f"{name}\t{t*1000000 + fr}\t{o}\t{d.strftime('%Y-%m-%d %H:%M:%S')}.{fr:06d}")
        # microsecond fraction applied only to Guion input; fields compare ignoring it
open('tz_cases.tsv','w').write("\n".join(out)+"\n")
print(len(zones), len(out))
