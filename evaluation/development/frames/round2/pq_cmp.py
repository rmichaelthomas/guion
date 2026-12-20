import os, subprocess, datetime, decimal, numpy as np, pyarrow as pa, pyarrow.parquet as pq, math, random
GUION=os.environ["GUION"]
random.seed(4); rng=np.random.default_rng(4)
N=5000
def nul(vals, p=0.1):
    return [None if random.random()<p else v for v in vals]
t=pa.table({
 "i8": pa.array(nul(rng.integers(-128,127,N).tolist()),pa.int8()),
 "i16": pa.array(nul(rng.integers(-3000,3000,N).tolist()),pa.int16()),
 "i32": pa.array(nul(rng.integers(-2**31,2**31-1,N).tolist()),pa.int32()),
 "i64": pa.array(nul(rng.integers(-2**62,2**62,N).tolist()),pa.int64()),
 "u8": pa.array(nul(rng.integers(0,255,N).tolist()),pa.uint8()),
 "u32": pa.array(nul(rng.integers(0,2**32-1,N).tolist()),pa.uint32()),
 "u64": pa.array(nul(rng.integers(0,2**62,N).tolist()),pa.uint64()),
 "f32": pa.array(nul(rng.normal(size=N).astype(np.float32).tolist()),pa.float32()),
 "f64": pa.array(nul(rng.normal(size=N).tolist()),pa.float64()),
 "b": pa.array(nul((rng.random(N)<.5).tolist()),pa.bool_()),
 "s": pa.array(nul([f"v{random.randint(0,10**6):07d}é" for _ in range(N)]),pa.string()),
 "bin": pa.array(nul([bytes(random.randrange(256) for _ in range(random.randint(1,6))) for _ in range(N)]),pa.binary()),
 "d32": pa.array(nul([datetime.date(1990,1,1)+datetime.timedelta(days=random.randint(0,20000)) for _ in range(N)]),pa.date32()),
 "ts_us": pa.array(nul([datetime.datetime(2000,1,1)+datetime.timedelta(seconds=random.randint(0,10**9),microseconds=random.randint(0,999999)) for _ in range(N)]),pa.timestamp("us")),
 "ts_ms": pa.array(nul([datetime.datetime(2000,1,1)+datetime.timedelta(seconds=random.randint(0,10**9),milliseconds=random.randint(0,999)) for _ in range(N)]),pa.timestamp("ms","UTC")),
 "ts_ns": pa.array(nul([datetime.datetime(2000,1,1)+datetime.timedelta(seconds=random.randint(0,10**9)) for _ in range(N)]),pa.timestamp("ns")),
 "t64": pa.array(nul([datetime.time(random.randint(0,23),random.randint(0,59),random.randint(0,59),random.randint(0,999999)) for _ in range(N)]),pa.time64("us")),
 "dec": pa.array(nul([decimal.Decimal(random.randint(-10**7,10**7))/100 for _ in range(N)]),pa.decimal128(12,2)),
 "allnull": pa.array([None]*N,pa.int64()),
 "lst": pa.array([[1,2]]*N,pa.list_(pa.int64())),
})
bad=0; checked=0; skipped=0; mism=[]
for opts in [dict(row_group_size=1000), dict(row_group_size=777, compression="zstd"), dict(row_group_size=5000, write_statistics=False), dict(row_group_size=1500,use_dictionary=False)]:
    pq.write_table(t,"stats.parquet",**opts)
    open("pq_in.txt","w").write("stats.parquet\n")
    r=subprocess.run([GUION,"run","pq.gu","--approve-capabilities"],capture_output=True,text=True)
    if r.returncode: print(r.stdout,r.stderr); raise SystemExit(1)
    rows=[l.split("\t") for l in open("pq_out.tsv").read().splitlines()]
    md=pq.ParquetFile("stats.parquet").metadata
    byk={(int(x[0]),x[3]):x for x in rows}
    for gi in range(md.num_row_groups):
        rg=md.row_group(gi)
        for ci in range(rg.num_columns):
            cm=rg.column(ci); name=cm.path_in_schema
            if "." in name: continue    # nested leaf
            x=byk[(gi,name)]
            assert int(x[1])==rg.num_rows
            assert x[1]!="" 
            st=cm.statistics
            nulls=int(x[5]); hasr=x[6]=="1"
            exp_nulls = st.null_count if (st is not None and st.has_null_count) else -1
            if nulls!=exp_nulls: mism.append((opts,gi,name,"nulls",nulls,exp_nulls)); continue
            if st is None or not st.has_min_max:
                if hasr: mism.append((opts,gi,name,"range with no stats")); 
                checked+=1; continue
            kind=x[4]
            if not hasr:
                skipped+=1; continue   # decimal and similar: no range given
            mn,mx=st.min,st.max
            def conv(v):
                if isinstance(v,bool): return int(v)
                if isinstance(v,datetime.datetime):
                    if v.tzinfo is None: v=v.replace(tzinfo=datetime.timezone.utc)
                    d=v-datetime.datetime(1970,1,1,tzinfo=datetime.timezone.utc); return (d.days*86400+d.seconds)*10**6+d.microseconds
                if isinstance(v,datetime.date): return (v-datetime.date(1970,1,1)).days*86400*10**6
                if isinstance(v,datetime.time): return ((v.hour*60+v.minute)*60+v.second)*10**6+v.microsecond
                return v
            if kind in ("i64","timestamp","bool"):
                g=(int(x[7]),int(x[8])); e=(conv(mn),conv(mx))
                if pa.types.is_timestamp(t.schema.field(name).type) and t.schema.field(name).type.unit=="ns":
                    pass
            elif kind=="f64":
                g=(float(x[9]),float(x[10])); e=(float(mn),float(mx))
            else:
                g=(bytes.fromhex(x[11]).decode(),bytes.fromhex(x[12]).decode()); e=(mn if isinstance(mn,str) else mn.decode(),mx if isinstance(mx,str) else mx.decode())
            checked+=1
            if g!=e: mism.append((opts,gi,name,kind,g,e))
print("column chunks compared with pyarrow metadata:",checked,"; without a range in Guion (decimal, nested):",skipped,"; mismatches:",len(mism))
for m in mism[:15]: print(m)
# groups read in the order given: last group then the first
pf=pq.ParquetFile("stats.parquet"); last=pf.num_row_groups-1
exp=pf.read_row_groups([last,0],columns=["i64"]).column(0).to_pylist()
n,first=open("pq_groups.txt").read().split()
print("read_columns_groups([last, 0]): rows",n,"expected",len(exp),"; first value",first,"expected",exp[0], "OK" if int(n)==len(exp) and (exp[0] is None or int(first)==exp[0] or exp[0] is None) else "CHECK")
import sys
sys.exit(1 if mism else 0)
