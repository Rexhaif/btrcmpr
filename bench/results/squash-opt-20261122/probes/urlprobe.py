import sys,ctypes as C,collections,re
from pathlib import Path
z=C.CDLL('libzstd.so.1');lz=C.CDLL('liblz4.so.1')
def comp(data):
 n=len(data)
 if not n:return (0,0,0)
 b=C.create_string_buffer(n+n//50+400)
 return [min(n,lz.LZ4_compress_default(data,b,n,len(b))),*[min(n,z.ZSTD_compress(b,len(b),data,n,lv)) for lv in [1,5]]]
def var(x):
 b=bytearray()
 while x>=128:b.append(128|x&127);x>>=7
 b.append(x);return b
def enc(s,mode):
 rows=s.splitlines(keepends=True);ln=bytearray();prefix=bytearray();suffix=bytearray();order=bytearray();hi=bytearray()
 if mode&8:
  tags=[re.split(rb'(?<=[/:.?&;=#])',line) for line in rows];freq=collections.Counter(c for v in tags for c in v if c);words=sorted(freq,key=lambda q:(-freq[q],q));codes={w:i for i,w in enumerate(words)};active={w:i for w,i in codes.items() if freq[w]>1};prev=b''
  for w in words[:len(active)]:
   k=next((i for i,(a,b) in enumerate(zip(w,prev)) if a!=b),min(len(w),len(prev)));prefix+=var(k);ln+=var(len(w)-k);suffix+=w[k:];prev=w
  uncommon=bytearray()
  for v in tags:
   for w in filter(None,v):
    i=active.get(w,-1)+1;order+=var(i)
    if i==0:hi+=var(len(w));uncommon+=w
  streams=[ln,prefix,suffix,order,hi,uncommon]
 else:
  ix=sorted(range(len(rows)),key=lambda k:rows[k]);last=b'';ranks=[0]*len(rows)
  for j,i in enumerate(ix):
   ranks[i]=j;r=rows[i];i=next((k for k,(a,b) in enumerate(zip(last,r)) if a!=b),min(len(last),len(r)));ln+=var(len(r)-i);prefix+=var(i);suffix+=r[i:];last=r
  last=0
  for j in ranks:
   v=j
   if mode&2:v=j-last;last=j;v=2*v if v>=0 else -2*v-1
   if mode&4:order+=var(v)
   else:order.append(v&255);hi+=var(v>>8)
  streams=[ln,prefix,suffix,order,hi]
 if mode&1:streams=[b''.join(streams)]
 return [sum(d) for d in zip(*(comp(bytes(v))for v in streams))]
s=Path('bench/data/squash-extra/urls.10K').read_bytes()
for size in [65536,196608,1048576]:
 blocks=[s[i:i+size]for i in range(0,len(s),size)]
 print(size,'base',[sum(d)for d in zip(*(comp(b)for b in blocks))],flush=True)
 for mode in range(10):print(size,mode,[sum(d)for d in zip(*(enc(b,mode)for b in blocks))],flush=True)
