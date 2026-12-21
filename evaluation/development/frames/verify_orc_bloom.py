"""An independent implementation of the hashing of ORC bloom filters (64-bit Murmur3 with seed 104729, and the integer mix of
ORC) checks that every value of a bloom column is in the bit set of its row group, in an UNCOMPRESSED ORC file.

    python3 verify_orc_bloom.py file.orc row_index_stride
"""
import os, sys, struct
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import verify_orc_stats as S
import pyarrow.orc as o, pyarrow as pa
M=(1<<64)-1
def rotl(x,r): return ((x<<r)|(x>>(64-r)))&M
def fmix(k):
    k^=k>>33; k=(k*0xff51afd7ed558ccd)&M; k^=k>>33; k=(k*0xc4ceb9fe1a85ec53)&M; k^=k>>33; return k
def murmur(data):
    C1=0x87c37b91114253d5; C2=0x4cf5ad432745937f; h=104729
    n=len(data)//8
    for i in range(n):
        k=struct.unpack_from("<Q",data,i*8)[0]
        k=(k*C1)&M; k=rotl(k,31); k=(k*C2)&M; h^=k; h=(rotl(h,27)*5+0x52dce729)&M
    tail=data[n*8:]
    if tail:
        k=0
        for i,b in enumerate(tail): k|=b<<(8*i)
        k=(k*C1)&M; k=rotl(k,31); k=(k*C2)&M; h^=k
    h^=len(data); return fmix(h)
def longhash(v):
    k=v&M
    k=((~k)+(k<<21))&M
    k^=(k>>24) if False else (((k if k<1<<63 else k-(1<<64))>>24)&M)
    k=(k+(k<<3)+(k<<8))&M
    k^=(((k if k<1<<63 else k-(1<<64))>>14)&M)
    k=(k+(k<<2)+(k<<4))&M
    k^=(((k if k<1<<63 else k-(1<<64))>>28)&M)
    k=(k+(k<<31))&M
    return k
def i32(x): 
    x&=0xffffffff
    return x-(1<<32) if x>=1<<31 else x
def test(bits, k, h):
    h1=i32(h); h2=i32(h>>32)
    for i in range(1,k+1):
        c=i32(h1+i*h2)
        if c<0: c=~c
        if not (bits[(c%(len(bits)*8))>>3] >> (c%(len(bits)*8)&7))&1: return False
    return True
def main(path, names, stride, strict=False):
    b=open(path,"rb").read()
    pl=b[-1]; ps=S.parse(b[-1-pl:-1]); fl=S.get(ps,1)
    footer=S.parse(b[-1-pl-fl:-1-pl])
    table=o.read_table(path)
    stripes=[S.parse(x) for x in S.get(footer,3,True)]
    start=0; bad=0; total=0; fp=0; probes=0
    for sf in stripes:
        rows=S.get(sf,5); off=S.get(sf,1); il=S.get(sf,2); dl=S.get(sf,3); fl2=S.get(sf,4)
        sfoot=S.parse(b[off+il+dl:off+il+dl+fl2]); pos=off
        for s in S.get(sfoot,1,True):
            f=S.parse(s); kind=S.get(f,1) or 0; col=S.get(f,2) or 0; ln=S.get(f,3) or 0
            if kind==8:
                name=table.column_names[col-1]
                for g,e in enumerate([S.parse(x[2]) for x in S.parse(b[pos:pos+ln]) if x[0]==1]):
                    k=S.get(e,1); bits=S.get(e,3)
                    if k is None: print('nohash',name,g,[(n,w) for n,w,v in e]); continue
                    vals=table.column(name).slice(start+g*stride,min(stride,rows-g*stride)).to_pylist()
                    for v in vals:
                        if v is None: continue
                        t=table.column(name).type
                        if pa.types.is_string(t): h=murmur(v.encode())
                        elif pa.types.is_binary(t): h=murmur(v)
                        elif pa.types.is_floating(t):
                            h=longhash(struct.unpack("<q",struct.pack("<d",v))[0])
                        elif pa.types.is_date(t):
                            import datetime; h=longhash((v-datetime.date(1970,1,1)).days)
                        elif pa.types.is_timestamp(t):
                            import datetime
                            ms=int(pa.scalar(v,t).value)//(1 if False else {'s':1,'ms':1,'us':1000,'ns':1000000}[t.unit]) if t.unit!='s' else int(pa.scalar(v,t).value)*1000
                            h=longhash(ms)
                        else: h=longhash(int(v))
                        total+=1
                        if not test(bits,k,h): bad+=1
            pos+=ln
        start+=rows
    print("bloom members checked", total, "missing", bad)
    assert not strict or (total > 0 and bad == 0), (path, total, bad)
if __name__=="__main__":
    main(sys.argv[1],None,int(sys.argv[2]))
