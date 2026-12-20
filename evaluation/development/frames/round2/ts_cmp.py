import datetime, random, subprocess, sys, os, string
random.seed(11)
GUION = os.environ.get("GUION", "guion")
EPOCH = datetime.datetime(1970,1,1,tzinfo=datetime.timezone.utc)
def render(fmt, d):
    return d.strftime(fmt)
FORMATS = [
 "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S.%f%z", "%d/%m/%Y", "%m/%d/%y %I:%M %p", "%d %b %Y",
 "%d %B %Y %H:%M", "%a, %d %b %Y %H:%M:%S %z", "%Y%m%d", "%Y-%j", "%Y-W%W-%w", "%G-W%V-%u",
 "%y%m%d %H%M%S", "%A %d %B %Y", "%Y-%m-%d %H:%M:%S.%f", "%H:%M:%S %Y/%m/%d", "%Y-%m-%d %I:%M:%S %p",
 "%m-%d-%Y", "%Y.%m.%d %H.%M", "%b %d, %Y %Z", "%Y-%U-%a",
]
def rand_dt():
    s = random.randint(-2_000_000_000, 4_000_000_000)
    d = EPOCH + datetime.timedelta(seconds=s, microseconds=random.choice([0,0,123456,5,999999]))
    off = random.choice([0,0,3600*5+1800,-3600*8,3600*14, -3600*3-1800*0])
    return d.astimezone(datetime.timezone(datetime.timedelta(seconds=off)))
def mutate(v):
    r = random.random()
    if r < 0.5 or not v: return v
    i = random.randrange(len(v))
    kind = random.choice("rtidc")
    if kind=="r": return v[:i]+random.choice(string.digits+string.ascii_letters+"-/: ")+v[i+1:]
    if kind=="t": return v[:i]
    if kind=="i": return v[:i]+random.choice(string.digits)+v[i:]
    if kind=="d": return v[:i]+v[i+1:]
    return v.upper() if random.random()<.5 else v.lower()
def ref_parse(fmt, v):
    try:
        d = datetime.datetime.strptime(v, fmt)
    except Exception:
        return None
    if d.tzinfo is None: d = d.replace(tzinfo=datetime.timezone.utc)
    delta = d - EPOCH
    return (delta.days*86400 + delta.seconds)*1000000 + delta.microseconds
import pandas as pd, warnings
warnings.filterwarnings('ignore')
ptotal=0; pequal=0; pdiff=[]
total=0; both_ok=0; mism=[]; disagree=0
for fmt in FORMATS:
    vals=[]
    for _ in range(1500):
        d = rand_dt()
        f = fmt.replace("%Z","UTC")
        try: v = d.strftime(f)
        except Exception: continue
        if "%z" in fmt and False: pass
        vals.append(mutate(v))
    vals=[v for v in vals if "\n" not in v and "\t" not in v] 
    open("fmt.txt","w").write(fmt+"\n"); open("vals.txt","w").write("\n".join(vals))
    r=subprocess.run([GUION,"run","ts.gu","--approve-capabilities"],capture_output=True,text=True)
    if r.returncode: print(fmt, r.stdout, r.stderr); sys.exit(1)
    rows=[l.split("\t") for l in open("ts_guion.tsv").read().splitlines()]
    dis=int(rows[-1][1]); rows=rows[:-1]; disagree+=dis
    assert len(rows)==len(vals),(fmt,len(rows),len(vals))
    pser=pd.to_datetime(pd.Series(vals),format=fmt,utc=True,errors='coerce')
    pvals=[None if pd.isna(x) else int((x - pd.Timestamp('1970-01-01', tz='UTC')) // pd.Timedelta(microseconds=1)) for x in pser]
    for v,row,pv in zip(vals,rows,pvals):
        g0=int(row[1]) if row[0]=="1" else None
        ptotal+=1
        if g0==pv: pequal+=1
        else: pdiff.append((fmt,v,pv,g0))
        total+=1
        ref=ref_parse(fmt,v)
        g=int(row[1]) if row[0]=="1" else None
        if ref is None and g is None: continue
        if ref==g: both_ok+=1; continue
        mism.append((fmt,v,ref,g,row))
print("values",total,"read by both and equal",both_ok,"batch/single disagreements",disagree,"differences from Python strptime",len(mism))
import collections
by=collections.Counter((m[0], "py ok,guion no" if m[3] is None else ("guion ok,py no" if m[2] is None else "value differs")) for m in mism)
for k,c in sorted(by.items()): print(k,c)
seen=set()
for m in mism:
    k=(m[0],m[3] is None, m[2] is None)
    if k in seen: continue
    seen.add(k); print(m)

print('pandas.to_datetime(format=..., utc=True, errors=coerce): equal on',pequal,'of',ptotal)
import collections as C
c=C.Counter((d[0], 'pandas ok,guion no' if d[3] is None else ('guion ok,pandas no' if d[2] is None else 'value differs')) for d in pdiff)
for k,n in sorted(c.items()): print(' ',k,n)
seen=set()
for d in pdiff:
    k=(d[0],d[2] is None,d[3] is None)
    if k in seen: continue
    seen.add(k); print('  e.g.',d)
# Allowed differences: %f with 7 to 9 digits and %z as +HH, which Python refuses and Guion reads.
unexpected=[m for m in mism if m[3] is None]
sys.exit(1 if disagree or unexpected else 0)
