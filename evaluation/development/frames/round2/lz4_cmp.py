import os, subprocess, random, pyarrow as pa, hashlib, struct
random.seed(9)
os.makedirs("lz4", exist_ok=True)
GUION=os.environ["GUION"]
cases={}
cases["empty"]=b""
cases["one"]=b"a"
cases["zeros1m"]=bytes(1_000_000)
cases["text"]=(b"the quick brown fox jumps over the lazy dog. "*5000)
cases["random64k"]=random.randbytes(65536)
cases["random64k+1"]=random.randbytes(65537)
cases["random300k"]=random.randbytes(300_000)
cases["mixed"]=b"".join(random.choice([random.randbytes(random.randint(1,300)), b"abc"*random.randint(1,200), bytes(random.randint(1,500))]) for _ in range(3000))
cases["csv"]=("".join(f"{i},{i*7%1000},name{i%50}\n" for i in range(100000))).encode()
cases["blocksize-edge"]=bytes(range(256))*256*3
for n in range(40):
    cases[f"rand{n}"]=b"".join(random.choice([random.randbytes(random.randint(0,40)), b"xyz"*random.randint(0,30)]) for _ in range(random.randint(0,60)))
open("lz4_in.txt","w").write("\n".join(cases)+"\n")
for n,d in cases.items():
    open(f"lz4/{n}.raw","wb").write(d)
    open(f"lz4/{n}.pa.lz4","wb").write(pa.compress(d,codec="lz4",asbytes=True)) if d else open(f"lz4/{n}.pa.lz4","wb").write(pa.compress(b"",codec="lz4",asbytes=True))
r=subprocess.run([GUION,"run","lz4.gu","--approve-capabilities"],capture_output=True,text=True)
print(r.stdout,r.stderr)
ok_dec=ok_enc=0; bad=[]
for n,d in cases.items():
    # Guion reads pyarrow's frame
    p=f"lz4/{n}.dec"
    if os.path.exists(p) and open(p,"rb").read()==d: ok_dec+=1
    else: bad.append(("guion decompress of pyarrow frame",n,open(f"lz4/{n}.dec.err").read() if os.path.exists(f"lz4/{n}.dec.err") else "differs"))
    # pyarrow reads Guion's frame
    g=open(f"lz4/{n}.guion.lz4","rb").read()
    try:
        out=pa.decompress(g,decompressed_size=len(d),codec="lz4",asbytes=True) if d else pa.decompress(g,decompressed_size=0,codec="lz4",asbytes=True)
        if out==d: ok_enc+=1
        else: bad.append(("pyarrow decompress of guion frame",n,"differs"))
    except Exception as e: bad.append(("pyarrow decompress of guion frame",n,str(e)[:100]))
print(f"{len(cases)} inputs: Guion reads pyarrow's frame correctly {ok_dec}, pyarrow reads Guion's frame correctly {ok_enc}")
for b in bad: print("BAD",b)
# also the lz4 command line tool if present
import shutil
if shutil.which("lz4"):
    for n in ["text","random300k","mixed"]:
        subprocess.run(["lz4","-qf",f"lz4/{n}.raw",f"lz4/{n}.cli.lz4"])
        subprocess.run(["lz4","-dqf",f"lz4/{n}.guion.lz4",f"lz4/{n}.cli.out"],check=True)
        print("lz4 CLI reads Guion frame", n, open(f"lz4/{n}.cli.out","rb").read()==open(f"lz4/{n}.raw","rb").read())
else: print("no lz4 command line tool")
import sys
sys.exit(1 if bad else 0)
