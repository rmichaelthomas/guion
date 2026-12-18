import numpy as np, pandas as pd, time, subprocess, os
rng=np.random.default_rng(2); N=1_000_000
df=pd.DataFrame({"id":np.arange(N),"x":rng.normal(size=N).round(6),"y":rng.integers(0,10**6,N),"name":rng.choice(["alpha","beta","gamma","delta","eps"],N),"flag":rng.random(N)<.5,"z":rng.normal(size=N).round(3)})
df.loc[rng.random(N)<.05,"x"]=np.nan
df.to_csv("big.csv",index=False)
print("file MB", os.path.getsize("big.csv")/1e6)
r=subprocess.run([os.environ["GUION"],"run","--allow-clock","speed_csv.gu","--approve-capabilities"],capture_output=True,text=True); print("(first round is cold; read the later rounds)"); print(r.stdout, r.stderr[:500])
for kw,label in [({},"pandas.read_csv (C engine)"),({"engine":"pyarrow"},"pandas.read_csv (pyarrow engine)")]:
    best=1e9
    for _ in range(3):
        t=time.perf_counter(); pd.read_csv("big.csv",**kw); best=min(best,time.perf_counter()-t)
    print(f"{label}: {best*1000:.0f} ms best of 3")
