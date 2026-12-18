import collections
exp=[l.rstrip("\n").split("\t") for l in open('tz_cases.tsv') if l.strip()]
got=[l.rstrip("\n").split("\t") for l in open('tz_guion.tsv') if l.strip()]
assert len(exp)==len(got)
bad=collections.defaultdict(list); unknown=set()
for e,g in zip(exp,got):
    assert e[0]==g[0] and e[1]==g[1]
    if g[2].startswith("ERR"):
        unknown.add((e[0],g[2])); continue
    if e[2]!=g[2] or e[3]!=g[3]:
        bad[e[0]].append((e[1],e[2],e[3],g[2],g[3]))
print("cases",len(exp),"zones",len({e[0] for e in exp}))
print("unknown/err zones",len(unknown),sorted(unknown)[:20])
print("zones with mismatches",len(bad),"mismatched cases",sum(len(v) for v in bad.values()))
for z,v in sorted(bad.items())[:40]: print(z,len(v),v[0])

# The 2026c reference (zic output) against Guion and against Python.
import json, bisect
ref={}
for l in open('ref.jsonl'):
    r=json.loads(l); ref[r['zone']]=(r['initial'],[c[0] for c in r['changes']],[c[1] for c in r['changes']])
def ref_off(z,t):
    i,ts,os_=ref[z]
    k=bisect.bisect_right(ts,t)
    return i if k==0 else os_[k-1]
g_vs_ref=0; p_vs_ref=0
for e,g in zip(exp,got):
    t=int(e[1])//1000000 if int(e[1])>=0 else -((-int(e[1]))//1000000)-(1 if (-int(e[1]))%1000000 else 0)
    r=ref_off(e[0],t)
    if r!=int(g[2]): g_vs_ref+=1
    if r!=int(e[2]): p_vs_ref+=1
print("Guion differs from the 2026c zic reference:",g_vs_ref,"; Python's zoneinfo (newer tzdata) differs from it:",p_vs_ref)
import sys
sys.exit(1 if g_vs_ref or unknown else 0)
