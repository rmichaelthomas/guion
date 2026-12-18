import random, datetime, time, subprocess, os, pandas as pd, numpy as np
random.seed(3)
N=500_000
EPOCH=datetime.datetime(1970,1,1)
FORMATS=["%Y-%m-%d %H:%M:%S","%d/%m/%Y","%Y-%m-%dT%H:%M:%S.%f%z","%m/%d/%y %I:%M %p"]
GUION=os.environ["GUION"]
secs=np.random.default_rng(1).integers(0,2_000_000_000,N)
base=pd.to_datetime(secs,unit='s')
for fmt in FORMATS:
    if "%z" in fmt:
        strs=(base.strftime("%Y-%m-%dT%H:%M:%S")+".123456+0100").tolist()
    elif "%f" in fmt:
        strs=base.strftime(fmt.replace("%f","000000")).tolist()
    else:
        strs=base.strftime(fmt).tolist()
    open("sfmt.txt","w").write(fmt+"\n"); open("svals.txt","w").write("\n".join(strs))
    r=subprocess.run([GUION,"run","--allow-clock","speed_ts.gu","--approve-capabilities"],capture_output=True,text=True)
    print(fmt); print("  guion:",r.stdout.strip().replace("\n","\n         "), r.stderr[:300])
    best=1e9
    for _ in range(3):
        t=time.perf_counter(); out=pd.to_datetime(pd.Series(strs),format=fmt,utc=True); best=min(best,time.perf_counter()-t)
    print(f"  pandas to_datetime(format=..., utc=True): {best*1000:.0f} ms (best of 3), pandas {pd.__version__}")
    # same results?
    gb=out.astype("datetime64[us, UTC]").astype("int64").to_numpy() if hasattr(out,'astype') else None
