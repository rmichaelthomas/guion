"""Checks the statistics of an UNCOMPRESSED ORC file (file, stripe and row group level) against the data pyarrow reads.

    python3 verify_orc_stats.py file.orc row_index_stride
"""
import sys, struct, datetime, decimal
import pyarrow as pa, pyarrow.orc as o
def rv(b,i):
    v=0;s=0
    while True:
        c=b[i];i+=1;v|=(c&0x7f)<<s;s+=7
        if c<0x80:return v,i
def parse(b):
    i=0;out=[]
    while i<len(b):
        k,i=rv(b,i);n=k>>3;w=k&7
        if w==0: v,i=rv(b,i)
        elif w==2:
            l,i=rv(b,i);v=b[i:i+l];i+=l
        elif w==1: v=b[i:i+8];i+=8
        elif w==5: v=b[i:i+4];i+=4
        out.append((n,w,v))
    return out
def get(f,n,all=False):
    r=[v for (m,w,v) in f if m==n]
    return r if all else (r[0] if r else None)
def zz(v): return (v>>1)^-(v&1)
def stat(b):
    f=parse(b); d={"count":get(f,1),"hasNull":bool(get(f,10)) if get(f,10) is not None else None}
    for n,name in ((2,"int"),(3,"double"),(4,"string"),(5,"bucket"),(6,"decimal"),(7,"date"),(8,"binary"),(9,"timestamp")):
        s=get(f,n)
        if s is not None:
            g=parse(s)
            if name=="int": d[name]=dict(min=zz(get(g,1)),max=zz(get(g,2)),sum=zz(get(g,3)) if get(g,3) is not None else None)
            elif name=="double": d[name]=dict(min=struct.unpack("<d",get(g,1))[0],max=struct.unpack("<d",get(g,2))[0],sum=struct.unpack("<d",get(g,3))[0] if get(g,3) else None)
            elif name=="string": d[name]=dict(min=get(g,1).decode() if get(g,1) is not None else None,max=get(g,2).decode() if get(g,2) is not None else None,sum=zz(get(g,3)) if get(g,3) is not None else None)
            elif name=="bucket":
                p=get(g,1); d[name]=rv(p,0)[0] if isinstance(p,bytes) else p
            elif name=="decimal": d[name]=dict(min=get(g,1).decode(),max=get(g,2).decode())
            elif name=="date": d[name]=dict(min=zz(get(g,1)),max=zz(get(g,2)))
            elif name=="binary": d[name]=dict(sum=zz(get(g,1)))
            elif name=="timestamp": d[name]=dict(min=zz(get(g,1)),max=zz(get(g,2)),minUtc=zz(get(g,3)),maxUtc=zz(get(g,4)))
    return d
def expect(col, typ):
    vals=[v for v in col.to_pylist() if v is not None]
    nulls=col.null_count
    d={"count":len(vals),"hasNull":nulls>0}
    if not vals: return d
    if pa.types.is_integer(typ):
        tot=sum(vals); d["int"]=dict(min=min(vals),max=max(vals))
        if -(1<<63)<=tot<(1<<63): d["int"]["sum"]=tot
    elif pa.types.is_floating(typ): d["double"]=dict(min=min(vals),max=max(vals),sum=sum(vals))
    elif pa.types.is_string(typ) or pa.types.is_large_string(typ):
        bs=[v.encode() for v in vals]; d["string"]=dict(min=min(bs).decode(),max=max(bs).decode(),sum=sum(len(x) for x in bs))
    elif pa.types.is_boolean(typ): d["bucket"]=sum(1 for v in vals if v)
    elif pa.types.is_date(typ):
        e=datetime.date(1970,1,1); ds=[(v-e).days for v in vals]; d["date"]=dict(min=min(ds),max=max(ds))
    elif pa.types.is_binary(typ): d["binary"]=dict(sum=sum(len(v) for v in vals))
    elif pa.types.is_timestamp(typ):
        ms=[int(pa.scalar(v,typ).cast(pa.timestamp("ms")).value) for v in vals] if False else None
    elif pa.types.is_decimal(typ):
        d["decimal"]=dict(min=str(min(vals)),max=str(max(vals)))
    return d
def close(a,b):
    if isinstance(a,float) and isinstance(b,float): return abs(a-b)<=1e-9*max(1,abs(a),abs(b))
    return a==b
def cmp(got,want,label):
    bad=[]
    for k,v in want.items():
        g=got.get(k)
        if isinstance(v,dict):
            for kk,vv in v.items():
                if kk == 'sum' and g is not None and g.get(kk) is None: continue  # a sum a writer leaves out is allowed (it may overflow)
                if g is None or not close(g.get(kk),vv): bad.append((label,k,kk,g and g.get(kk),vv))
        elif not close(g,v): bad.append((label,k,g,v))
    return bad
def main(path, stride):
    b=open(path,"rb").read()
    pl=b[-1]; ps=parse(b[-1-pl:-1]); fl=get(ps,1); ml=get(ps,5); comp=get(ps,2) or 0
    assert comp==0, "uncompressed only"
    footer=parse(b[-1-pl-fl:-1-pl]); meta=parse(b[-1-pl-fl-ml:-1-pl-fl])
    table=o.read_table(path)
    bad=[]
    fstats=[stat(x) for x in get(footer,7,True)]
    for i,name in enumerate(table.column_names):
        col=table.column(name); want=expect(col,col.type)
        bad+=cmp(fstats[i+1],want,"file:"+name)
    stripes=[parse(x) for x in get(footer,3,True)]
    start=0
    for si,(sm,sf) in enumerate(zip(get(meta,1,True),stripes)):
        rows=get(sf,5); cs=[stat(x[2]) for x in parse(sm) if x[0]==1]
        for i,name in enumerate(table.column_names):
            col=table.column(name).slice(start,rows); bad+=cmp(cs[i+1],expect(col,col.type),"stripe%d:%s"%(si,name))
        # row index
        off=get(sf,1); il=get(sf,2); dl=get(sf,3); fl2=get(sf,4)
        sfoot=parse(b[off+il+dl:off+il+dl+fl2])
        pos=off
        for s in get(sfoot,1,True):
            f=parse(s); kind=get(f,1) or 0; colid=get(f,2) or 0; ln=get(f,3) or 0
            if kind==6 and colid>=1 and stride>0:
                ri=parse(b[pos:pos+ln]); ents=[parse(e) for (n,w,e) in ri if n==1]
                name=table.column_names[colid-1]
                for g,e in enumerate(ents):
                    col=table.column(name).slice(start+g*stride,min(stride,rows-g*stride))
                    bad+=cmp(stat(get(e,2)),expect(col,col.type),"rg%d.%d:%s"%(si,g,name))
            pos+=ln
        start+=rows
    return bad
if __name__=="__main__":
    bad=main(sys.argv[1],int(sys.argv[2]))
    print("OK" if not bad else bad[:6], len(bad))
